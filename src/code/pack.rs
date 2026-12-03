//! Context packs: for a task, the right code, history and decisions, within a token budget,
//! each item with the reason it was picked.
//!
//! Signals, strongest first:
//!   named   — the task names a symbol, file, ticket or error
//!   trace   — an error you hit resolves to this symbol (stack frames)
//!   history — notes, clips and commits that match the task touch it
//!   focus   — minutes you spent in it recently (decays over ~12h)
//!   cochange— changes together with a seed file in git history
//!   calls   — calls or is called by a seed symbol (name-resolved)

use anyhow::Result;
use rusqlite::params;
use serde::Serialize;
use std::collections::HashMap;
use std::fmt::Write as _;
use std::path::Path;

use super::index::{self, row_to_symbol, Repo, Symbol, SYMBOL_SELECT};
use super::join;
use crate::extract;
use crate::store::{now_ms, Event, Store};

#[derive(Debug, Clone, Serialize)]
pub struct PackItem {
    pub kind: String, // code | signature | signal | file
    pub title: String,
    pub path: Option<String>,
    pub lines: Option<(i64, i64)>,
    pub reasons: Vec<String>,
    pub score: f64,
}

#[derive(Debug, Clone, Serialize)]
pub struct Pack {
    pub id: i64,
    pub repo: Option<String>,
    pub task: String,
    pub markdown: String,
    pub items: Vec<PackItem>,
    pub tokens: usize,
}

#[derive(Default)]
struct Cand {
    score: f64,
    reasons: Vec<String>,
}

impl Cand {
    fn add(&mut self, s: f64, why: impl Into<String>) {
        self.score += s;
        let why = why.into();
        if !self.reasons.contains(&why) && self.reasons.len() < 4 {
            self.reasons.push(why);
        }
    }
}

pub const SCHEMA: &str = r#"
CREATE TABLE IF NOT EXISTS context_packs (
  id       INTEGER PRIMARY KEY,
  ts       INTEGER NOT NULL,
  session  TEXT NOT NULL DEFAULT '',
  agent    TEXT NOT NULL DEFAULT '',
  repo_id  INTEGER,
  task     TEXT NOT NULL,
  files    TEXT NOT NULL,                 -- JSON array of repo-relative paths in the pack
  tokens   INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS context_packs_session ON context_packs(session);
"#;

pub struct Request<'a> {
    pub task: &'a str,
    pub cwd: Option<&'a str>,
    pub budget_tokens: usize,
    pub session: &'a str,
    pub agent: &'a str,
}

/// Pick the repo: the one containing cwd, else the one you've paid most attention to lately.
pub fn pick_repo(store: &Store, cwd: Option<&str>) -> Result<Option<Repo>> {
    if let Some(cwd) = cwd {
        if let Some(r) = index::repo_for_path(store, Path::new(cwd))? {
            return Ok(Some(r));
        }
    }
    let repos = index::repos(store)?;
    if repos.is_empty() {
        return Ok(None);
    }
    let since = now_ms() - 48 * 3_600_000;
    let attention: HashMap<String, f64> = store.with_conn(|c| {
        let mut st = c.prepare(
            "SELECT n.key, SUM(e.duration_ms) FROM event_nodes en JOIN events e ON e.id = en.event_id
             JOIN nodes n ON n.id = en.node_id WHERE n.kind = 'repo' AND e.ts >= ?1 GROUP BY n.key",
        )?;
        let rows = st.query_map(params![since], |r| Ok((r.get::<_, String>(0)?, r.get::<_, f64>(1)?)))?;
        Ok(rows.flatten().collect())
    })?;
    Ok(repos.into_iter().max_by(|a, b| {
        let wa = attention
            .get(&a.name.to_lowercase())
            .copied()
            .unwrap_or(0.0)
            + a.last_indexed as f64 * 1e-12;
        let wb = attention
            .get(&b.name.to_lowercase())
            .copied()
            .unwrap_or(0.0)
            + b.last_indexed as f64 * 1e-12;
        wa.partial_cmp(&wb).unwrap_or(std::cmp::Ordering::Equal)
    }))
}

fn identifiers(task: &str) -> Vec<String> {
    let mut out: Vec<String> = task
        .split(|c: char| !(c.is_alphanumeric() || c == '_'))
        .filter(|t| t.len() >= 4 && t.chars().any(|c| c.is_alphabetic()))
        .filter(|t| {
            // Code-looking words: camelCase, PascalCase, snake_case, or long.
            t.contains('_')
                || t.chars().skip(1).any(|c| c.is_uppercase())
                || t.chars().next().is_some_and(|c| c.is_uppercase())
                || t.len() >= 8
        })
        .map(str::to_string)
        .collect();
    // Qualified names like ClaimService.load are the strongest hint of all.
    for w in task
        .split(|c: char| c.is_whitespace() || matches!(c, ',' | ';' | '(' | ')' | '`' | '\'' | '"'))
    {
        let w = w.trim_end_matches(['.', '?', '!', ':']);
        if let Some((a, b)) = w.split_once('.') {
            let ok = |t: &str| !t.is_empty() && t.chars().all(|c| c.is_alphanumeric() || c == '_');
            if ok(a)
                && ok(b)
                && a.chars().next().is_some_and(|c| c.is_alphabetic())
                && !b.chars().all(|c| c.is_ascii_digit())
            {
                out.push(w.to_string());
            }
        }
    }
    out.sort();
    out.dedup();
    out.truncate(25);
    out
}

pub fn build(store: &Store, req: &Request) -> Result<Pack> {
    let repo = pick_repo(store, req.cwd)?;
    let budget = req.budget_tokens.clamp(300, 30_000);
    let mut files: HashMap<String, Cand> = HashMap::new(); // rel path
    let mut syms: HashMap<i64, (Symbol, Cand)> = HashMap::new();
    let mut signals: Vec<(Event, String)> = Vec::new();

    let task_ents = extract::from_text(req.task);

    if let Some(repo) = &repo {
        // ---- named: identifiers in the task that are symbols or files in this repo ----
        for ident in identifiers(req.task) {
            for s in symbols_named(store, repo.id, &ident)? {
                let w = if ident.contains('.') && s.qualified.eq_ignore_ascii_case(&ident) {
                    9.0
                } else if s.kind == "class" || s.kind == "interface" {
                    4.0
                } else {
                    6.0
                };
                add_sym(&mut syms, s, w, format!("named in the task ({ident})"));
            }
            for (path,) in files_with_stem(store, repo.id, &ident)? {
                files
                    .entry(path)
                    .or_default()
                    .add(5.0, format!("named in the task ({ident})"));
            }
        }
        for e in task_ents.iter().filter(|e| e.kind == "file") {
            for (rid, _, path) in index::files_named(store, &e.label)? {
                if rid == repo.id {
                    files
                        .entry(path)
                        .or_default()
                        .add(6.0, "file named in the task");
                }
            }
        }
    }

    // ---- history: captures that match the task (tickets/errors first, then free text) ----
    let mut query = task_ents
        .iter()
        .filter(|e| matches!(e.kind.as_str(), "ticket" | "error" | "pr" | "issue"))
        .map(|e| e.label.clone())
        .collect::<Vec<_>>()
        .join(" ");
    if query.is_empty() {
        query = req.task.to_string();
    }
    let mut hits = store.search(&query, 12)?;
    if hits.len() < 6 && query != req.task {
        hits.extend(store.search(req.task, 8)?);
    }
    // Skip window titles, model answers, and the prompt that asked for this pack.
    hits.retain(|e| {
        e.kind != "focus"
            && e.kind != "ai"
            && !(e.kind == "agent" && e.text.trim() == req.task.trim())
    });
    let mut seen = std::collections::HashSet::new();
    hits.retain(|e| seen.insert(e.id));
    for e in hits.iter().take(10) {
        signals.push((e.clone(), "matches the task".into()));
        if let Some(repo) = &repo {
            // Stack frames inside a matching capture point at exact symbols.
            for s in join::symbols_in_text(store, &e.text)? {
                if s.repo_id == repo.id {
                    add_sym(
                        &mut syms,
                        s,
                        5.0,
                        format!("in the stack trace from #{}", e.id),
                    );
                }
            }
            // Files and symbols already linked to the capture in the graph.
            for (kind, key, label) in nodes_of_event(store, e.id)? {
                if kind == "file" {
                    for (rid, _, path) in index::files_named(store, &label)? {
                        if rid == repo.id {
                            files
                                .entry(path)
                                .or_default()
                                .add(2.5, format!("mentioned in {} #{}", e.kind, e.id));
                        }
                    }
                } else if kind == "symbol" {
                    if let Some(s) = symbol_by_key(store, repo, &key)? {
                        add_sym(
                            &mut syms,
                            s,
                            3.0,
                            format!("touched by {} #{}", e.kind, e.id),
                        );
                    }
                }
            }
        }
    }

    let Some(repo) = repo else {
        return finish(store, req, None, budget, vec![], signals, vec![]);
    };

    // ---- focus: recent attention on files and symbols ----
    let now = now_ms();
    for (kind, key, label, weight, last) in attention_nodes(store, now - 48 * 3_600_000)? {
        let age_h = (now - last) as f64 / 3_600_000.0;
        let decay = (-age_h / 12.0).exp();
        let w = (1.0 + weight).ln() * decay;
        if w < 0.05 {
            continue;
        }
        if kind == "file" {
            for (rid, _, path) in index::files_named(store, &label)? {
                if rid == repo.id {
                    files
                        .entry(path)
                        .or_default()
                        .add(w.min(3.0), format!("you were in it {}", ago(age_h)));
                }
            }
        } else if kind == "symbol" {
            if let Some(s) = symbol_by_key(store, &repo, &key)? {
                add_sym(
                    &mut syms,
                    s,
                    (w * 1.5).min(3.0),
                    format!("you touched it {}", ago(age_h)),
                );
            }
        }
    }

    // ---- cochange: partners of the top seed files ----
    let mut seeds: Vec<(String, f64)> = files.iter().map(|(p, c)| (p.clone(), c.score)).collect();
    for (s, c) in syms.values() {
        seeds.push((s.path.clone(), c.score));
    }
    seeds.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal));
    seeds.dedup_by(|a, b| a.0 == b.0);
    for (seed, _) in seeds.iter().take(8) {
        for (other, n) in cochange_partners(store, repo.id, seed)? {
            files.entry(other).or_default().add(
                (0.6 * n as f64).min(2.5),
                format!(
                    "changes with {} ({n} commits)",
                    seed.rsplit('/').next().unwrap_or(seed)
                ),
            );
        }
    }

    // ---- calls: neighbors of the top seed symbols ----
    let mut top_syms: Vec<(i64, f64)> = syms.iter().map(|(id, (_, c))| (*id, c.score)).collect();
    top_syms.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal));
    for (id, _) in top_syms.iter().take(6) {
        let name = syms[id].0.qualified.clone();
        for s in callees(store, repo.id, *id)? {
            add_sym(&mut syms, s, 1.5, format!("called by {name}"));
        }
        for s in callers(store, repo.id, &syms[id].0.name.clone())? {
            add_sym(&mut syms, s, 1.0, format!("calls {name}"));
        }
    }

    // ---- files lend their score to the symbols inside them ----
    let mut ranked_files: Vec<(String, Cand)> = files.into_iter().collect();
    ranked_files.sort_by(|a, b| {
        b.1.score
            .partial_cmp(&a.1.score)
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    for (path, cand) in ranked_files.iter().take(10) {
        for s in symbols_in_file(store, repo.id, path)?.into_iter().take(6) {
            let why = cand.reasons.first().cloned().unwrap_or_default();
            add_sym(&mut syms, s, cand.score * 0.45, why);
        }
    }

    let mut ranked_syms: Vec<(Symbol, Cand)> = syms.into_values().collect();
    ranked_syms.sort_by(|a, b| {
        b.1.score
            .partial_cmp(&a.1.score)
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    finish(
        store,
        req,
        Some(repo),
        budget,
        ranked_syms,
        signals,
        ranked_files,
    )
}

fn finish(
    store: &Store,
    req: &Request,
    repo: Option<Repo>,
    budget: usize,
    syms: Vec<(Symbol, Cand)>,
    signals: Vec<(Event, String)>,
    files: Vec<(String, Cand)>,
) -> Result<Pack> {
    let mut md = String::new();
    let mut items = Vec::new();
    let cap = budget * 4; // ~4 chars per token
    let _ = writeln!(
        md,
        "# Context from Gizmo\n- **Task:** {}\n- **Repo:** {}\n\n_Picked from this engineer's recent activity and the local code index. Call relationships are name-based and approximate._\n",
        oneline(req.task, 200),
        repo.as_ref().map(|r| format!("{} ({})", r.name, r.root)).unwrap_or_else(|| "none indexed yet".into())
    );

    // Signals: at most ~25% of the budget.
    if !signals.is_empty() {
        md.push_str("## Related history\n");
        for (e, why) in signals.iter().take(6) {
            if md.len() > cap / 4 {
                break;
            }
            let when = chrono::DateTime::from_timestamp_millis(e.ts)
                .map(|d| {
                    d.with_timezone(&chrono::Local)
                        .format("%a %H:%M")
                        .to_string()
                })
                .unwrap_or_default();
            let _ = writeln!(
                md,
                "- [{} #{}, {when}] {}",
                e.kind,
                e.id,
                oneline(&e.title, 120)
            );
            if !e.text.is_empty() && e.text != e.title {
                let _ = writeln!(md, "  {}", oneline(&e.text, 360));
            }
            items.push(PackItem {
                kind: "signal".into(),
                title: format!("{} #{}: {}", e.kind, e.id, oneline(&e.title, 80)),
                path: None,
                lines: None,
                reasons: vec![why.clone()],
                score: 0.0,
            });
        }
        md.push('\n');
    }

    let mut shown_files: Vec<String> = Vec::new();
    if let Some(repo) = &repo {
        // Full code for the top symbols, signatures for the next ones.
        let mut bodies = 0;
        let mut sigs: Vec<&(Symbol, Cand)> = Vec::new();
        let mut code_header = false;
        for entry in syms.iter() {
            let (s, c) = entry;
            if c.score < 1.0 {
                break;
            }
            let body = (bodies < 8 && md.len() < cap * 8 / 10)
                .then(|| read_lines(&repo.root, &s.path, s.start_line, s.end_line, 80))
                .flatten();
            match body {
                Some(code) if md.len() + code.len() + 200 < cap * 9 / 10 => {
                    if !code_header {
                        md.push_str("## Code\n");
                        code_header = true;
                    }
                    let _ = writeln!(
                        md,
                        "### {} — {}:{}-{}\nWhy: {}\n```{}\n{}\n```\n",
                        s.qualified,
                        s.path,
                        s.start_line,
                        s.end_line,
                        c.reasons.join("; "),
                        fence_lang(&s.path),
                        code
                    );
                    bodies += 1;
                    if !shown_files.contains(&s.path) {
                        shown_files.push(s.path.clone());
                    }
                    items.push(PackItem {
                        kind: "code".into(),
                        title: s.qualified.clone(),
                        path: Some(s.path.clone()),
                        lines: Some((s.start_line, s.end_line)),
                        reasons: c.reasons.clone(),
                        score: c.score,
                    });
                }
                _ => sigs.push(entry),
            }
        }
        if !sigs.is_empty() {
            md.push_str("## Also relevant\n");
            for (s, c) in sigs.iter().take(14) {
                let line = format!(
                    "- `{}` {}:{} — {}\n",
                    oneline(&s.signature, 140),
                    s.path,
                    s.start_line,
                    c.reasons.join("; ")
                );
                if md.len() + line.len() > cap {
                    break;
                }
                md.push_str(&line);
                if !shown_files.contains(&s.path) {
                    shown_files.push(s.path.clone());
                }
                items.push(PackItem {
                    kind: "signature".into(),
                    title: s.qualified.clone(),
                    path: Some(s.path.clone()),
                    lines: Some((s.start_line, s.end_line)),
                    reasons: c.reasons.clone(),
                    score: c.score,
                });
            }
            md.push('\n');
        }
        let extra: Vec<&(String, Cand)> = files
            .iter()
            .filter(|(p, c)| !shown_files.contains(p) && c.score >= 1.0)
            .take(6)
            .collect();
        if !extra.is_empty() && md.len() < cap {
            md.push_str("## Files\n");
            for (p, c) in extra {
                let _ = writeln!(md, "- {p} — {}", c.reasons.join("; "));
                shown_files.push(p.clone());
                items.push(PackItem {
                    kind: "file".into(),
                    title: p.clone(),
                    path: Some(p.clone()),
                    lines: None,
                    reasons: c.reasons.clone(),
                    score: c.score,
                });
            }
        }
    }

    if items.is_empty() {
        md.push_str("Nothing in Gizmo's history or code index matches this yet.\n");
    }
    let tokens = md.len() / 4;
    let id = store.with_conn(|c| {
        c.execute(
            "INSERT INTO context_packs(ts, session, agent, repo_id, task, files, tokens) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![
                now_ms(),
                req.session,
                req.agent,
                repo.as_ref().map(|r| r.id),
                oneline(req.task, 500),
                serde_json::to_string(&shown_files)?,
                tokens as i64
            ],
        )?;
        Ok(c.last_insert_rowid())
    })?;
    Ok(Pack {
        id,
        repo: repo.map(|r| r.name),
        task: req.task.to_string(),
        markdown: md,
        items,
        tokens,
    })
}

fn add_sym(map: &mut HashMap<i64, (Symbol, Cand)>, s: Symbol, w: f64, why: String) {
    let e = map.entry(s.id).or_insert_with(|| (s, Cand::default()));
    e.1.add(w, why);
}

fn symbols_named(store: &Store, repo_id: i64, name: &str) -> Result<Vec<Symbol>> {
    store.with_conn(|c| {
        let mut st = c.prepare(&format!(
            "{SYMBOL_SELECT} WHERE f.repo_id = ?1 AND (s.name = ?2 COLLATE NOCASE OR s.qualified = ?2 COLLATE NOCASE) LIMIT 6"
        ))?;
        let rows = st.query_map(params![repo_id, name], row_to_symbol)?;
        Ok(rows.collect::<Result<_, _>>()?)
    })
}

fn files_with_stem(store: &Store, repo_id: i64, stem: &str) -> Result<Vec<(String,)>> {
    store.with_conn(|c| {
        let mut st =
            c.prepare("SELECT path FROM code_files WHERE repo_id = ?1 AND name LIKE ?2 LIMIT 5")?;
        let rows = st.query_map(
            params![repo_id, format!("{}.%", stem.to_lowercase())],
            |r| Ok((r.get(0)?,)),
        )?;
        Ok(rows.collect::<Result<_, _>>()?)
    })
}

fn symbols_in_file(store: &Store, repo_id: i64, path: &str) -> Result<Vec<Symbol>> {
    store.with_conn(|c| {
        let mut st = c.prepare(&format!(
            "{SYMBOL_SELECT} WHERE f.repo_id = ?1 AND f.path = ?2 AND s.kind NOT IN ('class','interface','enum')
             ORDER BY s.start_line"
        ))?;
        let rows = st.query_map(params![repo_id, path], row_to_symbol)?;
        Ok(rows.collect::<Result<_, _>>()?)
    })
}

fn symbol_by_key(store: &Store, repo: &Repo, key: &str) -> Result<Option<Symbol>> {
    // key = "<repo>/<path>#<qualified>", lowercase
    let Some((left, qualified)) = key.rsplit_once('#') else {
        return Ok(None);
    };
    let Some((_, path)) = left.split_once('/') else {
        return Ok(None);
    };
    store.with_conn(|c| {
        use rusqlite::OptionalExtension;
        Ok(c.query_row(
            &format!("{SYMBOL_SELECT} WHERE f.repo_id = ?1 AND lower(f.path) = ?2 AND lower(s.qualified) = ?3 LIMIT 1"),
            params![repo.id, path, qualified],
            row_to_symbol,
        )
        .optional()?)
    })
}

fn nodes_of_event(store: &Store, event_id: i64) -> Result<Vec<(String, String, String)>> {
    store.with_conn(|c| {
        let mut st = c.prepare(
            "SELECT n.kind, n.key, n.label FROM event_nodes en JOIN nodes n ON n.id = en.node_id
             WHERE en.event_id = ?1 AND n.kind IN ('file', 'symbol')",
        )?;
        let rows = st.query_map(params![event_id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?;
        Ok(rows.collect::<Result<_, _>>()?)
    })
}

/// (kind, key, label, weight, last_seen)
type AttentionRow = (String, String, String, f64, i64);

fn attention_nodes(store: &Store, since: i64) -> Result<Vec<AttentionRow>> {
    store.with_conn(|c| {
        let mut st = c.prepare(
            "SELECT kind, key, label, weight, last_seen FROM nodes
             WHERE kind IN ('file', 'symbol') AND last_seen >= ?1 ORDER BY weight DESC LIMIT 60",
        )?;
        let rows = st.query_map(params![since], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?))
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    })
}

fn cochange_partners(store: &Store, repo_id: i64, path: &str) -> Result<Vec<(String, i64)>> {
    store.with_conn(|c| {
        let mut st = c.prepare(
            "SELECT CASE WHEN a = ?2 THEN b ELSE a END, n FROM cochange
             WHERE repo_id = ?1 AND (a = ?2 OR b = ?2) ORDER BY n DESC LIMIT 5",
        )?;
        let rows = st.query_map(params![repo_id, path], |r| Ok((r.get(0)?, r.get(1)?)))?;
        Ok(rows.collect::<Result<_, _>>()?)
    })
}

/// Symbols this one calls, resolved by name within the repo (skip ambiguous names).
fn callees(store: &Store, repo_id: i64, symbol_id: i64) -> Result<Vec<Symbol>> {
    store.with_conn(|c| {
        let mut st = c.prepare("SELECT DISTINCT name FROM calls WHERE from_symbol = ?1 LIMIT 40")?;
        let names: Vec<String> = st.query_map(params![symbol_id], |r| r.get(0))?.flatten().collect();
        let mut q = c.prepare(&format!(
            "{SYMBOL_SELECT} WHERE f.repo_id = ?1 AND s.name = ?2 AND s.kind NOT IN ('class','interface','enum') LIMIT 4"
        ))?;
        let mut out = Vec::new();
        for n in names {
            let found: Vec<Symbol> = q.query_map(params![repo_id, n], row_to_symbol)?.flatten().collect();
            if (1..=2).contains(&found.len()) {
                out.extend(found);
            }
        }
        Ok(out)
    })
}

fn callers(store: &Store, repo_id: i64, name: &str) -> Result<Vec<Symbol>> {
    store.with_conn(|c| {
        let mut st = c.prepare(&format!(
            "{SYMBOL_SELECT} WHERE s.id IN (
               SELECT k.from_symbol FROM calls k JOIN code_files cf ON cf.id = k.file_id
               WHERE cf.repo_id = ?1 AND k.name = ?2 AND k.from_symbol IS NOT NULL LIMIT 8)"
        ))?;
        let rows = st.query_map(params![repo_id, name], row_to_symbol)?;
        Ok(rows.collect::<Result<_, _>>()?)
    })
}

fn read_lines(root: &str, path: &str, start: i64, end: i64, max: usize) -> Option<String> {
    let text = std::fs::read_to_string(Path::new(root).join(path)).ok()?;
    let lines: Vec<&str> = text.lines().collect();
    let s = (start.max(1) - 1) as usize;
    let e = (end as usize).min(lines.len());
    if s >= e {
        return None;
    }
    let mut out: Vec<String> = lines[s..e]
        .iter()
        .take(max)
        .map(|l| l.to_string())
        .collect();
    if e - s > max {
        out.push(format!("    // … {} more lines", e - s - max));
    }
    Some(out.join("\n"))
}

fn fence_lang(path: &str) -> &'static str {
    super::parse::Lang::from_path(path)
        .map(|l| match l.name() {
            "csharp" => "csharp",
            "tsx" => "tsx",
            other => other,
        })
        .unwrap_or("")
}

fn oneline(s: &str, max: usize) -> String {
    let flat = s.split_whitespace().collect::<Vec<_>>().join(" ");
    if flat.chars().count() <= max {
        flat
    } else {
        let mut t: String = flat.chars().take(max).collect();
        t.push('…');
        t
    }
}

fn ago(hours: f64) -> String {
    if hours < 1.0 {
        format!("{} min ago", (hours * 60.0).round().max(1.0))
    } else if hours < 24.0 {
        format!("{:.0}h ago", hours)
    } else {
        "yesterday".into()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::Command;

    fn git(dir: &Path, args: &[&str]) {
        let ok = Command::new("git")
            .args(["-c", "user.name=t", "-c", "user.email=t@t"])
            .args(args)
            .current_dir(dir)
            .status()
            .map(|s| s.success())
            .unwrap_or(false);
        assert!(ok, "git {args:?}");
    }

    #[test]
    fn pack_follows_stack_trace_calls_and_cochange() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("svc");
        let src = root.join("src");
        std::fs::create_dir_all(&src).unwrap();
        std::fs::write(
            src.join("Filter.java"),
            "class Filter {\n  void check(String k) {\n    if (seen(k)) throw new IllegalStateException(k);\n  }\n  boolean seen(String k) { return false; }\n}\n",
        )
        .unwrap();
        std::fs::write(
            src.join("Retry.java"),
            "class Retry {\n  void run(Filter f) {\n    f.check(\"x\");\n  }\n}\n",
        )
        .unwrap();
        std::fs::write(
            src.join("Unrelated.java"),
            "class Unrelated {\n  void noise() {}\n}\n",
        )
        .unwrap();
        git(&root, &["init", "-q"]);
        git(&root, &["add", "-A"]);
        git(&root, &["commit", "-qm", "init"]);
        for i in 0..2 {
            std::fs::write(
                src.join("Retry.java").with_extension(format!("txt{i}")),
                "x",
            )
            .unwrap();
            let r = std::fs::read_to_string(src.join("Retry.java")).unwrap();
            std::fs::write(src.join("Retry.java"), format!("{r}// {i}\n")).unwrap();
            let f = std::fs::read_to_string(src.join("Filter.java")).unwrap();
            std::fs::write(src.join("Filter.java"), format!("{f}// {i}\n")).unwrap();
            git(&root, &["commit", "-qam", "both"]);
        }

        let store = Store::open_in_memory().unwrap();
        index::register(&store, &src).unwrap().unwrap();
        let repo = index::repos(&store).unwrap().remove(0);
        index::index_repo(&store, &repo).unwrap();
        index::mine_cochange(&store, &repo).unwrap();

        let id = store
            .insert_event(
                "note",
                "",
                "boom",
                "IllegalStateException\n  at Filter.check(Filter.java:3)\n DEV-9",
                0,
            )
            .unwrap();
        store
            .link_event(id, &extract::from_text("DEV-9"), 1.0)
            .unwrap();

        let pack = build(
            &store,
            &Request {
                task: "DEV-9 is failing again",
                cwd: Some(root.to_str().unwrap()),
                budget_tokens: 2000,
                session: "s",
                agent: "t",
            },
        )
        .unwrap();
        let titles: Vec<&str> = pack.items.iter().map(|i| i.title.as_str()).collect();
        assert!(
            titles.contains(&"Filter.check"),
            "{titles:?}\n{}",
            pack.markdown
        );
        assert!(
            titles.contains(&"Retry.run"),
            "caller should come along: {titles:?}"
        );
        assert!(!titles.contains(&"Unrelated.noise"), "{titles:?}");
        let check = pack
            .items
            .iter()
            .find(|i| i.title == "Filter.check")
            .unwrap();
        assert!(
            check.reasons.iter().any(|r| r.contains("stack trace")),
            "{:?}",
            check.reasons
        );
        assert!(
            pack.markdown.contains("throw new IllegalStateException"),
            "code body included"
        );
    }
}
