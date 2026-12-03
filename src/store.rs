//! Local SQLite store: raw events (timeline), the things they mention (nodes, event_nodes),
//! FTS5 full-text search, and optional embeddings. Single file, no server.

use anyhow::Result;
use chrono::{DateTime, Local, TimeZone, Utc};
use rusqlite::{params, Connection, OptionalExtension};
use serde::Serialize;
use std::path::Path;
use std::sync::{Arc, Mutex};

use crate::extract::Entity;

#[derive(Clone)]
pub struct Store {
    conn: Arc<Mutex<Connection>>,
}

#[derive(Debug, Clone, Serialize)]
pub struct Event {
    pub id: i64,
    pub ts: i64,
    pub kind: String,
    pub app: String,
    pub title: String,
    pub text: String,
    pub duration_ms: i64,
    pub pinned: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct Node {
    pub id: i64,
    pub kind: String,
    pub key: String,
    pub label: String,
    pub weight: f64,
    pub last_seen: i64,
}

#[derive(Debug, Clone, Serialize)]
pub struct CommitRow {
    pub sha: String,
    pub event_id: i64,
    pub repo: String,
    pub branch: String,
    pub ts: i64,
}

#[derive(Debug, Clone, Serialize)]
pub struct AppTime {
    pub app: String,
    pub minutes: f64,
}

const SCHEMA: &str = r#"
PRAGMA journal_mode = WAL;
PRAGMA foreign_keys = ON;

CREATE TABLE IF NOT EXISTS events (
  id          INTEGER PRIMARY KEY,
  ts          INTEGER NOT NULL,          -- unix millis
  kind        TEXT NOT NULL,             -- focus | clipboard | note | ai
  app         TEXT NOT NULL DEFAULT '',
  title       TEXT NOT NULL DEFAULT '',
  text        TEXT NOT NULL DEFAULT '',
  duration_ms INTEGER NOT NULL DEFAULT 0,
  pinned      INTEGER NOT NULL DEFAULT 0
);
CREATE INDEX IF NOT EXISTS events_ts ON events(ts);

CREATE VIRTUAL TABLE IF NOT EXISTS events_fts USING fts5(
  title, text, app, content='events', content_rowid='id', tokenize='porter unicode61'
);
CREATE TRIGGER IF NOT EXISTS events_ai AFTER INSERT ON events BEGIN
  INSERT INTO events_fts(rowid, title, text, app) VALUES (new.id, new.title, new.text, new.app);
END;
CREATE TRIGGER IF NOT EXISTS events_ad AFTER DELETE ON events BEGIN
  INSERT INTO events_fts(events_fts, rowid, title, text, app) VALUES ('delete', old.id, old.title, old.text, old.app);
END;
CREATE TRIGGER IF NOT EXISTS events_au AFTER UPDATE ON events BEGIN
  INSERT INTO events_fts(events_fts, rowid, title, text, app) VALUES ('delete', old.id, old.title, old.text, old.app);
  INSERT INTO events_fts(rowid, title, text, app) VALUES (new.id, new.title, new.text, new.app);
END;

CREATE TABLE IF NOT EXISTS nodes (
  id         INTEGER PRIMARY KEY,
  kind       TEXT NOT NULL,              -- repo | file | ticket | pr | page | error | ... (see graph.rs)
  key        TEXT NOT NULL,              -- normalized identity within kind
  label      TEXT NOT NULL,
  weight     REAL NOT NULL DEFAULT 0,    -- accumulated attention (minutes) + mentions
  first_seen INTEGER NOT NULL,
  last_seen  INTEGER NOT NULL,
  UNIQUE(kind, key)
);

CREATE TABLE IF NOT EXISTS event_nodes (
  event_id INTEGER NOT NULL REFERENCES events(id) ON DELETE CASCADE,
  node_id  INTEGER NOT NULL REFERENCES nodes(id) ON DELETE CASCADE,
  source   TEXT NOT NULL DEFAULT 'capture',   -- capture | model (Enrich; never a relation endpoint)
  PRIMARY KEY (event_id, node_id)
);
CREATE INDEX IF NOT EXISTS event_nodes_node ON event_nodes(node_id, event_id);

-- One row per commit capture. Names only; git stays the authority for content.
CREATE TABLE IF NOT EXISTS commits (
  sha      TEXT PRIMARY KEY,             -- full SHA (short for commits captured before that)
  event_id INTEGER NOT NULL REFERENCES events(id) ON DELETE CASCADE,
  repo     TEXT NOT NULL,
  branch   TEXT NOT NULL,
  ts       INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS commits_event ON commits(event_id);

CREATE TABLE IF NOT EXISTS embeddings (
  event_id INTEGER PRIMARY KEY REFERENCES events(id) ON DELETE CASCADE,
  dim      INTEGER NOT NULL,
  vec      BLOB NOT NULL                 -- little-endian f32
);
"#;

fn init_schema(conn: &Connection) -> Result<()> {
    conn.execute_batch(SCHEMA)?;
    conn.execute_batch(crate::code::index::SCHEMA)?;
    conn.execute_batch(crate::code::pack::SCHEMA)?;
    conn.execute_batch(crate::agent::SCHEMA)?;
    conn.execute_batch(crate::llm::usage::SCHEMA)?;
    conn.execute_batch(crate::threads::SCHEMA)?;
    crate::threads::migrate(conn)?;
    migrate(conn)?;
    conn.execute_batch(crate::setup::SCHEMA)?;
    Ok(())
}

/// Changes to tables that already shipped. Runs after every SCHEMA; idempotent.
pub fn migrate(c: &Connection) -> Result<()> {
    // Relations are queries over the fact tables now (graph.rs); pairwise edges are gone.
    c.execute_batch("DROP TABLE IF EXISTS edges")?;
    let has_source: i64 = c.query_row(
        "SELECT COUNT(*) FROM pragma_table_info('event_nodes') WHERE name = 'source'",
        [],
        |r| r.get(0),
    )?;
    if has_source == 0 {
        c.execute_batch(
            "ALTER TABLE event_nodes ADD COLUMN source TEXT NOT NULL DEFAULT 'capture'",
        )?;
    }
    backfill_commits(c)?;
    // The node reshape reads every stored window title, so it runs once per database.
    let version: i64 = c.query_row("PRAGMA user_version", [], |r| r.get(0))?;
    if version < 1 {
        let tx = c.unchecked_transaction()?;
        let r = reshape_nodes(&tx)?;
        tx.execute_batch("PRAGMA user_version = 1")?;
        tx.commit()?;
        if r != Reshaped::default() {
            tracing::info!(
                "work graph migration: removed {} app/domain nodes, renamed {} conversations, \
                 re-read {} window titles, removed {} stale nodes",
                r.dropped,
                r.renamed,
                r.reparsed,
                r.orphans
            );
        }
    }
    Ok(())
}

#[derive(Debug, Default, PartialEq)]
struct Reshaped {
    dropped: usize,
    renamed: usize,
    reparsed: usize,
    orphans: usize,
}

/// Kinds a window title alone produces. A capture's link to one of these is re-derived from its title.
const TITLE_KINDS: &str = "'page','conversation','meeting','document','design'";

/// One-time move to the core vocabulary: no `app` or `domain` nodes, Teams and Outlook
/// entities become `conversation`, Enrich's links are marked as model-made, and stored window
/// titles are read again so documents, designs, meetings and people get their own kinds.
/// Captures keep their links and threads keep their members.
fn reshape_nodes(c: &Connection) -> Result<Reshaped> {
    let mut out = Reshaped::default();
    // Until now only Enrich made these kinds.
    c.execute(
        "UPDATE event_nodes SET source = 'model' WHERE node_id IN
           (SELECT id FROM nodes WHERE kind IN ('topic', 'person', 'system', 'decision'))",
        [],
    )?;
    out.dropped = c.execute("DELETE FROM nodes WHERE kind IN ('app', 'domain')", [])?;

    let old: Vec<(i64, String)> = {
        let mut st = c.prepare("SELECT id, key FROM nodes WHERE kind = 'thread'")?;
        let v = st
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<Result<_, _>>()?;
        v
    };
    for (id, key) in old {
        let existing: Option<i64> = c
            .query_row(
                "SELECT id FROM nodes WHERE kind = 'conversation' AND key = ?1",
                [&key],
                |r| r.get(0),
            )
            .optional()?;
        match existing {
            Some(into) => merge_node(c, id, into)?,
            None => {
                c.execute("UPDATE nodes SET kind = 'conversation' WHERE id = ?1", [id])?;
            }
        }
        out.renamed += 1;
    }

    type Row = (i64, i64, String, String, String, i64);
    let events: Vec<Row> = {
        let mut st = c.prepare(
            "SELECT id, ts, kind, app, title, duration_ms FROM events
             WHERE kind IN ('focus', 'clipboard')",
        )?;
        let v = st
            .query_map([], |r| {
                Ok((
                    r.get(0)?,
                    r.get(1)?,
                    r.get(2)?,
                    r.get(3)?,
                    r.get(4)?,
                    r.get(5)?,
                ))
            })?
            .collect::<Result<_, _>>()?;
        v
    };
    let titled: std::collections::HashSet<i64> = {
        let mut st = c.prepare(&format!(
            "SELECT DISTINCT en.event_id FROM event_nodes en JOIN nodes n ON n.id = en.node_id
             WHERE n.kind IN ({TITLE_KINDS})"
        ))?;
        let v = st.query_map([], |r| r.get(0))?.collect::<Result<_, _>>()?;
        v
    };
    for (id, ts, kind, app, title, duration_ms) in events {
        if crate::extract::is_editor(&app) {
            continue;
        }
        // A clipboard capture's title is "<what> from <window title>".
        let title = match kind.as_str() {
            "clipboard" => title.split_once(" from ").map(|(_, t)| t).unwrap_or(""),
            _ => title.as_str(),
        };
        let new = crate::extract::work_entities(&app, title);
        if new.is_empty() && !titled.contains(&id) {
            continue;
        }
        let linked: Vec<(i64, String, String)> = {
            let mut st = c.prepare_cached(&format!(
                "SELECT n.id, n.kind, n.key FROM event_nodes en JOIN nodes n ON n.id = en.node_id
                 WHERE en.event_id = ?1 AND n.kind IN ({TITLE_KINDS})"
            ))?;
            let v = st
                .query_map([id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
                .collect::<Result<_, _>>()?;
            v
        };
        // A title no parser reads keeps what it had, except views the old extractor took
        // for conversations (Calendar, Inbox).
        let stale: Vec<i64> = linked
            .iter()
            .filter(|(_, k, key)| match new.is_empty() {
                true => k == "conversation" && crate::extract::is_navigation(key),
                false => !new.iter().any(|e| &e.kind == k && &e.key == key),
            })
            .map(|l| l.0)
            .collect();
        let mut changed = !stale.is_empty();
        for e in &new {
            let known = linked
                .iter()
                .any(|(_, k, key)| k == &e.kind && key == &e.key);
            let minutes = duration_ms as f64 / 60_000.0;
            c.execute(
                "INSERT INTO nodes(kind, key, label, weight, first_seen, last_seen)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?5)
                 ON CONFLICT(kind, key) DO UPDATE SET
                   weight = weight + CASE WHEN ?6 THEN 0 ELSE excluded.weight END,
                   first_seen = min(first_seen, excluded.first_seen),
                   last_seen = max(last_seen, excluded.last_seen)",
                params![e.kind, e.key, e.label, minutes, ts, known],
            )?;
            let node: i64 = c.query_row(
                "SELECT id FROM nodes WHERE kind = ?1 AND key = ?2",
                params![e.kind, e.key],
                |r| r.get(0),
            )?;
            changed |= c.execute(
                "INSERT INTO event_nodes(event_id, node_id, source) VALUES (?1, ?2, 'capture')
                 ON CONFLICT(event_id, node_id) DO UPDATE SET source = 'capture'
                 WHERE source != 'capture'",
                params![id, node],
            )? > 0;
            // What replaces a node takes its place in the threads that node was a member of.
            if e.kind != "person" {
                for old in &stale {
                    c.execute(
                        "INSERT OR IGNORE INTO thread_members(thread_id, node_id, anchor)
                         SELECT thread_id, ?1, 0 FROM thread_members WHERE node_id = ?2",
                        params![node, old],
                    )?;
                }
            }
        }
        for old in &stale {
            c.execute(
                "DELETE FROM event_nodes WHERE event_id = ?1 AND node_id = ?2",
                params![id, old],
            )?;
        }
        out.reparsed += changed as usize;
    }
    out.orphans = c.execute(
        &format!(
            "DELETE FROM nodes WHERE kind IN ({TITLE_KINDS})
               AND NOT EXISTS (SELECT 1 FROM event_nodes en WHERE en.node_id = nodes.id)"
        ),
        [],
    )?;
    Ok(out)
}

/// Folds node `from` into `into`: captures and threads that pointed at one point at the other.
fn merge_node(c: &Connection, from: i64, into: i64) -> Result<()> {
    c.execute(
        "UPDATE OR IGNORE event_nodes SET node_id = ?2 WHERE node_id = ?1",
        params![from, into],
    )?;
    c.execute(
        "UPDATE OR IGNORE thread_members SET node_id = ?2 WHERE node_id = ?1",
        params![from, into],
    )?;
    c.execute(
        "UPDATE nodes SET
           weight = weight + (SELECT weight FROM nodes WHERE id = ?1),
           first_seen = min(first_seen, (SELECT first_seen FROM nodes WHERE id = ?1)),
           last_seen = max(last_seen, (SELECT last_seen FROM nodes WHERE id = ?1))
         WHERE id = ?2",
        params![from, into],
    )?;
    // Rows that could not move (the target already had them) go with the node.
    c.execute("DELETE FROM nodes WHERE id = ?1", [from])?;
    Ok(())
}

/// A commit capture's text starts "<sha> on <branch> (<repo>)" (`Assistant::commit`).
pub(crate) fn parse_commit_head(text: &str) -> Option<(String, String, String)> {
    static HEAD: once_cell::sync::Lazy<regex::Regex> = once_cell::sync::Lazy::new(|| {
        regex::Regex::new(r"^([0-9a-fA-F]{7,40}) on (\S+) \((.+?)\)").unwrap()
    });
    let c = HEAD.captures(text.lines().next()?)?;
    Some((c[1].to_lowercase(), c[2].to_string(), c[3].to_string()))
}

/// Commit captures stored before the `commits` table existed get a row from their text.
/// Ones that don't parse are skipped.
fn backfill_commits(c: &Connection) -> Result<()> {
    let todo: Vec<(i64, i64, String)> = {
        let mut st = c.prepare(
            "SELECT e.id, e.ts, e.text FROM events e
             WHERE e.kind = 'commit'
               AND NOT EXISTS (SELECT 1 FROM commits k WHERE k.event_id = e.id)",
        )?;
        let v = st
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
            .collect::<Result<_, _>>()?;
        v
    };
    for (id, ts, text) in todo {
        if let Some((sha, branch, repo)) = parse_commit_head(&text) {
            c.execute(
                "INSERT OR IGNORE INTO commits(sha, event_id, repo, branch, ts)
                 VALUES (?1, ?2, ?3, ?4, ?5)",
                params![sha, id, repo, branch, ts],
            )?;
        }
    }
    Ok(())
}

pub fn now_ms() -> i64 {
    Utc::now().timestamp_millis()
}

pub fn start_of_today_ms() -> i64 {
    start_of_day_ms(now_ms())
}

/// Local midnight at or before `ms`.
pub fn start_of_day_ms(ms: i64) -> i64 {
    let day = Local
        .timestamp_millis_opt(ms)
        .single()
        .unwrap_or_else(Local::now)
        .date_naive()
        .and_hms_opt(0, 0, 0)
        .unwrap();
    Local
        .from_local_datetime(&day)
        .earliest()
        .map(|d: DateTime<Local>| d.timestamp_millis())
        .unwrap_or(0)
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub struct Pruned {
    pub events: usize,
    pub nodes: usize,
}

impl Store {
    pub fn open(path: &Path) -> Result<Self> {
        let conn = Connection::open(path)?;
        init_schema(&conn)?;
        Ok(Self {
            conn: Arc::new(Mutex::new(conn)),
        })
    }

    #[cfg(test)]
    pub fn open_in_memory() -> Result<Self> {
        let conn = Connection::open_in_memory()?;
        init_schema(&conn)?;
        Ok(Self {
            conn: Arc::new(Mutex::new(conn)),
        })
    }

    /// Direct access for modules that own their own tables (code index, agent tracking).
    pub fn with_conn<R>(&self, f: impl FnOnce(&mut Connection) -> Result<R>) -> Result<R> {
        let mut c = self.conn.lock().unwrap();
        f(&mut c)
    }

    pub fn insert_event(
        &self,
        kind: &str,
        app: &str,
        title: &str,
        text: &str,
        duration_ms: i64,
    ) -> Result<i64> {
        self.insert_event_at(now_ms(), kind, app, title, text, duration_ms)
    }

    pub fn insert_event_at(
        &self,
        ts: i64,
        kind: &str,
        app: &str,
        title: &str,
        text: &str,
        duration_ms: i64,
    ) -> Result<i64> {
        let c = self.conn.lock().unwrap();
        c.execute(
            "INSERT INTO events(ts, kind, app, title, text, duration_ms) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![ts, kind, app, title, text, duration_ms],
        )?;
        Ok(c.last_insert_rowid())
    }

    pub fn is_empty(&self) -> Result<bool> {
        let c = self.conn.lock().unwrap();
        Ok(c.query_row("SELECT COUNT(*) FROM events", [], |r| r.get::<_, i64>(0))? == 0)
    }

    pub fn extend_duration(&self, event_id: i64, extra_ms: i64) -> Result<()> {
        let c = self.conn.lock().unwrap();
        c.execute(
            "UPDATE events SET duration_ms = duration_ms + ?1 WHERE id = ?2",
            params![extra_ms, event_id],
        )?;
        Ok(())
    }

    /// Replaces an event's text (e.g. OCR of a focus window); the FTS trigger reindexes it.
    pub fn set_event_text(&self, event_id: i64, text: &str) -> Result<()> {
        let c = self.conn.lock().unwrap();
        c.execute(
            "UPDATE events SET text = ?1 WHERE id = ?2",
            params![text, event_id],
        )?;
        Ok(())
    }

    pub fn setting(&self, key: &str) -> Result<Option<String>> {
        self.with_conn(|c| {
            Ok(
                c.query_row("SELECT value FROM settings WHERE key = ?1", [key], |r| {
                    r.get(0)
                })
                .optional()?,
            )
        })
    }

    pub fn set_setting(&self, key: &str, value: &str) -> Result<()> {
        self.with_conn(|c| {
            c.execute(
                "INSERT INTO settings(key, value) VALUES (?1, ?2)
                 ON CONFLICT(key) DO UPDATE SET value = excluded.value",
                params![key, value],
            )?;
            Ok(())
        })
    }

    /// Retention: forgets unpinned captures older than `before_ms`, the graph nodes only they
    /// mentioned, threads left empty, and agent and pack logs from then. Pinned captures stay.
    pub fn prune(&self, before_ms: i64) -> Result<Pruned> {
        let p = self.with_conn(|c| {
            let tx = c.transaction()?;
            let events = tx.execute(
                "DELETE FROM events WHERE ts < ?1 AND pinned = 0",
                [before_ms],
            )?;
            let nodes = tx.execute(
                "DELETE FROM nodes WHERE last_seen < ?1
                   AND NOT EXISTS (SELECT 1 FROM event_nodes en WHERE en.node_id = nodes.id)",
                [before_ms],
            )?;
            tx.execute(
                "DELETE FROM threads WHERE last_active < ?1
                   AND NOT EXISTS (SELECT 1 FROM event_threads et WHERE et.thread_id = threads.id)",
                [before_ms],
            )?;
            tx.execute("DELETE FROM context_packs WHERE ts < ?1", [before_ms])?;
            tx.execute("DELETE FROM agent_edits WHERE ts < ?1", [before_ms])?;
            tx.execute("DELETE FROM agent_sessions WHERE started < ?1", [before_ms])?;
            tx.commit()?;
            Ok(Pruned { events, nodes })
        })?;
        if p.events > 0 {
            self.compact(p.events > 500)?;
        }
        Ok(p)
    }

    /// "Delete my data": every capture, the graph, threads and agent logs. The code index
    /// (rebuilt from the repos themselves) and settings stay.
    pub fn delete_all_captures(&self) -> Result<()> {
        self.with_conn(|c| {
            c.execute_batch(
                "BEGIN;
                 DELETE FROM events; DELETE FROM nodes;
                 DELETE FROM threads; DELETE FROM context_packs;
                 DELETE FROM agent_edits; DELETE FROM agent_sessions;
                 COMMIT;",
            )?;
            Ok(())
        })?;
        self.compact(true)
    }

    /// Drops deleted text from the search index and the WAL; with `vacuum`, from the file too.
    fn compact(&self, vacuum: bool) -> Result<()> {
        self.with_conn(|c| {
            c.execute_batch("INSERT INTO events_fts(events_fts) VALUES ('optimize');")?;
            if vacuum {
                c.execute_batch("VACUUM;")?;
            }
            c.execute_batch("PRAGMA wal_checkpoint(TRUNCATE);")?;
            Ok(())
        })
    }

    pub fn set_pinned(&self, event_id: i64, pinned: bool) -> Result<()> {
        let c = self.conn.lock().unwrap();
        c.execute(
            "UPDATE events SET pinned = ?1 WHERE id = ?2",
            params![pinned as i64, event_id],
        )?;
        Ok(())
    }

    pub fn delete_event(&self, event_id: i64) -> Result<()> {
        let c = self.conn.lock().unwrap();
        c.execute("DELETE FROM events WHERE id = ?1", params![event_id])?;
        Ok(())
    }

    /// Attach entities to an event: one node per entity, one `event_nodes` row per link.
    /// Relations between things are derived from these rows on request (graph.rs).
    pub fn link_event(&self, event_id: i64, entities: &[Entity], weight: f64) -> Result<Vec<i64>> {
        let mut c = self.conn.lock().unwrap();
        let tx = c.transaction()?;
        let mut ids = Vec::with_capacity(entities.len());
        for e in entities {
            let id = upsert_node_tx(&tx, e, weight)?;
            tx.execute(
                "INSERT INTO event_nodes(event_id, node_id, source) VALUES (?1, ?2, 'capture')
                 ON CONFLICT(event_id, node_id) DO UPDATE SET source = 'capture'",
                params![event_id, id],
            )?;
            ids.push(id);
        }
        tx.commit()?;
        Ok(ids)
    }

    /// Like `link_event`, for entities a model named (Enrich). They show as mentions and are
    /// never the endpoint of a relation. A link a capture already made stays a capture link.
    pub fn link_event_model(&self, event_id: i64, entities: &[Entity]) -> Result<Vec<i64>> {
        let mut c = self.conn.lock().unwrap();
        let tx = c.transaction()?;
        let mut ids = Vec::with_capacity(entities.len());
        for e in entities {
            let id = upsert_node_tx(&tx, e, 1.0)?;
            tx.execute(
                "INSERT OR IGNORE INTO event_nodes(event_id, node_id, source)
                 VALUES (?1, ?2, 'model')",
                params![event_id, id],
            )?;
            ids.push(id);
        }
        tx.commit()?;
        Ok(ids)
    }

    pub fn attach_nodes(&self, event_id: i64, node_ids: &[i64]) -> Result<()> {
        let c = self.conn.lock().unwrap();
        for id in node_ids {
            c.execute(
                "INSERT OR IGNORE INTO event_nodes(event_id, node_id) VALUES (?1, ?2)",
                params![event_id, id],
            )?;
        }
        Ok(())
    }

    pub fn add_node_weight(&self, node_ids: &[i64], weight: f64) -> Result<()> {
        let c = self.conn.lock().unwrap();
        for id in node_ids {
            c.execute(
                "UPDATE nodes SET weight = weight + ?1, last_seen = ?2 WHERE id = ?3",
                params![weight, now_ms(), id],
            )?;
        }
        Ok(())
    }

    pub fn recent_events(&self, since_ms: i64, limit: usize) -> Result<Vec<Event>> {
        let c = self.conn.lock().unwrap();
        let mut st = c.prepare(
            "SELECT id, ts, kind, app, title, text, duration_ms, pinned FROM events
             WHERE ts >= ?1 ORDER BY ts DESC LIMIT ?2",
        )?;
        let rows = st.query_map(params![since_ms, limit as i64], row_to_event)?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    pub fn pinned_events(&self, limit: usize) -> Result<Vec<Event>> {
        let c = self.conn.lock().unwrap();
        let mut st = c.prepare(
            "SELECT id, ts, kind, app, title, text, duration_ms, pinned FROM events
             WHERE pinned = 1 ORDER BY ts DESC LIMIT ?1",
        )?;
        let rows = st.query_map(params![limit as i64], row_to_event)?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    pub fn get_event(&self, id: i64) -> Result<Option<Event>> {
        let c = self.conn.lock().unwrap();
        Ok(c.query_row(
            "SELECT id, ts, kind, app, title, text, duration_ms, pinned FROM events WHERE id = ?1",
            params![id],
            row_to_event,
        )
        .optional()?)
    }

    /// Full-text search over titles, captured text, and app names.
    pub fn search(&self, query: &str, limit: usize) -> Result<Vec<Event>> {
        let q = fts_query(query);
        if q.is_empty() {
            return Ok(vec![]);
        }
        let c = self.conn.lock().unwrap();
        let mut st = c.prepare(
            "SELECT e.id, e.ts, e.kind, e.app, e.title, e.text, e.duration_ms, e.pinned
             FROM events_fts f JOIN events e ON e.id = f.rowid
             WHERE events_fts MATCH ?1
             ORDER BY bm25(events_fts) + (e.pinned * -2.0) LIMIT ?2",
        )?;
        let rows = st.query_map(params![q, limit as i64], row_to_event)?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// Minutes of focused time per app since a timestamp.
    pub fn app_time(&self, since_ms: i64) -> Result<Vec<AppTime>> {
        self.app_time_between(since_ms, i64::MAX)
    }

    pub fn app_time_between(&self, since_ms: i64, until_ms: i64) -> Result<Vec<AppTime>> {
        let c = self.conn.lock().unwrap();
        let mut st = c.prepare(
            "SELECT app, SUM(duration_ms) / 60000.0 AS mins FROM events
             WHERE kind = 'focus' AND ts >= ?1 AND ts < ?2 GROUP BY app ORDER BY mins DESC LIMIT 15",
        )?;
        let rows = st.query_map(params![since_ms, until_ms], |r| {
            Ok(AppTime {
                app: r.get(0)?,
                minutes: r.get(1)?,
            })
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// A thread's captures, newest first.
    pub fn thread_events(&self, thread_id: i64, limit: usize) -> Result<Vec<Event>> {
        let c = self.conn.lock().unwrap();
        let mut st = c.prepare(
            "SELECT e.id, e.ts, e.kind, e.app, e.title, e.text, e.duration_ms, e.pinned
             FROM event_threads et JOIN events e ON e.id = et.event_id
             WHERE et.thread_id = ?1 ORDER BY e.ts DESC LIMIT ?2",
        )?;
        let rows = st.query_map(params![thread_id, limit as i64], row_to_event)?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// Events in [since, until), oldest first.
    pub fn events_between(&self, since_ms: i64, until_ms: i64, limit: usize) -> Result<Vec<Event>> {
        let c = self.conn.lock().unwrap();
        let mut st = c.prepare(
            "SELECT id, ts, kind, app, title, text, duration_ms, pinned FROM events
             WHERE ts >= ?1 AND ts < ?2 ORDER BY ts ASC LIMIT ?3",
        )?;
        let rows = st.query_map(params![since_ms, until_ms, limit as i64], row_to_event)?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// Nodes ranked by attention (focus minutes + mentions) within a window.
    pub fn top_nodes_between(&self, since_ms: i64, until_ms: i64, n: usize) -> Result<Vec<Node>> {
        let c = self.conn.lock().unwrap();
        let mut st = c.prepare(
            "SELECT n.id, n.kind, n.key, n.label,
                    SUM(e.duration_ms) / 60000.0 + COUNT(*) * 0.5 AS w, MAX(e.ts)
             FROM event_nodes en
             JOIN events e ON e.id = en.event_id
             JOIN nodes n ON n.id = en.node_id
             WHERE e.ts >= ?1 AND e.ts < ?2
             GROUP BY n.id ORDER BY w DESC LIMIT ?3",
        )?;
        let rows = st.query_map(params![since_ms, until_ms, n as i64], |r| {
            Ok(Node {
                id: r.get(0)?,
                kind: r.get(1)?,
                key: r.get(2)?,
                label: r.get(3)?,
                weight: r.get(4)?,
                last_seen: r.get(5)?,
            })
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// Repos attached to a set of events, most frequent first.
    pub fn repos_for_events(&self, ids: &[i64]) -> Result<Vec<String>> {
        if ids.is_empty() {
            return Ok(vec![]);
        }
        let c = self.conn.lock().unwrap();
        let list = ids
            .iter()
            .map(|i| i.to_string())
            .collect::<Vec<_>>()
            .join(",");
        let sql = format!(
            "SELECT n.label, COUNT(*) AS c FROM event_nodes en JOIN nodes n ON n.id = en.node_id
             WHERE n.kind = 'repo' AND en.event_id IN ({list}) GROUP BY n.id ORDER BY c DESC"
        );
        let mut st = c.prepare(&sql)?;
        let rows = st.query_map([], |r| r.get::<_, String>(0))?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// Timestamp of the latest event strictly before `before_ms`.
    pub fn last_event_before(&self, before_ms: i64) -> Result<Option<i64>> {
        let c = self.conn.lock().unwrap();
        Ok(c.query_row(
            "SELECT MAX(ts) FROM events WHERE ts < ?1",
            params![before_ms],
            |r| r.get(0),
        )?)
    }

    pub fn find_nodes(&self, query: &str, limit: usize) -> Result<Vec<Node>> {
        let c = self.conn.lock().unwrap();
        let like = format!("%{}%", query.to_lowercase());
        let mut st = c.prepare(
            "SELECT id, kind, key, label, weight, last_seen FROM nodes
             WHERE lower(label) LIKE ?1 OR key LIKE ?1 ORDER BY weight DESC LIMIT ?2",
        )?;
        let rows = st.query_map(params![like, limit as i64], |r| {
            Ok(Node {
                id: r.get(0)?,
                kind: r.get(1)?,
                key: r.get(2)?,
                label: r.get(3)?,
                weight: r.get(4)?,
                last_seen: r.get(5)?,
            })
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// Records the commit behind a commit capture. Ignored unless `sha` is 7 to 40 hex digits.
    pub fn insert_commit(
        &self,
        sha: &str,
        event_id: i64,
        repo: &str,
        branch: &str,
        ts: i64,
    ) -> Result<()> {
        let sha = sha.trim().to_lowercase();
        if !is_sha(&sha) {
            return Ok(());
        }
        let c = self.conn.lock().unwrap();
        c.execute(
            "INSERT OR IGNORE INTO commits(sha, event_id, repo, branch, ts)
             VALUES (?1, ?2, ?3, ?4, ?5)",
            params![sha, event_id, repo, branch, ts],
        )?;
        Ok(())
    }

    /// The commit whose SHA starts with `prefix` (at least 7 hex digits), newest first. A full
    /// SHA also finds a commit stored under its short form.
    pub fn commit_by_prefix(&self, prefix: &str) -> Result<Option<CommitRow>> {
        let p = prefix.trim().to_lowercase();
        if !is_sha(&p) {
            return Ok(None);
        }
        let c = self.conn.lock().unwrap();
        Ok(c.query_row(
            "SELECT sha, event_id, repo, branch, ts FROM commits
             WHERE (sha >= ?1 AND sha < ?1 || 'g') OR ?1 LIKE sha || '%'
             ORDER BY ts DESC LIMIT 1",
            params![p],
            |r| {
                Ok(CommitRow {
                    sha: r.get(0)?,
                    event_id: r.get(1)?,
                    repo: r.get(2)?,
                    branch: r.get(3)?,
                    ts: r.get(4)?,
                })
            },
        )
        .optional()?)
    }

    pub fn put_embedding(&self, event_id: i64, v: &[f32]) -> Result<()> {
        let bytes: Vec<u8> = v.iter().flat_map(|f| f.to_le_bytes()).collect();
        let c = self.conn.lock().unwrap();
        c.execute(
            "INSERT OR REPLACE INTO embeddings(event_id, dim, vec) VALUES (?1, ?2, ?3)",
            params![event_id, v.len() as i64, bytes],
        )?;
        Ok(())
    }

    /// Brute-force cosine search. Fine for a personal store (tens of thousands of rows).
    pub fn nearest(&self, q: &[f32], k: usize) -> Result<Vec<(f32, i64)>> {
        let c = self.conn.lock().unwrap();
        let mut st = c.prepare("SELECT event_id, vec FROM embeddings WHERE dim = ?1")?;
        let mut scored: Vec<(f32, i64)> = st
            .query_map(params![q.len() as i64], |r| {
                let id: i64 = r.get(0)?;
                let b: Vec<u8> = r.get(1)?;
                Ok((id, b))
            })?
            .filter_map(|r| r.ok())
            .map(|(id, b)| {
                let v: Vec<f32> = b
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .map(|c| f32::from_le_bytes(*c))
                    .collect();
                (cosine(q, &v), id)
            })
            .collect();
        scored.sort_by(|a, b| b.0.partial_cmp(&a.0).unwrap_or(std::cmp::Ordering::Equal));
        scored.truncate(k);
        Ok(scored)
    }
}

/// 7 to 40 hex digits: a git SHA or a usable prefix of one.
pub fn is_sha(s: &str) -> bool {
    (7..=40).contains(&s.len()) && s.bytes().all(|b| b.is_ascii_hexdigit())
}

fn upsert_node_tx(c: &Connection, e: &Entity, weight: f64) -> Result<i64> {
    let now = now_ms();
    c.execute(
        "INSERT INTO nodes(kind, key, label, weight, first_seen, last_seen) VALUES (?1, ?2, ?3, ?4, ?5, ?5)
         ON CONFLICT(kind, key) DO UPDATE SET weight = weight + excluded.weight, last_seen = excluded.last_seen",
        params![e.kind, e.key, e.label, weight, now],
    )?;
    let id: i64 = c.query_row(
        "SELECT id FROM nodes WHERE kind = ?1 AND key = ?2",
        params![e.kind, e.key],
        |r| r.get(0),
    )?;
    Ok(id)
}

fn row_to_event(r: &rusqlite::Row<'_>) -> rusqlite::Result<Event> {
    Ok(Event {
        id: r.get(0)?,
        ts: r.get(1)?,
        kind: r.get(2)?,
        app: r.get(3)?,
        title: r.get(4)?,
        text: r.get(5)?,
        duration_ms: r.get(6)?,
        pinned: r.get::<_, i64>(7)? != 0,
    })
}

/// Turn free text into a safe FTS5 query: quoted terms OR'd together.
fn fts_query(q: &str) -> String {
    q.split(|c: char| !c.is_alphanumeric() && c != '_' && c != '-')
        .filter(|t| t.len() > 1)
        .map(|t| format!("\"{}\"", t.replace('"', "")))
        .collect::<Vec<_>>()
        .join(" OR ")
}

fn cosine(a: &[f32], b: &[f32]) -> f32 {
    let (mut dot, mut na, mut nb) = (0f32, 0f32, 0f32);
    for (x, y) in a.iter().zip(b) {
        dot += x * y;
        na += x * x;
        nb += y * y;
    }
    if na == 0.0 || nb == 0.0 {
        0.0
    } else {
        dot / (na.sqrt() * nb.sqrt())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::extract::Entity;

    #[test]
    fn set_event_text_makes_ocr_text_searchable() {
        let s = Store::open_in_memory().unwrap();
        let ev = s.insert_event("focus", "Chrome", "Jira", "", 3000).unwrap();
        s.set_event_text(ev, "CLAIM-482 NullPointerException in ClaimService")
            .unwrap();
        let hits = s.search("NullPointerException", 10).unwrap();
        assert_eq!(hits.iter().map(|e| e.id).collect::<Vec<_>>(), vec![ev]);
    }

    #[test]
    fn linking_many_entities_is_linear() {
        let s = Store::open_in_memory().unwrap();
        let id = s
            .insert_event_at(1_000, "commit", "git", "c", "", 0)
            .unwrap();
        let ents: Vec<_> = (0..60)
            .map(|i| Entity::new("file", &format!("f{i}.rs")))
            .collect();
        s.link_event(id, &ents, 1.0).unwrap();
        let (en, tables): (i64, i64) = s
            .with_conn(|c| {
                Ok((
                    c.query_row("SELECT COUNT(*) FROM event_nodes", [], |r| r.get(0))?,
                    c.query_row(
                        "SELECT COUNT(*) FROM sqlite_master WHERE name = 'edges'",
                        [],
                        |r| r.get(0),
                    )?,
                ))
            })
            .unwrap();
        assert_eq!((en, tables), (60, 0));
    }

    #[test]
    fn top_nodes_respect_the_window() {
        let s = Store::open_in_memory().unwrap();
        let old = s.insert_event_at(1_000, "note", "", "old", "", 0).unwrap();
        s.link_event(old, &[Entity::new("ticket", "OLD-1")], 1.0)
            .unwrap();
        let new = s.insert_event_at(9_000, "note", "", "new", "", 0).unwrap();
        s.link_event(new, &[Entity::new("ticket", "NEW-2")], 1.0)
            .unwrap();
        let top = s.top_nodes_between(5_000, 10_000, 10).unwrap();
        let keys: Vec<&str> = top.iter().map(|n| n.key.as_str()).collect();
        assert_eq!(keys, ["new-2"]);
    }

    #[test]
    fn migrate_drops_an_old_edges_table() {
        let s = Store::open_in_memory().unwrap();
        s.with_conn(|c| {
            c.execute_batch("CREATE TABLE edges (src INTEGER, dst INTEGER, rel TEXT)")?;
            migrate(c)?;
            migrate(c)?;
            let n: i64 = c.query_row(
                "SELECT COUNT(*) FROM sqlite_master WHERE name = 'edges'",
                [],
                |r| r.get(0),
            )?;
            assert_eq!(n, 0);
            Ok(())
        })
        .unwrap();
    }

    #[test]
    fn backfill_parses_old_commit_events() {
        let s = Store::open_in_memory().unwrap();
        let good = s
            .insert_event_at(
                5_000,
                "commit",
                "git",
                "gizmo: subject",
                "cb1d17c on main (gizmo)

subject",
                0,
            )
            .unwrap();
        s.insert_event_at(
            6_000,
            "commit",
            "git",
            "x",
            "fix(intake): retry

Files:",
            0,
        )
        .unwrap();
        s.insert_event_at(7_000, "commit", "git", "x", "work on main (gizmo)", 0)
            .unwrap();
        s.with_conn(|c| {
            migrate(c)?;
            migrate(c)
        })
        .unwrap();
        let rows: Vec<(String, i64, String, String, i64)> = s
            .with_conn(|c| {
                let mut st = c.prepare("SELECT sha, event_id, repo, branch, ts FROM commits")?;
                let v = st
                    .query_map([], |r| {
                        Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?))
                    })?
                    .collect::<Result<_, _>>()?;
                Ok(v)
            })
            .unwrap();
        assert_eq!(
            rows,
            vec![("cb1d17c".into(), good, "gizmo".into(), "main".into(), 5_000)]
        );
        // A full SHA finds the short one stored before full SHAs were sent, and the reverse.
        let full = "cb1d17c0123456789abcdef0123456789abcdef0";
        assert_eq!(s.commit_by_prefix(full).unwrap().unwrap().event_id, good);
        assert_eq!(
            s.commit_by_prefix("cb1d17c").unwrap().unwrap().sha,
            "cb1d17c"
        );
        assert!(s.commit_by_prefix("cb1d1").unwrap().is_none(), "too short");
        assert!(s.commit_by_prefix("%%%%%%%").unwrap().is_none());
    }

    #[test]
    fn commit_rows_go_when_their_capture_is_deleted() {
        let s = Store::open_in_memory().unwrap();
        s.insert_event_at(5_000, "commit", "git", "t", "cb1d17c on main (gizmo)", 0)
            .unwrap();
        s.with_conn(|c| migrate(c)).unwrap();
        s.delete_all_captures().unwrap();
        assert!(s.commit_by_prefix("cb1d17c").unwrap().is_none());
    }

    #[test]
    fn migration_keeps_conversations_the_parser_cannot_read() {
        let s = Store::open_in_memory().unwrap();
        // An app whose titles no parser knows, with a conversation link from the old extractor.
        let odd = s
            .insert_event_at(1_000, "focus", "Mailbird", "Budget review", "", 0)
            .unwrap();
        s.link_event(odd, &[Entity::new("thread", "Budget review")], 0.0)
            .unwrap();
        // A navigation view the old extractor took for a conversation.
        let nav = s
            .insert_event_at(2_000, "focus", "Mailbird", "Calendar", "", 0)
            .unwrap();
        s.link_event(nav, &[Entity::new("thread", "Calendar")], 0.0)
            .unwrap();
        s.with_conn(|c| {
            c.execute_batch("PRAGMA user_version = 0")?;
            migrate(c)
        })
        .unwrap();
        let kinds = |e: i64| -> Vec<String> {
            s.with_conn(|c| {
                let mut st = c.prepare(
                    "SELECT n.kind || ':' || n.key FROM event_nodes en
                     JOIN nodes n ON n.id = en.node_id WHERE en.event_id = ?1",
                )?;
                let v = st.query_map([e], |r| r.get(0))?.collect::<Result<_, _>>()?;
                Ok(v)
            })
            .unwrap()
        };
        assert_eq!(kinds(odd), ["conversation:budget review"]);
        assert!(kinds(nav).is_empty());
    }

    #[test]
    fn migration_reshapes_old_nodes() {
        let s = Store::open_in_memory().unwrap();
        // An old-shape store: app and domain nodes, Teams/Outlook entities of kind `thread`,
        // office and Figma windows recorded as pages.
        let teams = s
            .insert_event_at(
                1_000,
                "focus",
                "Teams",
                "Chat | Ross Geller | Microsoft Teams",
                "",
                60_000,
            )
            .unwrap();
        s.link_event(
            teams,
            &[
                Entity::new("app", "Teams"),
                Entity::new("thread", "Ross Geller"),
                Entity::new("ticket", "CLAIM-482"),
            ],
            0.0,
        )
        .unwrap();
        let word = s
            .insert_event_at(
                2_000,
                "focus",
                "Word",
                "Q3 pricing.docx - Word",
                "",
                120_000,
            )
            .unwrap();
        s.link_event(
            word,
            &[
                Entity::new("app", "Word"),
                Entity::new("page", "Q3 pricing.docx"),
                Entity::new("ticket", "CLAIM-482"),
            ],
            0.0,
        )
        .unwrap();
        let figma = s
            .insert_event_at(
                3_000,
                "focus",
                "Edge",
                "Claims flow – Figma - Profile 1 - Microsoft Edge",
                "",
                0,
            )
            .unwrap();
        s.link_event(figma, &[Entity::new("page", "Claims flow – Figma")], 0.0)
            .unwrap();
        let web = s
            .insert_event_at(
                4_000,
                "focus",
                "Edge",
                "Rust book - Profile 1 - Microsoft Edge",
                "",
                0,
            )
            .unwrap();
        s.link_event(
            web,
            &[
                Entity::new("page", "Rust book"),
                Entity::new("domain", "rust-lang.org"),
            ],
            0.0,
        )
        .unwrap();
        // A clipboard capture carries the nodes of the window it was copied from.
        let clip = s
            .insert_event_at(
                2_500,
                "clipboard",
                "Word",
                "text from Q3 pricing.docx - Word",
                "x",
                0,
            )
            .unwrap();
        s.link_event(clip, &[Entity::new("page", "Q3 pricing.docx")], 0.0)
            .unwrap();
        // An Enrich result from before links carried their source.
        let note = s
            .insert_event_at(5_000, "note", "", "n", "ask Ross", 0)
            .unwrap();
        s.link_event(
            note,
            &[
                Entity::new("person", "Ross"),
                Entity::new("topic", "pricing"),
            ],
            1.0,
        )
        .unwrap();
        for e in [teams, word] {
            crate::threads::assign(&s, e, true).unwrap();
        }
        let thread: i64 = s
            .with_conn(|c| {
                Ok(c.query_row(
                    "SELECT thread_id FROM event_threads WHERE event_id = ?1",
                    [word],
                    |r| r.get(0),
                )?)
            })
            .unwrap();
        s.with_conn(|c| {
            // As an old store had them: a model link indistinguishable from a capture, a
            // conversation node already present under the new kind, and version 0.
            c.execute_batch(
                "INSERT INTO nodes(kind, key, label, first_seen, last_seen)
                   VALUES ('conversation', 'ross geller', 'Ross Geller', 1, 1);
                 PRAGMA user_version = 0;",
            )?;
            c.execute(
                "INSERT OR IGNORE INTO thread_members(thread_id, node_id, anchor)
                 SELECT ?1, id, 0 FROM nodes WHERE kind IN ('thread', 'page')",
                [thread],
            )?;
            migrate(c)?;
            migrate(c)
        })
        .unwrap();

        let linked = |event: i64| -> Vec<String> {
            s.with_conn(|c| {
                let mut st = c.prepare(
                    "SELECT n.kind || ':' || n.key || ':' || en.source FROM event_nodes en
                     JOIN nodes n ON n.id = en.node_id WHERE en.event_id = ?1 ORDER BY 1",
                )?;
                let v = st
                    .query_map([event], |r| r.get(0))?
                    .collect::<Result<_, _>>()?;
                Ok(v)
            })
            .unwrap()
        };
        assert_eq!(
            linked(teams),
            [
                "conversation:ross geller:capture",
                "person:ross geller:capture",
                "ticket:claim-482:capture"
            ]
        );
        assert_eq!(
            linked(word),
            [
                "document:q3 pricing.docx:capture",
                "ticket:claim-482:capture"
            ]
        );
        assert_eq!(linked(clip), ["document:q3 pricing.docx:capture"]);
        assert_eq!(linked(figma), ["design:claims flow:capture"]);
        assert_eq!(linked(web), ["page:rust book:capture"]);
        assert_eq!(linked(note), ["person:ross:model", "topic:pricing:model"]);

        let (kinds, members, threads, ver): (String, String, i64, i64) = s
            .with_conn(|c| {
                Ok((
                    c.query_row("SELECT group_concat(k, ',') FROM (SELECT DISTINCT kind AS k FROM nodes ORDER BY 1)", [], |r| r.get(0))?,
                    c.query_row(
                        "SELECT group_concat(k, ',') FROM (SELECT n.kind || ':' || n.key AS k
                         FROM thread_members m JOIN nodes n ON n.id = m.node_id
                         WHERE m.thread_id = ?1 ORDER BY 1)",
                        [thread],
                        |r| r.get(0),
                    )?,
                    c.query_row("SELECT COUNT(*) FROM event_threads WHERE thread_id = ?1", [thread], |r| r.get(0))?,
                    c.query_row("PRAGMA user_version", [], |r| r.get(0))?,
                ))
            })
            .unwrap();
        assert_eq!(
            kinds,
            "conversation,design,document,page,person,ticket,topic"
        );
        assert_eq!(
            members,
            "conversation:ross geller,design:claims flow,document:q3 pricing.docx,page:rust book,ticket:claim-482"
        );
        assert_eq!(threads, 2, "both captures stay on their thread");
        assert_eq!(ver, 1);
    }

    #[test]
    fn enrich_links_are_model_sourced() {
        let s = Store::open_in_memory().unwrap();
        let e = s
            .insert_event_at(1_000, "note", "", "n", "ask Ross", 0)
            .unwrap();
        s.link_event_model(
            e,
            &[
                Entity::new("person", "Ross"),
                Entity::new("topic", "pricing"),
            ],
        )
        .unwrap();
        let sources = |s: &Store| -> Vec<String> {
            s.with_conn(|c| {
                let mut st = c.prepare(
                    "SELECT n.kind || ':' || en.source FROM event_nodes en
                     JOIN nodes n ON n.id = en.node_id ORDER BY 1",
                )?;
                let v = st.query_map([], |r| r.get(0))?.collect::<Result<_, _>>()?;
                Ok(v)
            })
            .unwrap()
        };
        assert_eq!(sources(&s), ["person:model", "topic:model"]);
        // Seen in a title later: the link becomes a capture fact; the reverse never downgrades.
        s.link_event(e, &[Entity::new("person", "Ross")], 0.0)
            .unwrap();
        s.link_event_model(e, &[Entity::new("person", "Ross")])
            .unwrap();
        assert_eq!(sources(&s), ["person:capture", "topic:model"]);
    }

    #[test]
    fn embeddings_nearest() {
        let s = Store::open_in_memory().unwrap();
        let a = s.insert_event("note", "", "a", "alpha", 0).unwrap();
        let b = s.insert_event("note", "", "b", "beta", 0).unwrap();
        s.put_embedding(a, &[1.0, 0.0]).unwrap();
        s.put_embedding(b, &[0.0, 1.0]).unwrap();
        let n = s.nearest(&[0.9, 0.1], 1).unwrap();
        assert_eq!(n[0].1, a);
    }

    #[test]
    fn fts_query_is_sanitized() {
        assert_eq!(
            fts_query("why is \"foo\" broken?"),
            "\"why\" OR \"is\" OR \"foo\" OR \"broken\""
        );
    }

    #[test]
    fn prune_forgets_old_unpinned_captures_and_what_only_they_mentioned() {
        let s = Store::open_in_memory().unwrap();
        let old = s
            .insert_event_at(1_000, "focus", "app", "old page", "secret plans", 0)
            .unwrap();
        s.link_event(old, &[crate::extract::Entity::new("page", "Old page")], 0.5)
            .unwrap();
        let kept = s
            .insert_event_at(1_500, "note", "", "pinned note", "keep me", 0)
            .unwrap();
        s.set_pinned(kept, true).unwrap();
        let new = s
            .insert_event_at(9_000, "focus", "app", "new page", "", 0)
            .unwrap();
        s.link_event(new, &[crate::extract::Entity::new("page", "New page")], 0.5)
            .unwrap();
        s.with_conn(|c| {
            c.execute(
                "UPDATE nodes SET last_seen = 1000 WHERE key = 'old page'",
                [],
            )?;
            Ok(())
        })
        .unwrap();

        let p = s.prune(5_000).unwrap();
        assert_eq!(
            p,
            Pruned {
                events: 1,
                nodes: 1
            }
        );
        let ids: Vec<i64> = s
            .with_conn(|c| {
                let mut st = c.prepare("SELECT id FROM events ORDER BY id")?;
                let v = st.query_map([], |r| r.get(0))?.collect::<Result<_, _>>()?;
                Ok(v)
            })
            .unwrap();
        assert_eq!(ids, vec![kept, new]);
        assert!(
            s.search("secret", 10).unwrap().is_empty(),
            "gone from search too"
        );
        assert_eq!(
            s.prune(5_000).unwrap(),
            Pruned {
                events: 0,
                nodes: 0
            }
        );
    }

    #[test]
    fn delete_all_captures_empties_everything_but_settings() {
        let s = Store::open_in_memory().unwrap();
        let e = s
            .insert_event_at(1_000, "clipboard", "", "copied", "hello", 0)
            .unwrap();
        s.link_event(e, &[crate::extract::Entity::new("ticket", "ABC-1")], 0.5)
            .unwrap();
        s.set_setting("x", "1").unwrap();
        s.delete_all_captures().unwrap();
        let n: i64 = s
            .with_conn(|c| {
                Ok(c.query_row(
                    "SELECT (SELECT COUNT(*) FROM events) + (SELECT COUNT(*) FROM nodes)",
                    [],
                    |r| r.get(0),
                )?)
            })
            .unwrap();
        assert_eq!(n, 0);
        assert!(s.search("hello", 10).unwrap().is_empty());
        assert_eq!(s.setting("x").unwrap().as_deref(), Some("1"));
    }
}
