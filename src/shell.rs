//! Tray icon + global hotkeys. On Windows this owns the main thread's message loop.
//!   Ctrl+Alt+Space  open Cairn                          (configurable in [hotkeys])
//!   Ctrl+Alt+K      stash current clipboard as a pinned note

// Only wired up on Windows; still compiled elsewhere so it gets type-checked.
#![cfg_attr(not(windows), allow(dead_code))]

use anyhow::Result;
use global_hotkey::hotkey::HotKey;
use global_hotkey::{GlobalHotKeyEvent, GlobalHotKeyManager, HotKeyState};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use tray_icon::menu::{CheckMenuItem, Menu, MenuEvent, MenuItem, PredefinedMenuItem};
use tray_icon::{Icon, TrayIcon, TrayIconBuilder};

use crate::assist::Assistant;

pub struct ShellCtx {
    pub url: String,
    pub hotkeys: crate::config::HotkeyConfig,
    pub paused: Arc<AtomicBool>,
    pub assistant: Arc<Assistant>,
    pub rt: tokio::runtime::Handle,
}

/// Things that must stay alive for the tray/hotkeys to keep working.
pub struct Shell {
    _tray: TrayIcon,
    _hotkeys: GlobalHotKeyManager,
}

pub fn install(ctx: ShellCtx) -> Result<Shell> {
    let ctx = Arc::new(ctx);

    // ---- tray ----
    let open = MenuItem::new(
        format!("Open Cairn\t{}", pretty(&ctx.hotkeys.open)),
        true,
        None,
    );
    let stash = MenuItem::new(
        format!("Stash clipboard\t{}", pretty(&ctx.hotkeys.stash_clipboard)),
        true,
        None,
    );
    let pause = CheckMenuItem::new("Pause capture", true, false, None);
    let quit = MenuItem::new("Quit", true, None);
    let menu = Menu::new();
    menu.append_items(&[
        &open,
        &stash,
        &pause,
        &PredefinedMenuItem::separator(),
        &quit,
    ])?;

    let tray = TrayIconBuilder::new()
        .with_menu(Box::new(menu))
        .with_tooltip("Cairn — capturing")
        .with_icon(icon()?)
        .build()?;

    let (open_id, stash_id, pause_id, quit_id) = (
        open.id().clone(),
        stash.id().clone(),
        pause.id().clone(),
        quit.id().clone(),
    );
    {
        let ctx = ctx.clone();
        MenuEvent::set_event_handler(Some(move |e: MenuEvent| {
            if e.id == open_id {
                open_ui(&ctx.url);
            } else if e.id == stash_id {
                stash_clipboard(&ctx);
            } else if e.id == pause_id {
                let now = !ctx.paused.load(Ordering::Relaxed);
                ctx.paused.store(now, Ordering::Relaxed);
                tracing::info!("capture {}", if now { "paused" } else { "resumed" });
            } else if e.id == quit_id {
                std::process::exit(0);
            }
        }));
    }

    // ---- hotkeys ----
    let hotkeys = GlobalHotKeyManager::new()?;
    // A hotkey another app already owns fails to register; Cairn keeps running without it.
    let register = |spec: &str| -> Option<u32> {
        if spec.trim().is_empty() {
            return None;
        }
        match spec.parse::<HotKey>() {
            Ok(hk) => match hotkeys.register(hk) {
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
            open_ui(&ctx.url);
        } else if Some(e.id) == stash_hk {
            stash_clipboard(&ctx);
        }
    }));

    Ok(Shell {
        _tray: tray,
        _hotkeys: hotkeys,
    })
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

/// Pump Win32 messages forever (tray + hotkey callbacks are dispatched from here).
#[cfg(windows)]
pub fn run_message_loop() {
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        DispatchMessageW, GetMessageW, TranslateMessage, MSG,
    };
    unsafe {
        let mut msg: MSG = std::mem::zeroed();
        while GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0) > 0 {
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
}

/// Edge in `--app` mode gives a chromeless desktop window with no extra runtime to ship.
pub fn open_ui(url: &str) {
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

/// 32x32 icon drawn in code: three stacked stones (a cairn) in blue on transparent.
fn icon() -> Result<Icon> {
    const N: u32 = 32;
    let mut rgba = vec![0u8; (N * N * 4) as usize];
    let stones = [
        (16.0, 25.0, 12.0, 5.0),
        (16.0, 16.0, 9.0, 4.2),
        (16.0, 8.5, 6.0, 3.6),
    ];
    for y in 0..N {
        for x in 0..N {
            let (fx, fy) = (x as f32 + 0.5, y as f32 + 0.5);
            if stones
                .iter()
                .any(|&(cx, cy, rx, ry)| ((fx - cx) / rx).powi(2) + ((fy - cy) / ry).powi(2) <= 1.0)
            {
                let i = ((y * N + x) * 4) as usize;
                rgba[i..i + 4].copy_from_slice(&[0x1C, 0x57, 0xA5, 0xFF]);
            }
        }
    }
    Ok(Icon::from_rgba(rgba, N, N)?)
}
