//! Start at login: the per-user Run key (no admin rights needed).

const KEY: &str = r"HKCU\Software\Microsoft\Windows\CurrentVersion\Run";

#[cfg(windows)]
fn reg(args: &[&str]) -> bool {
    use std::os::windows::process::CommandExt;
    std::process::Command::new("reg")
        .args(args)
        .creation_flags(0x0800_0000) // CREATE_NO_WINDOW
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .map(|s| s.success())
        .unwrap_or(false)
}

pub fn is_on() -> bool {
    #[cfg(windows)]
    {
        reg(&["query", KEY, "/v", "Gizmo"])
    }
    #[cfg(not(windows))]
    {
        false
    }
}

pub fn set(on: bool) -> anyhow::Result<()> {
    #[cfg(windows)]
    {
        let exe = std::env::current_exe()?;
        let ok = if on {
            let cmd = format!("\"{}\"", exe.display());
            reg(&["add", KEY, "/v", "Gizmo", "/t", "REG_SZ", "/d", &cmd, "/f"])
        } else {
            !is_on() || reg(&["delete", KEY, "/v", "Gizmo", "/f"])
        };
        anyhow::ensure!(ok, "couldn't change the Run key");
        Ok(())
    }
    #[cfg(not(windows))]
    {
        let _ = (on, KEY);
        anyhow::bail!("start at login is Windows-only")
    }
}
