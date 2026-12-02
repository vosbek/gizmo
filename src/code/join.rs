//! Joins activity to code: stack-trace frames and commit hunks become exact symbols,
//! so an error or a ticket points at real methods instead of a file name.

use anyhow::Result;
use once_cell::sync::Lazy;
use regex::Regex;
use rusqlite::params;

use super::index::{self, row_to_symbol, Symbol, SYMBOL_SELECT};
use crate::extract::Entity;
use crate::store::Store;

/// file + line in the shapes stack traces use:
///   Java   at com.acme.ClaimService.load(ClaimService.java:88)
///   Python File "/app/loader.py", line 42, in load
///   C#     at Acme.Policy.Renew() in C:\src\Policy.cs:line 42
///   JS/TS  at load (/app/src/api.ts:12:5)
///   Go     /app/server.go:42 +0x1d
///   Rust   at ./src/main.rs:10:5
static FRAME: Lazy<Regex> = Lazy::new(|| {
    Regex::new(r#"([\w./\\:-]*?[\w-]+\.(?:java|kt|cs|ts|tsx|js|jsx|mjs|py|go|rs))(?:", line |:line |:)(\d{1,6})"#).unwrap()
});

pub fn symbol_entity(s: &Symbol) -> Entity {
    let repo = s
        .repo_root
        .rsplit('/')
        .next()
        .unwrap_or(&s.repo_root)
        .to_lowercase();
    Entity {
        kind: "symbol".into(),
        key: format!("{repo}/{}#{}", s.path, s.qualified).to_lowercase(),
        label: s.qualified.clone(),
    }
}

/// Every symbol a block of text points at through file:line frames.
pub fn symbols_in_text(store: &Store, text: &str) -> Result<Vec<Symbol>> {
    let mut out: Vec<Symbol> = Vec::new();
    for cap in FRAME.captures_iter(text).take(40) {
        let raw = cap[1].replace('\\', "/");
        let line: i64 = cap[2].parse().unwrap_or(0);
        let name = raw.rsplit('/').next().unwrap_or(&raw);
        let mut candidates = index::files_named(store, name)?;
        // Prefer the file whose path best matches the frame's path.
        candidates.sort_by_key(|(_, _, path)| std::cmp::Reverse(common_suffix(path, &raw)));
        for (repo_id, _root, path) in candidates.into_iter().take(1) {
            if let Some(sym) = index::symbol_at(store, repo_id, &path, line)? {
                if !out.iter().any(|s| s.id == sym.id) {
                    out.push(sym);
                }
            }
        }
    }
    Ok(out)
}

fn common_suffix(a: &str, b: &str) -> usize {
    a.split('/')
        .rev()
        .zip(b.split('/').rev())
        .take_while(|(x, y)| x.eq_ignore_ascii_case(y))
        .count()
}

#[derive(Debug, Clone, serde::Deserialize)]
pub struct Hunk {
    pub path: String,
    pub start: i64,
    pub count: i64,
}

/// Symbols overlapping the changed line ranges of a commit.
pub fn symbols_in_hunks(store: &Store, repo_id: i64, hunks: &[Hunk]) -> Result<Vec<Symbol>> {
    let mut out: Vec<Symbol> = Vec::new();
    store.with_conn(|c| {
        let mut st = c.prepare(&format!(
            "{SYMBOL_SELECT} WHERE f.repo_id = ?1 AND f.path = ?2 AND s.start_line <= ?4 AND s.end_line >= ?3
             AND s.kind NOT IN ('class', 'interface', 'enum')
             ORDER BY (s.end_line - s.start_line) ASC LIMIT 5"
        ))?;
        for h in hunks.iter().take(80) {
            let end = h.start + h.count.max(1) - 1;
            for s in st.query_map(params![repo_id, h.path, h.start, end], row_to_symbol)?.flatten() {
                if !out.iter().any(|o| o.id == s.id) {
                    out.push(s);
                }
            }
        }
        Ok(())
    })?;
    Ok(out)
}

/// Parse `git diff -U0` output into new-side hunks.
pub fn parse_unified_zero(diff: &str) -> Vec<Hunk> {
    static HDR: Lazy<Regex> =
        Lazy::new(|| Regex::new(r"^@@ -\d+(?:,\d+)? \+(\d+)(?:,(\d+))? @@").unwrap());
    let mut out = Vec::new();
    let mut path: Option<String> = None;
    for line in diff.lines() {
        if let Some(p) = line.strip_prefix("+++ ") {
            path = p
                .strip_prefix("b/")
                .map(str::to_string)
                .filter(|p| p != "/dev/null");
        } else if let (Some(c), Some(p)) = (HDR.captures(line), path.as_ref()) {
            let start: i64 = c[1].parse().unwrap_or(0);
            let count: i64 = c
                .get(2)
                .map(|m| m.as_str().parse().unwrap_or(1))
                .unwrap_or(1);
            if count > 0 {
                out.push(Hunk {
                    path: p.clone(),
                    start,
                    count,
                });
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frames_in_many_shapes() {
        let t = "at com.acme.ClaimService.load(ClaimService.java:88)\n  File \"/app/loader.py\", line 42, in load\n at Acme.Policy.Renew() in C:\\src\\Policy.cs:line 7\n at load (/app/src/api.ts:12:5)";
        let found: Vec<(String, String)> = FRAME
            .captures_iter(t)
            .map(|c| {
                (
                    c[1].rsplit(['/', '\\']).next().unwrap().to_string(),
                    c[2].to_string(),
                )
            })
            .collect();
        assert_eq!(
            found,
            vec![
                ("ClaimService.java".into(), "88".into()),
                ("loader.py".into(), "42".into()),
                ("Policy.cs".into(), "7".into()),
                ("api.ts".into(), "12".into())
            ]
        );
    }

    #[test]
    fn unified_zero_hunks() {
        let d = "diff --git a/src/A.java b/src/A.java\n--- a/src/A.java\n+++ b/src/A.java\n@@ -10,2 +10,3 @@ class A\n+x\n@@ -40 +41 @@\n-y\n+z\n@@ -50,2 +52,0 @@\n";
        let h = parse_unified_zero(d);
        assert_eq!(h.len(), 2);
        assert_eq!((h[0].start, h[0].count), (10, 3));
        assert_eq!((h[1].start, h[1].count), (41, 1));
    }
}
