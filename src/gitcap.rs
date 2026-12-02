//! Git integration.
//!   cairn hook install   add a post-commit hook to the repo in the current directory
//!   cairn commit         (called by the hook) send HEAD's commit to the running Cairn
//!
//! Commits become first-class graph events: repo ↔ files ↔ tickets ↔ branch,
//! which is the strongest signal Cairn gets about what you actually shipped.

use anyhow::{bail, Context, Result};
use serde_json::json;
use std::path::PathBuf;
use std::process::Command;

fn git(args: &[&str]) -> Result<String> {
    let out = Command::new("git")
        .args(args)
        .output()
        .context("running git")?;
    if !out.status.success() {
        bail!(
            "git {}: {}",
            args.join(" "),
            String::from_utf8_lossy(&out.stderr).trim()
        );
    }
    Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
}

pub async fn send_head(port: u16) -> Result<()> {
    let top = git(&["rev-parse", "--show-toplevel"])?;
    let repo = remote_name().unwrap_or_else(|| {
        PathBuf::from(&top)
            .file_name()
            .map(|s| s.to_string_lossy().to_string())
            .unwrap_or(top.clone())
    });
    let sha = git(&["rev-parse", "--short", "HEAD"])?;
    let branch = git(&["rev-parse", "--abbrev-ref", "HEAD"]).unwrap_or_default();
    let subject = git(&["log", "-1", "--pretty=%s"])?;
    let body = git(&["log", "-1", "--pretty=%b"]).unwrap_or_default();
    let files: Vec<String> = git(&["diff-tree", "--no-commit-id", "--name-only", "-r", "HEAD"])
        .unwrap_or_default()
        .lines()
        .take(60)
        .map(str::to_string)
        .collect();

    let diff = git(&[
        "diff-tree",
        "--root",
        "-p",
        "-U0",
        "--no-commit-id",
        "--no-color",
        "HEAD",
    ])
    .unwrap_or_default();
    let hunks = crate::code::join::parse_unified_zero(&diff);
    let hunks: Vec<_> = hunks
        .iter()
        .map(|h| json!({"path": h.path, "start": h.start, "count": h.count}))
        .collect();

    crate::mcp::Client::new(port)
        .post(
            "/api/commit",
            json!({"repo": repo, "branch": branch, "sha": sha, "subject": subject, "body": body,
                   "files": files, "root": top, "hunks": hunks}),
        )
        .await?;
    Ok(())
}

/// "org/name" from origin, so commits land on the same node as GitHub links.
fn remote_name() -> Option<String> {
    let url = git(&["remote", "get-url", "origin"]).ok()?;
    let trimmed = url.trim_end_matches(".git");
    let mut parts = trimmed.rsplit(['/', ':']);
    let name = parts.next()?;
    let owner = parts.next()?;
    Some(format!("{owner}/{name}"))
}

pub fn install_hook() -> Result<()> {
    let hooks = PathBuf::from(git(&["rev-parse", "--git-path", "hooks"])?);
    std::fs::create_dir_all(&hooks)?;
    let hook = hooks.join("post-commit");
    let exe = std::env::current_exe()?
        .to_string_lossy()
        .replace('\\', "/");
    let line = format!("\"{exe}\" commit >/dev/null 2>&1 &  # cairn");

    let existing = std::fs::read_to_string(&hook).unwrap_or_default();
    if existing.contains("# cairn") {
        println!("Cairn hook already installed in {}", hook.display());
        return Ok(());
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
    println!("Installed {}", hook.display());
    Ok(())
}
