//! Always-on capture loop: foreground window + clipboard + idle detection.
//! Runs on its own OS thread; cheap enough to leave on all day (one poll every ~1.5s).

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use crate::config::{CaptureConfig, PrivacyConfig};
use crate::extract::{self, Redactor};
use crate::store::Store;

/// Persist accumulated focus time at least this often.
const FLUSH_EVERY: Duration = Duration::from_secs(15);

struct Focus {
    process: String,
    title: String,
    event_id: i64,
    node_ids: Vec<i64>,
    pending_ms: i64,
    last_flush: Instant,
}

pub struct Capturer {
    store: Store,
    cfg: CaptureConfig,
    privacy: PrivacyConfig,
    redactor: Redactor,
    paused: Arc<AtomicBool>,
}

impl Capturer {
    pub fn new(
        store: Store,
        cfg: CaptureConfig,
        privacy: PrivacyConfig,
        paused: Arc<AtomicBool>,
    ) -> Self {
        let redactor = Redactor::new(&privacy.redact_patterns);
        Self {
            store,
            cfg,
            privacy,
            redactor,
            paused,
        }
    }

    pub fn spawn(self) -> std::thread::JoinHandle<()> {
        std::thread::Builder::new()
            .name("gizmo-capture".into())
            .spawn(move || self.run())
            .expect("spawn capture thread")
    }

    fn run(self) {
        let poll = Duration::from_millis(self.cfg.poll_ms.max(250));
        let mut focus: Option<Focus> = None;
        let mut candidate: Option<(String, String)> = None;
        let mut clipboard = arboard::Clipboard::new().ok();
        let mut last_clip_hash: u64 = 0;
        tracing::info!("capture loop started (poll {:?})", poll);

        loop {
            std::thread::sleep(poll);

            let paused = self.paused.load(Ordering::Relaxed) || !self.cfg.enabled;
            let idle = idle_seconds() >= self.cfg.idle_after_secs;
            if paused || idle {
                if let Some(f) = focus.take() {
                    self.flush(&f);
                }
                candidate = None;
                continue;
            }

            // ---- foreground window ----
            // Err: lock screen, UAC prompt, etc.
            if let Ok(win) = active_win_pos_rs::get_active_window() {
                let process = win
                    .process_path
                    .file_name()
                    .map(|s| s.to_string_lossy().to_string())
                    .unwrap_or_else(|| win.app_name.clone());
                let title = win.title.clone();

                if self.is_excluded(&process, &title) {
                    if let Some(f) = focus.take() {
                        self.flush(&f);
                    }
                    candidate = None;
                } else if let Some(f) = focus
                    .as_mut()
                    .filter(|f| f.process == process && f.title == title)
                {
                    f.pending_ms += poll.as_millis() as i64;
                    if f.last_flush.elapsed() >= FLUSH_EVERY {
                        self.flush(f);
                        f.pending_ms = 0;
                        f.last_flush = Instant::now();
                    }
                } else if candidate.as_ref() == Some(&(process.clone(), title.clone())) {
                    // Stable for two polls: commit as a new focus span (filters alt-tab flicker).
                    let prev = focus.take();
                    if let Some(p) = &prev {
                        self.flush(p);
                    }
                    match self.open_focus(&process, &title, poll) {
                        Ok(nf) => {
                            if let Some(p) = prev {
                                let _ = self.store.link_sequence(&p.node_ids, &nf.node_ids);
                            }
                            focus = Some(nf);
                        }
                        Err(e) => tracing::warn!("focus insert failed: {e:#}"),
                    }
                    candidate = None;
                } else {
                    candidate = Some((process, title));
                }
            }

            // ---- clipboard ----
            if !self.cfg.clipboard {
                continue;
            }
            if let Some(cb) = clipboard.as_mut() {
                if let Ok(text) = cb.get_text() {
                    let h = hash(&text);
                    if h != last_clip_hash {
                        last_clip_hash = h;
                        if let Err(e) = self.record_clip(&text, focus.as_ref()) {
                            tracing::warn!("clipboard record failed: {e:#}");
                        }
                    }
                }
            } else {
                clipboard = arboard::Clipboard::new().ok();
            }
        }
    }

    fn open_focus(&self, process: &str, title: &str, poll: Duration) -> anyhow::Result<Focus> {
        let title = self.redactor.apply(title);
        let app = extract::friendly_app(process);
        let id = self
            .store
            .insert_event("focus", &app, &title, "", 2 * poll.as_millis() as i64)?;
        let ents = extract::from_window(process, &title);
        let node_ids = self.store.link_event(id, &ents, 0.0)?;
        Ok(Focus {
            process: process.to_string(),
            title,
            event_id: id,
            node_ids,
            pending_ms: 0,
            last_flush: Instant::now(),
        })
    }

    fn flush(&self, f: &Focus) {
        if f.pending_ms <= 0 {
            return;
        }
        let _ = self.store.extend_duration(f.event_id, f.pending_ms);
        // Node weight = minutes of attention.
        let _ = self
            .store
            .add_node_weight(&f.node_ids, f.pending_ms as f64 / 60_000.0);
    }

    fn record_clip(&self, text: &str, focus: Option<&Focus>) -> anyhow::Result<()> {
        let trimmed = text.trim();
        if trimmed.is_empty() || trimmed.chars().count() > self.cfg.clipboard_max_chars {
            return Ok(());
        }
        let text = self.redactor.apply(trimmed);
        let (app, src) = focus
            .map(|f| (extract::friendly_app(&f.process), f.title.clone()))
            .unwrap_or_default();
        let title = format!(
            "{} from {}",
            extract::classify(&text),
            if src.is_empty() { "?" } else { &src }
        );
        let id = self
            .store
            .insert_event("clipboard", &app, &title, &text, 0)?;
        let mut ents = extract::from_text(&text);
        ents.extend(crate::assist::code_symbols(&self.store, &text));
        let ids = self.store.link_event(id, &ents, 0.5)?;
        // Tie the snippet to whatever you were working in when you copied it.
        if let Some(f) = focus {
            self.store.attach_nodes(id, &f.node_ids)?;
            self.store.link_nodes(&f.node_ids, &ids, "mentions", 0.5)?;
        }
        Ok(())
    }

    fn is_excluded(&self, process: &str, title: &str) -> bool {
        let p = process.to_lowercase();
        let t = title.to_lowercase();
        self.privacy
            .exclude_apps
            .iter()
            .any(|a| a.eq_ignore_ascii_case(&p))
            || self
                .privacy
                .exclude_title_contains
                .iter()
                .any(|s| t.contains(&s.to_lowercase()))
            || p.contains("gizmo") // don't capture ourselves
    }
}

fn hash(s: &str) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    s.hash(&mut h);
    h.finish()
}

/// Seconds since last keyboard/mouse input.
#[cfg(windows)]
pub fn idle_seconds() -> u64 {
    use windows_sys::Win32::System::SystemInformation::GetTickCount;
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{GetLastInputInfo, LASTINPUTINFO};
    unsafe {
        let mut lii = LASTINPUTINFO {
            cbSize: std::mem::size_of::<LASTINPUTINFO>() as u32,
            dwTime: 0,
        };
        if GetLastInputInfo(&mut lii) == 0 {
            return 0;
        }
        (GetTickCount().wrapping_sub(lii.dwTime) / 1000) as u64
    }
}

#[cfg(not(windows))]
pub fn idle_seconds() -> u64 {
    0
}
