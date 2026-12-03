//! The background process's log: `<data>\logs\gizmo.log`, rolled to `gizmo.1.log` past a size
//! cap, so a user with a problem has something to send. Release builds have no console.

use std::fs::{File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};

pub const MAX_BYTES: u64 = 2 * 1024 * 1024;

pub struct Rolling {
    path: PathBuf,
    file: File,
    written: u64,
    max: u64,
}

impl Rolling {
    pub fn open(dir: &Path, max: u64) -> io::Result<Self> {
        std::fs::create_dir_all(dir)?;
        let path = dir.join("gizmo.log");
        let file = OpenOptions::new().create(true).append(true).open(&path)?;
        let written = file.metadata()?.len();
        Ok(Self {
            path,
            file,
            written,
            max,
        })
    }

    fn roll(&mut self) -> io::Result<()> {
        let old = self.path.with_file_name("gizmo.1.log");
        let _ = std::fs::remove_file(&old);
        std::fs::rename(&self.path, &old)?;
        self.file = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&self.path)?;
        self.written = 0;
        Ok(())
    }
}

impl Write for Rolling {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        if self.written + buf.len() as u64 > self.max && self.written > 0 {
            self.roll()?;
        }
        let n = self.file.write(buf)?;
        self.written += n as u64;
        Ok(n)
    }
    fn flush(&mut self) -> io::Result<()> {
        self.file.flush()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rolls_past_the_cap_and_keeps_one_old_file() {
        let tmp = tempfile::tempdir().unwrap();
        let mut log = Rolling::open(tmp.path(), 100).unwrap();
        for i in 0..30 {
            writeln!(log, "line {i:02} ........").unwrap();
        }
        let cur = std::fs::read_to_string(tmp.path().join("gizmo.log")).unwrap();
        let old = std::fs::read_to_string(tmp.path().join("gizmo.1.log")).unwrap();
        assert!(cur.len() <= 100 && old.len() <= 100);
        assert!(cur.contains("line 29"));
        assert!(!tmp.path().join("gizmo.2.log").exists());
        // Reopening appends.
        let mut again = Rolling::open(tmp.path(), 100).unwrap();
        assert_eq!(again.written, cur.len() as u64);
        writeln!(again, "x").unwrap();
    }
}
