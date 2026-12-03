//! Work threads: durable workstreams ("CLAIM-482 retry fix", "gizmo · ocr") that tie together a
//! branch, its tickets, the chats and pages about them, and the agent sessions working on them.
//!
//! Deterministic and cheap: no model, no background work. Each capture is assigned inline, right
//! after its graph nodes are linked, with a few indexed queries.
//!
//! - **Anchors** (`ticket`, `branch`) identify a thread. A branch named after a ticket
//!   (`feature/CLAIM-482-retry`) carries that ticket too, so the two join one thread.
//! - **Members** are the work nodes a thread has touched (files, pages, PRs, errors). A capture
//!   with no anchor joins the thread it shares the most members with, if the overlap is strong.
//! - Only strong signals **create** threads (titles, commits, prompts, notes, copies), and only when a
//!   capture names at most `MAX_NEW_ANCHORS` of them; screen text (a Jira board) only **joins**.

use anyhow::Result;
use rusqlite::{params, OptionalExtension};
use serde::Serialize;
use std::collections::HashMap;

use crate::extract::Entity;
use crate::store::Store;

pub const SCHEMA: &str = r#"
CREATE TABLE IF NOT EXISTS threads (
  id          INTEGER PRIMARY KEY,
  name        TEXT NOT NULL,
  status      TEXT NOT NULL DEFAULT 'active',   -- active | parked | done
  auto        INTEGER NOT NULL DEFAULT 1,       -- 0 = started by hand
  workstream  TEXT NOT NULL DEFAULT '',         -- a tag the user groups threads by
  created     INTEGER NOT NULL,
  last_active INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS thread_members (
  thread_id INTEGER NOT NULL REFERENCES threads(id) ON DELETE CASCADE,
  node_id   INTEGER NOT NULL REFERENCES nodes(id) ON DELETE CASCADE,
  anchor    INTEGER NOT NULL DEFAULT 0,
  PRIMARY KEY (thread_id, node_id)
);
CREATE INDEX IF NOT EXISTS thread_members_node ON thread_members(node_id);
CREATE TABLE IF NOT EXISTS event_threads (
  event_id  INTEGER PRIMARY KEY REFERENCES events(id) ON DELETE CASCADE,
  thread_id INTEGER NOT NULL REFERENCES threads(id) ON DELETE CASCADE,
  manual    INTEGER NOT NULL DEFAULT 0
);
CREATE INDEX IF NOT EXISTS event_threads_thread ON event_threads(thread_id);
"#;

/// Columns added after a table first shipped. Runs after SCHEMA; idempotent.
pub fn migrate(c: &rusqlite::Connection) -> Result<()> {
    let has: bool = c.query_row(
        "SELECT COUNT(*) FROM pragma_table_info('threads') WHERE name = 'workstream'",
        [],
        |r| r.get::<_, i64>(0).map(|n| n > 0),
    )?;
    if !has {
        c.execute_batch("ALTER TABLE threads ADD COLUMN workstream TEXT NOT NULL DEFAULT ''")?;
    }
    Ok(())
}

/// A capture naming more anchors than this is a list (a board, a search page), not one piece of work.
const MAX_NEW_ANCHORS: usize = 3;
/// Member overlap needed to join a thread without an anchor.
const JOIN_SCORE: i64 = 2;
/// Branches that are everyone's baseline, not a workstream.
const DEFAULT_BRANCHES: &[&str] = &["main", "master", "develop", "dev", "trunk", "head"];

fn anchor_kind(kind: &str) -> bool {
    matches!(kind, "ticket" | "branch")
}

/// How much sharing a node of this kind says "same work". 0 = remembered but not evidence.
fn member_weight(kind: &str) -> Option<i64> {
    match kind {
        "ticket" | "branch" | "pr" | "issue" | "page" | "error" => Some(2),
        "file" => Some(1),
        // Remembered, but they join a thread only through a capture naming its ticket or branch.
        "repo" | "conversation" | "meeting" | "document" | "design" | "person" => Some(0),
        _ => None, // topics and other model-made kinds
    }
}

/// Graph entities for "this repo is on this branch": the branch, plus any ticket its name carries.
/// Empty for default branches.
pub fn branch_entities(repo: &str, branch: &str) -> Vec<Entity> {
    let branch = branch.trim();
    if branch.is_empty() || DEFAULT_BRANCHES.contains(&branch.to_lowercase().as_str()) {
        return vec![];
    }
    let repo = repo
        .rsplit('/')
        .next()
        .unwrap_or(repo)
        .trim_end_matches(".git");
    let mut out = vec![Entity::new("branch", &format!("{repo}@{branch}"))];
    // Ticket keys are upper case in trackers and usually lower case in branch names.
    for t in crate::extract::from_text(&branch.to_uppercase()) {
        if t.kind == "ticket" && !out.iter().any(|e| e.key == t.key) {
            out.push(t);
        }
    }
    out
}

/// The checked-out branch of the repo at `root`, from `.git/HEAD` (one small file read).
/// Follows `.git` files (worktrees, submodules). None when detached or not a repo.
pub fn git_branch(root: &std::path::Path) -> Option<String> {
    let dot_git = root.join(".git");
    let git_dir = if dot_git.is_file() {
        let s = std::fs::read_to_string(&dot_git).ok()?;
        let p = std::path::PathBuf::from(s.trim().strip_prefix("gitdir:")?.trim());
        if p.is_absolute() {
            p
        } else {
            root.join(p)
        }
    } else {
        dot_git
    };
    let head = std::fs::read_to_string(git_dir.join("HEAD")).ok()?;
    head.trim()
        .strip_prefix("ref: refs/heads/")
        .map(str::to_string)
}

/// Branch entities for an indexed repo known only by name (as in a VS Code title).
pub fn branch_of_repo_named(store: &Store, name: &str) -> Vec<Entity> {
    let Ok(repos) = crate::code::index::repos(store) else {
        return vec![];
    };
    repos
        .iter()
        .find(|r| r.name.eq_ignore_ascii_case(name))
        .and_then(|r| Some((r, git_branch(std::path::Path::new(&r.root))?)))
        .map(|(r, b)| branch_entities(&r.name, &b))
        .unwrap_or_default()
}

/// Branch entities for the repo containing `dir` (an agent's working directory).
pub fn branch_at(dir: &str) -> Vec<Entity> {
    let Some(root) = crate::code::index::git_root(std::path::Path::new(dir)) else {
        return vec![];
    };
    let name = root
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_default();
    git_branch(&root)
        .map(|b| branch_entities(&name, &b))
        .unwrap_or_default()
}

/// First run: thread the history captured before threads existed. Runs once (until a thread exists).
pub fn backfill(store: &Store) -> Result<usize> {
    let ids: Vec<i64> = store.with_conn(|c| {
        if c.query_row("SELECT COUNT(*) FROM threads", [], |r| r.get::<_, i64>(0))? > 0 {
            return Ok(vec![]);
        }
        let mut st = c.prepare(
            "SELECT id FROM events WHERE kind IN ('focus', 'clipboard', 'note', 'commit', 'agent') ORDER BY ts",
        )?;
        let rows = st.query_map([], |r| r.get(0))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    })?;
    let mut n = 0;
    for id in ids {
        if assign(store, id, true)?.is_some() {
            n += 1;
        }
    }
    Ok(n)
}

struct EventNode {
    id: i64,
    kind: String,
    label: String,
}

/// Puts `event_id` on the thread its graph nodes point to, creating one when `create` and the
/// event names a new branch or ticket. Never overrides a manual assignment. Returns the thread.
pub fn assign(store: &Store, event_id: i64, create: bool) -> Result<Option<i64>> {
    store.with_conn(|c| {
        let tx = c.transaction()?;
        let current: Option<(i64, bool)> = tx
            .query_row(
                "SELECT thread_id, manual FROM event_threads WHERE event_id = ?1",
                [event_id],
                |r| Ok((r.get(0)?, r.get::<_, i64>(1)? == 1)),
            )
            .optional()?;
        if let Some((t, true)) = current {
            return Ok(Some(t));
        }
        let Some(ts) = tx
            .query_row("SELECT ts FROM events WHERE id = ?1", [event_id], |r| {
                r.get::<_, i64>(0)
            })
            .optional()?
        else {
            return Ok(None);
        };
        let nodes: Vec<EventNode> = {
            let mut st = tx.prepare(
                "SELECT n.id, n.kind, n.label FROM event_nodes en JOIN nodes n ON n.id = en.node_id
                 WHERE en.event_id = ?1 AND en.source = 'capture'",
            )?;
            let rows = st.query_map([event_id], |r| {
                Ok(EventNode {
                    id: r.get(0)?,
                    kind: r.get(1)?,
                    label: r.get(2)?,
                })
            })?;
            rows.collect::<rusqlite::Result<_>>()?
        };
        let anchors: Vec<&EventNode> = nodes.iter().filter(|n| anchor_kind(&n.kind)).collect();
        if anchors.len() > MAX_NEW_ANCHORS {
            // A board or search page: says nothing about which one you're working on.
            return Ok(current.map(|(t, _)| t));
        }

        // 1. Anchors that already belong to a thread decide it.
        let mut hits: HashMap<i64, i64> = HashMap::new();
        let mut unthreaded: Vec<&EventNode> = vec![];
        for a in &anchors {
            let owners = threads_of(&tx, a.id, false)?;
            if owners.is_empty() {
                unthreaded.push(a);
            }
            for t in owners {
                *hits.entry(t).or_default() += 1;
            }
        }
        let mut by_anchor = true;
        let mut chosen = pick(&tx, &hits)?;
        // 2. New anchors start a thread.
        if chosen.is_none() && create && !anchors.is_empty() {
            let name = anchors
                .iter()
                .find(|a| a.kind == "ticket")
                .or(anchors.first())
                .map(|a| a.label.replacen('@', " · ", 1))
                .unwrap_or_default();
            tx.execute(
                "INSERT INTO threads(name, auto, created, last_active) VALUES (?1, 1, ?2, ?2)",
                params![name, ts],
            )?;
            chosen = Some(tx.last_insert_rowid());
        }
        // 3. No anchors: join the thread this shares the most work with, if strongly enough.
        if chosen.is_none() {
            by_anchor = false;
            let mut score: HashMap<i64, i64> = HashMap::new();
            for n in &nodes {
                let w = member_weight(&n.kind).unwrap_or(0);
                if w == 0 {
                    continue;
                }
                for t in threads_of(&tx, n.id, true)? {
                    *score.entry(t).or_default() += w;
                }
            }
            score.retain(|_, s| *s >= JOIN_SCORE);
            chosen = pick(&tx, &score)?;
        }
        // An overlap guess never moves an event an anchor (or an earlier read) already placed.
        if let (Some((t, _)), false) = (current, by_anchor) {
            return Ok(Some(t));
        }
        let Some(thread) = chosen else {
            return Ok(current.map(|(t, _)| t));
        };

        if create {
            for a in &unthreaded {
                add_member(&tx, thread, a.id, true)?;
            }
        }
        for n in nodes.iter().filter(|n| !anchor_kind(&n.kind)) {
            if member_weight(&n.kind).is_some() {
                add_member(&tx, thread, n.id, false)?;
            }
        }
        tx.execute(
            "INSERT INTO event_threads(event_id, thread_id, manual) VALUES (?1, ?2, 0)
             ON CONFLICT(event_id) DO UPDATE SET thread_id = excluded.thread_id",
            params![event_id, thread],
        )?;
        tx.execute(
            "UPDATE threads SET last_active = MAX(last_active, ?2) WHERE id = ?1",
            params![thread, ts],
        )?;
        tx.commit()?;
        Ok(Some(thread))
    })
}

/// Threads that have `node` as a member (`open_only`: skip finished threads).
fn threads_of(c: &rusqlite::Connection, node: i64, open_only: bool) -> Result<Vec<i64>> {
    let sql = if open_only {
        "SELECT m.thread_id FROM thread_members m JOIN threads t ON t.id = m.thread_id
         WHERE m.node_id = ?1 AND t.status != 'done'"
    } else {
        "SELECT thread_id FROM thread_members WHERE node_id = ?1"
    };
    let mut st = c.prepare_cached(sql)?;
    let rows = st.query_map([node], |r| r.get(0))?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

/// Highest score wins; ties go to the most recently active thread.
fn pick(c: &rusqlite::Connection, scores: &HashMap<i64, i64>) -> Result<Option<i64>> {
    let mut best: Option<(i64, i64, i64)> = None; // (score, last_active, id)
    for (&t, &s) in scores {
        let last: i64 = c.query_row("SELECT last_active FROM threads WHERE id = ?1", [t], |r| {
            r.get(0)
        })?;
        if best.is_none_or(|b| (s, last) > (b.0, b.1)) {
            best = Some((s, last, t));
        }
    }
    Ok(best.map(|b| b.2))
}

fn add_member(c: &rusqlite::Connection, thread: i64, node: i64, anchor: bool) -> Result<()> {
    c.execute(
        "INSERT INTO thread_members(thread_id, node_id, anchor) VALUES (?1, ?2, ?3)
         ON CONFLICT(thread_id, node_id) DO UPDATE SET anchor = MAX(anchor, excluded.anchor)",
        params![thread, node, anchor as i64],
    )?;
    Ok(())
}

#[derive(Debug, Serialize, Clone, PartialEq)]
pub struct ThreadSummary {
    pub id: i64,
    pub name: String,
    pub status: String,
    pub auto: bool,
    pub last_active: i64,
    pub workstream: String,
    /// Focus time on this thread since `since_ms`.
    pub minutes: f64,
    pub minutes_total: f64,
    pub events: i64,
    pub anchors: Vec<String>,
    pub last_title: String,
}

/// Threads in `status` (or all, if empty), most recently active first.
pub fn list(
    store: &Store,
    status: &str,
    since_ms: i64,
    limit: usize,
) -> Result<Vec<ThreadSummary>> {
    store.with_conn(|c| {
        let mut st = c.prepare(
            "SELECT t.id, t.name, t.status, t.auto, t.last_active, t.workstream,
                    COALESCE(SUM(CASE WHEN e.kind = 'focus' AND e.ts >= ?2 THEN e.duration_ms END), 0),
                    COALESCE(SUM(CASE WHEN e.kind = 'focus' THEN e.duration_ms END), 0),
                    COUNT(e.id)
             FROM threads t
             LEFT JOIN event_threads et ON et.thread_id = t.id
             LEFT JOIN events e ON e.id = et.event_id
             WHERE ?1 = '' OR t.status = ?1
             GROUP BY t.id ORDER BY t.last_active DESC LIMIT ?3",
        )?;
        let rows = st.query_map(params![status, since_ms, limit as i64], |r| {
            Ok(ThreadSummary {
                id: r.get(0)?,
                name: r.get(1)?,
                status: r.get(2)?,
                auto: r.get::<_, i64>(3)? == 1,
                last_active: r.get(4)?,
                workstream: r.get(5)?,
                minutes: r.get::<_, i64>(6)? as f64 / 60_000.0,
                minutes_total: r.get::<_, i64>(7)? as f64 / 60_000.0,
                events: r.get(8)?,
                anchors: vec![],
                last_title: String::new(),
            })
        })?;
        let mut out: Vec<ThreadSummary> = rows.collect::<rusqlite::Result<_>>()?;
        for t in &mut out {
            let mut a = c.prepare_cached(
                "SELECT n.label FROM thread_members m JOIN nodes n ON n.id = m.node_id
                 WHERE m.thread_id = ?1 AND m.anchor = 1 ORDER BY n.kind DESC, n.label",
            )?;
            t.anchors = a
                .query_map([t.id], |r| r.get(0))?
                .collect::<rusqlite::Result<_>>()?;
            t.last_title = c
                .query_row(
                    "SELECT e.title FROM event_threads et JOIN events e ON e.id = et.event_id
                     WHERE et.thread_id = ?1 ORDER BY e.ts DESC LIMIT 1",
                    [t.id],
                    |r| r.get(0),
                )
                .optional()?
                .unwrap_or_default();
        }
        Ok(out)
    })
}

/// Starts a thread by hand.
pub fn create(store: &Store, name: &str) -> Result<i64> {
    let name = name.trim();
    anyhow::ensure!(!name.is_empty(), "a thread needs a name");
    store.with_conn(|c| {
        c.execute(
            "INSERT INTO threads(name, auto, created, last_active) VALUES (?1, 0, ?2, ?2)",
            params![name, crate::store::now_ms()],
        )?;
        Ok(c.last_insert_rowid())
    })
}

pub fn rename(store: &Store, id: i64, name: &str) -> Result<()> {
    let name = name.trim();
    anyhow::ensure!(!name.is_empty(), "a thread needs a name");
    changed(store.with_conn(|c| {
        Ok(c.execute(
            "UPDATE threads SET name = ?2 WHERE id = ?1",
            params![id, name],
        )?)
    })?)
}

pub fn set_status(store: &Store, id: i64, status: &str) -> Result<()> {
    anyhow::ensure!(
        matches!(status, "active" | "parked" | "done"),
        "status must be active, parked or done"
    );
    changed(store.with_conn(|c| {
        Ok(c.execute(
            "UPDATE threads SET status = ?2 WHERE id = ?1",
            params![id, status],
        )?)
    })?)
}

/// Tags a thread into a workstream; empty clears it.
pub fn set_workstream(store: &Store, id: i64, workstream: &str) -> Result<()> {
    let w: String = workstream.split_whitespace().collect::<Vec<_>>().join(" ");
    anyhow::ensure!(
        w.chars().count() <= 80,
        "a workstream name is at most 80 characters"
    );
    changed(store.with_conn(|c| {
        Ok(c.execute(
            "UPDATE threads SET workstream = ?2 WHERE id = ?1",
            params![id, w],
        )?)
    })?)
}

fn changed(rows: usize) -> Result<()> {
    anyhow::ensure!(rows > 0, "no such thread");
    Ok(())
}

/// Moves everything in `from` into `into` and deletes `from`.
pub fn merge(store: &Store, from: i64, into: i64) -> Result<()> {
    anyhow::ensure!(from != into, "can't merge a thread into itself");
    store.with_conn(|c| {
        let tx = c.transaction()?;
        let n = tx.query_row("SELECT COUNT(*) FROM threads WHERE id IN (?1, ?2)", params![from, into], |r| {
            r.get::<_, i64>(0)
        })?;
        anyhow::ensure!(n == 2, "no such thread");
        tx.execute(
            "INSERT INTO thread_members(thread_id, node_id, anchor)
             SELECT ?2, node_id, anchor FROM thread_members WHERE thread_id = ?1
             ON CONFLICT(thread_id, node_id) DO UPDATE SET anchor = MAX(anchor, excluded.anchor)",
            params![from, into],
        )?;
        tx.execute("UPDATE event_threads SET thread_id = ?2 WHERE thread_id = ?1", params![from, into])?;
        tx.execute(
            "UPDATE threads SET last_active = MAX(last_active, (SELECT last_active FROM threads WHERE id = ?1))
             WHERE id = ?2",
            params![from, into],
        )?;
        tx.execute("DELETE FROM threads WHERE id = ?1", [from])?;
        tx.commit()?;
        Ok(())
    })
}

/// Puts an event on a thread by hand; assignment never moves it afterwards. Its anchors and
/// work nodes join the thread, so similar captures follow on their own.
pub fn assign_manual(store: &Store, event_id: i64, thread_id: i64) -> Result<()> {
    store.with_conn(|c| {
        let tx = c.transaction()?;
        let ts: i64 = tx
            .query_row("SELECT ts FROM events WHERE id = ?1", [event_id], |r| r.get(0))
            .optional()?
            .ok_or_else(|| anyhow::anyhow!("no such capture"))?;
        changed(tx.execute("UPDATE threads SET last_active = MAX(last_active, ?2) WHERE id = ?1", params![thread_id, ts])?)?;
        tx.execute(
            "INSERT INTO event_threads(event_id, thread_id, manual) VALUES (?1, ?2, 1)
             ON CONFLICT(event_id) DO UPDATE SET thread_id = excluded.thread_id, manual = 1",
            params![event_id, thread_id],
        )?;
        let nodes: Vec<(i64, String)> = {
            let mut st = tx.prepare(
                "SELECT n.id, n.kind FROM event_nodes en JOIN nodes n ON n.id = en.node_id WHERE en.event_id = ?1",
            )?;
            let rows = st.query_map([event_id], |r| Ok((r.get(0)?, r.get(1)?)))?;
            rows.collect::<rusqlite::Result<_>>()?
        };
        for (id, kind) in nodes {
            if member_weight(&kind).is_some() {
                add_member(&tx, thread_id, id, anchor_kind(&kind))?;
            }
        }
        tx.commit()?;
        Ok(())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ev(s: &Store, ts: i64, kind: &str, title: &str, ents: &[Entity], dur: i64) -> i64 {
        let id = s.insert_event_at(ts, kind, "", title, "", dur).unwrap();
        s.link_event(id, ents, 0.5).unwrap();
        id
    }
    fn thread_of(s: &Store, event: i64) -> Option<i64> {
        s.with_conn(|c| {
            Ok(c.query_row(
                "SELECT thread_id FROM event_threads WHERE event_id = ?1",
                [event],
                |r| r.get(0),
            )
            .optional()?)
        })
        .unwrap()
    }

    #[test]
    fn a_branch_named_after_a_ticket_carries_the_ticket_and_default_branches_are_ignored() {
        let keys: Vec<String> = branch_entities("claims-api", "feature/claim-482-retry")
            .iter()
            .map(|e| format!("{}:{}", e.kind, e.key))
            .collect();
        assert_eq!(
            keys,
            vec![
                "branch:claims-api@feature/claim-482-retry",
                "ticket:claim-482"
            ]
        );
        assert!(branch_entities("claims-api", "main").is_empty());
        assert!(branch_entities("claims-api", "HEAD").is_empty());
    }

    #[test]
    fn reads_the_branch_from_git_head() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join(".git")).unwrap();
        std::fs::write(
            dir.path().join(".git/HEAD"),
            "ref: refs/heads/feature/x-1\n",
        )
        .unwrap();
        assert_eq!(git_branch(dir.path()).as_deref(), Some("feature/x-1"));
        std::fs::write(dir.path().join(".git/HEAD"), "3f2a9c1e\n").unwrap();
        assert_eq!(git_branch(dir.path()), None, "detached HEAD");
        assert_eq!(git_branch(&dir.path().join("nope")), None);
    }

    #[test]
    fn a_ticket_starts_a_thread_and_later_captures_of_it_join() {
        let s = Store::open_in_memory().unwrap();
        let a = ev(
            &s,
            1_000,
            "clipboard",
            "copied",
            &[Entity::new("ticket", "CLAIM-482")],
            0,
        );
        let t = assign(&s, a, true).unwrap().expect("thread created");
        let b = ev(
            &s,
            2_000,
            "focus",
            "CLAIM-482 retry storm - Teams",
            &[
                Entity::new("ticket", "CLAIM-482"),
                Entity::new("page", "Retry storm chat"),
            ],
            60_000,
        );
        assert_eq!(assign(&s, b, true).unwrap(), Some(t));
        let threads = list(&s, "", 0, 10).unwrap();
        assert_eq!(threads.len(), 1);
        assert_eq!(threads[0].name, "CLAIM-482");
        assert_eq!(threads[0].events, 2);
        assert_eq!(threads[0].minutes, 1.0);
    }

    #[test]
    fn a_branch_named_after_a_ticket_joins_the_tickets_thread() {
        let s = Store::open_in_memory().unwrap();
        let a = ev(
            &s,
            1_000,
            "note",
            "n",
            &[Entity::new("ticket", "CLAIM-482")],
            0,
        );
        let t = assign(&s, a, true).unwrap().unwrap();
        let b = ev(
            &s,
            2_000,
            "commit",
            "c",
            &branch_entities("claims-api", "feature/CLAIM-482-retry"),
            0,
        );
        assert_eq!(assign(&s, b, true).unwrap(), Some(t));
        // A focus that only knows the branch (from .git/HEAD) lands there too.
        let only_branch: Vec<Entity> = branch_entities("claims-api", "feature/CLAIM-482-retry")
            .into_iter()
            .filter(|e| e.kind == "branch")
            .collect();
        let c = ev(
            &s,
            3_000,
            "focus",
            "Retry.java - claims-api",
            &only_branch,
            0,
        );
        assert_eq!(assign(&s, c, true).unwrap(), Some(t));
        assert_eq!(list(&s, "", 0, 10).unwrap().len(), 1);
    }

    #[test]
    fn captures_without_anchors_join_only_on_strong_overlap() {
        let s = Store::open_in_memory().unwrap();
        let chat = Entity::new("page", "Retry storm chat");
        let a = ev(
            &s,
            1_000,
            "focus",
            "t",
            &[Entity::new("ticket", "CLAIM-482"), chat.clone()],
            0,
        );
        let t = assign(&s, a, true).unwrap().unwrap();
        // Same chat later, ticket scrolled off screen: joins through the page.
        let b = ev(
            &s,
            2_000,
            "focus",
            "t",
            &[chat, Entity::new("app", "Teams")],
            0,
        );
        assert_eq!(assign(&s, b, true).unwrap(), Some(t));
        // Unrelated browsing shares only the app: stays off every thread.
        let c = ev(
            &s,
            3_000,
            "focus",
            "r",
            &[Entity::new("app", "Teams"), Entity::new("page", "Reddit")],
            0,
        );
        assert_eq!(assign(&s, c, true).unwrap(), None);
        assert_eq!(thread_of(&s, c), None);
    }

    #[test]
    fn screen_text_joins_threads_but_never_starts_them_and_lists_start_nothing() {
        let s = Store::open_in_memory().unwrap();
        let a = ev(
            &s,
            1_000,
            "focus",
            "board",
            &[Entity::new("ticket", "ABC-1")],
            0,
        );
        assert_eq!(
            assign(&s, a, false).unwrap(),
            None,
            "screen text can't create"
        );
        let board: Vec<Entity> = (1..=5)
            .map(|i| Entity::new("ticket", &format!("XYZ-{i}")))
            .collect();
        let b = ev(&s, 2_000, "focus", "Sprint board", &board, 0);
        assert_eq!(
            assign(&s, b, true).unwrap(),
            None,
            "a list of tickets isn't one workstream"
        );
        assert!(list(&s, "", 0, 10).unwrap().is_empty());
    }

    #[test]
    fn manual_threads_merge_rename_status_and_pinned_events() {
        let s = Store::open_in_memory().unwrap();
        let talk = create(&s, "QCon talk").unwrap();
        let a = ev(&s, 1_000, "note", "n", &[Entity::new("ticket", "DOC-9")], 0);
        let doc = assign(&s, a, true).unwrap().unwrap();
        assign_manual(&s, a, talk).unwrap();
        // Re-assigning never moves a hand-placed event.
        assert_eq!(assign(&s, a, true).unwrap(), Some(talk));
        merge(&s, doc, talk).unwrap();
        rename(&s, talk, "QCon 2027 talk").unwrap();
        set_status(&s, talk, "parked").unwrap();
        let all = list(&s, "", 0, 10).unwrap();
        assert_eq!(all.len(), 1);
        assert_eq!(
            (all[0].name.as_str(), all[0].status.as_str(), all[0].auto),
            ("QCon 2027 talk", "parked", false)
        );
        assert!(
            all[0].anchors.contains(&"DOC-9".to_string()),
            "{:?}",
            all[0].anchors
        );
        assert!(list(&s, "active", 0, 10).unwrap().is_empty());
        assert!(set_status(&s, talk, "deleted").is_err());
        // The merged thread's anchor now routes new captures to the survivor.
        let b = ev(
            &s,
            2_000,
            "clipboard",
            "c",
            &[Entity::new("ticket", "DOC-9")],
            0,
        );
        assert_eq!(assign(&s, b, true).unwrap(), Some(talk));
    }

    #[test]
    fn threads_are_tagged_into_workstreams() {
        let s = Store::open_in_memory().unwrap();
        let a = create(&s, "claims-api · feature/retry").unwrap();
        let b = create(&s, "CLAIM-482").unwrap();
        let c = create(&s, "lunch").unwrap();
        set_workstream(&s, a, "  Claims modernization ").unwrap();
        set_workstream(&s, b, "Claims modernization").unwrap();
        let all = list(&s, "", 0, 10).unwrap();
        let ws = |id: i64| all.iter().find(|t| t.id == id).unwrap().workstream.clone();
        assert_eq!(ws(a), "Claims modernization");
        assert_eq!(ws(b), "Claims modernization");
        assert_eq!(ws(c), "");
        set_workstream(&s, a, "").unwrap();
        assert_eq!(
            list(&s, "", 0, 10)
                .unwrap()
                .iter()
                .find(|t| t.id == a)
                .unwrap()
                .workstream,
            ""
        );
        assert!(set_workstream(&s, 999, "x").is_err());
    }

    #[test]
    fn workstream_column_is_added_to_an_older_database() {
        let conn = rusqlite::Connection::open_in_memory().unwrap();
        conn.execute_batch(
            "CREATE TABLE threads (id INTEGER PRIMARY KEY, name TEXT NOT NULL,
             status TEXT NOT NULL DEFAULT 'active', auto INTEGER NOT NULL DEFAULT 1,
             created INTEGER NOT NULL, last_active INTEGER NOT NULL);",
        )
        .unwrap();
        migrate(&conn).unwrap();
        migrate(&conn).unwrap(); // idempotent
        conn.execute(
            "INSERT INTO threads(name, created, last_active) VALUES ('x', 0, 0)",
            [],
        )
        .unwrap();
        let w: String = conn
            .query_row("SELECT workstream FROM threads", [], |r| r.get(0))
            .unwrap();
        assert_eq!(w, "");
    }
}
