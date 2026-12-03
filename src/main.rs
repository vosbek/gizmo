// No console window in release builds on Windows.
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod agent;
mod assist;
mod autostart;
mod capture;
mod code;
mod config;
mod demo;
mod extract;
mod gitcap;
mod graph;
mod llm;
mod logfile;
mod mcp;
mod ocr;
mod secret;
mod server;
mod setup;
#[cfg(feature = "tray")]
mod shell;
mod sso;
mod store;
mod team;
mod threads;

use anyhow::Result;
use std::net::SocketAddr;
use std::sync::atomic::AtomicBool;
use std::sync::Arc;

fn main() -> Result<()> {
    let args: Vec<String> = std::env::args().collect();
    // The background process (no subcommand) logs to a file; helpers (hooks, MCP, CLI) to
    // stderr, which never reaches stdout (that belongs to MCP when running `gizmo mcp`).
    let background = args
        .get(1)
        .is_none_or(|a| a == "--open" || a == "--demo" || a == "--after");
    let filter = || {
        tracing_subscriber::EnvFilter::try_from_default_env()
            .unwrap_or_else(|_| "gizmo=info".into())
    };
    let log_dir = config::paths()
        .ok()
        .and_then(|p| p.db_file.parent().map(|d| d.join("logs")));
    match log_dir
        .filter(|_| background)
        .and_then(|d| logfile::Rolling::open(&d, logfile::MAX_BYTES).ok())
    {
        Some(file) => tracing_subscriber::fmt()
            .with_env_filter(filter())
            .with_ansi(false)
            .with_writer(std::sync::Mutex::new(file))
            .init(),
        None => tracing_subscriber::fmt()
            .with_env_filter(filter())
            .with_writer(std::io::stderr)
            .init(),
    }

    let cli = matches!(
        args.get(1).map(String::as_str),
        Some("hook" | "help" | "--help" | "-h" | "--paths" | "--install-autostart")
    );
    if cli {
        attach_console();
    }
    let paths = config::paths()?;
    if args.iter().any(|a| a == "--paths") {
        println!(
            "config: {}\ndb:     {}",
            paths.config_file.display(),
            paths.db_file.display()
        );
        return Ok(());
    }
    if args.iter().any(|a| a == "--install-autostart") {
        autostart::set(true)?;
        println!("Gizmo will start when you sign in");
        return Ok(());
    }
    // Subcommands that talk to an already-running Gizmo.
    match args.get(1).map(String::as_str) {
        Some("mcp") | Some("commit") | Some("team-push") | Some("agent-hook") | Some("index") => {
            // The running Gizmo's port: a port saved in Settings applies only after a restart.
            let port = paths.helper_port(config::Config::load_or_create(&paths.config_file)?.port);
            // Short-lived helper processes (hooks, MCP, commit): one thread is plenty.
            let rt = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()?;
            return match args[1].as_str() {
                "mcp" => rt.block_on(mcp::serve(port)),
                "commit" => rt.block_on(gitcap::send_head(port)),
                "team-push" => {
                    let remote = args.get(2).map(String::as_str).unwrap_or("origin");
                    // Runs in the background from pre-push: never fail the user's push.
                    let _ = rt.block_on(gitcap::team_push(port, remote));
                    Ok(())
                }
                "agent-hook" => {
                    let agent = args.get(2).map(String::as_str).unwrap_or("claude");
                    let event = args.get(3).map(String::as_str).unwrap_or("");
                    // Never fail the agent's hook.
                    let _ = rt.block_on(agent::run_hook(port, agent, event));
                    Ok(())
                }
                _ => {
                    attach_console();
                    let path = args.get(2).cloned().unwrap_or_else(|| ".".into());
                    let abs = std::fs::canonicalize(&path)?;
                    let r = rt.block_on(mcp::Client::new(port).post(
                        "/api/code/repos",
                        serde_json::json!({ "path": abs.to_string_lossy() }),
                    ));
                    match r {
                        Ok(_) => println!("Indexing {} (watch the Context page)", abs.display()),
                        Err(e) => println!("{e:#}"),
                    }
                    Ok(())
                }
            };
        }
        // Child of the capture loop: OCR one window, print its text, exit (memory back to the OS).
        Some("ocr") => {
            let hwnd = args
                .iter()
                .position(|a| a == "--hwnd")
                .and_then(|i| args.get(i + 1))
                .and_then(|s| s.parse::<isize>().ok())
                .or_else(ocr::foreground_hwnd)
                .ok_or_else(|| anyhow::anyhow!("no window to read"))?;
            return ocr::run_child(hwnd);
        }
        #[cfg(feature = "tray")]
        Some("window") => {
            let url = args
                .iter()
                .position(|a| a == "--url")
                .and_then(|i| args.get(i + 1).cloned())
                .unwrap_or_else(|| "http://127.0.0.1:7878".into());
            return shell::run_window(url, paths.db_file.with_file_name("webview"));
        }
        Some("hook") => {
            let project = args.iter().any(|a| a == "--project");
            match args.get(2).map(String::as_str) {
                Some("install") => return gitcap::install_hook(),
                Some("install-all") | Some("remove-all") => {
                    let store = store::Store::open(&paths.db_file)?;
                    let s = if args[2] == "install-all" {
                        setup::install_all(&store)?
                    } else {
                        setup::remove_all(&store)?
                    };
                    for a in &s.agents {
                        let state = match (a.present, a.installed) {
                            (_, true) => "installed",
                            (true, false) => "not installed",
                            (false, false) => "not on this machine",
                        };
                        println!("{:<12} {state}", a.name);
                    }
                    for r in &s.repos {
                        println!(
                            "{:<12} git hooks {}",
                            r.name,
                            if r.commit && r.push { "on" } else { "off" }
                        );
                    }
                    println!(
                        "new repos get git hooks: {}",
                        if s.auto { "yes" } else { "no" }
                    );
                }
                Some("install-claude") => println!(
                    "Claude Code hooks written to {}",
                    agent::install_claude(project)?.display()
                ),
                Some("install-codex") => {
                    for p in agent::install_codex(project)? {
                        println!("Codex config written to {}", p.display());
                    }
                }
                Some("install-copilot") => println!(
                    "Copilot hooks written to {}",
                    agent::install_copilot(project)?.display()
                ),
                Some("install-agents") => {
                    println!("Claude Code: {}", agent::install_claude(project)?.display());
                    for p in agent::install_codex(project)? {
                        println!("Codex:       {}", p.display());
                    }
                    println!(
                        "Copilot:     {}",
                        agent::install_copilot(project)?.display()
                    );
                }
                _ => println!("{HOOK_HELP}"),
            }
            return Ok(());
        }
        Some("help") | Some("--help") | Some("-h") => {
            println!("{}", HELP);
            return Ok(());
        }
        _ => {}
    }

    // Restarted from Settings: let the old process let go of the port, tray and hotkeys first.
    let after = args
        .iter()
        .position(|a| a == "--after")
        .and_then(|i| args.get(i + 1))
        .and_then(|p| p.parse::<u32>().ok());
    if let Some(pid) = after {
        wait_for_exit(pid, std::time::Duration::from_secs(10));
    }

    let mut cfg = config::Config::load_or_create(&paths.config_file)?;
    // As the user wrote it: Settings edits and saves this, so the policy never overwrites
    // their preferences in the file. `cfg` is what runs.
    let saved = cfg.clone();
    let policy = config::Policy::load();
    cfg.apply(&policy);
    tracing::info!(
        "Gizmo {} ({}) starting; ocr {}, team sharing {}, retention {} days",
        env!("CARGO_PKG_VERSION"),
        env!("GIZMO_COMMIT"),
        cfg.capture.ocr,
        cfg.team.share,
        cfg.capture.retention_days
    );
    let demo_mode = args.iter().any(|a| a == "--demo");
    let paused = Arc::new(AtomicBool::new(false));
    let store = if demo_mode {
        // Separate database, never captures: safe to show anyone.
        let store = store::Store::open(&paths.db_file.with_file_name("gizmo-demo.db"))?;
        demo::seed(&store)?;
        paused.store(true, std::sync::atomic::Ordering::Relaxed);
        tracing::info!("demo mode: fictional data, capture off");
        store
    } else {
        store::Store::open(&paths.db_file)?
    };

    {
        // One-time: thread what was captured before threads existed. Off the startup path.
        let store = store.clone();
        std::thread::spawn(move || match threads::backfill(&store) {
            Ok(0) => {}
            Ok(n) => tracing::info!("threaded {n} earlier captures"),
            Err(e) => tracing::warn!("thread backfill failed: {e:#}"),
        });
    }

    if !demo_mode && cfg.capture.retention_days > 0 {
        // Retention: a few deletes every six hours, on a plain thread that mostly sleeps.
        let store = store.clone();
        let keep_ms = cfg.capture.retention_days as i64 * 86_400_000;
        std::thread::Builder::new()
            .name("gizmo-retention".into())
            .spawn(move || loop {
                match store.prune(store::now_ms() - keep_ms) {
                    Ok(p) if p.events > 0 => {
                        tracing::info!("retention: forgot {} captures, {} nodes", p.events, p.nodes)
                    }
                    Ok(_) => {}
                    Err(e) => tracing::warn!("retention failed: {e:#}"),
                }
                std::thread::sleep(std::time::Duration::from_secs(6 * 3600));
            })?;
    }

    if !demo_mode {
        capture::Capturer::new(
            store.clone(),
            cfg.capture.clone(),
            cfg.privacy.clone(),
            paused.clone(),
        )
        .spawn();
    }

    // Two workers is enough for a local UI and agent hooks; the default (one per core) isn't needed.
    let rt = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .max_blocking_threads(4)
        .thread_name("gizmo-rt")
        .enable_all()
        .build()?;
    let llm: Arc<dyn llm::Llm> = match rt.block_on(llm::build(&cfg.llm)) {
        Ok(l) => l,
        Err(e) => {
            tracing::warn!("model provider unavailable ({e:#}); running capture-only");
            Arc::new(llm::NoLlm)
        }
    };
    tracing::info!("model: {}", llm.name());

    let assistant = Arc::new(assist::Assistant::new(
        store.clone(),
        llm,
        Arc::new(extract::Redactor::new(&cfg.privacy.redact_patterns)),
    ));
    let index_kick = Arc::new(AtomicBool::new(false));
    if cfg.code.enabled {
        code::index::Indexer {
            store: store.clone(),
            kick: index_kick.clone(),
            roots: cfg.code.roots.clone(),
        }
        .spawn(std::time::Duration::from_secs(
            cfg.code.reindex_secs.max(10),
        ));
    }
    let started = Arc::new(cfg.clone());
    let state = server::AppState {
        store,
        assistant: assistant.clone(),
        paused: paused.clone(),
        port: cfg.port,
        index_kick,
        prompt_budget: cfg.code.prompt_budget_tokens,
        info: Arc::new(server::Info {
            version: env!("CARGO_PKG_VERSION"),
            commit: env!("GIZMO_COMMIT"),
            config_file: paths.config_file.display().to_string(),
            db_file: paths.db_file.display().to_string(),
            log_dir: paths
                .db_file
                .parent()
                .map(|d| d.join("logs").display().to_string())
                .unwrap_or_default(),
            policy_file: config::Policy::path()
                .map(|p| p.display().to_string())
                .unwrap_or_default(),
            policy,
            ocr: cfg.capture.ocr,
            team_share: cfg.team.share,
            retention_days: cfg.capture.retention_days,
            demo: demo_mode,
        }),
        config: Arc::new(std::sync::Mutex::new(saved)),
        started,
        sso: Arc::new(sso::Ctx::from_env()),
    };
    let addr = SocketAddr::from(([127, 0, 0, 1], cfg.port));
    let url = format!("http://127.0.0.1:{}", cfg.port);

    let listener = rt.block_on(async {
        // After a restart the old process may hold the port a moment longer.
        let mut tries = if after.is_some() { 20 } else { 1 };
        loop {
            match tokio::net::TcpListener::bind(addr).await {
                Ok(l) => return Ok(l),
                Err(e) if tries <= 1 => return Err(e),
                Err(_) => {
                    tries -= 1;
                    tokio::time::sleep(std::time::Duration::from_millis(250)).await;
                }
            }
        }
    })?;
    rt.spawn(async move {
        if let Err(e) = axum::serve(listener, server::router(state)).await {
            tracing::error!("server stopped: {e}");
        }
    });
    paths.record_port(cfg.port);
    tracing::info!("Gizmo is up at {url}");

    let open_now = args.iter().any(|a| a == "--open");

    #[cfg(feature = "tray")]
    return run_tray(&rt, url, cfg.hotkeys.clone(), paused, assistant, open_now);

    #[cfg(not(feature = "tray"))]
    return run_headless(&rt, &url, open_now);
}

#[cfg(feature = "tray")]
fn run_tray(
    rt: &tokio::runtime::Runtime,
    url: String,
    hotkeys: config::HotkeyConfig,
    paused: Arc<AtomicBool>,
    assistant: Arc<assist::Assistant>,
    open_now: bool,
) -> Result<()> {
    shell::run(
        shell::ShellCtx {
            url,
            hotkeys,
            paused,
            assistant,
            rt: rt.handle().clone(),
        },
        open_now,
    )
}

#[cfg(not(feature = "tray"))]
fn run_headless(rt: &tokio::runtime::Runtime, url: &str, open_now: bool) -> Result<()> {
    if open_now {
        let _ = webbrowser::open(url);
    }
    rt.block_on(tokio::signal::ctrl_c())?;
    Ok(())
}

/// The arguments a restarted Gizmo runs with: this one's (without the program name), less
/// `--open` (the window is already open) and any earlier `--after <pid>`, plus `--after <pid>`.
pub fn restart_args(orig: &[String], pid: u32) -> Vec<String> {
    let mut out = Vec::with_capacity(orig.len() + 2);
    let mut it = orig.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--after" => {
                it.next();
            }
            "--open" => {}
            _ => out.push(a.clone()),
        }
    }
    out.extend(["--after".to_string(), pid.to_string()]);
    out
}

/// Waits until process `pid` has exited, for at most `limit`. Returns early if it's already gone.
fn wait_for_exit(pid: u32, limit: std::time::Duration) {
    #[cfg(windows)]
    // SAFETY: the handle from OpenProcess is checked for null and closed after the wait.
    unsafe {
        use windows_sys::Win32::Foundation::CloseHandle;
        use windows_sys::Win32::System::Threading::{
            OpenProcess, WaitForSingleObject, PROCESS_SYNCHRONIZE,
        };
        let h = OpenProcess(PROCESS_SYNCHRONIZE, 0, pid);
        if h.is_null() {
            return; // already gone (or not ours to wait for)
        }
        WaitForSingleObject(h, limit.as_millis().min(u32::MAX as u128) as u32);
        CloseHandle(h);
    }
    #[cfg(not(windows))]
    {
        let proc_dir = std::path::PathBuf::from(format!("/proc/{pid}"));
        let until = std::time::Instant::now() + limit;
        while proc_dir.exists() && std::time::Instant::now() < until {
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
    }
}

/// Release builds use the GUI subsystem (no console window). For CLI subcommands,
/// borrow the terminal that launched us so output is visible.
fn attach_console() {
    #[cfg(windows)]
    unsafe {
        use windows_sys::Win32::System::Console::{AttachConsole, ATTACH_PARENT_PROCESS};
        AttachConsole(ATTACH_PARENT_PROCESS);
    }
}

const HOOK_HELP: &str = "gizmo hook <command> [--project]

  install-all      everything, for this user: agent hooks (Claude Code, Codex, Copilot, for
                   whichever is installed) and git hooks in every repo Gizmo knows, and new ones
  remove-all       take every Gizmo hook out again; other hooks and settings are kept
  install          commit and push hooks in the current git repo: captures commits,
                   shares this repo's threads with the team through git
  install-claude   Claude Code   ~/.claude/settings.json      (--project: .claude/settings.json)
  install-codex    Codex CLI     ~/.codex/hooks.json + MCP     (--project: .codex/hooks.json)
  install-copilot  Copilot       ~/.copilot/hooks/gizmo.json   (--project: .github/hooks/gizmo.json)
  install-agents   all three";

const HELP: &str = "gizmo — always-on work companion

USAGE
  gizmo                      run (tray + capture + UI on http://127.0.0.1:7878)
                             hotkeys ([hotkeys] in config): Ctrl+Alt+Space open, Ctrl+Alt+K stash clipboard
  gizmo --open               run and open the UI
  gizmo --demo --open        try it on two fictional days (separate db, no capture)
  gizmo --paths              print config and database locations
                             (set GIZMO_HOME=<folder> to keep config and data in one folder)
  gizmo ocr [--hwnd N]       print the text in a window (default: the one in front) via Windows OCR
  gizmo --install-autostart  start at login (per-user)
  gizmo index [path]         index a repo for context packs (any path inside it)
  gizmo hook install         add commit and push hooks to the current git repo (team threads)
  gizmo hook install-agents  context hooks for Claude Code, Codex CLI and Copilot (add --project for repo-level)
  gizmo commit               send HEAD to Gizmo (what the hook runs)
  gizmo team-push [remote]   publish this branch's thread handover (what the pre-push hook runs)
  gizmo mcp                  MCP server over stdio for Claude Code:
                               claude mcp add gizmo -- <path-to>/gizmo.exe mcp";

#[cfg(test)]
mod tests {
    use super::*;

    fn strings(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn restart_args_add_after_and_drop_an_old_one() {
        assert_eq!(restart_args(&[], 42), strings(&["--after", "42"]));
        assert_eq!(
            restart_args(&strings(&["--demo", "--after", "7", "--open"]), 42),
            strings(&["--demo", "--after", "42"])
        );
    }

    #[test]
    fn wait_for_exit_returns_at_once_for_a_finished_process() {
        let mut child = std::process::Command::new(std::env::current_exe().unwrap())
            .arg("--list")
            .stdout(std::process::Stdio::null())
            .spawn()
            .unwrap();
        let pid = child.id();
        child.wait().unwrap();
        let t = std::time::Instant::now();
        wait_for_exit(pid, std::time::Duration::from_secs(10));
        assert!(t.elapsed() < std::time::Duration::from_secs(5));
    }
}
