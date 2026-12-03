//! Desktop shell: tray icon, global hotkeys, and a native Gizmo window.
//!
//! Two processes from one exe:
//!   gizmo.exe          background: tray, hotkeys, capture, index, API. Never starts a
//!                      browser engine, so it stays small.
//!   gizmo.exe window   the UI: a native window embedding the system web view (WebView2 on
//!                      Windows, via `wry`). Launched on demand; closing it ends the process,
//!                      so every byte the web engine used goes back to the OS.
//! If the web view can't start, Gizmo opens Edge in app mode instead.
//!
//!   Ctrl+Alt+Space  open Gizmo                          (configurable in [hotkeys])
//!   Ctrl+Alt+K      stash current clipboard as a pinned note

use anyhow::Result;
use global_hotkey::hotkey::HotKey;
use global_hotkey::{GlobalHotKeyEvent, GlobalHotKeyManager, HotKeyState};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use tao::dpi::LogicalSize;
use tao::event::{Event, StartCause, WindowEvent};
use tao::event_loop::{ControlFlow, EventLoopBuilder, EventLoopProxy, EventLoopWindowTarget};
use tao::window::{Window, WindowBuilder};
use tray_icon::menu::{CheckMenuItem, Menu, MenuEvent, MenuItem, PredefinedMenuItem};
use tray_icon::{TrayIcon, TrayIconBuilder};
use wry::{WebContext, WebView, WebViewBuilder};

use crate::assist::Assistant;

pub struct ShellCtx {
    pub url: String,
    pub hotkeys: crate::config::HotkeyConfig,
    pub paused: Arc<AtomicBool>,
    pub assistant: Arc<Assistant>,
    pub rt: tokio::runtime::Handle,
}

#[derive(Debug, Clone, Copy)]
enum Cmd {
    Open,
    Stash,
    TogglePause,
    Quit,
}

// Field order matters: the web view drops before its context and window.
struct OpenWindow {
    _webview: WebView,
    _context: Box<WebContext>,
    window: Window,
}

/// Runs forever on the main thread.
pub fn run(ctx: ShellCtx, open_now: bool) -> Result<()> {
    let event_loop = EventLoopBuilder::<Cmd>::with_user_event().build();
    let proxy = event_loop.create_proxy();
    let ctx = Arc::new(ctx);

    // Restart (Settings) quits through the loop, so the tray icon is removed on the way out.
    {
        let proxy = proxy.clone();
        let _ = crate::server::QUIT.set(Box::new(move || {
            let _ = proxy.send_event(Cmd::Quit);
        }));
    }
    // Hotkeys can register before the loop starts; their callbacks just post commands.
    let hotkeys = register_hotkeys(&ctx, proxy.clone());

    let mut tray: Option<TrayIcon> = None;
    let mut window: Option<std::process::Child> = None;

    event_loop.run(move |event, _, control_flow| {
        let _keep_alive = &hotkeys;
        *control_flow = ControlFlow::Wait;
        match event {
            Event::NewEvents(StartCause::Init) => {
                // Tray icons must be created once the loop is running.
                match build_tray(&ctx, proxy.clone()) {
                    Ok(t) => tray = Some(t),
                    Err(e) => tracing::warn!("tray unavailable: {e:#}"),
                }
                if open_now {
                    let _ = proxy.send_event(Cmd::Open);
                }
            }
            Event::UserEvent(Cmd::Open) => {
                // One window at a time: if it's still running, leave it (it raises itself).
                let alive = window
                    .as_mut()
                    .is_some_and(|c| matches!(c.try_wait(), Ok(None)));
                if !alive {
                    window = spawn_window(&ctx.url);
                }
            }
            Event::UserEvent(Cmd::Stash) => stash_clipboard(&ctx),
            Event::UserEvent(Cmd::TogglePause) => {
                let now = !ctx.paused.load(Ordering::Relaxed);
                ctx.paused.store(now, Ordering::Relaxed);
                if let Some(t) = &tray {
                    let _ = t.set_tooltip(Some(if now {
                        "Gizmo — paused"
                    } else {
                        "Gizmo — capturing"
                    }));
                }
            }
            Event::UserEvent(Cmd::Quit) => *control_flow = ControlFlow::Exit,
            Event::WindowEvent {
                event: WindowEvent::CloseRequested,
                ..
            } => {
                // Drop the web view and window: the browser engine's memory goes with them.
                window = None;
            }
            _ => {}
        }
    })
}

/// Start `gizmo window` as its own process. Falls back to the browser if that fails.
fn spawn_window(url: &str) -> Option<std::process::Child> {
    let exe = std::env::current_exe().ok()?;
    match std::process::Command::new(exe)
        .args(["window", "--url", url])
        .spawn()
    {
        Ok(child) => Some(child),
        Err(e) => {
            tracing::warn!("couldn't start the window process ({e}); using the browser");
            open_in_browser(url);
            None
        }
    }
}

/// `gizmo window`: host the UI in a native window until it's closed, then exit.
pub fn run_window(url: String, data_dir: std::path::PathBuf) -> Result<()> {
    let event_loop = EventLoopBuilder::<()>::with_user_event().build();
    let open = match open_window(&event_loop, &url, &data_dir) {
        Ok(w) => w,
        Err(e) => {
            tracing::warn!("native window failed ({e:#}); using the browser");
            open_in_browser(&url);
            return Ok(());
        }
    };
    open.window.set_focus();
    event_loop.run(move |event, _, control_flow| {
        // The window lives in this closure; the process exits with it when it's closed.
        let _window = &open;
        *control_flow = ControlFlow::Wait;
        match event {
            Event::WindowEvent {
                event: WindowEvent::CloseRequested,
                ..
            } => *control_flow = ControlFlow::Exit,
            // In the background, let WebView2 drop caches and trim its working set.
            #[cfg(windows)]
            Event::WindowEvent {
                event: WindowEvent::Focused(focused),
                ..
            } => {
                use wry::{MemoryUsageLevel, WebViewExtWindows};
                let level = if focused {
                    MemoryUsageLevel::Normal
                } else {
                    MemoryUsageLevel::Low
                };
                let _ = open._webview.set_memory_usage_level(level);
            }
            _ => {}
        }
    })
}

/// The browser engine is created here, on demand, and torn down when the window closes.
fn open_window(
    target: &EventLoopWindowTarget<()>,
    url: &str,
    data_dir: &std::path::Path,
) -> Result<OpenWindow> {
    let mut context = Box::new(WebContext::new(Some(data_dir.to_path_buf())));
    let window = WindowBuilder::new()
        .with_title("Gizmo")
        .with_inner_size(LogicalSize::new(1280.0, 860.0))
        .with_min_inner_size(LogicalSize::new(720.0, 520.0))
        .with_window_icon(Some(tao::window::Icon::from_rgba(icon_rgba(), ICON, ICON)?))
        .build(target)?;
    let builder = WebViewBuilder::new_with_web_context(&mut context)
        .with_url(url)
        .with_devtools(cfg!(debug_assertions));
    // A local, mostly-text UI doesn't need a GPU process or more than one renderer.
    // The first flag repeats wry's default (no mini menu, no SmartScreen on localhost).
    #[cfg(windows)]
    let builder = {
        use wry::WebViewBuilderExtWindows;
        builder.with_additional_browser_args(
            "--disable-features=msWebOOUI,msPdfOOUI,msSmartScreenProtection              --disable-gpu --renderer-process-limit=1 --disable-background-networking",
        )
    };

    #[cfg(target_os = "linux")]
    let webview = {
        use tao::platform::unix::WindowExtUnix;
        use wry::WebViewBuilderExtUnix;
        let vbox = window
            .default_vbox()
            .ok_or_else(|| anyhow::anyhow!("no gtk container"))?;
        builder.build_gtk(vbox)?
    };
    #[cfg(not(target_os = "linux"))]
    let webview = builder.build(&window)?;

    Ok(OpenWindow {
        _webview: webview,
        _context: context,
        window,
    })
}

fn register_hotkeys(
    ctx: &Arc<ShellCtx>,
    proxy: EventLoopProxy<Cmd>,
) -> Option<GlobalHotKeyManager> {
    let manager = match GlobalHotKeyManager::new() {
        Ok(m) => m,
        Err(e) => {
            tracing::warn!("global hotkeys unavailable: {e}");
            return None;
        }
    };
    // A hotkey another app already owns fails to register; Gizmo keeps running without it.
    let register = |spec: &str| -> Option<u32> {
        if spec.trim().is_empty() {
            return None;
        }
        match spec.parse::<HotKey>() {
            Ok(hk) => match manager.register(hk) {
                Ok(()) => Some(hk.id()),
                Err(e) => {
                    tracing::warn!("hotkey {spec} unavailable: {e}");
                    None
                }
            },
            Err(e) => {
                tracing::warn!("bad hotkey '{spec}': {e}");
                None
            }
        }
    };
    let (open_hk, stash_hk) = (
        register(&ctx.hotkeys.open),
        register(&ctx.hotkeys.stash_clipboard),
    );
    GlobalHotKeyEvent::set_event_handler(Some(move |e: GlobalHotKeyEvent| {
        if e.state != HotKeyState::Pressed {
            return;
        }
        if Some(e.id) == open_hk {
            let _ = proxy.send_event(Cmd::Open);
        } else if Some(e.id) == stash_hk {
            let _ = proxy.send_event(Cmd::Stash);
        }
    }));
    Some(manager)
}

fn build_tray(ctx: &Arc<ShellCtx>, proxy: EventLoopProxy<Cmd>) -> Result<TrayIcon> {
    let open = MenuItem::new(
        format!("Open Gizmo\t{}", pretty(&ctx.hotkeys.open)),
        true,
        None,
    );
    let stash = MenuItem::new(
        format!("Stash clipboard\t{}", pretty(&ctx.hotkeys.stash_clipboard)),
        true,
        None,
    );
    let pause = CheckMenuItem::new(
        "Pause capture",
        true,
        ctx.paused.load(Ordering::Relaxed),
        None,
    );
    let quit = MenuItem::new("Quit", true, None);
    let menu = Menu::new();
    menu.append_items(&[
        &open,
        &stash,
        &pause,
        &PredefinedMenuItem::separator(),
        &quit,
    ])?;

    let ids = (
        open.id().clone(),
        stash.id().clone(),
        pause.id().clone(),
        quit.id().clone(),
    );
    MenuEvent::set_event_handler(Some(Arc::new(move |e: MenuEvent| {
        let cmd = if e.id == ids.0 {
            Cmd::Open
        } else if e.id == ids.1 {
            Cmd::Stash
        } else if e.id == ids.2 {
            Cmd::TogglePause
        } else if e.id == ids.3 {
            Cmd::Quit
        } else {
            return;
        };
        let _ = proxy.send_event(cmd);
    })));

    Ok(TrayIconBuilder::new()
        .with_menu(Box::new(menu))
        .with_tooltip("Gizmo — capturing")
        .with_icon(tray_icon::Icon::from_rgba(icon_rgba(), ICON, ICON)?)
        .build()?)
}

/// Fallback when the native window can't start: Edge app mode, then the default browser.
pub fn open_in_browser(url: &str) {
    #[cfg(windows)]
    {
        let ok = std::process::Command::new("cmd")
            .args(["/C", "start", "", "msedge", &format!("--app={url}")])
            .spawn()
            .is_ok();
        if ok {
            return;
        }
    }
    let _ = webbrowser::open(url);
}

fn stash_clipboard(ctx: &Arc<ShellCtx>) {
    let text = arboard::Clipboard::new().and_then(|mut c| c.get_text());
    match text {
        Ok(t) if !t.trim().is_empty() => {
            let a = ctx.assistant.clone();
            ctx.rt.spawn(async move {
                match a.note(&t, true).await {
                    Ok(id) => tracing::info!("stashed clipboard as note #{id}"),
                    Err(e) => tracing::warn!("stash failed: {e:#}"),
                }
            });
        }
        _ => tracing::info!("clipboard empty or not text"),
    }
}

/// "ctrl+alt+KeyK" -> "Ctrl+Alt+K" for menus.
fn pretty(spec: &str) -> String {
    spec.split('+')
        .map(|t| {
            let t = t.trim();
            let t = t
                .strip_prefix("Key")
                .or_else(|| t.strip_prefix("Digit"))
                .unwrap_or(t);
            let mut c = t.chars();
            c.next()
                .map(|f| f.to_uppercase().collect::<String>() + c.as_str())
                .unwrap_or_default()
        })
        .collect::<Vec<_>>()
        .join("+")
}

const ICON: u32 = 32;

/// 32x32 icon drawn in code: the Gizmo mark, an eight-tooth gear with an open hub,
/// in Nationwide blue on transparent. 4x4 supersampled so the teeth stay crisp.
fn icon_rgba() -> Vec<u8> {
    const TEETH: f32 = 8.0;
    let inside = |x: f32, y: f32| {
        let (dx, dy) = (x - 16.0, y - 16.0);
        let r = (dx * dx + dy * dy).sqrt();
        if r < 4.8 {
            return false; // hub
        }
        if r <= 11.2 {
            return true; // body
        }
        // Where this angle falls within one tooth pitch: teeth span the middle of each pitch.
        let a = dy.atan2(dx) + std::f32::consts::FRAC_PI_2 + std::f32::consts::PI / TEETH * 0.5;
        let f = (a / std::f32::consts::TAU * TEETH).rem_euclid(1.0);
        r <= 15.0 && (0.1..=0.4).contains(&f)
    };
    let mut rgba = vec![0u8; (ICON * ICON * 4) as usize];
    for y in 0..ICON {
        for x in 0..ICON {
            let mut hits = 0u32;
            for sy in 0..4 {
                for sx in 0..4 {
                    let (fx, fy) = (
                        x as f32 + (sx as f32 + 0.5) / 4.0,
                        y as f32 + (sy as f32 + 0.5) / 4.0,
                    );
                    hits += u32::from(inside(fx, fy));
                }
            }
            if hits > 0 {
                let i = ((y * ICON + x) * 4) as usize;
                rgba[i..i + 4].copy_from_slice(&[0x1C, 0x57, 0xA5, (hits * 255 / 16) as u8]);
            }
        }
    }
    rgba
}
