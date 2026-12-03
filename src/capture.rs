//! Always-on capture loop: foreground window + clipboard + idle detection.
//! Runs on its own OS thread; cheap enough to leave on all day (one poll every ~1.5s).

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use crate::config::{CaptureConfig, PrivacyConfig};
use crate::extract::{self, Redactor};
use crate::ocr;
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
        let mut clips = ClipWatch::default();
        let ocr_jobs = self.cfg.ocr.then(|| {
            OcrWorker {
                store: self.store.clone(),
                redactor: Redactor::new(&self.privacy.redact_patterns),
                max_chars: self.cfg.ocr_max_chars,
            }
            .spawn()
        });
        tracing::info!("capture loop started (poll {:?})", poll);

        loop {
            std::thread::sleep(poll);

            let paused = self.paused.load(Ordering::Relaxed) || !self.cfg.enabled;
            let idle = idle_seconds() >= self.cfg.idle_after_secs;
            // Clipboard changes are consumed but not recorded while this is true.
            let mut blocked = paused || idle;
            if blocked {
                if let Some(f) = focus.take() {
                    self.flush(&f);
                }
                candidate = None;
            } else {
                match active_win_pos_rs::get_active_window() {
                    // Lock screen, UAC or credential prompt: record nothing.
                    Err(_) => blocked = true,
                    Ok(win) => {
                        let process = win
                            .process_path
                            .file_name()
                            .map(|s| s.to_string_lossy().to_string())
                            .unwrap_or_else(|| win.app_name.clone());
                        let title = win.title.clone();
                        if is_excluded(&self.privacy, &process, &title) {
                            blocked = true;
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
                                    if let (Some(tx), Some(hwnd)) =
                                        (&ocr_jobs, ocr::foreground_hwnd())
                                    {
                                        // Full queue: skip this read rather than stall capture.
                                        let _ = tx.try_send(OcrJob {
                                            event_id: nf.event_id,
                                            key: format!("{}|{}", nf.process, nf.title),
                                            app: nf.process.clone(),
                                            title: nf.title.clone(),
                                            node_ids: nf.node_ids.clone(),
                                            hwnd,
                                        });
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
                }
            }

            // ---- clipboard ----
            if !self.cfg.clipboard {
                continue;
            }
            if let Some(cb) = clipboard.as_mut() {
                if let Ok(text) = cb.get_text() {
                    if clips.observe(&text, blocked || clipboard_marked_private()) {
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
        let mut ents = extract::from_window(process, &title);
        // In a repo's window, the checked-out branch says which workstream this is.
        if let Some(repo) = ents
            .iter()
            .find(|e| e.kind == "repo")
            .map(|e| e.label.clone())
        {
            ents.extend(crate::threads::branch_of_repo_named(&self.store, &repo));
        }
        let node_ids = self.store.link_event(id, &ents, 0.0)?;
        let _ = crate::threads::assign(&self.store, id, true);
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
        let _ = crate::threads::assign(&self.store, id, true);
        // Tie the snippet to whatever you were working in when you copied it.
        if let Some(f) = focus {
            self.store.attach_nodes(id, &f.node_ids)?;
            self.store.link_nodes(&f.node_ids, &ids, "mentions", 0.5)?;
        }
        Ok(())
    }
}

/// Apps and window titles that are never recorded or read (password managers, private windows, Gizmo).
fn is_excluded(privacy: &PrivacyConfig, process: &str, title: &str) -> bool {
    let p = process.to_lowercase();
    let t = title.to_lowercase();
    privacy
        .exclude_apps
        .iter()
        .any(|a| a.eq_ignore_ascii_case(&p))
        || privacy
            .exclude_title_contains
            .iter()
            .any(|s| t.contains(&s.to_lowercase()))
        || p.contains("gizmo") // don't capture ourselves
}

/// Decides which clipboard changes to record. Every change is consumed, so text copied while
/// recording is blocked (paused, password manager in front) is never recorded later.
#[derive(Default)]
struct ClipWatch {
    last: Option<u64>,
}

impl ClipWatch {
    /// True if `text` is a new copy that should be recorded.
    fn observe(&mut self, text: &str, blocked: bool) -> bool {
        let h = hash(text);
        let first = self.last.is_none();
        if self.last == Some(h) {
            return false;
        }
        self.last = Some(h);
        // The clipboard at startup predates this session: don't record it.
        !first && !blocked
    }
}

/// Password managers mark copies with these formats to ask clipboard monitors to skip them.
#[cfg(windows)]
fn clipboard_marked_private() -> bool {
    use windows_sys::Win32::System::DataExchange::{
        IsClipboardFormatAvailable, RegisterClipboardFormatW,
    };
    [
        "ExcludeClipboardContentFromMonitorProcessing",
        "Clipboard Viewer Ignore",
    ]
    .iter()
    .any(|name| {
        let wide: Vec<u16> = name.encode_utf16().chain(std::iter::once(0)).collect();
        unsafe {
            let f = RegisterClipboardFormatW(wide.as_ptr());
            f != 0 && IsClipboardFormatAvailable(f) != 0
        }
    })
}

#[cfg(not(windows))]
fn clipboard_marked_private() -> bool {
    false
}

/// A screen read: the window that just took focus, and the focus event to attach its text to.
struct OcrJob {
    event_id: i64,
    key: String,
    app: String,
    title: String,
    node_ids: Vec<i64>,
    hwnd: isize,
}

/// Reads screens on its own thread, so a slow OCR child never stalls focus or clipboard capture.
struct OcrWorker {
    store: Store,
    redactor: Redactor,
    max_chars: usize,
}

impl OcrWorker {
    fn spawn(self) -> std::sync::mpsc::SyncSender<OcrJob> {
        let (tx, rx) = std::sync::mpsc::sync_channel::<OcrJob>(4);
        std::thread::Builder::new()
            .name("gizmo-ocr".into())
            .spawn(move || {
                let mut gate = ocr::Gate::default();
                let mut chrome = ocr::Chrome::default();
                for job in rx {
                    self.read(job, &mut gate, &mut chrome);
                }
            })
            .expect("spawn ocr thread");
        tx
    }

    fn read(&self, job: OcrJob, gate: &mut ocr::Gate, chrome: &mut ocr::Chrome) {
        if !gate.allow(&job.key, Instant::now()) {
            return;
        }
        let before = ocr::foreground_hwnd();
        let raw = ocr::read_window_via_child(job.hwnd);
        // The read copies the screen, so it's only this window's text if it stayed in front.
        if !same_window(job.hwnd, before, ocr::foreground_hwnd()) {
            return;
        }
        let Some(raw) = raw else { return };
        // Redact before capping, so a cut can't leave half a secret the patterns no longer match.
        let lines: Vec<String> = self
            .redactor
            .apply(&raw)
            .lines()
            .map(String::from)
            .collect();
        let lines = chrome.strip(&job.app, &job.title, &ocr::clean(&lines));
        let text = ocr::tidy(&lines, self.max_chars);
        if text.is_empty() {
            return;
        }
        if let Err(e) = self.store.set_event_text(job.event_id, &text) {
            tracing::warn!("ocr text save failed: {e:#}");
            return;
        }
        let mut ents = extract::from_screen(&text);
        ents.extend(crate::assist::code_symbols(&self.store, &text));
        if let Ok(ids) = self.store.link_event(job.event_id, &ents, 0.25) {
            let _ = self.store.link_nodes(&job.node_ids, &ids, "mentions", 0.25);
        }
        // Screen text can join this window to a thread, never start one (a Jira board isn't a workstream).
        let _ = crate::threads::assign(&self.store, job.event_id, false);
    }
}

/// True if `expected` was in front both before and after the read.
fn same_window(expected: isize, before: Option<isize>, after: Option<isize>) -> bool {
    before == Some(expected) && after == Some(expected)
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn private_windows_password_managers_and_gizmo_are_excluded() {
        let p = PrivacyConfig::default();
        assert!(is_excluded(
            &p,
            "firefox.exe",
            "Reddit — Mozilla Firefox Private Browsing"
        ));
        assert!(is_excluded(
            &p,
            "msedge.exe",
            "New tab - [InPrivate] - Microsoft Edge"
        ));
        assert!(is_excluded(&p, "KeePassXC.exe", "Passwords.kdbx"));
        assert!(is_excluded(&p, "gizmo.exe", "Gizmo"));
        assert!(!is_excluded(&p, "firefox.exe", "Reddit — Mozilla Firefox"));
    }

    #[test]
    fn clipboard_copies_made_while_blocked_are_never_recorded_later() {
        let mut w = ClipWatch::default();
        // Whatever was on the clipboard before Gizmo started isn't recorded.
        assert!(!w.observe("copied yesterday", false));
        assert!(w.observe("stack trace", false));
        assert!(!w.observe("stack trace", false), "same text twice");
        // Copied in a password manager (or while paused): consumed, not recorded...
        assert!(!w.observe("hunter2", true));
        // ...and still not recorded once you switch to a normal window.
        assert!(!w.observe("hunter2", false));
        assert!(w.observe("next copy", false));
    }

    #[test]
    fn ocr_only_keeps_a_read_if_the_same_window_stayed_in_front() {
        assert!(same_window(7, Some(7), Some(7)));
        assert!(
            !same_window(7, Some(8), Some(7)),
            "switched before the read"
        );
        assert!(
            !same_window(7, Some(7), Some(8)),
            "switched during the read"
        );
        assert!(!same_window(7, None, Some(7)), "lock screen");
    }
}
