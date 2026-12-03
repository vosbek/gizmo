//! The code index: repos you work in, their files, symbols, calls, and git co-change.
//!
//! Repos are discovered, not configured: a Claude Code / Copilot hook reports its cwd,
//! a commit hook reports its root, or you add one in the UI. Each pass is incremental
//! (mtime + size), respects .gitignore, and never holds the database lock while walking.

use anyhow::{Context, Result};
use rusqlite::{params, Connection, OptionalExtension};
use serde::Serialize;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

use super::parse::{self, Lang};
use crate::store::{now_ms, Store};

pub const SCHEMA: &str = r#"
CREATE TABLE IF NOT EXISTS repos (
  id            INTEGER PRIMARY KEY,
  root          TEXT NOT NULL UNIQUE,      -- absolute path, forward slashes
  name          TEXT NOT NULL,
  added         INTEGER NOT NULL,
  last_indexed  INTEGER NOT NULL DEFAULT 0,
  last_mined    INTEGER NOT NULL DEFAULT 0,
  files         INTEGER NOT NULL DEFAULT 0,
  symbols       INTEGER NOT NULL DEFAULT 0,
  status        TEXT NOT NULL DEFAULT 'queued'
);
CREATE TABLE IF NOT EXISTS code_files (
  id      INTEGER PRIMARY KEY,
  repo_id INTEGER NOT NULL REFERENCES repos(id) ON DELETE CASCADE,
  path    TEXT NOT NULL,                     -- relative, forward slashes
  name    TEXT NOT NULL,                     -- lowercase file name, for joins
  lang    TEXT NOT NULL,
  mtime   INTEGER NOT NULL,
  size    INTEGER NOT NULL,
  UNIQUE(repo_id, path)
);
CREATE INDEX IF NOT EXISTS code_files_name ON code_files(name);
CREATE TABLE IF NOT EXISTS symbols (
  id         INTEGER PRIMARY KEY,
  file_id    INTEGER NOT NULL REFERENCES code_files(id) ON DELETE CASCADE,
  name       TEXT NOT NULL,
  qualified  TEXT NOT NULL,
  kind       TEXT NOT NULL,
  start_line INTEGER NOT NULL,
  end_line   INTEGER NOT NULL,
  signature  TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS symbols_name ON symbols(name);
CREATE INDEX IF NOT EXISTS symbols_file ON symbols(file_id);
CREATE TABLE IF NOT EXISTS calls (
  file_id     INTEGER NOT NULL REFERENCES code_files(id) ON DELETE CASCADE,
  from_symbol INTEGER REFERENCES symbols(id) ON DELETE CASCADE,
  name        TEXT NOT NULL,
  line        INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS calls_from ON calls(from_symbol);
CREATE INDEX IF NOT EXISTS calls_name ON calls(name);
CREATE TABLE IF NOT EXISTS cochange (
  repo_id INTEGER NOT NULL REFERENCES repos(id) ON DELETE CASCADE,
  a       TEXT NOT NULL,
  b       TEXT NOT NULL,
  n       INTEGER NOT NULL,
  PRIMARY KEY (repo_id, a, b)
);
"#;

const MAX_FILE_BYTES: u64 = 400_000;
const MAX_FILES_PER_REPO: usize = 40_000;

#[derive(Debug, Clone, Serialize)]
pub struct Repo {
    pub id: i64,
    pub root: String,
    pub name: String,
    pub last_indexed: i64,
    pub files: i64,
    pub symbols: i64,
    pub status: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct Symbol {
    pub id: i64,
    pub repo_id: i64,
    pub repo_root: String,
    pub path: String,
    pub name: String,
    pub qualified: String,
    pub kind: String,
    pub start_line: i64,
    pub end_line: i64,
    pub signature: String,
}

pub fn norm(p: &Path) -> String {
    let s = p.to_string_lossy().replace('\\', "/");
    // `canonicalize` on Windows returns verbatim paths (\\?\C:\...); agents report plain ones.
    let s = s.strip_prefix("//?/").unwrap_or(&s);
    s.trim_end_matches('/').to_string()
}

/// Walk up from `dir` to the enclosing git repo root.
pub fn git_root(dir: &Path) -> Option<PathBuf> {
    let mut cur = Some(dir);
    while let Some(d) = cur {
        let dot_git = d.join(".git");
        // A .git file (worktree, submodule) or a .git dir git would accept (it has HEAD).
        if dot_git.is_file() || dot_git.join("HEAD").is_file() {
            return Some(d.to_path_buf());
        }
        cur = d.parent();
    }
    None
}

/// The system temp folder itself: never a repo worth indexing, whatever is in it.
pub fn is_temp_root(root: &Path) -> bool {
    let canon = |p: &Path| {
        std::fs::canonicalize(p)
            .map(|p| norm(&p).to_lowercase())
            .ok()
    };
    canon(root).is_some() && canon(root) == canon(&std::env::temp_dir())
}

/// Register a repo (idempotent). Returns its id. Accepts any path inside the repo.
pub fn register(store: &Store, path: &Path) -> Result<Option<i64>> {
    let Some(root) = git_root(path).filter(|r| !is_temp_root(r)) else {
        return Ok(None);
    };
    let root_s = norm(&root);
    let name = root
        .file_name()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_else(|| root_s.clone());
    store.with_conn(|c| {
        c.execute(
            "INSERT OR IGNORE INTO repos(root, name, added) VALUES (?1, ?2, ?3)",
            params![root_s, name, now_ms()],
        )?;
        Ok(Some(c.query_row(
            "SELECT id FROM repos WHERE root = ?1",
            params![root_s],
            |r| r.get(0),
        )?))
    })
}

pub fn repos(store: &Store) -> Result<Vec<Repo>> {
    store.with_conn(|c| {
        let mut st = c.prepare(
            "SELECT id, root, name, last_indexed, files, symbols, status FROM repos ORDER BY last_indexed DESC",
        )?;
        let rows = st.query_map([], |r| {
            Ok(Repo {
                id: r.get(0)?,
                root: r.get(1)?,
                name: r.get(2)?,
                last_indexed: r.get(3)?,
                files: r.get(4)?,
                symbols: r.get(5)?,
                status: r.get(6)?,
            })
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    })
}

pub fn remove_repo(store: &Store, id: i64) -> Result<()> {
    store.with_conn(|c| {
        Ok(c.execute("DELETE FROM repos WHERE id = ?1", params![id])
            .map(|_| ())?)
    })
}

/// The registered repo containing `path`, if any.
pub fn repo_for_path(store: &Store, path: &Path) -> Result<Option<Repo>> {
    let p = norm(path).to_lowercase();
    Ok(repos(store)?
        .into_iter()
        .filter(|r| p.starts_with(&r.root.to_lowercase()))
        .max_by_key(|r| r.root.len()))
}

/// One incremental pass over a repo. Parsing happens outside the DB lock.
pub fn index_repo(store: &Store, repo: &Repo) -> Result<(usize, usize)> {
    let root = PathBuf::from(&repo.root);
    if !root.exists() {
        store.with_conn(|c| {
            c.execute(
                "UPDATE repos SET status = 'missing' WHERE id = ?1",
                params![repo.id],
            )?;
            Ok(())
        })?;
        return Ok((0, 0));
    }
    set_status(store, repo.id, "indexing")?;

    let known: HashMap<String, (i64, i64, i64)> = store.with_conn(|c| {
        let mut st =
            c.prepare("SELECT path, id, mtime, size FROM code_files WHERE repo_id = ?1")?;
        let rows = st.query_map(params![repo.id], |r| {
            Ok((r.get::<_, String>(0)?, (r.get(1)?, r.get(2)?, r.get(3)?)))
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    })?;

    let mut seen = std::collections::HashSet::new();
    let mut changed = 0usize;
    let walker = ignore::WalkBuilder::new(&root)
        .hidden(true)
        .git_ignore(true)
        .git_exclude(true)
        .build();
    for entry in walker.flatten().take(MAX_FILES_PER_REPO * 4) {
        if !entry.file_type().map(|t| t.is_file()).unwrap_or(false) {
            continue;
        }
        let path = entry.path();
        let rel = match path.strip_prefix(&root) {
            Ok(r) => norm(r),
            Err(_) => continue,
        };
        let Some(lang) = Lang::from_path(&rel) else {
            continue;
        };
        if rel.contains("node_modules/")
            || rel.contains("/target/")
            || rel.starts_with("target/")
            || rel.ends_with(".min.js")
        {
            continue;
        }
        let Ok(meta) = entry.metadata() else { continue };
        if meta.len() > MAX_FILE_BYTES {
            continue;
        }
        if seen.len() >= MAX_FILES_PER_REPO {
            break;
        }
        seen.insert(rel.clone());
        let mtime = meta
            .modified()
            .ok()
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .map(|d| d.as_millis() as i64)
            .unwrap_or(0);
        let size = meta.len() as i64;
        if let Some((_, m, s)) = known.get(&rel) {
            if *m == mtime && *s == size {
                continue;
            }
        }
        let Ok(src) = std::fs::read_to_string(path) else {
            continue;
        };
        let parsed = match parse::parse(lang, &src) {
            Ok(p) => p,
            Err(e) => {
                tracing::debug!("parse {rel}: {e}");
                continue;
            }
        };
        store.with_conn(|c| write_file(c, repo.id, &rel, lang, mtime, size, &parsed))?;
        changed += 1;
    }

    // Files that disappeared.
    let gone: Vec<i64> = known
        .iter()
        .filter(|(p, _)| !seen.contains(*p))
        .map(|(_, (id, _, _))| *id)
        .collect();
    store.with_conn(|c| {
        let tx = c.transaction()?;
        for id in &gone {
            tx.execute("DELETE FROM code_files WHERE id = ?1", params![id])?;
        }
        let files: i64 = tx.query_row("SELECT COUNT(*) FROM code_files WHERE repo_id = ?1", params![repo.id], |r| r.get(0))?;
        let syms: i64 = tx.query_row(
            "SELECT COUNT(*) FROM symbols s JOIN code_files f ON f.id = s.file_id WHERE f.repo_id = ?1",
            params![repo.id],
            |r| r.get(0),
        )?;
        tx.execute(
            "UPDATE repos SET last_indexed = ?1, files = ?2, symbols = ?3, status = 'ready' WHERE id = ?4",
            params![now_ms(), files, syms, repo.id],
        )?;
        tx.commit()?;
        Ok(())
    })?;
    Ok((changed, gone.len()))
}

fn set_status(store: &Store, id: i64, status: &str) -> Result<()> {
    store.with_conn(|c| {
        c.execute(
            "UPDATE repos SET status = ?1 WHERE id = ?2",
            params![status, id],
        )?;
        Ok(())
    })
}

fn write_file(
    c: &mut Connection,
    repo_id: i64,
    rel: &str,
    lang: Lang,
    mtime: i64,
    size: i64,
    p: &parse::Parsed,
) -> Result<()> {
    let tx = c.transaction()?;
    let name = rel.rsplit('/').next().unwrap_or(rel).to_lowercase();
    tx.execute(
        "INSERT INTO code_files(repo_id, path, name, lang, mtime, size) VALUES (?1, ?2, ?3, ?4, ?5, ?6)
         ON CONFLICT(repo_id, path) DO UPDATE SET mtime = excluded.mtime, size = excluded.size, lang = excluded.lang",
        params![repo_id, rel, name, lang.name(), mtime, size],
    )?;
    let file_id: i64 = tx.query_row(
        "SELECT id FROM code_files WHERE repo_id = ?1 AND path = ?2",
        params![repo_id, rel],
        |r| r.get(0),
    )?;
    tx.execute("DELETE FROM symbols WHERE file_id = ?1", params![file_id])?;
    tx.execute("DELETE FROM calls WHERE file_id = ?1", params![file_id])?;
    let mut ids = Vec::with_capacity(p.defs.len());
    for d in &p.defs {
        tx.execute(
            "INSERT INTO symbols(file_id, name, qualified, kind, start_line, end_line, signature) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![file_id, d.name, d.qualified(), d.kind, d.start_line as i64, d.end_line as i64, d.signature],
        )?;
        ids.push(tx.last_insert_rowid());
    }
    for call in &p.calls {
        let from = call.from.map(|i| ids[i]);
        tx.execute(
            "INSERT INTO calls(file_id, from_symbol, name, line) VALUES (?1, ?2, ?3, ?4)",
            params![file_id, from, call.name, call.line as i64],
        )?;
    }
    tx.commit()?;
    Ok(())
}

/// Files that changed together in recent history. Cheap: one `git log`.
pub fn mine_cochange(store: &Store, repo: &Repo) -> Result<usize> {
    let out = std::process::Command::new("git")
        .args([
            "-C",
            &repo.root,
            "log",
            "--no-merges",
            "-n",
            "400",
            "--name-only",
            "--pretty=format:@@",
        ])
        .output()
        .context("git log")?;
    if !out.status.success() {
        return Ok(0);
    }
    let text = String::from_utf8_lossy(&out.stdout);
    let mut counts: HashMap<(String, String), i64> = HashMap::new();
    for commit in text.split("@@") {
        let mut files: Vec<&str> = commit
            .lines()
            .map(str::trim)
            .filter(|l| !l.is_empty() && Lang::from_path(l).is_some())
            .collect();
        files.sort();
        files.dedup();
        if files.len() < 2 || files.len() > 25 {
            continue; // skip formatting sweeps and renames
        }
        for i in 0..files.len() {
            for j in (i + 1)..files.len() {
                *counts
                    .entry((files[i].to_string(), files[j].to_string()))
                    .or_default() += 1;
            }
        }
    }
    let n = counts.len();
    store.with_conn(|c| {
        let tx = c.transaction()?;
        tx.execute("DELETE FROM cochange WHERE repo_id = ?1", params![repo.id])?;
        for ((a, b), k) in counts.into_iter().filter(|(_, k)| *k >= 2) {
            tx.execute(
                "INSERT INTO cochange(repo_id, a, b, n) VALUES (?1, ?2, ?3, ?4)",
                params![repo.id, a, b, k],
            )?;
        }
        tx.execute(
            "UPDATE repos SET last_mined = ?1 WHERE id = ?2",
            params![now_ms(), repo.id],
        )?;
        tx.commit()?;
        Ok(())
    })?;
    Ok(n)
}

/// The innermost symbol in `path` (relative) of `repo_id` containing `line`.
pub fn symbol_at(store: &Store, repo_id: i64, path: &str, line: i64) -> Result<Option<Symbol>> {
    store.with_conn(|c| {
        Ok(c.query_row(
            &format!(
                "{SYMBOL_SELECT} WHERE f.repo_id = ?1 AND f.path = ?2 AND s.start_line <= ?3 AND s.end_line >= ?3
                 ORDER BY (s.end_line - s.start_line) ASC LIMIT 1"
            ),
            params![repo_id, path, line],
            row_to_symbol,
        )
        .optional()?)
    })
}

/// Files whose name matches (case-insensitive), across repos. Used to join stack frames.
pub fn files_named(store: &Store, name: &str) -> Result<Vec<(i64, String, String)>> {
    store.with_conn(|c| {
        let mut st = c.prepare(
            "SELECT f.repo_id, r.root, f.path FROM code_files f JOIN repos r ON r.id = f.repo_id WHERE f.name = ?1 LIMIT 20",
        )?;
        let rows = st.query_map(params![name.to_lowercase()], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?;
        Ok(rows.collect::<Result<_, _>>()?)
    })
}

pub const SYMBOL_SELECT: &str = "SELECT s.id, f.repo_id, r.root, f.path, s.name, s.qualified, s.kind, s.start_line, s.end_line, s.signature
     FROM symbols s JOIN code_files f ON f.id = s.file_id JOIN repos r ON r.id = f.repo_id";

pub fn row_to_symbol(r: &rusqlite::Row<'_>) -> rusqlite::Result<Symbol> {
    Ok(Symbol {
        id: r.get(0)?,
        repo_id: r.get(1)?,
        repo_root: r.get(2)?,
        path: r.get(3)?,
        name: r.get(4)?,
        qualified: r.get(5)?,
        kind: r.get(6)?,
        start_line: r.get(7)?,
        end_line: r.get(8)?,
        signature: r.get(9)?,
    })
}

/// Background thread: index every registered repo, then re-check every `every`.
pub struct Indexer {
    pub store: Store,
    pub kick: Arc<AtomicBool>,
    pub roots: Vec<String>,
}

impl Indexer {
    pub fn spawn(self, every: Duration) -> std::thread::JoinHandle<()> {
        std::thread::Builder::new()
            .name("gizmo-index".into())
            .spawn(move || {
                for r in &self.roots {
                    if let Err(e) = register(&self.store, Path::new(r)) {
                        tracing::warn!("register {r}: {e:#}");
                    }
                }
                loop {
                    self.pass();
                    // Sleep, but wake early when a hook registers a new repo.
                    let start = std::time::Instant::now();
                    while start.elapsed() < every && !self.kick.swap(false, Ordering::Relaxed) {
                        std::thread::sleep(Duration::from_millis(500));
                    }
                }
            })
            .expect("spawn index thread")
    }

    fn pass(&self) {
        let Ok(list) = repos(&self.store) else { return };
        for repo in list {
            match index_repo(&self.store, &repo) {
                Ok((changed, removed)) if changed + removed > 0 => {
                    tracing::info!(
                        "indexed {}: {changed} changed, {removed} removed",
                        repo.name
                    )
                }
                Ok(_) => {}
                Err(e) => tracing::warn!("index {}: {e:#}", repo.name),
            }
            let stale = self
                .store
                .with_conn(|c| {
                    Ok(c.query_row(
                        "SELECT last_mined FROM repos WHERE id = ?1",
                        params![repo.id],
                        |r| r.get::<_, i64>(0),
                    )?)
                })
                .map(|t| now_ms() - t > 6 * 3_600_000)
                .unwrap_or(true);
            if stale {
                if let Err(e) = mine_cochange(&self.store, &repo) {
                    tracing::debug!("cochange {}: {e:#}", repo.name);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn git_root_skips_broken_git_dirs_and_the_temp_folder() {
        let tmp = tempfile::tempdir().unwrap();
        let repo = tmp.path().join("real");
        let inner = repo.join("src");
        std::fs::create_dir_all(&inner).unwrap();
        // An empty .git (as left behind in %TEMP%) isn't a repo; git agrees.
        std::fs::create_dir_all(repo.join(".git")).unwrap();
        assert_eq!(git_root(&inner), None);
        std::fs::write(repo.join(".git/HEAD"), "ref: refs/heads/main\n").unwrap();
        assert_eq!(git_root(&inner), Some(repo.clone()));
        // A worktree or submodule has a .git file.
        let wt = tmp.path().join("wt");
        std::fs::create_dir_all(&wt).unwrap();
        std::fs::write(wt.join(".git"), "gitdir: ../real/.git\n").unwrap();
        assert_eq!(git_root(&wt), Some(wt.clone()));

        assert!(is_temp_root(&std::env::temp_dir()));
        assert!(!is_temp_root(&repo));
    }

    #[test]
    fn norm_drops_the_windows_verbatim_prefix() {
        assert_eq!(norm(Path::new(r"\\?\C:\devl\archviz\")), "C:/devl/archviz");
        assert_eq!(norm(Path::new("C:/devl/archviz")), "C:/devl/archviz");
        assert_eq!(norm(Path::new("/home/me/repo/")), "/home/me/repo");
    }
}
