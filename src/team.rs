//! Team threads: a handover per thread, shared with the team through git.
//!
//! Each engineer's Gizmo writes one small commit per branch it worked on to
//! `refs/gizmo/threads/<branch>/<author>` and pushes it when the branch is pushed
//! (pre-push hook). `gizmo hook install git` adds a fetch refspec, so a normal
//! `git fetch` brings teammates' handovers. No server: whoever can read the repo
//! can read its threads.
//!
//! A handover holds only what the team works on together: agent prompts (already
//! redacted when stored), files agents edited, and commits. Personal captures
//! (windows, screen text, clipboard, browsing) never go into one.

use anyhow::{bail, Context, Result};
use rusqlite::{params, OptionalExtension};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::io::Write;
use std::path::Path;
use std::process::{Command, Stdio};

use crate::store::Store;

pub const REF_ROOT: &str = "refs/gizmo/threads";
const FETCH_SPEC: &str = "+refs/gizmo/*:refs/gizmo/*";
const MAX_PROMPTS: usize = 15;
const MAX_PROMPT_CHARS: usize = 500;
const MAX_FILES: usize = 30;
const MAX_COMMITS: usize = 20;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Handover {
    pub v: u32,
    pub repo: String,
    pub branch: String,
    pub author: String,
    pub updated: i64,
    pub thread: String,
    /// The workstream the author tagged this thread into ("" when none).
    #[serde(default)]
    pub workstream: String,
    pub prompts: Vec<Note>,
    pub edits: Vec<FileCount>,
    pub commits: Vec<Note>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Note {
    pub ts: i64,
    pub by: String,
    pub text: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct FileCount {
    pub path: String,
    pub count: i64,
}

// ---------------------------------------------------------------- building (server side)

/// The open thread anchored on `repo@branch`, if any.
pub fn thread_for_branch(
    store: &Store,
    repo: &str,
    branch: &str,
) -> Result<Option<(i64, String, String)>> {
    let Some(anchor) = crate::threads::branch_entities(repo, branch)
        .into_iter()
        .find(|e| e.kind == "branch")
    else {
        return Ok(None);
    };
    store.with_conn(|c| {
        Ok(c.query_row(
            "SELECT t.id, t.name, t.workstream FROM thread_members tm
             JOIN nodes n ON n.id = tm.node_id
             JOIN threads t ON t.id = tm.thread_id
             WHERE n.kind = 'branch' AND n.key = ?1 AND tm.anchor = 1
             ORDER BY t.last_active DESC LIMIT 1",
            params![anchor.key],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()?)
    })
}

/// This engineer's handover for `repo@branch`, from the thread's agent and commit captures.
pub fn build(store: &Store, repo: &str, branch: &str, author: &str) -> Result<Option<Handover>> {
    let Some((thread_id, thread, workstream)) = thread_for_branch(store, repo, branch)? else {
        return Ok(None);
    };
    let rows: Vec<(i64, String, String, String, String)> = store.with_conn(|c| {
        let mut st = c.prepare(
            "SELECT e.ts, e.kind, e.app, e.title, e.text FROM event_threads et
             JOIN events e ON e.id = et.event_id
             WHERE et.thread_id = ?1 AND e.kind IN ('agent', 'commit')
             ORDER BY e.ts",
        )?;
        let rows = st
            .query_map(params![thread_id], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?))
            })?
            .collect::<Result<_, _>>()?;
        Ok(rows)
    })?;

    let mut prompts = Vec::new();
    let mut commits = Vec::new();
    let mut files: HashMap<String, i64> = HashMap::new();
    let mut updated = 0;
    for (ts, kind, app, title, text) in rows {
        updated = updated.max(ts);
        if kind == "commit" {
            commits.push(Note {
                ts,
                by: author.to_string(),
                text: title,
            });
        } else if title.starts_with("Asked ") && !text.is_empty() {
            prompts.push(Note {
                ts,
                by: app,
                text: clip(&text, MAX_PROMPT_CHARS),
            });
        } else if let Some((_, list)) = title.split_once(" edited ") {
            // Written by server::agent_event as "<agent> edited a, b".
            for p in list.split(", ").filter(|p| !p.is_empty()) {
                *files.entry(p.to_string()).or_default() += 1;
            }
        }
    }
    if prompts.is_empty() && commits.is_empty() && files.is_empty() {
        return Ok(None);
    }
    let mut edits: Vec<FileCount> = files
        .into_iter()
        .map(|(path, count)| FileCount { path, count })
        .collect();
    edits.sort_by(|a, b| b.count.cmp(&a.count).then(a.path.cmp(&b.path)));
    edits.truncate(MAX_FILES);
    Ok(Some(Handover {
        v: 1,
        repo: repo.to_string(),
        branch: branch.to_string(),
        author: author.to_string(),
        updated,
        thread,
        workstream,
        prompts: last(prompts, MAX_PROMPTS),
        edits,
        commits: last(commits, MAX_COMMITS),
    }))
}

fn last<T>(mut v: Vec<T>, n: usize) -> Vec<T> {
    if v.len() > n {
        v.drain(..v.len() - n);
    }
    v
}

fn clip(s: &str, n: usize) -> String {
    let s = s.trim();
    if s.chars().count() <= n {
        s.to_string()
    } else {
        format!("{}…", s.chars().take(n - 1).collect::<String>())
    }
}

/// Teammates' handovers as a short section for an agent's context. Empty when there are none.
pub fn render(handovers: &[Handover], max_chars: usize) -> String {
    if handovers.is_empty() {
        return String::new();
    }
    let mut out = String::from("## From your team on this branch\n");
    for h in handovers {
        let mut s = format!("\n### {} (updated {})\n", h.author, age(h.updated));
        if !h.commits.is_empty() {
            s.push_str("Commits: ");
            let subjects: Vec<&str> = h
                .commits
                .iter()
                .rev()
                .take(5)
                .map(|c| c.text.as_str())
                .collect();
            s.push_str(&subjects.join("; "));
            s.push('\n');
        }
        if !h.edits.is_empty() {
            let files: Vec<&str> = h.edits.iter().take(8).map(|f| f.path.as_str()).collect();
            s.push_str(&format!(
                "Files their agents edited: {}\n",
                files.join(", ")
            ));
        }
        for p in h.prompts.iter().rev().take(4) {
            s.push_str(&format!(
                "- asked {}: {}\n",
                p.by,
                clip(&p.text, 200).replace('\n', " ")
            ));
        }
        if out.len() + s.len() > max_chars {
            break;
        }
        out.push_str(&s);
    }
    out
}

fn age(ts: i64) -> String {
    let mins = (crate::store::now_ms() - ts) / 60_000;
    match mins {
        m if m < 60 => format!("{}m ago", m.max(1)),
        m if m < 48 * 60 => format!("{}h ago", m / 60),
        m => format!("{}d ago", m / (24 * 60)),
    }
}

// ---------------------------------------------------------------- git side

pub fn git_in(root: &Path, args: &[&str], input: Option<&[u8]>) -> Result<String> {
    let mut cmd = Command::new("git");
    cmd.args(args)
        .current_dir(root)
        .stdin(if input.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    let mut child = cmd.spawn().context("running git")?;
    if let Some(bytes) = input {
        child.stdin.take().context("git stdin")?.write_all(bytes)?;
    }
    let out = child.wait_with_output()?;
    if !out.status.success() {
        bail!(
            "git {}: {}",
            args.join(" "),
            String::from_utf8_lossy(&out.stderr).trim()
        );
    }
    Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
}

/// A ref path segment: anything outside [A-Za-z0-9._-] becomes '-'.
pub fn slug(s: &str) -> String {
    let s: String = s
        .trim()
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || "._-".contains(c) {
                c
            } else {
                '-'
            }
        })
        .collect();
    let s = s.trim_matches(|c| c == '.' || c == '-').replace("..", "-");
    if s.is_empty() {
        "unknown".into()
    } else {
        s
    }
}

pub fn ref_name(branch: &str, author: &str) -> String {
    format!("{REF_ROOT}/{}/{}", slug(branch), slug(author))
}

pub fn author(root: &Path) -> String {
    git_in(root, &["config", "user.name"], None)
        .ok()
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "unknown".into())
}

/// Write the handover as a commit on its ref (the previous one is its parent). Local only.
pub fn publish(root: &Path, h: &Handover) -> Result<String> {
    let name = ref_name(&h.branch, &h.author);
    let json = serde_json::to_vec_pretty(h)?;
    let blob = git_in(root, &["hash-object", "-w", "--stdin"], Some(&json))?;
    let tree = git_in(
        root,
        &["mktree"],
        Some(format!("100644 blob {blob}\thandover.json\n").as_bytes()),
    )?;
    let parent = git_in(root, &["rev-parse", "--verify", "-q", &name], None).ok();
    if let Some(p) = &parent {
        if git_in(root, &["rev-parse", &format!("{p}^{{tree}}")], None)
            .ok()
            .as_deref()
            == Some(tree.as_str())
        {
            return Ok(name); // unchanged
        }
    }
    let msg = format!("gizmo handover: {} on {}", h.author, h.branch);
    let mut args = vec!["commit-tree", tree.as_str(), "-m", msg.as_str()];
    if let Some(p) = &parent {
        args.extend(["-p", p.as_str()]);
    }
    let commit = git_in(root, &args, None)?;
    git_in(root, &["update-ref", &name, &commit], None)?;
    Ok(name)
}

/// Push one handover ref. `--no-verify` so the pre-push hook doesn't run again.
pub fn push(root: &Path, remote: &str, name: &str) -> Result<()> {
    git_in(
        root,
        &[
            "push",
            "--no-verify",
            "-q",
            remote,
            &format!("+{name}:{name}"),
        ],
        None,
    )?;
    Ok(())
}

/// Handovers for `branch` by everyone except `me`, newest first.
pub fn read_team(root: &Path, branch: &str, me: &str) -> Vec<Handover> {
    let prefix = format!("{REF_ROOT}/{}/", slug(branch));
    let Ok(refs) = git_in(
        root,
        &["for-each-ref", "--format=%(refname)", &prefix],
        None,
    ) else {
        return vec![];
    };
    let mine = ref_name(branch, me);
    let mut out: Vec<Handover> = refs
        .lines()
        .filter(|r| !r.is_empty() && *r != mine)
        .filter_map(|r| git_in(root, &["show", &format!("{r}:handover.json")], None).ok())
        .filter_map(|j| serde_json::from_str::<Handover>(&j).ok())
        .filter(|h| h.branch == branch)
        .collect();
    out.sort_by_key(|h| std::cmp::Reverse(h.updated));
    out
}

pub fn has_fetch(root: &Path) -> bool {
    git_in(root, &["config", "--get-all", "remote.origin.fetch"], None)
        .unwrap_or_default()
        .lines()
        .any(|l| l.trim() == FETCH_SPEC)
}

/// Undoes `install_fetch`. Refs already fetched stay (they're small and harmless).
pub fn remove_fetch(root: &Path) -> Result<()> {
    if has_fetch(root) {
        git_in(
            root,
            &[
                "config",
                "--unset-all",
                "remote.origin.fetch",
                r"^\+refs/gizmo/\*:refs/gizmo/\*$",
            ],
            None,
        )?;
    }
    Ok(())
}

/// Fetch teammates' handovers with every `git fetch` from origin. Idempotent.
pub fn install_fetch(root: &Path) -> Result<bool> {
    if git_in(root, &["remote", "get-url", "origin"], None).is_err() {
        return Ok(false);
    }
    let specs =
        git_in(root, &["config", "--get-all", "remote.origin.fetch"], None).unwrap_or_default();
    if specs.lines().any(|l| l.trim() == FETCH_SPEC) {
        return Ok(false);
    }
    git_in(
        root,
        &["config", "--add", "remote.origin.fetch", FETCH_SPEC],
        None,
    )?;
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::extract::Entity;

    fn ev(
        s: &Store,
        ts: i64,
        kind: &str,
        app: &str,
        title: &str,
        text: &str,
        ents: &[Entity],
    ) -> i64 {
        let id = s.insert_event_at(ts, kind, app, title, text, 0).unwrap();
        s.link_event(id, ents, 0.5).unwrap();
        crate::threads::assign(s, id, true).unwrap();
        id
    }

    #[test]
    fn handover_holds_prompts_edits_and_commits_but_no_personal_captures() {
        let s = Store::open_in_memory().unwrap();
        let b = crate::threads::branch_entities("claims-api", "feature/retry");
        ev(
            &s,
            1_000,
            "agent",
            "Claude Code",
            "Asked Claude Code: add backoff",
            "add backoff to the retry loop",
            &b,
        );
        ev(
            &s,
            2_000,
            "agent",
            "Claude Code",
            "Claude Code edited src/Retry.java, src/Filter.java",
            "",
            &b,
        );
        ev(
            &s,
            3_000,
            "agent",
            "Codex",
            "Codex edited src/Retry.java",
            "",
            &b,
        );
        ev(
            &s,
            4_000,
            "commit",
            "git",
            "claims-api: Back off on 503",
            "abc on feature/retry",
            &b,
        );
        // A personal capture in the same thread stays out.
        ev(&s, 5_000, "clipboard", "", "copied", "my private notes", &b);
        ev(
            &s,
            5_500,
            "focus",
            "Firefox",
            "Some page",
            "screen text",
            &b,
        );

        let (tid, _, _) = thread_for_branch(&s, "claims-api", "feature/retry")
            .unwrap()
            .unwrap();
        crate::threads::set_workstream(&s, tid, "Claims modernization").unwrap();
        let h = build(&s, "claims-api", "feature/retry", "Ana")
            .unwrap()
            .expect("handover");
        assert_eq!(h.workstream, "Claims modernization");
        assert_eq!(h.thread, "claims-api · feature/retry");
        assert_eq!(h.prompts.len(), 1);
        assert_eq!(h.prompts[0].by, "Claude Code");
        assert_eq!(h.prompts[0].text, "add backoff to the retry loop");
        assert_eq!(
            h.edits[0],
            FileCount {
                path: "src/Retry.java".into(),
                count: 2
            }
        );
        assert_eq!(h.edits.len(), 2);
        assert_eq!(h.commits[0].text, "claims-api: Back off on 503");
        assert_eq!(
            h.updated, 4_000,
            "personal captures don't even move the timestamp"
        );
        let json = serde_json::to_string(&h).unwrap();
        assert!(!json.contains("private") && !json.contains("screen text"));

        assert!(build(&s, "claims-api", "feature/other", "Ana")
            .unwrap()
            .is_none());
        assert!(build(&s, "claims-api", "main", "Ana").unwrap().is_none());
    }

    #[test]
    fn slugs_and_ref_names_are_valid_git_ref_segments() {
        assert_eq!(slug("feature/CLAIM-482 retry"), "feature-CLAIM-482-retry");
        assert_eq!(slug("Matt O'Neil"), "Matt-O-Neil");
        assert_eq!(slug("..lock.."), "lock");
        assert_eq!(slug("  "), "unknown");
        assert_eq!(
            ref_name("feat/x", "Ana B"),
            "refs/gizmo/threads/feat-x/Ana-B"
        );
    }

    #[test]
    fn render_lists_teammates_within_budget() {
        let h = |author: &str| Handover {
            v: 1,
            repo: "r".into(),
            branch: "b".into(),
            author: author.into(),
            updated: crate::store::now_ms(),
            thread: "r · b".into(),
            workstream: String::new(),
            prompts: vec![Note {
                ts: 1,
                by: "Codex".into(),
                text: "why does the cache miss".into(),
            }],
            edits: vec![FileCount {
                path: "src/cache.rs".into(),
                count: 3,
            }],
            commits: vec![Note {
                ts: 1,
                by: author.into(),
                text: "r: warm the cache".into(),
            }],
        };
        assert_eq!(render(&[], 1000), "");
        let md = render(&[h("Ana"), h("Bo")], 10_000);
        assert!(md.contains("### Ana") && md.contains("### Bo"));
        assert!(
            md.contains("src/cache.rs")
                && md.contains("warm the cache")
                && md.contains("asked Codex: why")
        );
        let short = render(&[h("Ana"), h("Bo")], 250);
        assert!(short.contains("### Ana") && !short.contains("### Bo"));
    }

    fn git(dir: &Path, args: &[&str]) -> String {
        git_in(dir, args, None).unwrap()
    }

    #[test]
    fn publish_push_fetch_and_read_round_trip_between_two_clones() {
        let tmp = tempfile::tempdir().unwrap();
        let origin = tmp.path().join("origin.git");
        std::fs::create_dir_all(&origin).unwrap();
        git(&origin, &["init", "-q", "--bare"]);
        let clone = |name: &str, who: &str| {
            let dir = tmp.path().join(name);
            git(tmp.path(), &["clone", "-q", origin.to_str().unwrap(), name]);
            git(&dir, &["config", "user.name", who]);
            git(&dir, &["config", "user.email", "x@example.com"]);
            dir
        };
        let ana = clone("ana", "Ana");
        let bo = clone("bo", "Bo");
        assert!(install_fetch(&bo).unwrap());
        assert!(!install_fetch(&bo).unwrap(), "idempotent");

        let mut h = Handover {
            v: 1,
            repo: "svc".into(),
            branch: "feature/x".into(),
            author: author(&ana),
            updated: 10,
            thread: "svc · feature/x".into(),
            workstream: "Speed".into(),
            prompts: vec![Note {
                ts: 10,
                by: "Claude Code".into(),
                text: "make it faster".into(),
            }],
            edits: vec![],
            commits: vec![],
        };
        let name = publish(&ana, &h).unwrap();
        assert_eq!(name, "refs/gizmo/threads/feature-x/Ana");
        let first = git(&ana, &["rev-parse", &name]);
        assert_eq!(publish(&ana, &h).unwrap(), name);
        assert_eq!(
            git(&ana, &["rev-parse", &name]),
            first,
            "unchanged handover writes nothing"
        );
        h.updated = 20;
        publish(&ana, &h).unwrap();
        assert_eq!(
            git(&ana, &["rev-parse", &format!("{name}^")]),
            first,
            "history is kept"
        );
        push(&ana, "origin", &name).unwrap();

        assert!(
            read_team(&bo, "feature/x", "Bo").is_empty(),
            "not fetched yet"
        );
        git(&bo, &["fetch", "-q"]);
        let team = read_team(&bo, "feature/x", "Bo");
        assert_eq!(team, vec![h.clone()]);
        assert!(read_team(&bo, "feature/y", "Bo").is_empty());
        assert!(
            read_team(&ana, "feature/x", "Ana").is_empty(),
            "your own handover isn't 'team'"
        );
    }
}
