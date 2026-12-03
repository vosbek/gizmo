//! Coding-agent integration: Claude Code, GitHub Copilot (VS Code / CLI) and Codex CLI.
//!
//! One handler, `gizmo agent-hook <agent> <event>`, is installed into each tool's hook config.
//! It reads the event JSON on stdin (snake_case or camelCase), forwards it to the running
//! Gizmo, and prints context back in the format that tool expects:
//!   claude, codex  {"hookSpecificOutput": {"hookEventName": E, "additionalContext": "…"}}
//!   copilot        {"additionalContext": "…"}
//! If Gizmo isn't running, the hook prints nothing and exits 0, so it never blocks the agent.
//!
//! Gizmo records which packs it served and which files the agent then edited; the hit rate
//! (edited files that were in a pack this session) is the measure of whether context helps.

use anyhow::{Context, Result};
use rusqlite::params;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::io::Read;
use std::path::{Path, PathBuf};

use crate::store::{now_ms, Store};

pub const SCHEMA: &str = r#"
CREATE TABLE IF NOT EXISTS agent_edits (
  id      INTEGER PRIMARY KEY,
  ts      INTEGER NOT NULL,
  agent   TEXT NOT NULL,
  session TEXT NOT NULL,
  repo_id INTEGER,
  path    TEXT NOT NULL,      -- repo-relative when the repo is known
  in_pack INTEGER NOT NULL    -- 1 if a pack served earlier in this session contained it
);
CREATE TABLE IF NOT EXISTS agent_sessions (
  session TEXT PRIMARY KEY,
  agent   TEXT NOT NULL,
  started INTEGER NOT NULL,
  cwd     TEXT NOT NULL,
  prompts INTEGER NOT NULL DEFAULT 0
);
"#;

/// Normalized hook input, whatever the tool's field naming.
#[derive(Debug, Default, Serialize, Deserialize, Clone)]
pub struct HookEvent {
    pub agent: String,
    pub event: String,
    pub session: String,
    pub cwd: String,
    pub prompt: String,
    pub tool: String,
    pub edited: Vec<String>,
}

pub fn normalize(agent: &str, event: &str, raw: &Value) -> HookEvent {
    let s = |keys: &[&str]| -> String {
        keys.iter()
            .find_map(|k| raw.get(*k).and_then(|v| v.as_str()).map(str::to_string))
            .unwrap_or_default()
    };
    let mut input = raw
        .get("tool_input")
        .or_else(|| raw.get("toolArgs"))
        .cloned()
        .unwrap_or(Value::Null);
    if let Some(text) = input.as_str() {
        // Copilot may send args as a JSON string.
        if let Ok(v) = serde_json::from_str::<Value>(text) {
            input = v;
        }
    }
    HookEvent {
        agent: agent.to_string(),
        event: event.to_string(),
        session: s(&["session_id", "sessionId"]),
        cwd: s(&["cwd"]),
        prompt: s(&["prompt", "initialPrompt", "initial_prompt"]),
        tool: s(&["tool_name", "toolName"]),
        edited: edited_paths(&input),
    }
}

/// File paths an edit tool touched: Claude (file_path), Copilot (path/filePath),
/// Codex apply_patch (patch text in `command`).
fn edited_paths(input: &Value) -> Vec<String> {
    let mut out = Vec::new();
    for k in ["file_path", "filePath", "path", "filename", "notebook_path"] {
        if let Some(p) = input.get(k).and_then(|v| v.as_str()) {
            out.push(p.to_string());
        }
    }
    if let Some(edits) = input.get("edits").and_then(|v| v.as_array()) {
        for e in edits {
            if let Some(p) = e
                .get("file_path")
                .or_else(|| e.get("path"))
                .and_then(|v| v.as_str())
            {
                out.push(p.to_string());
            }
        }
    }
    let patch = input
        .get("command")
        .and_then(|v| v.as_str())
        .or_else(|| input.get("patch").and_then(|v| v.as_str()));
    if let Some(patch) = patch {
        for line in patch.lines() {
            for prefix in ["*** Update File: ", "*** Add File: "] {
                if let Some(p) = line.strip_prefix(prefix) {
                    out.push(p.trim().to_string());
                }
            }
        }
    }
    out.sort();
    out.dedup();
    out
}

fn is_edit_tool(tool: &str) -> bool {
    let t = tool.to_lowercase();
    [
        "edit",
        "write",
        "create",
        "replace",
        "apply_patch",
        "insert",
    ]
    .iter()
    .any(|k| t.contains(k))
}

pub fn is_start(event: &str) -> bool {
    event.eq_ignore_ascii_case("sessionstart")
}
pub fn is_prompt(event: &str) -> bool {
    matches!(
        event.to_lowercase().as_str(),
        "userpromptsubmit" | "userpromptsubmitted"
    )
}
/// A prompt a person typed, worth recording: not a slash command, not a few characters, and
/// not a message the agent's harness submits as a prompt (background task results, reminders).
pub fn is_user_prompt(p: &str) -> bool {
    const HARNESS: &[&str] = &[
        "<task-notification",
        "<system-reminder",
        "<command-",
        "<local-command",
        "<bash-",
        "Caveat: The messages below were generated",
    ];
    let p = p.trim();
    p.chars().count() >= 12 && !p.starts_with('/') && !HARNESS.iter().any(|h| p.starts_with(h))
}

pub fn is_post_tool(event: &str) -> bool {
    event.eq_ignore_ascii_case("posttooluse")
}

// ---------------------------------------------------------------- server side

pub fn record_session(store: &Store, ev: &HookEvent) -> Result<()> {
    if ev.session.is_empty() {
        return Ok(());
    }
    store.with_conn(|c| {
        c.execute(
            "INSERT OR IGNORE INTO agent_sessions(session, agent, started, cwd) VALUES (?1, ?2, ?3, ?4)",
            params![ev.session, ev.agent, now_ms(), ev.cwd],
        )?;
        if is_prompt(&ev.event) {
            c.execute("UPDATE agent_sessions SET prompts = prompts + 1 WHERE session = ?1", params![ev.session])?;
        }
        Ok(())
    })
}

/// Record edits and whether each file was in a pack served earlier in the session.
pub fn record_edits(store: &Store, ev: &HookEvent) -> Result<Vec<String>> {
    if !is_edit_tool(&ev.tool) || ev.edited.is_empty() {
        return Ok(vec![]);
    }
    let repo = crate::code::index::repo_for_path(store, Path::new(&ev.cwd))?;
    let mut rels = Vec::new();
    for p in &ev.edited {
        let abs = if Path::new(p).is_absolute() {
            PathBuf::from(p)
        } else {
            Path::new(&ev.cwd).join(p)
        };
        let abs_s = crate::code::index::norm(&abs);
        let rel = repo
            .as_ref()
            .and_then(|r| {
                abs_s
                    .strip_prefix(&format!("{}/", r.root))
                    .map(str::to_string)
            })
            .unwrap_or_else(|| p.replace('\\', "/"));
        let in_pack: bool = store.with_conn(|c| {
            let mut st =
                c.prepare("SELECT files FROM context_packs WHERE session = ?1 AND session != ''")?;
            let packs: Vec<String> = st
                .query_map(params![ev.session], |r| r.get(0))?
                .flatten()
                .collect();
            Ok(packs.iter().any(|f| {
                serde_json::from_str::<Vec<String>>(f)
                    .unwrap_or_default()
                    .contains(&rel)
            }))
        })?;
        store.with_conn(|c| {
            c.execute(
                "INSERT INTO agent_edits(ts, agent, session, repo_id, path, in_pack) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                params![now_ms(), ev.agent, ev.session, repo.as_ref().map(|r| r.id), rel, in_pack as i64],
            )?;
            Ok(())
        })?;
        rels.push(rel);
    }
    Ok(rels)
}

#[derive(Debug, Serialize)]
pub struct AgentStats {
    pub sessions: i64,
    pub prompts: i64,
    pub packs: i64,
    pub avg_pack_tokens: f64,
    pub edits: i64,
    pub edits_in_pack: i64,
    pub hit_rate: Option<f64>,
    pub by_agent: Vec<AgentRow>,
}

#[derive(Debug, Serialize)]
pub struct AgentRow {
    pub agent: String,
    pub sessions: i64,
    pub edits: i64,
    pub edits_in_pack: i64,
}

pub fn stats(store: &Store, since: i64) -> Result<AgentStats> {
    store.with_conn(|c| {
        let one = |sql: &str| -> rusqlite::Result<i64> { c.query_row(sql, params![since], |r| r.get(0)) };
        let sessions = one("SELECT COUNT(*) FROM agent_sessions WHERE started >= ?1")?;
        let prompts = one("SELECT COALESCE(SUM(prompts),0) FROM agent_sessions WHERE started >= ?1")?;
        let packs = one("SELECT COUNT(*) FROM context_packs WHERE ts >= ?1")?;
        let avg_pack_tokens: f64 =
            c.query_row("SELECT COALESCE(AVG(tokens),0) FROM context_packs WHERE ts >= ?1", params![since], |r| r.get(0))?;
        let edits = one("SELECT COUNT(*) FROM agent_edits WHERE ts >= ?1")?;
        let edits_in_pack = one("SELECT COALESCE(SUM(in_pack),0) FROM agent_edits WHERE ts >= ?1")?;
        let mut st = c.prepare(
            "SELECT s.agent, COUNT(DISTINCT s.session),
                    (SELECT COUNT(*) FROM agent_edits e WHERE e.agent = s.agent AND e.ts >= ?1),
                    (SELECT COALESCE(SUM(in_pack),0) FROM agent_edits e WHERE e.agent = s.agent AND e.ts >= ?1)
             FROM agent_sessions s WHERE s.started >= ?1 GROUP BY s.agent",
        )?;
        let by_agent = st
            .query_map(params![since], |r| {
                Ok(AgentRow { agent: r.get(0)?, sessions: r.get(1)?, edits: r.get(2)?, edits_in_pack: r.get(3)? })
            })?
            .collect::<Result<_, _>>()?;
        Ok(AgentStats {
            sessions,
            prompts,
            packs,
            avg_pack_tokens,
            edits,
            edits_in_pack,
            hit_rate: (edits > 0).then(|| edits_in_pack as f64 / edits as f64),
            by_agent,
        })
    })
}

// ---------------------------------------------------------------- hook process side

/// Runs inside the agent's hook process. Never fails loudly.
pub async fn run_hook(port: u16, agent: &str, event: &str) -> Result<()> {
    let mut raw = String::new();
    let _ = std::io::stdin().read_to_string(&mut raw);
    let input: Value = serde_json::from_str(&raw).unwrap_or(Value::Null);
    let ev = normalize(agent, event, &input);

    let client = crate::mcp::Client::new(port);
    let resp = tokio::time::timeout(
        std::time::Duration::from_secs(8),
        client.post("/api/agent/event", json!(ev)),
    )
    .await;
    let context = match resp {
        Ok(Ok(v)) => v["context"].as_str().unwrap_or_default().to_string(),
        _ => String::new(), // Gizmo not running or slow: stay out of the way
    };
    if context.trim().is_empty() {
        return Ok(());
    }
    let out = match agent {
        "copilot" => json!({ "additionalContext": context }),
        _ => {
            json!({ "hookSpecificOutput": { "hookEventName": event, "additionalContext": context } })
        }
    };
    println!("{out}");
    Ok(())
}

// ---------------------------------------------------------------- installers

fn exe_path() -> Result<String> {
    Ok(std::env::current_exe()?
        .to_string_lossy()
        .replace('\\', "/"))
}

fn home() -> Result<PathBuf> {
    directories::BaseDirs::new()
        .map(|b| b.home_dir().to_path_buf())
        .context("no home directory")
}

/// Unquoted when possible: `"C:/x/gizmo.exe" args` is valid in bash and cmd but not PowerShell.
fn hook_cmd(exe: &str, agent: &str, event: &str) -> String {
    if exe.contains(' ') {
        format!("\"{exe}\" agent-hook {agent} {event}")
    } else {
        format!("{exe} agent-hook {agent} {event}")
    }
}

/// Claude Code and Codex share the event → matcher group → handlers shape.
fn merge_event(
    hooks: &mut serde_json::Map<String, Value>,
    event: &str,
    matcher: Option<&str>,
    command: &str,
    timeout: u64,
    command_windows: Option<String>,
) {
    let groups = hooks.entry(event.to_string()).or_insert_with(|| json!([]));
    let Some(arr) = groups.as_array_mut() else {
        return;
    };
    // Drop any earlier Gizmo entry so re-installing updates the exe path.
    for g in arr.iter_mut() {
        if let Some(hs) = g.get_mut("hooks").and_then(|h| h.as_array_mut()) {
            hs.retain(|h| {
                !h["command"]
                    .as_str()
                    .unwrap_or_default()
                    .contains(" agent-hook ")
            });
        }
    }
    arr.retain(|g| g["hooks"].as_array().map(|h| !h.is_empty()).unwrap_or(true));
    let mut handler = json!({ "type": "command", "command": command, "timeout": timeout });
    if let Some(w) = command_windows {
        handler["commandWindows"] = json!(w);
    }
    let mut group = json!({ "hooks": [handler] });
    if let Some(m) = matcher {
        group["matcher"] = json!(m);
    }
    arr.push(group);
}

fn write_json_with_backup(path: &Path, value: &Value) -> Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    if path.exists() {
        let bak = path.with_extension("json.gizmo-bak");
        if !bak.exists() {
            std::fs::copy(path, &bak)?;
        }
    }
    std::fs::write(path, serde_json::to_string_pretty(value)? + "\n")?;
    Ok(())
}

fn load_json(path: &Path) -> Result<Value> {
    if !path.exists() {
        return Ok(json!({}));
    }
    let raw = std::fs::read_to_string(path)?;
    if raw.trim().is_empty() {
        return Ok(json!({}));
    }
    serde_json::from_str(&raw).with_context(|| {
        format!(
            "{} isn't valid JSON; fix it or move it aside",
            path.display()
        )
    })
}

/// Where hooks go. For this user: under the home folder, for every repo. For one repo
/// (`repo`): under the root of the git repo the command runs in (the current folder outside one).
fn scope_root(repo: bool) -> Result<PathBuf> {
    if !repo {
        return home();
    }
    let cwd = std::env::current_dir()?;
    Ok(
        crate::team::git_in(&cwd, &["rev-parse", "--show-toplevel"], None)
            .map(|s| PathBuf::from(s.trim()))
            .unwrap_or(cwd),
    )
}

/// Claude Code: ~/.claude/settings.json, or <repo>/.claude/settings.json.
pub fn claude_file(repo: bool) -> Result<PathBuf> {
    Ok(scope_root(repo)?.join(".claude").join("settings.json"))
}

/// Codex CLI: ~/.codex, or <repo>/.codex (hooks.json; config.toml for the user's MCP server).
pub fn codex_dir(repo: bool) -> Result<PathBuf> {
    Ok(scope_root(repo)?.join(".codex"))
}

/// Copilot: ~/.copilot/hooks/gizmo.json, or <repo>/.github/hooks/gizmo.json.
pub fn copilot_file(repo: bool) -> Result<PathBuf> {
    let root = scope_root(repo)?;
    Ok(if repo {
        root.join(".github").join("hooks").join("gizmo.json")
    } else {
        root.join(".copilot").join("hooks").join("gizmo.json")
    })
}

/// Claude Code, for this user or (`repo`) the repo the command runs in.
pub fn install_claude(repo: bool) -> Result<PathBuf> {
    let path = claude_file(repo)?;
    install_claude_at(&path)?;
    Ok(path)
}

/// Takes Gizmo's Claude Code hooks out; true if there were any.
pub fn remove_claude(repo: bool) -> Result<(PathBuf, bool)> {
    let path = claude_file(repo)?;
    let removed = crate::setup::remove_claude_at(&path)?;
    Ok((path, removed))
}

/// Takes Gizmo's Codex hooks (and, for the user, its MCP server) out.
pub fn remove_codex(repo: bool) -> Result<(PathBuf, bool)> {
    let dir = codex_dir(repo)?;
    let removed = crate::setup::remove_codex_at(&dir)?;
    Ok((dir.join("hooks.json"), removed))
}

/// Deletes Gizmo's Copilot hook file.
pub fn remove_copilot(repo: bool) -> Result<(PathBuf, bool)> {
    let path = copilot_file(repo)?;
    let removed = crate::setup::remove_copilot_at(&path)?;
    Ok((path, removed))
}

pub fn install_claude_at(path: &Path) -> Result<()> {
    let exe = exe_path()?;
    let mut v = load_json(path)?;
    let hooks = v
        .as_object_mut()
        .context("settings must be an object")?
        .entry("hooks")
        .or_insert_with(|| json!({}));
    let hooks = hooks.as_object_mut().context("hooks must be an object")?;
    merge_event(
        hooks,
        "SessionStart",
        None,
        &hook_cmd(&exe, "claude", "SessionStart"),
        10,
        None,
    );
    merge_event(
        hooks,
        "UserPromptSubmit",
        None,
        &hook_cmd(&exe, "claude", "UserPromptSubmit"),
        10,
        None,
    );
    merge_event(
        hooks,
        "PostToolUse",
        Some("Edit|Write|MultiEdit|NotebookEdit"),
        &hook_cmd(&exe, "claude", "PostToolUse"),
        5,
        None,
    );
    write_json_with_backup(path, &v)
}

/// Codex CLI hooks; for the user also the MCP server in config.toml.
pub fn install_codex(repo: bool) -> Result<Vec<PathBuf>> {
    install_codex_at(&codex_dir(repo)?, !repo)
}

/// Hooks in `base`/hooks.json; with `mcp`, also the MCP server in `base`/config.toml.
pub fn install_codex_at(base: &Path, mcp: bool) -> Result<Vec<PathBuf>> {
    let path = base.join("hooks.json");
    let exe = exe_path()?;
    let mut v = load_json(&path)?;
    let hooks = v
        .as_object_mut()
        .context("hooks.json must be an object")?
        .entry("hooks")
        .or_insert_with(|| json!({}));
    let hooks = hooks.as_object_mut().context("hooks must be an object")?;
    let win = |event: &str| Some(format!("& '{exe}' agent-hook codex {event}"));
    merge_event(
        hooks,
        "SessionStart",
        Some("startup|resume"),
        &hook_cmd(&exe, "codex", "SessionStart"),
        10,
        win("SessionStart"),
    );
    merge_event(
        hooks,
        "UserPromptSubmit",
        None,
        &hook_cmd(&exe, "codex", "UserPromptSubmit"),
        10,
        win("UserPromptSubmit"),
    );
    merge_event(
        hooks,
        "PostToolUse",
        Some("Edit|Write"),
        &hook_cmd(&exe, "codex", "PostToolUse"),
        5,
        win("PostToolUse"),
    );
    write_json_with_backup(&path, &v)?;

    let mut written = vec![path];
    if mcp {
        let cfg = base.join("config.toml");
        let existing = std::fs::read_to_string(&cfg).unwrap_or_default();
        if !existing.contains("[mcp_servers.gizmo]") {
            let block = format!("\n[mcp_servers.gizmo]\ncommand = \"{exe}\"\nargs = [\"mcp\"]\n");
            std::fs::write(&cfg, existing + &block)?;
            written.push(cfg);
        }
    }
    Ok(written)
}

/// GitHub Copilot (VS Code agent mode, Copilot CLI).
pub fn install_copilot(repo: bool) -> Result<PathBuf> {
    let path = copilot_file(repo)?;
    install_copilot_at(&path)?;
    Ok(path)
}

pub fn install_copilot_at(path: &Path) -> Result<()> {
    // Gizmo used to be called Cairn; its hook file would run a second, stale copy.
    let _ = std::fs::remove_file(path.with_file_name("cairn.json"));
    let exe = exe_path()?;
    let entry = |event: &str| {
        json!([{
            "type": "command",
            "bash": format!("'{exe}' agent-hook copilot {event}"),
            "powershell": format!("& '{exe}' agent-hook copilot {event}"),
            "timeoutSec": 10
        }])
    };
    let v = json!({
        "version": 1,
        "hooks": {
            "sessionStart": entry("sessionStart"),
            "userPromptSubmitted": entry("userPromptSubmitted"),
            "postToolUse": entry("postToolUse")
        }
    });
    write_json_with_backup(path, &v)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_all_three_shapes() {
        let claude = json!({"session_id": "s1", "cwd": "/r", "hook_event_name": "PostToolUse",
            "tool_name": "Edit", "tool_input": {"file_path": "/r/src/A.java", "old_string": "x"}});
        let e = normalize("claude", "PostToolUse", &claude);
        assert_eq!(
            (e.session.as_str(), e.edited.clone()),
            ("s1", vec!["/r/src/A.java".to_string()])
        );

        let copilot = json!({"sessionId": "s2", "cwd": "/r", "toolName": "editFile",
            "toolArgs": "{\"filePath\": \"src/B.ts\"}"});
        let e = normalize("copilot", "postToolUse", &copilot);
        assert_eq!(e.edited, vec!["src/B.ts".to_string()]);

        let codex = json!({"session_id": "s3", "cwd": "/r", "tool_name": "apply_patch",
            "tool_input": {"command": "*** Begin Patch\n*** Update File: src/C.py\n@@\n-a\n+b\n*** Add File: src/D.py\n*** End Patch"}});
        let e = normalize("codex", "PostToolUse", &codex);
        assert_eq!(
            e.edited,
            vec!["src/C.py".to_string(), "src/D.py".to_string()]
        );
        assert!(is_edit_tool(&e.tool));
        assert!(
            is_prompt("userPromptSubmitted")
                && is_prompt("UserPromptSubmit")
                && is_start("sessionStart")
        );
    }

    #[test]
    fn harness_messages_are_not_user_prompts() {
        assert!(is_user_prompt("why does the retry loop spin on 503?"));
        assert!(!is_user_prompt("ok thanks"));
        assert!(!is_user_prompt("/clear the context please"));
        assert!(!is_user_prompt(
            "<task-notification> <task-id>a1</task-id> <status>completed</status>"
        ));
        assert!(!is_user_prompt(
            "  <system-reminder>Plan mode is active</system-reminder>"
        ));
    }

    #[test]
    fn merge_replaces_old_gizmo_entries_and_keeps_others() {
        let mut v = json!({"hooks": {"PostToolUse": [
            {"matcher": "Edit", "hooks": [{"type": "command", "command": "lint.sh"}]},
            {"hooks": [{"type": "command", "command": "\"/old/gizmo.exe\" agent-hook claude PostToolUse"}]}
        ]}});
        let hooks = v["hooks"].as_object_mut().unwrap();
        merge_event(
            hooks,
            "PostToolUse",
            Some("Edit|Write"),
            "/new/gizmo.exe agent-hook claude PostToolUse",
            5,
            None,
        );
        let groups = v["hooks"]["PostToolUse"].as_array().unwrap();
        assert_eq!(groups.len(), 2);
        assert_eq!(groups[0]["hooks"][0]["command"], "lint.sh");
        assert!(groups[1]["hooks"][0]["command"]
            .as_str()
            .unwrap()
            .contains("/new/"));
    }
}
