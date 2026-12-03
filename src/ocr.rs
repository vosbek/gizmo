//! On-device OCR of the foreground window, so the graph sees what is *in* a window, not just
//! its title. Runs in a short-lived child process (`gizmo ocr --hwnd N`) so the OCR engine's
//! memory goes back to the OS after each read; the background process only reads its stdout.
//! Windows OCR (`Windows.Media.Ocr`) is built into Windows 10/11: no model, no network.

use std::collections::{HashMap, HashSet, VecDeque};
use std::time::{Duration, Instant};

/// Don't OCR the same window (process + title) again within this long.
pub const COOLDOWN: Duration = Duration::from_secs(60);
/// Pages per app remembered for spotting toolbars, tabs and menus.
const CHROME_PAGES: usize = 8;
/// A line on this many *other* pages of the same app is that app's chrome, not content.
const CHROME_MIN_PAGES: usize = 2;
/// A child that takes longer than this is killed and the capture skipped.
pub const CHILD_TIMEOUT: Duration = Duration::from_secs(8);

/// Joins OCR lines into stored text: trimmed, blank lines dropped, capped at `max_chars`.
pub fn tidy(lines: &[String], max_chars: usize) -> String {
    let joined = lines
        .iter()
        .map(|l| l.trim())
        .filter(|l| !l.is_empty())
        .collect::<Vec<_>>()
        .join("\n");
    joined.chars().take(max_chars).collect()
}

/// Trims OCR lines and drops fragments with fewer than three letters or digits ("c", "00", "O").
pub fn clean(lines: &[String]) -> Vec<String> {
    lines
        .iter()
        .map(|l| l.trim())
        .filter(|l| l.chars().filter(|c| c.is_alphanumeric()).count() >= 3)
        .map(String::from)
        .collect()
}

/// Learns each app's chrome (browser tabs and bookmarks, menus, sidebars) from the lines its
/// different pages share, and strips it, so what's stored is the page itself.
#[derive(Default)]
pub struct Chrome {
    pages: HashMap<String, VecDeque<(String, HashSet<String>)>>,
}

impl Chrome {
    /// Returns `lines` minus those already seen on `CHROME_MIN_PAGES` other pages of `app`,
    /// then remembers this page.
    pub fn strip(&mut self, app: &str, page: &str, lines: &[String]) -> Vec<String> {
        let norm = |l: &str| l.trim().to_lowercase();
        let history = self.pages.entry(app.to_string()).or_default();
        let kept = lines
            .iter()
            .filter(|l| {
                let n = norm(l);
                history
                    .iter()
                    .filter(|(p, seen)| p != page && seen.contains(&n))
                    .count()
                    < CHROME_MIN_PAGES
            })
            .cloned()
            .collect();
        history.retain(|(p, _)| p != page);
        history.push_back((page.to_string(), lines.iter().map(|l| norm(l)).collect()));
        if history.len() > CHROME_PAGES {
            history.pop_front();
        }
        kept
    }
}

/// Remembers which windows were read recently so switching back and forth doesn't re-OCR.
#[derive(Default)]
pub struct Gate {
    seen: HashMap<String, Instant>,
}

impl Gate {
    /// True (and remembers `key`) if `key` wasn't read within `COOLDOWN` of `now`.
    pub fn allow(&mut self, key: &str, now: Instant) -> bool {
        self.seen.retain(|_, t| now.duration_since(*t) < COOLDOWN);
        if self.seen.contains_key(key) {
            return false;
        }
        self.seen.insert(key.to_string(), now);
        true
    }
}

/// Runs `gizmo ocr --hwnd <hwnd>` and returns its stdout, or None on any failure or timeout.
pub fn read_window_via_child(hwnd: isize) -> Option<String> {
    use std::io::Read;
    use std::process::{Command, Stdio};

    let exe = std::env::current_exe().ok()?;
    let mut cmd = Command::new(exe);
    cmd.args(["ocr", "--hwnd", &hwnd.to_string()])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    let mut child = cmd.spawn().ok()?;
    let mut stdout = child.stdout.take()?;
    // Read on a helper thread so a stuck child can't block us past the timeout.
    let reader = std::thread::spawn(move || {
        let mut s = String::new();
        let _ = stdout.read_to_string(&mut s);
        s
    });
    let start = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(status)) if status.success() => break,
            Ok(Some(_)) => return None,
            Ok(None) if start.elapsed() < CHILD_TIMEOUT => {
                std::thread::sleep(Duration::from_millis(20))
            }
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    }
    reader.join().ok().filter(|s| !s.trim().is_empty())
}

/// The foreground window handle, for passing to the child.
#[cfg(windows)]
pub fn foreground_hwnd() -> Option<isize> {
    let h = unsafe { windows::Win32::UI::WindowsAndMessaging::GetForegroundWindow() };
    (!h.is_invalid()).then_some(h.0 as isize)
}

#[cfg(not(windows))]
pub fn foreground_hwnd() -> Option<isize> {
    None
}

/// Child-process entry point: OCR one window and print its lines to stdout.
#[cfg(windows)]
pub fn run_child(hwnd: isize) -> anyhow::Result<()> {
    let lines = win::read_window(hwnd)?;
    for l in lines {
        println!("{l}");
    }
    Ok(())
}

#[cfg(not(windows))]
pub fn run_child(_hwnd: isize) -> anyhow::Result<()> {
    anyhow::bail!("OCR uses Windows.Media.Ocr and is Windows-only")
}

#[cfg(windows)]
mod win {
    use anyhow::{bail, Context, Result};
    use windows::Graphics::Imaging::{BitmapPixelFormat, SoftwareBitmap};
    use windows::Media::Ocr::OcrEngine;
    use windows::Security::Cryptography::CryptographicBuffer;
    use windows::Win32::Foundation::{HWND, RECT};
    use windows::Win32::Graphics::Gdi::{
        BitBlt, CreateCompatibleBitmap, CreateCompatibleDC, DeleteDC, DeleteObject, GetDC,
        GetDIBits, ReleaseDC, SelectObject, BITMAPINFO, BITMAPINFOHEADER, BI_RGB, DIB_RGB_COLORS,
        SRCCOPY,
    };
    use windows::Win32::UI::HiDpi::{
        SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        GetSystemMetrics, GetWindowRect, SM_CXVIRTUALSCREEN, SM_CYVIRTUALSCREEN, SM_XVIRTUALSCREEN,
        SM_YVIRTUALSCREEN,
    };

    pub fn read_window(hwnd: isize) -> Result<Vec<String>> {
        // Physical pixels, so text on scaled displays is captured at full resolution.
        unsafe {
            let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        }
        let (w, h, bgra) = grab(HWND(hwnd as *mut _))?;
        let engine = OcrEngine::TryCreateFromUserProfileLanguages()
            .context("no OCR language installed (Settings > Time & language > Language)")?;
        let max = OcrEngine::MaxImageDimension()? as i32;
        if w > max || h > max {
            bail!("window {w}x{h} exceeds OCR limit {max}");
        }
        let buf = CryptographicBuffer::CreateFromByteArray(&bgra)?;
        let bmp = SoftwareBitmap::CreateCopyFromBuffer(&buf, BitmapPixelFormat::Bgra8, w, h)?;
        let result = engine.RecognizeAsync(&bmp)?.join()?;
        let mut out = Vec::new();
        for line in result.Lines()? {
            out.push(line.Text()?.to_string());
        }
        Ok(out)
    }

    /// Copies the window's on-screen pixels (it is in front, so the screen shows it).
    /// Screen copies work for GPU-rendered windows (browsers, VS Code) where PrintWindow can be blank.
    fn grab(hwnd: HWND) -> Result<(i32, i32, Vec<u8>)> {
        unsafe {
            let mut r = RECT::default();
            GetWindowRect(hwnd, &mut r).context("window gone")?;
            let vx = GetSystemMetrics(SM_XVIRTUALSCREEN);
            let vy = GetSystemMetrics(SM_YVIRTUALSCREEN);
            let vw = GetSystemMetrics(SM_CXVIRTUALSCREEN);
            let vh = GetSystemMetrics(SM_CYVIRTUALSCREEN);
            let (x0, y0) = (r.left.max(vx), r.top.max(vy));
            let (x1, y1) = (r.right.min(vx + vw), r.bottom.min(vy + vh));
            let (w, h) = (x1 - x0, y1 - y0);
            if w < 32 || h < 32 {
                bail!("window too small or off-screen");
            }

            let screen = GetDC(None);
            let mem = CreateCompatibleDC(Some(screen));
            let bmp = CreateCompatibleBitmap(screen, w, h);
            let old = SelectObject(mem, bmp.into());
            let copied = BitBlt(mem, 0, 0, w, h, Some(screen), x0, y0, SRCCOPY);

            let mut info = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: w,
                    biHeight: -h, // top-down rows
                    biPlanes: 1,
                    biBitCount: 32,
                    biCompression: BI_RGB.0,
                    ..Default::default()
                },
                ..Default::default()
            };
            let mut px = vec![0u8; (w * h * 4) as usize];
            let rows = GetDIBits(
                mem,
                bmp,
                0,
                h as u32,
                Some(px.as_mut_ptr().cast()),
                &mut info,
                DIB_RGB_COLORS,
            );

            SelectObject(mem, old);
            let _ = DeleteObject(bmp.into());
            let _ = DeleteDC(mem);
            ReleaseDC(None, screen);

            copied.context("screen copy failed")?;
            if rows != h {
                bail!("read {rows} of {h} rows");
            }
            // GDI leaves alpha at 0; OCR doesn't care, but make it opaque for a valid Bgra8.
            for a in px.iter_mut().skip(3).step_by(4) {
                *a = 255;
            }
            Ok((w, h, px))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tidy_trims_drops_blank_lines_and_caps() {
        let lines = vec![
            "  CLAIM-482 failing  ".into(),
            "".into(),
            "   ".into(),
            "at Foo.java:88".into(),
        ];
        assert_eq!(tidy(&lines, 1000), "CLAIM-482 failing\nat Foo.java:88");
        assert_eq!(tidy(&lines, 5), "CLAIM");
        assert_eq!(tidy(&[], 10), "");
    }

    fn lines(s: &str) -> Vec<String> {
        s.lines().map(String::from).collect()
    }

    #[test]
    fn clean_drops_lines_with_under_three_letters_or_digits() {
        let got = clean(&lines(
            "c
00
 O 
Fix CLAIM-482
ok!
ab1",
        ));
        assert_eq!(got, vec!["Fix CLAIM-482".to_string(), "ab1".to_string()]);
    }

    #[test]
    fn chrome_lines_seen_on_two_other_pages_of_the_same_app_are_dropped() {
        let mut b = Chrome::default();
        let toolbar = "Claud.
QCon state
M Gmail";
        // First pages of an app: nothing to compare against yet, everything is kept.
        assert_eq!(
            b.strip(
                "firefox",
                "Page A",
                &lines(&format!(
                    "{toolbar}
alpha post"
                ))
            )
            .len(),
            4
        );
        assert_eq!(
            b.strip(
                "firefox",
                "Page B",
                &lines(&format!(
                    "{toolbar}
beta post"
                ))
            )
            .len(),
            4
        );
        // Third page: the toolbar has now been on two other pages, so only the content stays.
        assert_eq!(
            b.strip(
                "firefox",
                "Page C",
                &lines(&format!(
                    "{toolbar}
gamma post"
                ))
            ),
            vec!["gamma post".to_string()]
        );
        // Re-reading a page doesn't count as evidence against its own content.
        assert_eq!(
            b.strip(
                "firefox",
                "Page C",
                &lines(&format!(
                    "{toolbar}
gamma post"
                ))
            ),
            vec!["gamma post".to_string()]
        );
        // Other apps have their own history.
        assert_eq!(b.strip("code", "main.rs", &lines(toolbar)).len(), 3);
    }

    #[test]
    fn gate_skips_recent_windows_until_cooldown_passes() {
        let mut g = Gate::default();
        let t0 = Instant::now();
        assert!(g.allow("code.exe|main.rs - gizmo", t0));
        assert!(!g.allow("code.exe|main.rs - gizmo", t0 + Duration::from_secs(30)));
        assert!(g.allow("chrome.exe|PR #12", t0 + Duration::from_secs(30)));
        assert!(g.allow(
            "code.exe|main.rs - gizmo",
            t0 + COOLDOWN + Duration::from_secs(1)
        ));
    }
}
