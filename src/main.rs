// No console window in release builds on Windows.
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod assist;
mod capture;
mod config;
mod demo;
mod extract;
mod gitcap;
mod llm;
mod mcp;
mod server;
#[cfg(feature = "tray")]
mod shell;
mod store;

use anyhow::Result;
use std::net::SocketAddr;
use std::sync::atomic::AtomicBool;
use std::sync::Arc;

fn main() -> Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| "cairn=info".into()),
        )
        .with_writer(std::io::stderr) // stdout belongs to MCP when running `cairn mcp`
        .init();

    let args: Vec<String> = std::env::args().collect();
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
        return install_autostart();
    }
    // Subcommands that talk to an already-running Cairn.
    match args.get(1).map(String::as_str) {
        Some("mcp") | Some("commit") => {
            let port = config::Config::load_or_create(&paths.config_file)?.port;
            let rt = tokio::runtime::Runtime::new()?;
            return if args[1] == "mcp" {
                rt.block_on(mcp::serve(port))
            } else {
                rt.block_on(gitcap::send_head(port))
            };
        }
        Some("hook") => {
            if args.get(2).map(String::as_str) == Some("install") {
                return gitcap::install_hook();
            }
            println!("usage: cairn hook install   (run inside a git repo)");
            return Ok(());
        }
        Some("help") | Some("--help") | Some("-h") => {
            println!("{}", HELP);
            return Ok(());
        }
        _ => {}
    }

    let cfg = config::Config::load_or_create(&paths.config_file)?;
    let demo_mode = args.iter().any(|a| a == "--demo");
    let paused = Arc::new(AtomicBool::new(false));
    let store = if demo_mode {
        // Separate database, never captures: safe to show anyone.
        let store = store::Store::open(&paths.db_file.with_file_name("cairn-demo.db"))?;
        demo::seed(&store)?;
        paused.store(true, std::sync::atomic::Ordering::Relaxed);
        tracing::info!("demo mode: fictional data, capture off");
        store
    } else {
        store::Store::open(&paths.db_file)?
    };

    if !demo_mode {
        capture::Capturer::new(
            store.clone(),
            cfg.capture.clone(),
            cfg.privacy.clone(),
            paused.clone(),
        )
        .spawn();
    }

    let rt = tokio::runtime::Runtime::new()?;
    let llm: Arc<dyn llm::Llm> = match rt.block_on(llm::build(&cfg.llm)) {
        Ok(l) => l,
        Err(e) => {
            tracing::warn!("model provider unavailable ({e:#}); running capture-only");
            Arc::new(llm::NoLlm)
        }
    };
    tracing::info!("model: {}", llm.name());

    let assistant = Arc::new(assist::Assistant {
        store: store.clone(),
        llm,
        redactor: Arc::new(extract::Redactor::new(&cfg.privacy.redact_patterns)),
    });
    let state = server::AppState {
        store,
        assistant: assistant.clone(),
        paused: paused.clone(),
        port: cfg.port,
    };
    let addr = SocketAddr::from(([127, 0, 0, 1], cfg.port));
    let url = format!("http://127.0.0.1:{}", cfg.port);

    let listener = rt.block_on(tokio::net::TcpListener::bind(addr))?;
    rt.spawn(async move {
        if let Err(e) = axum::serve(listener, server::router(state)).await {
            tracing::error!("server stopped: {e}");
        }
    });
    tracing::info!("Cairn is up at {url}");

    let open_now = args.iter().any(|a| a == "--open");

    #[cfg(all(windows, feature = "tray"))]
    return run_tray(&rt, url, cfg.hotkeys.clone(), paused, assistant, open_now);

    #[cfg(not(all(windows, feature = "tray")))]
    return run_headless(&rt, &url, open_now);
}

#[cfg(all(windows, feature = "tray"))]
fn run_tray(
    rt: &tokio::runtime::Runtime,
    url: String,
    hotkeys: config::HotkeyConfig,
    paused: Arc<AtomicBool>,
    assistant: Arc<assist::Assistant>,
    open_now: bool,
) -> Result<()> {
    let _shell = shell::install(shell::ShellCtx {
        url: url.clone(),
        hotkeys,
        paused,
        assistant,
        rt: rt.handle().clone(),
    })?;
    if open_now {
        shell::open_ui(&url);
    }
    shell::run_message_loop();
    Ok(())
}

#[cfg(not(all(windows, feature = "tray")))]
fn run_headless(rt: &tokio::runtime::Runtime, url: &str, open_now: bool) -> Result<()> {
    if open_now {
        let _ = webbrowser::open(url);
    }
    rt.block_on(tokio::signal::ctrl_c())?;
    Ok(())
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

const HELP: &str = "cairn — always-on work companion

USAGE
  cairn                      run (tray + capture + UI on http://127.0.0.1:7878)
                             hotkeys ([hotkeys] in config): Ctrl+Alt+Space open, Ctrl+Alt+K stash clipboard
  cairn --open               run and open the UI
  cairn --demo --open        try it on two fictional days (separate db, no capture)
  cairn --paths              print config and database locations
  cairn --install-autostart  start at login (per-user)
  cairn hook install         add a post-commit hook to the current git repo
  cairn commit               send HEAD to Cairn (what the hook runs)
  cairn mcp                  MCP server over stdio for Claude Code:
                               claude mcp add cairn -- <path-to>/cairn.exe mcp";

/// Start Cairn at login (per-user Run key; no admin needed).
fn install_autostart() -> Result<()> {
    #[cfg(windows)]
    {
        let exe = std::env::current_exe()?;
        let status = std::process::Command::new("reg")
            .args([
                "add",
                r"HKCU\Software\Microsoft\Windows\CurrentVersion\Run",
                "/v",
                "Cairn",
                "/t",
                "REG_SZ",
                "/d",
                &format!("\"{}\"", exe.display()),
                "/f",
            ])
            .status()?;
        println!(
            "autostart {}",
            if status.success() {
                "installed"
            } else {
                "failed"
            }
        );
    }
    #[cfg(not(windows))]
    println!("autostart is Windows-only; use launchd/systemd elsewhere");
    Ok(())
}
