//! One-click setup: install or remove every Gizmo hook for this user.
//!
//! - Agents (user level): Claude Code, Codex CLI and Copilot, for whichever of them is installed
//!   (its folder exists in the home directory).
//! - Git (every repo Gizmo knows): post-commit and pre-push hooks, and the team fetch refspec.
//!   While setup is on, a repo Gizmo meets later (an agent session in it) gets them too.
//!
//! Removal takes out only Gizmo's own entries: other hooks, settings and MCP servers stay.

use anyhow::{Context, Result};
use serde::Serialize;
use serde_json::Value;
use std::path::{Path, PathBuf};

use crate::store::Store;

pub const SCHEMA: &str = r#"
CREATE TABLE IF NOT EXISTS settings (
  key   TEXT PRIMARY KEY,
  value TEXT NOT NULL
);
"#;

const AUTO_KEY: &str = "hooks.auto";
const MARK: &str = "# gizmo";

#[derive(Debug, Serialize, PartialEq)]
pub struct AgentHooks {
    pub name: &'static str,
    pub path: String,
    /// The agent is installed on this machine (its folder exists).
    pub present: bool,
    pub installed: bool,
}

#[derive(Debug, Serialize, PartialEq)]
pub struct RepoHooks {
    pub name: String,
    pub root: String,
    pub commit: bool,
    pub push: bool,
    pub fetch: bool,
}

#[derive(Debug, Serialize)]
pub struct Status {
    /// New repos get git hooks automatically.
    pub auto: bool,
    pub agents: Vec<AgentHooks>,
    pub repos: Vec<RepoHooks>,
}

// ---------------------------------------------------------------- settings

pub fn auto_hooks(store: &Store) -> bool {
    store.setting(AUTO_KEY).ok().flatten().as_deref() == Some("1")
}

fn set_auto(store: &Store, on: bool) -> Result<()> {
    store.set_setting(AUTO_KEY, if on { "1" } else { "0" })
}

// ---------------------------------------------------------------- agents

struct Agent {
    name: &'static str,
    dir: &'static str,
    file: &'static str,
}

const AGENTS: &[Agent] = &[
    Agent {
        name: "Claude Code",
        dir: ".claude",
        file: "settings.json",
    },
    Agent {
        name: "Codex",
        dir: ".codex",
        file: "hooks.json",
    },
    Agent {
        name: "Copilot",
        dir: ".copilot",
        file: "hooks/gizmo.json",
    },
];

fn is_gizmo_cmd(s: &str) -> bool {
    s.contains(" agent-hook ")
}

/// Any Gizmo handler in a Claude/Codex-shaped hooks file.
fn has_gizmo_hook(v: &Value) -> bool {
    v["hooks"].as_object().is_some_and(|events| {
        events
            .values()
            .filter_map(Value::as_array)
            .flatten()
            .any(|g| {
                g["hooks"].as_array().is_some_and(|hs| {
                    hs.iter()
                        .any(|h| is_gizmo_cmd(h["command"].as_str().unwrap_or_default()))
                })
            })
    })
}

/// Takes Gizmo's handlers out of a Claude/Codex hooks object; drops groups and events left empty.
pub fn strip_gizmo_hooks(v: &mut Value) -> bool {
    let Some(events) = v.get_mut("hooks").and_then(Value::as_object_mut) else {
        return false;
    };
    let mut changed = false;
    for groups in events.values_mut() {
        let Some(arr) = groups.as_array_mut() else {
            continue;
        };
        for g in arr.iter_mut() {
            if let Some(hs) = g.get_mut("hooks").and_then(Value::as_array_mut) {
                let before = hs.len();
                hs.retain(|h| !is_gizmo_cmd(h["command"].as_str().unwrap_or_default()));
                changed |= hs.len() != before;
            }
        }
        arr.retain(|g| g["hooks"].as_array().is_none_or(|h| !h.is_empty()));
    }
    events.retain(|_, g| g.as_array().is_none_or(|a| !a.is_empty()));
    if events.is_empty() {
        if let Some(o) = v.as_object_mut() {
            o.remove("hooks");
        }
    }
    changed
}

/// Removes the `[mcp_servers.gizmo]` table from a Codex config.toml.
pub fn strip_codex_mcp(toml: &str) -> String {
    let mut out = Vec::new();
    let mut skipping = false;
    for line in toml.lines() {
        let t = line.trim();
        if t.starts_with('[') {
            skipping = t == "[mcp_servers.gizmo]";
        }
        if !skipping {
            out.push(line);
        }
    }
    let mut s = out.join("\n").trim_end().to_string();
    if !s.is_empty() {
        s.push('\n');
    }
    s
}

fn agent_status(home: &Path) -> Vec<AgentHooks> {
    AGENTS
        .iter()
        .map(|a| {
            let path = home.join(a.dir).join(a.file);
            let installed = if a.name == "Copilot" {
                path.exists()
            } else {
                std::fs::read_to_string(&path)
                    .ok()
                    .and_then(|s| serde_json::from_str::<Value>(&s).ok())
                    .is_some_and(|v| has_gizmo_hook(&v))
            };
            AgentHooks {
                name: a.name,
                path: path.to_string_lossy().replace('\\', "/"),
                present: home.join(a.dir).is_dir(),
                installed,
            }
        })
        .collect()
}

fn install_agents(home: &Path) -> Result<()> {
    for a in AGENTS.iter().filter(|a| home.join(a.dir).is_dir()) {
        match a.name {
            "Claude Code" => {
                crate::agent::install_claude_at(&home.join(".claude/settings.json"))?;
            }
            "Codex" => {
                crate::agent::install_codex_at(&home.join(".codex"), true)?;
            }
            _ => {
                crate::agent::install_copilot_at(&home.join(".copilot/hooks/gizmo.json"))?;
            }
        }
    }
    Ok(())
}

fn remove_agents(home: &Path) -> Result<()> {
    remove_claude_at(&home.join(".claude/settings.json"))?;
    remove_codex_at(&home.join(".codex"))?;
    remove_copilot_at(&home.join(".copilot/hooks/gizmo.json"))?;
    Ok(())
}

/// Takes Gizmo's handlers out of a Claude Code settings file. True if something was removed.
pub fn remove_claude_at(file: &Path) -> Result<bool> {
    strip_hooks_file(file)
}

/// Takes Gizmo out of a Codex folder: its hooks.json handlers and the MCP server in config.toml.
pub fn remove_codex_at(base: &Path) -> Result<bool> {
    let mut changed = strip_hooks_file(&base.join("hooks.json"))?;
    let cfg = base.join("config.toml");
    if let Ok(raw) = std::fs::read_to_string(&cfg) {
        let stripped = strip_codex_mcp(&raw);
        if stripped != raw {
            std::fs::write(&cfg, stripped)?;
            changed = true;
        }
    }
    Ok(changed)
}

/// Copilot's hook file is Gizmo's own, so it goes entirely.
pub fn remove_copilot_at(file: &Path) -> Result<bool> {
    if !file.exists() {
        return Ok(false);
    }
    std::fs::remove_file(file)?;
    Ok(true)
}

fn strip_hooks_file(file: &Path) -> Result<bool> {
    let Ok(raw) = std::fs::read_to_string(file) else {
        return Ok(false);
    };
    let Ok(mut v) = serde_json::from_str::<Value>(&raw) else {
        return Ok(false);
    };
    if !strip_gizmo_hooks(&mut v) {
        return Ok(false);
    }
    std::fs::write(file, serde_json::to_string_pretty(&v)? + "\n")?;
    Ok(true)
}

// ---------------------------------------------------------------- git

fn exe_for_hooks() -> Result<String> {
    Ok(std::env::current_exe()?
        .to_string_lossy()
        .replace('\\', "/"))
}

fn hooks_dir(root: &Path) -> Result<PathBuf> {
    let p = PathBuf::from(crate::team::git_in(
        root,
        &["rev-parse", "--git-path", "hooks"],
        None,
    )?);
    Ok(if p.is_absolute() { p } else { root.join(p) })
}

fn hook_has_mark(root: &Path, name: &str) -> bool {
    hooks_dir(root)
        .ok()
        .and_then(|d| std::fs::read_to_string(d.join(name)).ok())
        .is_some_and(|s| s.contains(MARK))
}

fn add_hook_line(dir: &Path, name: &str, line: &str) -> Result<bool> {
    std::fs::create_dir_all(dir)?;
    let hook = dir.join(name);
    let existing = std::fs::read_to_string(&hook).unwrap_or_default();
    if existing.contains(MARK) {
        return Ok(false);
    }
    let content = if existing.is_empty() {
        format!("#!/bin/sh\n{line}\n")
    } else {
        format!("{}\n{line}\n", existing.trim_end())
    };
    std::fs::write(&hook, content)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o755))?;
    }
    Ok(true)
}

/// Drops Gizmo's line; deletes the hook if nothing but the shebang is left.
fn remove_hook_line(dir: &Path, name: &str) -> Result<()> {
    let hook = dir.join(name);
    let Ok(existing) = std::fs::read_to_string(&hook) else {
        return Ok(());
    };
    if !existing.contains(MARK) {
        return Ok(());
    }
    let kept: Vec<&str> = existing.lines().filter(|l| !l.contains(MARK)).collect();
    if kept
        .iter()
        .all(|l| l.trim().is_empty() || l.starts_with("#!"))
    {
        std::fs::remove_file(&hook)?;
    } else {
        std::fs::write(&hook, kept.join("\n") + "\n")?;
    }
    Ok(())
}

/// post-commit (captures commits), pre-push (publishes the team handover), team fetch refspec.
pub fn install_repo(root: &Path) -> Result<RepoHooks> {
    let exe = exe_for_hooks()?;
    let dir = hooks_dir(root)?;
    add_hook_line(
        &dir,
        "post-commit",
        &format!("\"{exe}\" commit >/dev/null 2>&1 &  {MARK}"),
    )?;
    // $1 is the remote being pushed to. In the background so a push never waits on Gizmo.
    add_hook_line(
        &dir,
        "pre-push",
        &format!("\"{exe}\" team-push \"$1\" >/dev/null 2>&1 &  {MARK}"),
    )?;
    crate::team::install_fetch(root)?;
    Ok(repo_status(root))
}

pub fn remove_repo(root: &Path) -> Result<()> {
    let dir = hooks_dir(root)?;
    remove_hook_line(&dir, "post-commit")?;
    remove_hook_line(&dir, "pre-push")?;
    crate::team::remove_fetch(root)
}

pub fn repo_status(root: &Path) -> RepoHooks {
    RepoHooks {
        name: root
            .file_name()
            .map(|s| s.to_string_lossy().to_string())
            .unwrap_or_default(),
        root: crate::code::index::norm(root),
        commit: hook_has_mark(root, "post-commit"),
        push: hook_has_mark(root, "pre-push"),
        fetch: crate::team::has_fetch(root),
    }
}

fn known_repos(store: &Store) -> Vec<PathBuf> {
    crate::code::index::repos(store)
        .unwrap_or_default()
        .into_iter()
        .map(|r| PathBuf::from(r.root))
        .filter(|p| p.join(".git").exists())
        .collect()
}

// ---------------------------------------------------------------- the two buttons

fn home() -> Result<PathBuf> {
    directories::BaseDirs::new()
        .map(|b| b.home_dir().to_path_buf())
        .context("no home directory")
}

pub fn status(store: &Store) -> Result<Status> {
    status_at(store, &home()?)
}

fn status_at(store: &Store, home: &Path) -> Result<Status> {
    Ok(Status {
        auto: auto_hooks(store),
        agents: agent_status(home),
        repos: known_repos(store).iter().map(|r| repo_status(r)).collect(),
    })
}

pub fn install_all(store: &Store) -> Result<Status> {
    install_all_at(store, &home()?)
}

fn install_all_at(store: &Store, home: &Path) -> Result<Status> {
    install_agents(home)?;
    for r in known_repos(store) {
        if let Err(e) = install_repo(&r) {
            tracing::warn!("git hooks in {}: {e:#}", r.display());
        }
    }
    set_auto(store, true)?;
    status_at(store, home)
}

pub fn remove_all(store: &Store) -> Result<Status> {
    remove_all_at(store, &home()?)
}

fn remove_all_at(store: &Store, home: &Path) -> Result<Status> {
    set_auto(store, false)?;
    remove_agents(home)?;
    for r in known_repos(store) {
        if let Err(e) = remove_repo(&r) {
            tracing::warn!("git hooks in {}: {e:#}", r.display());
        }
    }
    status_at(store, home)
}

/// A repo Gizmo just met: give it git hooks if setup is on.
pub fn on_new_repo(store: &Store, root: &Path) {
    if auto_hooks(store) {
        if let Err(e) = install_repo(root) {
            tracing::warn!("git hooks in {}: {e:#}", root.display());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn git(dir: &Path, args: &[&str]) {
        crate::team::git_in(dir, args, None).unwrap();
    }

    #[test]
    fn strip_takes_out_only_gizmo_handlers() {
        let mut v = json!({"model": "x", "hooks": {
            "PostToolUse": [
                {"matcher": "Edit", "hooks": [{"type": "command", "command": "lint.sh"}]},
                {"matcher": "Edit|Write", "hooks": [{"type": "command", "command": "C:/g/gizmo.exe agent-hook claude PostToolUse"}]}
            ],
            "SessionStart": [{"hooks": [{"type": "command", "command": "\"C:/g g/gizmo.exe\" agent-hook claude SessionStart"}]}]
        }});
        assert!(has_gizmo_hook(&v));
        assert!(strip_gizmo_hooks(&mut v));
        assert!(!has_gizmo_hook(&v));
        assert_eq!(
            v,
            json!({"model": "x", "hooks": {"PostToolUse": [
                {"matcher": "Edit", "hooks": [{"type": "command", "command": "lint.sh"}]}
            ]}})
        );
        assert!(!strip_gizmo_hooks(&mut v), "nothing left to strip");

        let mut only =
            json!({"hooks": {"Stop": [{"hooks": [{"command": "x agent-hook claude Stop"}]}]}});
        strip_gizmo_hooks(&mut only);
        assert_eq!(only, json!({}));
    }

    #[test]
    fn each_agent_installs_and_removes_in_a_repo_folder() {
        let tmp = tempfile::tempdir().unwrap();
        let repo = tmp.path();
        let claude = repo.join(".claude/settings.json");
        std::fs::create_dir_all(claude.parent().unwrap()).unwrap();
        std::fs::write(&claude, r#"{"model": "x"}"#).unwrap();
        crate::agent::install_claude_at(&claude).unwrap();
        crate::agent::install_codex_at(&repo.join(".codex"), false).unwrap();
        let copilot = repo.join(".github/hooks/gizmo.json");
        crate::agent::install_copilot_at(&copilot).unwrap();

        assert!(remove_claude_at(&claude).unwrap());
        assert!(remove_codex_at(&repo.join(".codex")).unwrap());
        assert!(remove_copilot_at(&copilot).unwrap());

        let left: Value = serde_json::from_str(&std::fs::read_to_string(&claude).unwrap()).unwrap();
        assert_eq!(left, json!({"model": "x"}), "the user's own settings stay");
        assert!(!copilot.exists());
        // A second removal finds nothing and says so.
        assert!(!remove_claude_at(&claude).unwrap());
        assert!(!remove_codex_at(&repo.join(".codex")).unwrap());
        assert!(!remove_copilot_at(&copilot).unwrap());
    }

    #[test]
    fn codex_mcp_block_is_removed_and_the_rest_kept() {
        let toml = "model = \"o4\"\n\n[mcp_servers.gizmo]\ncommand = \"C:/g/gizmo.exe\"\nargs = [\"mcp\"]\n\n[mcp_servers.other]\ncommand = \"o\"\n";
        assert_eq!(
            strip_codex_mcp(toml),
            "model = \"o4\"\n\n[mcp_servers.other]\ncommand = \"o\"\n"
        );
        assert_eq!(
            strip_codex_mcp("[mcp_servers.gizmo]\ncommand = \"g\"\n"),
            ""
        );
    }

    #[test]
    fn install_all_then_remove_all_leaves_a_machine_as_it_was() {
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path().join("home");
        // Claude and Codex are installed here; Copilot isn't.
        std::fs::create_dir_all(home.join(".claude")).unwrap();
        std::fs::create_dir_all(home.join(".codex")).unwrap();
        let claude_before = json!({"theme": "dark", "hooks": {"Stop": [{"hooks": [{"type": "command", "command": "notify.sh"}]}]}});
        std::fs::write(
            home.join(".claude/settings.json"),
            claude_before.to_string(),
        )
        .unwrap();
        std::fs::write(home.join(".codex/config.toml"), "model = \"o4\"\n").unwrap();

        let repo = tmp.path().join("svc");
        std::fs::create_dir_all(&repo).unwrap();
        git(&repo, &["init", "-q"]);
        git(
            &repo,
            &["remote", "add", "origin", "https://example.com/svc.git"],
        );
        let hooks = repo.join(".git/hooks");
        std::fs::write(hooks.join("pre-push"), "#!/bin/sh\nnpm test\n").unwrap();

        let store = Store::open_in_memory().unwrap();
        crate::code::index::register(&store, &repo).unwrap();

        let s = install_all_at(&store, &home).unwrap();
        assert!(s.auto);
        let by = |n: &str| s.agents.iter().find(|a| a.name == n).unwrap();
        assert!(by("Claude Code").installed && by("Codex").installed);
        assert!(
            !by("Copilot").present && !by("Copilot").installed,
            "Copilot isn't on this machine"
        );
        assert!(!home.join(".copilot").exists());
        assert_eq!(s.repos.len(), 1);
        assert!(s.repos[0].commit && s.repos[0].push && s.repos[0].fetch);
        let pre_push = std::fs::read_to_string(hooks.join("pre-push")).unwrap();
        assert!(pre_push.contains("npm test") && pre_push.contains("team-push"));
        assert!(std::fs::read_to_string(home.join(".codex/config.toml"))
            .unwrap()
            .contains("[mcp_servers.gizmo]"));

        // Idempotent.
        install_all_at(&store, &home).unwrap();
        assert_eq!(
            std::fs::read_to_string(hooks.join("pre-push")).unwrap(),
            pre_push
        );

        let s = remove_all_at(&store, &home).unwrap();
        assert!(!s.auto);
        assert!(s.agents.iter().all(|a| !a.installed));
        assert!(!s.repos[0].commit && !s.repos[0].push && !s.repos[0].fetch);
        let claude: Value = serde_json::from_str(
            &std::fs::read_to_string(home.join(".claude/settings.json")).unwrap(),
        )
        .unwrap();
        assert_eq!(claude, claude_before);
        assert_eq!(
            std::fs::read_to_string(home.join(".codex/config.toml")).unwrap(),
            "model = \"o4\"\n"
        );
        assert_eq!(
            std::fs::read_to_string(hooks.join("pre-push")).unwrap(),
            "#!/bin/sh\nnpm test\n"
        );
        assert!(
            !hooks.join("post-commit").exists(),
            "a hook Gizmo created is deleted"
        );
    }

    #[test]
    fn new_repos_get_hooks_only_while_setup_is_on() {
        let tmp = tempfile::tempdir().unwrap();
        let repo = tmp.path().join("r");
        std::fs::create_dir_all(&repo).unwrap();
        git(&repo, &["init", "-q"]);
        let store = Store::open_in_memory().unwrap();
        on_new_repo(&store, &repo);
        assert!(!repo_status(&repo).commit);
        set_auto(&store, true).unwrap();
        on_new_repo(&store, &repo);
        assert!(repo_status(&repo).commit && repo_status(&repo).push);
        assert!(!repo_status(&repo).fetch, "no origin, no fetch refspec");
    }
}
