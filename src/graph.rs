//! The work graph: a closed vocabulary of relations, each one a query over facts Gizmo already
//! stores (`events`, `event_nodes`, `event_threads`, `thread_members`, `commits`, the code index,
//! packs and agent edits). No relation is stored as an edge, and every result row says which
//! capture, commit or index proves it.
//!
//! To add a relation: add it to `Rel`, write its query here, and add a test in `graph::tests`.

use anyhow::Result;
use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;

use crate::code::index::{row_to_symbol, Symbol, SYMBOL_SELECT};
use crate::code::join::{symbol_entity, symbols_in_text};
use crate::store::{is_sha, Store};

/// Node kinds, as `extract.rs` and the capture paths make them. Core (every tool): `ticket`,
/// `pr`, `issue`, `conversation`, `meeting`, `document`, `design`, `page`, `file`, `person`.
/// Code: the kinds below. Model-made (Enrich; mentions only): `topic`, `system`, `decision`.
/// A name that matches several kinds resolves to a code kind first.
pub const CODE_KINDS: &[&str] = &["file", "symbol", "repo", "branch", "error"];

/// What a relation query is asked about.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Subject {
    /// A row in `nodes`.
    Node(i64),
    /// A work thread.
    Thread(i64),
    /// A commit, by the SHA stored in `commits`.
    Commit(String),
}

#[derive(Debug, Serialize, Clone, Copy, PartialEq, Eq, Hash)]
#[serde(rename_all = "snake_case")]
pub enum Rel {
    /// A capture names the subject.
    Mentions,
    /// A subject belongs to a thread.
    PartOf,
    /// A ticket or branch identifies a thread.
    Anchors,
    /// Time in front of the subject.
    WorkedOn,
    /// The subject came up in a conversation or meeting.
    DiscussedIn,
    /// A person is in a conversation or meeting.
    With,
    /// Clipboard text taken while the subject was in front.
    CopiedFrom,
    /// A context pack handed the file to an agent.
    Given,
    /// An agent session edited the file.
    Edited,
    /// A file defines a symbol.
    Defines,
    /// A symbol calls another (matched by name).
    Calls,
    /// Files that change in the same commits.
    Cochanges,
    /// A commit changed a file or symbol.
    Modifies,
    /// A thread's work reached a file.
    Touches,
    /// An error's stack frames resolve to a symbol.
    PointsAt,
    /// Why links: a commit names a ticket (in its message or its branch).
    Implements,
    /// Why links: the prompt an agent was given just before it edited a file.
    AskedFor,
    /// Why links (probable): a note, conversation, meeting or document about the commit's
    /// ticket or files in the days before it.
    DecidedIn,
}

impl Rel {
    pub const ALL: [Rel; 18] = [
        Rel::Mentions,
        Rel::PartOf,
        Rel::Anchors,
        Rel::WorkedOn,
        Rel::DiscussedIn,
        Rel::With,
        Rel::CopiedFrom,
        Rel::Given,
        Rel::Edited,
        Rel::Defines,
        Rel::Calls,
        Rel::Cochanges,
        Rel::Modifies,
        Rel::Touches,
        Rel::PointsAt,
        Rel::Implements,
        Rel::AskedFor,
        Rel::DecidedIn,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Rel::Mentions => "mentions",
            Rel::PartOf => "part_of",
            Rel::Anchors => "anchors",
            Rel::WorkedOn => "worked_on",
            Rel::DiscussedIn => "discussed_in",
            Rel::With => "with",
            Rel::CopiedFrom => "copied_from",
            Rel::Given => "given",
            Rel::Edited => "edited",
            Rel::Defines => "defines",
            Rel::Calls => "calls",
            Rel::Cochanges => "cochanges",
            Rel::Modifies => "modifies",
            Rel::Touches => "touches",
            Rel::PointsAt => "points_at",
            Rel::Implements => "implements",
            Rel::AskedFor => "asked_for",
            Rel::DecidedIn => "decided_in",
        }
    }

    pub fn parse(s: &str) -> Option<Rel> {
        Rel::ALL.into_iter().find(|r| r.name() == s.trim())
    }

    /// How a group of rows reads from the subject's side, for people and for agents.
    pub fn heading(self, outgoing: bool) -> &'static str {
        match (self, outgoing) {
            (Rel::Mentions, true) => "Mentions",
            (Rel::Mentions, false) => "Mentioned in",
            (Rel::PartOf, true) => "Part of",
            (Rel::PartOf, false) => "Includes",
            (Rel::Anchors, true) => "Anchors",
            (Rel::Anchors, false) => "Anchored by",
            (Rel::WorkedOn, _) => "Worked on in",
            (Rel::DiscussedIn, true) => "Discussed in",
            (Rel::DiscussedIn, false) => "Discussed here",
            (Rel::With, true) => "With",
            (Rel::With, false) => "In conversations",
            (Rel::CopiedFrom, _) => "Copied from it",
            (Rel::Given, _) => "Given to agents",
            (Rel::Edited, _) => "Edited by",
            (Rel::Defines, true) => "Defines",
            (Rel::Defines, false) => "Defined in",
            (Rel::Calls, true) => "Calls",
            (Rel::Calls, false) => "Called by",
            (Rel::Cochanges, _) => "Changes with",
            (Rel::Modifies, true) => "Modifies",
            (Rel::Modifies, false) => "Modified by",
            (Rel::Touches, _) => "Touches",
            (Rel::PointsAt, _) => "Points at",
            (Rel::Implements, true) => "Implements",
            (Rel::Implements, false) => "Implemented by",
            (Rel::AskedFor, true) => "Asked for",
            (Rel::AskedFor, false) => "Asked for in",
            (Rel::DecidedIn, true) => "Decided in",
            (Rel::DecidedIn, false) => "Led to",
        }
    }
}

/// The other end of a relation. `id` is the `nodes` row (or the thread id for kind `thread`)
/// when there is one; captures, commits, packs, sessions and apps are named by `key` alone.
#[derive(Debug, Serialize, Clone, PartialEq)]
pub struct NodeRef {
    pub kind: String,
    pub key: String,
    pub label: String,
    pub id: Option<i64>,
}

#[derive(Debug, Serialize, Clone)]
pub struct Related {
    pub rel: Rel,
    /// `rel` as read from the subject: "Called by", "Part of" (`Rel::heading`).
    pub heading: &'static str,
    /// True when the relation reads subject → node.
    pub outgoing: bool,
    pub node: NodeRef,
    pub count: i64,
    /// Unix millis of the latest evidence; 0 for facts from the code index.
    pub last: i64,
    /// "#<event id>", "commit <sha7>", "pack #<id>", "session <id8>", "code index",
    /// "git log ×<n>". Never empty.
    pub evidence: Vec<String>,
    /// Inferred rather than seen: name-based call matches, links a model made.
    pub derived: bool,
    /// Focus minutes, for `worked_on`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub minutes: Option<i64>,
}

/// One `/api/related` request: exactly one of `node`, `thread`, `commit` or `name`.
#[derive(Debug, Default, Clone, Deserialize)]
pub struct Lookup {
    pub node: Option<i64>,
    pub thread: Option<i64>,
    /// A SHA or a prefix of at least 7 digits.
    pub commit: Option<String>,
    /// Free text: resolved with `resolve`; the best match is the subject.
    pub name: Option<String>,
    /// Comma-separated relation names; all when absent.
    pub rels: Option<String>,
    pub limit: Option<usize>,
}

#[derive(Debug, Serialize)]
pub struct Answer {
    pub subject: NodeRef,
    /// Other things the name could mean, best first.
    pub alternatives: Vec<NodeRef>,
    pub related: Vec<Related>,
}

/// Answers a lookup. None when nothing matches; an error when `rels` names no known relation.
pub fn lookup(store: &Store, q: &Lookup) -> Result<Option<Answer>> {
    let rels: Vec<Rel> = match q.rels.as_deref().map(str::trim).filter(|r| !r.is_empty()) {
        Some(list) => {
            let rels: Vec<Rel> = list.split(',').filter_map(Rel::parse).collect();
            if rels.is_empty() {
                anyhow::bail!(
                    "unknown relation '{list}'; known: {}",
                    Rel::ALL.map(Rel::name).join(", ")
                );
            }
            rels
        }
        None => vec![],
    };
    let mut candidates = if let Some(id) = q.node {
        vec![Subject::Node(id)]
    } else if let Some(id) = q.thread {
        vec![Subject::Thread(id)]
    } else if let Some(sha) = &q.commit {
        store
            .commit_by_prefix(sha)?
            .map(|k| Subject::Commit(k.sha))
            .into_iter()
            .collect()
    } else if let Some(name) = &q.name {
        resolve(store, name)?
    } else {
        vec![]
    }
    .into_iter();
    let Some(subject) = candidates.next() else {
        return Ok(None);
    };
    let Some(described) = describe(store, &subject)? else {
        return Ok(None);
    };
    let mut alternatives = Vec::new();
    for other in candidates {
        alternatives.extend(describe(store, &other)?);
    }
    Ok(Some(Answer {
        subject: described,
        alternatives,
        related: related(store, &subject, &rels, q.limit.unwrap_or(25).clamp(1, 100))?,
    }))
}

/// Evidence ids kept per row.
const EVIDENCE_MAX: usize = 3;
/// Most recent links read for one relation of one subject. Counts are over these.
const SCAN_MAX: i64 = 20_000;

/// Typed relations of `subject`, at most `limit_per_rel` rows for each relation, newest first.
/// Empty `rels` means all. A relation that doesn't apply to the subject's kind gives nothing.
pub fn related(
    store: &Store,
    subject: &Subject,
    rels: &[Rel],
    limit_per_rel: usize,
) -> Result<Vec<Related>> {
    let rels = if rels.is_empty() { &Rel::ALL[..] } else { rels };
    let mut out = Vec::new();
    if limit_per_rel == 0 {
        return Ok(out);
    }
    let Some(me) = describe(store, subject)? else {
        return Ok(out);
    };
    for rel in rels {
        let mut rows = if *rel == Rel::PointsAt {
            points_at(store, subject, &me)?
        } else {
            store.with_conn(|c| {
                let q = Query {
                    c,
                    subject,
                    me: &me,
                    limit: limit_per_rel,
                };
                match rel {
                    Rel::Mentions => q.mentions(),
                    Rel::PartOf => q.part_of(),
                    Rel::Anchors => q.anchors(),
                    Rel::WorkedOn => q.worked_on(),
                    Rel::DiscussedIn => q.discussed_in(),
                    Rel::With => q.with(),
                    Rel::CopiedFrom => q.copied_from(),
                    Rel::Given => q.given(),
                    Rel::Edited => q.edited(),
                    Rel::Defines => q.defines(),
                    Rel::Calls => q.calls(),
                    Rel::Cochanges => q.cochanges(),
                    Rel::Modifies => q.modifies(),
                    Rel::Touches => q.touches(),
                    Rel::Implements => q.implements(),
                    Rel::AskedFor => q.asked_for(),
                    Rel::DecidedIn => q.decided_in(),
                    Rel::PointsAt => Ok(vec![]),
                }
            })?
        };
        // Facts from the code index carry no time; they keep the order their query gave.
        rows.sort_by_key(|r| std::cmp::Reverse(r.last));
        // The cap is per direction, so a symbol's callees can't push out its callers.
        for outgoing in [true, false] {
            out.extend(
                rows.iter()
                    .filter(|r| r.outgoing == outgoing)
                    .take(limit_per_rel)
                    .cloned(),
            );
        }
    }
    Ok(out)
}

/// The subject as a node reference; None if it no longer exists.
pub fn describe(store: &Store, subject: &Subject) -> Result<Option<NodeRef>> {
    store.with_conn(|c| describe_conn(c, subject))
}

fn describe_conn(c: &Connection, subject: &Subject) -> Result<Option<NodeRef>> {
    Ok(match subject {
        Subject::Node(id) => c
            .query_row(
                "SELECT id, kind, key, label FROM nodes WHERE id = ?1",
                [id],
                node_ref,
            )
            .optional()?,
        Subject::Thread(id) => c
            .query_row(
                "SELECT id, name FROM threads WHERE id = ?1",
                [id],
                thread_ref,
            )
            .optional()?,
        Subject::Commit(sha) => commit_of(c, sha)?.map(|k| k.node),
    })
}

/// Subjects a name could mean, best first: a commit SHA, then exact matches (code kinds before
/// others, then the most recently seen), then partial matches.
pub fn resolve(store: &Store, name: &str) -> Result<Vec<Subject>> {
    let name = name.trim().to_lowercase();
    let mut out: Vec<Subject> = Vec::new();
    if name.is_empty() {
        return Ok(out);
    }
    if is_sha(&name) {
        if let Some(k) = store.commit_by_prefix(&name)? {
            out.push(Subject::Commit(k.sha));
        }
    }
    // "src/ocr.rs" names the file node "ocr.rs" (files are keyed by name until they get paths).
    let base = name.rsplit(['/', '\\']).next().unwrap_or(&name).to_string();
    let like = format!(
        "%{}%",
        name.replace('\\', "\\\\")
            .replace('%', "\\%")
            .replace('_', "\\_")
    );
    let code = CODE_KINDS
        .iter()
        .map(|k| format!("'{k}'"))
        .collect::<Vec<_>>()
        .join(",");
    store.with_conn(|c| {
        let mut push = |s: Subject| {
            if !out.contains(&s) && out.len() < 12 {
                out.push(s);
            }
        };
        let mut st = c.prepare(&format!(
            "SELECT id FROM nodes
             WHERE key = ?1 OR lower(label) = ?1 OR (kind = 'file' AND key = ?2)
             ORDER BY kind IN ({code}) DESC, last_seen DESC, id DESC LIMIT 8"
        ))?;
        for id in st.query_map(params![name, base], |r| r.get(0))? {
            push(Subject::Node(id?));
        }
        let mut st = c.prepare(
            "SELECT id FROM threads WHERE lower(name) = ?1 ORDER BY last_active DESC LIMIT 3",
        )?;
        for id in st.query_map([&name], |r| r.get(0))? {
            push(Subject::Thread(id?));
        }
        // A symbol's key holds its repo and path; a partial name must match the symbol itself.
        let mut st = c.prepare(&format!(
            "SELECT id FROM nodes
             WHERE lower(label) LIKE ?1 ESCAPE '\\' OR (kind <> 'symbol' AND key LIKE ?1 ESCAPE '\\')
             ORDER BY kind IN ({code}) DESC, last_seen DESC, id DESC LIMIT 8"
        ))?;
        for id in st.query_map([&like], |r| r.get(0))? {
            push(Subject::Node(id?));
        }
        let mut st = c.prepare(
            "SELECT id FROM threads WHERE lower(name) LIKE ?1 ESCAPE '\\'
             ORDER BY last_active DESC LIMIT 3",
        )?;
        for id in st.query_map([&like], |r| r.get(0))? {
            push(Subject::Thread(id?));
        }
        Ok(())
    })?;
    Ok(out)
}

fn node_ref(r: &rusqlite::Row<'_>) -> rusqlite::Result<NodeRef> {
    Ok(NodeRef {
        id: Some(r.get(0)?),
        kind: r.get(1)?,
        key: r.get(2)?,
        label: r.get(3)?,
    })
}

fn thread_ref(r: &rusqlite::Row<'_>) -> rusqlite::Result<NodeRef> {
    let id: i64 = r.get(0)?;
    Ok(NodeRef {
        kind: "thread".into(),
        key: id.to_string(),
        label: r.get(1)?,
        id: Some(id),
    })
}

/// A capture as the other end of a relation.
fn capture_ref(id: i64, kind: &str, title: &str) -> NodeRef {
    let title = title.trim();
    NodeRef {
        kind: "capture".into(),
        key: format!("#{id}"),
        label: if title.is_empty() {
            format!("{kind} #{id}")
        } else {
            title.chars().take(140).collect()
        },
        id: None,
    }
}

struct CommitInfo {
    node: NodeRef,
    event_id: i64,
    ts: i64,
}

fn short(sha: &str) -> &str {
    &sha[..sha.len().min(7)]
}

fn commit_of(c: &Connection, sha: &str) -> Result<Option<CommitInfo>> {
    Ok(c.query_row(
        "SELECT k.sha, k.event_id, k.ts, e.title FROM commits k JOIN events e ON e.id = k.event_id
         WHERE k.sha = ?1",
        [sha],
        |r| {
            let sha: String = r.get(0)?;
            let title: String = r.get(3)?;
            Ok(CommitInfo {
                node: NodeRef {
                    kind: "commit".into(),
                    label: format!("{} {}", short(&sha), title).trim().to_string(),
                    key: sha,
                    id: None,
                },
                event_id: r.get(1)?,
                ts: r.get(2)?,
            })
        },
    )
    .optional()?)
}

/// Rows that share a node become one `Related`: a count, the latest time, the first few
/// pieces of evidence. Rows arrive newest first.
struct Groups {
    rel: Rel,
    outgoing: bool,
    order: Vec<String>,
    by_key: HashMap<String, Related>,
}

impl Groups {
    fn new(rel: Rel, outgoing: bool) -> Self {
        Self {
            rel,
            outgoing,
            order: Vec::new(),
            by_key: HashMap::new(),
        }
    }

    fn add(&mut self, node: NodeRef, ts: i64, evidence: String) -> &mut Related {
        let key = format!("{}\0{}", node.kind, node.key);
        let (rel, outgoing) = (self.rel, self.outgoing);
        let order = &mut self.order;
        let r = self.by_key.entry(key.clone()).or_insert_with(|| {
            order.push(key);
            Related {
                rel,
                heading: rel.heading(outgoing),
                outgoing,
                node,
                count: 0,
                last: ts,
                evidence: Vec::new(),
                derived: false,
                minutes: None,
            }
        });
        r.count += 1;
        r.last = r.last.max(ts);
        if r.evidence.len() < EVIDENCE_MAX && !r.evidence.contains(&evidence) {
            r.evidence.push(evidence);
        }
        r
    }

    fn done(mut self) -> Vec<Related> {
        self.order
            .iter()
            .filter_map(|k| self.by_key.remove(k))
            .collect()
    }
}

/// One subject's relation queries. Each is a single indexed query (anchors: one per anchor).
/// Links a model made (`event_nodes.source = 'model'`) are read only by `mentions`.
struct Query<'a> {
    c: &'a Connection,
    subject: &'a Subject,
    me: &'a NodeRef,
    limit: usize,
}

const TALK: &str = "'conversation','meeting'";

impl Query<'_> {
    /// (node id, node kind, node key, node label, event id, event ts) rows, grouped by node.
    fn by_node(&self, rel: Rel, outgoing: bool, sql: &str, id: i64) -> Result<Vec<Related>> {
        let mut g = Groups::new(rel, outgoing);
        let mut st = self.c.prepare_cached(sql)?;
        let mut rows = st.query(params![id, SCAN_MAX])?;
        while let Some(r) = rows.next()? {
            let event: i64 = r.get(4)?;
            g.add(node_ref(r)?, r.get(5)?, format!("#{event}"));
        }
        Ok(g.done())
    }

    /// capture → subject. One row per capture, newest first.
    fn mentions(&self) -> Result<Vec<Related>> {
        let mut out = Vec::new();
        match self.subject {
            Subject::Node(id) => {
                let mut st = self.c.prepare_cached(
                    "SELECT e.id, e.ts, e.kind, e.title, en.source
                     FROM event_nodes en JOIN events e ON e.id = en.event_id
                     WHERE en.node_id = ?1 ORDER BY e.ts DESC, e.id DESC LIMIT ?2",
                )?;
                let mut rows = st.query(params![id, self.limit as i64])?;
                while let Some(r) = rows.next()? {
                    let event: i64 = r.get(0)?;
                    let (kind, title): (String, String) = (r.get(2)?, r.get(3)?);
                    out.push(Related {
                        rel: Rel::Mentions,
                        heading: Rel::Mentions.heading(false),
                        outgoing: false,
                        node: capture_ref(event, &kind, &title),
                        count: 1,
                        last: r.get(1)?,
                        evidence: vec![format!("#{event}")],
                        derived: r.get::<_, String>(4)? == "model",
                        minutes: None,
                    });
                }
            }
            // What the commit's message and branch name: tickets, the repo, symbols it changed.
            Subject::Commit(sha) => {
                let Some(k) = commit_of(self.c, sha)? else {
                    return Ok(out);
                };
                let mut st = self.c.prepare_cached(
                    "SELECT n.id, n.kind, n.key, n.label FROM event_nodes en
                     JOIN nodes n ON n.id = en.node_id
                     WHERE en.event_id = ?1 AND en.source = 'capture'
                       AND n.kind NOT IN ('file', 'symbol')
                     ORDER BY n.kind, n.key LIMIT ?2",
                )?;
                let mut rows = st.query(params![k.event_id, self.limit as i64])?;
                while let Some(r) = rows.next()? {
                    out.push(Related {
                        rel: Rel::Mentions,
                        heading: Rel::Mentions.heading(true),
                        outgoing: true,
                        node: node_ref(r)?,
                        count: 1,
                        last: k.ts,
                        evidence: vec![
                            format!("commit {}", short(sha)),
                            format!("#{}", k.event_id),
                        ],
                        derived: false,
                        minutes: None,
                    });
                }
            }
            Subject::Thread(_) => {}
        }
        Ok(out)
    }

    /// subject → thread; for a thread, the subjects its captures name (files, conversations
    /// and people are listed by `touches`, `discussed_in` and `with`).
    fn part_of(&self) -> Result<Vec<Related>> {
        match self.subject {
            Subject::Node(id) => {
                let mut g = Groups::new(Rel::PartOf, true);
                let mut st = self.c.prepare_cached(
                    "SELECT t.id, t.name, e.id, e.ts FROM event_nodes en
                     JOIN event_threads et ON et.event_id = en.event_id
                     JOIN threads t ON t.id = et.thread_id
                     JOIN events e ON e.id = en.event_id
                     WHERE en.node_id = ?1 AND en.source = 'capture'
                     ORDER BY e.ts DESC, e.id DESC LIMIT ?2",
                )?;
                let mut rows = st.query(params![id, SCAN_MAX])?;
                while let Some(r) = rows.next()? {
                    let event: i64 = r.get(2)?;
                    g.add(thread_ref(r)?, r.get(3)?, format!("#{event}"));
                }
                Ok(g.done())
            }
            Subject::Thread(id) => self.by_node(
                Rel::PartOf,
                false,
                "SELECT n.id, n.kind, n.key, n.label, e.id, e.ts FROM event_threads et
                 JOIN event_nodes en ON en.event_id = et.event_id AND en.source = 'capture'
                 JOIN nodes n ON n.id = en.node_id
                 JOIN events e ON e.id = et.event_id
                 WHERE et.thread_id = ?1
                   AND n.kind NOT IN ('file','symbol','conversation','meeting','person')
                   AND NOT EXISTS (SELECT 1 FROM thread_members m
                                   WHERE m.thread_id = et.thread_id AND m.node_id = n.id AND m.anchor = 1)
                 ORDER BY e.ts DESC, e.id DESC LIMIT ?2",
                *id,
            ),
            Subject::Commit(sha) => {
                let Some(k) = commit_of(self.c, sha)? else {
                    return Ok(vec![]);
                };
                let mut g = Groups::new(Rel::PartOf, true);
                let thread = self
                    .c
                    .query_row(
                        "SELECT t.id, t.name FROM event_threads et JOIN threads t ON t.id = et.thread_id
                         WHERE et.event_id = ?1",
                        [k.event_id],
                        thread_ref,
                    )
                    .optional()?;
                if let Some(t) = thread {
                    g.add(t, k.ts, format!("#{}", k.event_id));
                }
                Ok(g.done())
            }
        }
    }

    /// ticket or branch → the thread it identifies. Evidence: the thread's captures that name it.
    fn anchors(&self) -> Result<Vec<Related>> {
        let (sql, id, outgoing) = match self.subject {
            Subject::Thread(id) => (
                "SELECT m.thread_id, m.node_id, t.last_active FROM thread_members m
                 JOIN threads t ON t.id = m.thread_id
                 WHERE m.thread_id = ?1 AND m.anchor = 1 LIMIT ?2",
                *id,
                false,
            ),
            Subject::Node(id) if matches!(self.me.kind.as_str(), "ticket" | "branch") => (
                "SELECT m.thread_id, m.node_id, t.last_active FROM thread_members m
                 JOIN threads t ON t.id = m.thread_id
                 WHERE m.node_id = ?1 AND m.anchor = 1 ORDER BY t.last_active DESC LIMIT ?2",
                *id,
                true,
            ),
            _ => return Ok(vec![]),
        };
        let pairs: Vec<(i64, i64, i64)> = {
            let mut st = self.c.prepare_cached(sql)?;
            let v = st
                .query_map(params![id, self.limit as i64], |r| {
                    Ok((r.get(0)?, r.get(1)?, r.get(2)?))
                })?
                .collect::<rusqlite::Result<_>>()?;
            v
        };
        let mut out = Vec::new();
        for (thread, node, last_active) in pairs {
            let other = if outgoing {
                self.c.query_row(
                    "SELECT id, name FROM threads WHERE id = ?1",
                    [thread],
                    thread_ref,
                )?
            } else {
                self.c.query_row(
                    "SELECT id, kind, key, label FROM nodes WHERE id = ?1",
                    [node],
                    node_ref,
                )?
            };
            let mut g = Groups::new(Rel::Anchors, outgoing);
            let mut st = self.c.prepare_cached(
                "SELECT e.id, e.ts FROM event_nodes en
                 JOIN event_threads et ON et.event_id = en.event_id AND et.thread_id = ?2
                 JOIN events e ON e.id = en.event_id
                 WHERE en.node_id = ?1 AND en.source = 'capture'
                 ORDER BY e.ts DESC, e.id DESC LIMIT ?3",
            )?;
            let mut rows = st.query(params![node, thread, SCAN_MAX])?;
            while let Some(r) = rows.next()? {
                let event: i64 = r.get(0)?;
                g.add(other.clone(), r.get(1)?, format!("#{event}"));
            }
            let mut rows = g.done();
            if rows.is_empty() {
                // Named by hand, or its captures have aged out: the membership itself is the fact.
                rows.push(Related {
                    rel: Rel::Anchors,
                    heading: Rel::Anchors.heading(outgoing),
                    outgoing,
                    node: other,
                    count: 1,
                    last: last_active,
                    evidence: vec![format!("thread #{thread}")],
                    derived: false,
                    minutes: None,
                });
            }
            out.extend(rows);
        }
        Ok(out)
    }

    /// Focus time in front of the subject (or on the thread), by app.
    fn worked_on(&self) -> Result<Vec<Related>> {
        let (sql, id) = match self.subject {
            Subject::Node(id) => (
                "SELECT e.app, e.id, e.ts, e.duration_ms FROM event_nodes en
                 JOIN events e ON e.id = en.event_id
                 WHERE en.node_id = ?1 AND en.source = 'capture' AND e.kind = 'focus'
                 ORDER BY e.ts DESC, e.id DESC LIMIT ?2",
                *id,
            ),
            Subject::Thread(id) => (
                "SELECT e.app, e.id, e.ts, e.duration_ms FROM event_threads et
                 JOIN events e ON e.id = et.event_id
                 WHERE et.thread_id = ?1 AND e.kind = 'focus'
                 ORDER BY e.ts DESC, e.id DESC LIMIT ?2",
                *id,
            ),
            Subject::Commit(_) => return Ok(vec![]),
        };
        let mut g = Groups::new(Rel::WorkedOn, false);
        let mut ms: HashMap<String, i64> = HashMap::new();
        let mut st = self.c.prepare_cached(sql)?;
        let mut rows = st.query(params![id, SCAN_MAX])?;
        while let Some(r) = rows.next()? {
            let app: String = r.get(0)?;
            let event: i64 = r.get(1)?;
            let label = if app.is_empty() {
                "an app"
            } else {
                app.as_str()
            };
            let node = NodeRef {
                kind: "app".into(),
                key: app.to_lowercase(),
                label: label.to_string(),
                id: None,
            };
            g.add(node, r.get(2)?, format!("#{event}"));
            *ms.entry(app.to_lowercase()).or_default() += r.get::<_, i64>(3)?;
        }
        let mut out = g.done();
        for r in &mut out {
            let total = ms.get(&r.node.key).copied().unwrap_or(0);
            r.minutes = Some((total as f64 / 60_000.0).round() as i64);
        }
        Ok(out)
    }

    /// subject → the conversations and meetings whose captures also name it; for a
    /// conversation or meeting, what came up in it.
    fn discussed_in(&self) -> Result<Vec<Related>> {
        match self.subject {
            Subject::Node(id) if matches!(self.me.kind.as_str(), "conversation" | "meeting") => {
                self.by_node(
                    Rel::DiscussedIn,
                    false,
                    &co_linked("n.kind NOT IN ('conversation','meeting','person','repo')"),
                    *id,
                )
            }
            Subject::Node(id) if self.me.kind != "person" => self.by_node(
                Rel::DiscussedIn,
                true,
                &co_linked(&format!("n.kind IN ({TALK})")),
                *id,
            ),
            Subject::Thread(id) => self.by_node(
                Rel::DiscussedIn,
                true,
                &on_thread(&format!("n.kind IN ({TALK})")),
                *id,
            ),
            _ => Ok(vec![]),
        }
    }

    /// conversation or meeting → person, from the window title.
    fn with(&self) -> Result<Vec<Related>> {
        match self.subject {
            Subject::Node(id) if matches!(self.me.kind.as_str(), "conversation" | "meeting") => {
                self.by_node(Rel::With, true, &co_linked("n.kind = 'person'"), *id)
            }
            Subject::Node(id) if self.me.kind == "person" => self.by_node(
                Rel::With,
                false,
                &co_linked(&format!("n.kind IN ({TALK})")),
                *id,
            ),
            Subject::Thread(id) => {
                self.by_node(Rel::With, true, &on_thread("n.kind = 'person'"), *id)
            }
            _ => Ok(vec![]),
        }
    }

    /// Clipboard captures taken while a window on the subject was in front: the focus span
    /// that started last before the copy, if the copy fell inside it (or within 5 s of its end).
    fn copied_from(&self) -> Result<Vec<Related>> {
        let Subject::Node(id) = self.subject else {
            return Ok(vec![]);
        };
        let mut out = Vec::new();
        let mut st = self.c.prepare_cached(
            "SELECT c.id, c.ts, c.title, f.id
             FROM (SELECT en.event_id FROM event_nodes en
                   WHERE en.node_id = ?1 AND en.source = 'capture'
                   ORDER BY en.event_id DESC LIMIT 2000) mine
             JOIN events f ON f.id = mine.event_id AND f.kind = 'focus'
             JOIN events c ON c.ts >= f.ts AND c.ts <= f.ts + f.duration_ms + 5000
                          AND c.kind = 'clipboard'
             WHERE NOT EXISTS (SELECT 1 FROM events g
                               WHERE g.ts > f.ts AND g.ts <= c.ts AND g.kind = 'focus')
             ORDER BY c.ts DESC, c.id DESC LIMIT ?2",
        )?;
        let mut rows = st.query(params![id, self.limit as i64])?;
        while let Some(r) = rows.next()? {
            let (clip, focus): (i64, i64) = (r.get(0)?, r.get(3)?);
            let title: String = r.get(2)?;
            out.push(Related {
                rel: Rel::CopiedFrom,
                heading: Rel::CopiedFrom.heading(false),
                outgoing: false,
                node: capture_ref(clip, "clipboard", &title),
                count: 1,
                last: r.get(1)?,
                evidence: vec![format!("#{clip}"), format!("#{focus}")],
                derived: false,
                minutes: None,
            });
        }
        Ok(out)
    }
}

// ---------------------------------------------------------------- code relations

/// Kinds of symbol that are containers, not things one calls.
const TYPES: &str = "'class','interface','enum'";

/// A file in the code index that a `file` node (keyed by file name) can mean.
struct IndexedFile {
    id: i64,
    repo_id: i64,
    path: String,
}

fn row(rel: Rel, outgoing: bool, node: NodeRef, count: i64, evidence: Vec<String>) -> Related {
    Related {
        rel,
        heading: rel.heading(outgoing),
        outgoing,
        node,
        count,
        last: 0,
        evidence,
        derived: false,
        minutes: None,
    }
}

fn node_id(c: &Connection, kind: &str, key: &str) -> Result<Option<i64>> {
    Ok(c.query_row(
        "SELECT id FROM nodes WHERE kind = ?1 AND key = ?2",
        params![kind, key],
        |r| r.get(0),
    )
    .optional()?)
}

/// A symbol from the code index as a node reference; `id` is set once a capture has named it.
fn symbol_ref(c: &Connection, s: &Symbol) -> Result<NodeRef> {
    let e = symbol_entity(s);
    Ok(NodeRef {
        id: node_id(c, "symbol", &e.key)?,
        kind: e.kind,
        key: e.key,
        label: e.label,
    })
}

/// A repo-relative path as a `file` node reference (files are keyed by name).
fn file_ref(c: &Connection, path: &str) -> Result<NodeRef> {
    let key = path.rsplit('/').next().unwrap_or(path).to_lowercase();
    Ok(NodeRef {
        id: node_id(c, "file", &key)?,
        kind: "file".into(),
        key,
        label: path.to_string(),
    })
}

fn symbol_by_id(c: &Connection, id: i64) -> Result<Option<Symbol>> {
    Ok(c.query_row(
        &format!("{SYMBOL_SELECT} WHERE s.id = ?1"),
        [id],
        row_to_symbol,
    )
    .optional()?)
}

impl Query<'_> {
    fn is_node(&self, kind: &str) -> Option<i64> {
        match self.subject {
            Subject::Node(id) if self.me.kind == kind => Some(*id),
            _ => None,
        }
    }

    /// Indexed files with this file node's name.
    fn indexed_files(&self) -> Result<Vec<IndexedFile>> {
        let mut st = self.c.prepare_cached(
            "SELECT id, repo_id, path FROM code_files WHERE name = ?1 ORDER BY path LIMIT 8",
        )?;
        let v = st
            .query_map([&self.me.key], |r| {
                Ok(IndexedFile {
                    id: r.get(0)?,
                    repo_id: r.get(1)?,
                    path: r.get(2)?,
                })
            })?
            .collect::<rusqlite::Result<_>>()?;
        Ok(v)
    }

    /// The indexed symbols a symbol node ("repo/path#qualified") names.
    fn indexed_symbols(&self) -> Result<Vec<Symbol>> {
        let Some((file, qualified)) = self.me.key.rsplit_once('#') else {
            return Ok(vec![]);
        };
        let name = file.rsplit('/').next().unwrap_or(file);
        let mut st = self.c.prepare_cached(&format!(
            "{SYMBOL_SELECT} WHERE f.name = ?1 AND lower(s.qualified) = ?2 LIMIT 8"
        ))?;
        let found: Vec<Symbol> = st
            .query_map(params![name, qualified], row_to_symbol)?
            .collect::<rusqlite::Result<_>>()?;
        Ok(found
            .into_iter()
            .filter(|s| symbol_entity(s).key == self.me.key)
            .collect())
    }

    /// pack → file: context packs that handed this file to an agent.
    fn given(&self) -> Result<Vec<Related>> {
        if self.is_node("file").is_none() {
            return Ok(vec![]);
        }
        let mut st = self.c.prepare_cached(
            "SELECT DISTINCT p.id, p.ts, p.task FROM context_packs p, json_each(p.files) j
             WHERE json_valid(p.files)
               AND (lower(j.value) = ?1 OR substr(lower(j.value), -length(?2)) = ?2)
             ORDER BY p.ts DESC, p.id DESC LIMIT ?3",
        )?;
        let tail = format!("/{}", self.me.key);
        let mut rows = st.query(params![self.me.key, tail, self.limit as i64])?;
        let mut out = Vec::new();
        while let Some(r) = rows.next()? {
            let id: i64 = r.get(0)?;
            let task: String = r.get(2)?;
            let node = NodeRef {
                kind: "pack".into(),
                key: format!("#{id}"),
                label: if task.trim().is_empty() {
                    format!("pack #{id}")
                } else {
                    task.chars().take(120).collect()
                },
                id: None,
            };
            let mut rel = row(Rel::Given, false, node, 1, vec![format!("pack #{id}")]);
            rel.last = r.get(1)?;
            out.push(rel);
        }
        Ok(out)
    }

    /// session → file: agent sessions that edited this file.
    fn edited(&self) -> Result<Vec<Related>> {
        if self.is_node("file").is_none() {
            return Ok(vec![]);
        }
        let mut st = self.c.prepare_cached(
            "SELECT session, MAX(agent), COUNT(*), MAX(ts) FROM agent_edits
             WHERE lower(path) = ?1 OR substr(lower(path), -length(?2)) = ?2
             GROUP BY session ORDER BY MAX(ts) DESC LIMIT ?3",
        )?;
        let tail = format!("/{}", self.me.key);
        let mut rows = st.query(params![self.me.key, tail, self.limit as i64])?;
        let mut out = Vec::new();
        while let Some(r) = rows.next()? {
            let (session, agent): (String, String) = (r.get(0)?, r.get(1)?);
            let id8: String = session.chars().take(8).collect();
            let id8 = if id8.is_empty() {
                "unknown".to_string()
            } else {
                id8
            };
            let node = NodeRef {
                kind: "session".into(),
                key: if session.is_empty() {
                    "unknown".into()
                } else {
                    session
                },
                label: format!("{agent} session {id8}").trim().to_string(),
                id: None,
            };
            let mut rel = row(
                Rel::Edited,
                false,
                node,
                r.get(2)?,
                vec![format!("session {id8}")],
            );
            rel.last = r.get(3)?;
            out.push(rel);
        }
        Ok(out)
    }

    /// file → the symbols it defines; symbol → its file. From the code index.
    fn defines(&self) -> Result<Vec<Related>> {
        let mut out = Vec::new();
        if self.is_node("file").is_some() {
            for f in self.indexed_files()? {
                let mut st = self.c.prepare_cached(&format!(
                    "{SYMBOL_SELECT} WHERE s.file_id = ?1 ORDER BY s.start_line LIMIT ?2"
                ))?;
                let syms: Vec<Symbol> = st
                    .query_map(params![f.id, self.limit as i64], row_to_symbol)?
                    .collect::<rusqlite::Result<_>>()?;
                for s in syms {
                    let at = format!("{}:{}", s.path, s.start_line);
                    let node = symbol_ref(self.c, &s)?;
                    out.push(row(
                        Rel::Defines,
                        true,
                        node,
                        1,
                        vec!["code index".into(), at],
                    ));
                }
            }
        } else if self.is_node("symbol").is_some() {
            for s in self.indexed_symbols()? {
                let at = format!("{}:{}", s.path, s.start_line);
                let node = file_ref(self.c, &s.path)?;
                out.push(row(
                    Rel::Defines,
                    false,
                    node,
                    1,
                    vec!["code index".into(), at],
                ));
            }
        }
        Ok(out)
    }

    /// Calls matched by name, as the code index has them: approximate, and labelled so.
    /// For a file: what it calls in other files, and who calls into it from other files.
    fn calls(&self) -> Result<Vec<Related>> {
        // (sql, first id, repo, second param) per direction; each gives (symbol id, call sites).
        let mut queries: Vec<(bool, String, Vec<rusqlite::types::Value>)> = Vec::new();
        if self.is_node("file").is_some() {
            for f in self.indexed_files()? {
                queries.push((
                    true,
                    format!(
                        "SELECT s2.id, COUNT(*) FROM calls c
                         JOIN symbols s2 ON s2.name = c.name
                         JOIN code_files f2 ON f2.id = s2.file_id
                         WHERE c.file_id = ?1 AND s2.file_id != ?1 AND f2.repo_id = ?2
                           AND s2.kind NOT IN ({TYPES})
                         GROUP BY s2.id ORDER BY COUNT(*) DESC, s2.id LIMIT ?3"
                    ),
                    vec![f.id.into(), f.repo_id.into()],
                ));
                queries.push((
                    false,
                    format!(
                        "SELECT c.from_symbol, COUNT(*) FROM symbols s
                         JOIN calls c ON c.name = s.name
                         JOIN code_files f1 ON f1.id = c.file_id
                         WHERE s.file_id = ?1 AND c.file_id != ?1 AND f1.repo_id = ?2
                           AND c.from_symbol IS NOT NULL AND s.kind NOT IN ({TYPES})
                         GROUP BY c.from_symbol ORDER BY COUNT(*) DESC, c.from_symbol LIMIT ?3"
                    ),
                    vec![f.id.into(), f.repo_id.into()],
                ));
            }
        } else if self.is_node("symbol").is_some() {
            for s in self.indexed_symbols()? {
                queries.push((
                    true,
                    format!(
                        "SELECT s2.id, COUNT(*) FROM calls c
                         JOIN symbols s2 ON s2.name = c.name
                         JOIN code_files f2 ON f2.id = s2.file_id
                         WHERE c.from_symbol = ?1 AND s2.id != ?1 AND f2.repo_id = ?2
                           AND s2.kind NOT IN ({TYPES})
                         GROUP BY s2.id ORDER BY COUNT(*) DESC, s2.id LIMIT ?3"
                    ),
                    vec![s.id.into(), s.repo_id.into()],
                ));
                queries.push((
                    false,
                    "SELECT c.from_symbol, COUNT(*) FROM calls c
                     JOIN code_files f1 ON f1.id = c.file_id
                     WHERE c.name = ?4 AND f1.repo_id = ?2 AND c.from_symbol IS NOT NULL
                       AND c.from_symbol != ?1
                     GROUP BY c.from_symbol ORDER BY COUNT(*) DESC, c.from_symbol LIMIT ?3"
                        .to_string(),
                    vec![s.id.into(), s.repo_id.into(), s.name.clone().into()],
                ));
            }
        }
        let mut out = Vec::new();
        for (outgoing, sql, mut args) in queries {
            let name = (args.len() == 3).then(|| args.remove(2));
            args.push((self.limit as i64).into());
            args.extend(name);
            let found: Vec<(i64, i64)> = {
                let mut st = self.c.prepare_cached(&sql)?;
                let v = st
                    .query_map(rusqlite::params_from_iter(args.iter()), |r| {
                        Ok((r.get(0)?, r.get(1)?))
                    })?
                    .collect::<rusqlite::Result<_>>()?;
                v
            };
            for (id, sites) in found {
                if let Some(s) = symbol_by_id(self.c, id)? {
                    let node = symbol_ref(self.c, &s)?;
                    let mut rel = row(
                        Rel::Calls,
                        outgoing,
                        node,
                        sites,
                        vec!["code index (name-based)".into()],
                    );
                    rel.derived = true;
                    out.push(rel);
                }
            }
        }
        out.truncate(self.limit * 2);
        Ok(out)
    }

    /// file ↔ file: changed in the same commits, counted from git log by the indexer.
    fn cochanges(&self) -> Result<Vec<Related>> {
        if self.is_node("file").is_none() {
            return Ok(vec![]);
        }
        let mut out = Vec::new();
        for f in self.indexed_files()? {
            let mut st = self.c.prepare_cached(
                "SELECT CASE WHEN a = ?2 THEN b ELSE a END, n FROM cochange
                 WHERE repo_id = ?1 AND (a = ?2 OR b = ?2) ORDER BY n DESC LIMIT ?3",
            )?;
            let pairs: Vec<(String, i64)> = st
                .query_map(params![f.repo_id, f.path, self.limit as i64], |r| {
                    Ok((r.get(0)?, r.get(1)?))
                })?
                .collect::<rusqlite::Result<_>>()?;
            for (path, n) in pairs {
                let node = file_ref(self.c, &path)?;
                out.push(row(
                    Rel::Cochanges,
                    true,
                    node,
                    n,
                    vec![format!("git log ×{n}")],
                ));
            }
        }
        out.sort_by_key(|r| std::cmp::Reverse(r.count));
        Ok(out)
    }

    /// commit → the files and symbols it changed (the names its capture recorded; git has
    /// the content); file or symbol → the commits that changed it.
    fn modifies(&self) -> Result<Vec<Related>> {
        let mut out = Vec::new();
        match self.subject {
            Subject::Commit(sha) => {
                let Some(k) = commit_of(self.c, sha)? else {
                    return Ok(out);
                };
                let mut st = self.c.prepare_cached(
                    "SELECT n.id, n.kind, n.key, n.label FROM event_nodes en
                     JOIN nodes n ON n.id = en.node_id
                     WHERE en.event_id = ?1 AND en.source = 'capture'
                       AND n.kind IN ('file', 'symbol')
                     ORDER BY n.kind, n.key LIMIT ?2",
                )?;
                let mut rows = st.query(params![k.event_id, self.limit as i64])?;
                while let Some(r) = rows.next()? {
                    let evidence =
                        vec![format!("commit {}", short(sha)), format!("#{}", k.event_id)];
                    let mut rel = row(Rel::Modifies, true, node_ref(r)?, 1, evidence);
                    rel.last = k.ts;
                    out.push(rel);
                }
            }
            Subject::Node(id) if matches!(self.me.kind.as_str(), "file" | "symbol") => {
                let mut st = self.c.prepare_cached(
                    "SELECT e.id, e.ts, e.title, k.sha FROM event_nodes en
                     JOIN events e ON e.id = en.event_id AND e.kind = 'commit'
                     LEFT JOIN commits k ON k.event_id = e.id
                     WHERE en.node_id = ?1 AND en.source = 'capture'
                     ORDER BY e.ts DESC, e.id DESC LIMIT ?2",
                )?;
                let mut rows = st.query(params![id, self.limit as i64])?;
                while let Some(r) = rows.next()? {
                    let event: i64 = r.get(0)?;
                    let title: String = r.get(2)?;
                    let sha: Option<String> = r.get(3)?;
                    let (node, evidence) = match sha {
                        Some(sha) => (
                            NodeRef {
                                kind: "commit".into(),
                                label: format!("{} {}", short(&sha), title).trim().to_string(),
                                key: sha.clone(),
                                id: None,
                            },
                            vec![format!("commit {}", short(&sha)), format!("#{event}")],
                        ),
                        // Captured before commits were recorded by SHA.
                        None => (
                            capture_ref(event, "commit", &title),
                            vec![format!("#{event}")],
                        ),
                    };
                    let mut rel = row(Rel::Modifies, false, node, 1, evidence);
                    rel.last = r.get(1)?;
                    out.push(rel);
                }
            }
            _ => {}
        }
        Ok(out)
    }

    /// thread → the files its captures name, with how each was touched.
    fn touches(&self) -> Result<Vec<Related>> {
        let Subject::Thread(id) = self.subject else {
            return Ok(vec![]);
        };
        let mut g = Groups::new(Rel::Touches, true);
        let mut how: HashMap<i64, Vec<(&'static str, i64)>> = HashMap::new();
        let mut st = self.c.prepare_cached(
            "SELECT n.id, n.kind, n.key, n.label, e.id, e.ts, e.kind, e.title FROM event_threads et
             JOIN event_nodes en ON en.event_id = et.event_id AND en.source = 'capture'
             JOIN nodes n ON n.id = en.node_id AND n.kind = 'file'
             JOIN events e ON e.id = et.event_id
             WHERE et.thread_id = ?1 ORDER BY e.ts DESC, e.id DESC LIMIT ?2",
        )?;
        let mut rows = st.query(params![id, SCAN_MAX])?;
        while let Some(r) = rows.next()? {
            let node = node_ref(r)?;
            let (event, kind, title): (i64, String, String) = (r.get(4)?, r.get(6)?, r.get(7)?);
            let verb = match kind.as_str() {
                "commit" => "committed",
                "agent" if title.contains(" edited ") => "edited",
                "agent" => "asked",
                "focus" => "focused",
                "clipboard" => "copied",
                "note" => "noted",
                _ => "mentioned",
            };
            let counts = how.entry(node.id.unwrap_or(0)).or_default();
            match counts.iter_mut().find(|(v, _)| *v == verb) {
                Some((_, n)) => *n += 1,
                None => counts.push((verb, 1)),
            }
            g.add(node, r.get(5)?, format!("#{event}"));
        }
        let mut out = g.done();
        for r in &mut out {
            let mut evidence: Vec<String> = how
                .get(&r.node.id.unwrap_or(0))
                .into_iter()
                .flatten()
                .map(|(verb, n)| format!("{verb} ×{n}"))
                .collect();
            evidence.append(&mut r.evidence);
            r.evidence = evidence;
        }
        Ok(out)
    }
}

/// How far back a prompt can be from the edit it asked for.
const ASKED_WINDOW_MS: i64 = 30 * 60_000;
/// How far back a note or conversation can be from the commit it led to.
const DECIDED_WINDOW_MS: i64 = 3 * 24 * 60 * 60_000;
/// Kinds of node a decision is made in.
const DECISION_KINDS: &str = "'conversation','meeting','document','page','design','decision'";

/// A prompt or note capture drawn as a place of its own (`kind` "prompt" or "note").
fn why_ref(kind: &str, id: i64, title: &str) -> NodeRef {
    let label = match kind {
        "prompt" => title.split_once(": ").map_or(title, |(_, t)| t),
        _ => title,
    }
    .trim();
    NodeRef {
        kind: kind.into(),
        key: format!("#{id}"),
        label: if label.is_empty() {
            format!("{kind} #{id}")
        } else {
            label.chars().take(140).collect()
        },
        id: None,
    }
}

impl Query<'_> {
    /// commit → the tickets it names; ticket → the commits that name it.
    fn implements(&self) -> Result<Vec<Related>> {
        let mut out = Vec::new();
        match self.subject {
            Subject::Commit(sha) => {
                let Some(k) = commit_of(self.c, sha)? else {
                    return Ok(out);
                };
                let mut st = self.c.prepare_cached(
                    "SELECT n.id, n.kind, n.key, n.label FROM event_nodes en
                     JOIN nodes n ON n.id = en.node_id AND n.kind = 'ticket'
                     WHERE en.event_id = ?1 AND en.source = 'capture'
                     ORDER BY n.key LIMIT ?2",
                )?;
                let mut rows = st.query(params![k.event_id, self.limit as i64])?;
                while let Some(r) = rows.next()? {
                    let evidence =
                        vec![format!("commit {}", short(sha)), format!("#{}", k.event_id)];
                    let mut rel = row(Rel::Implements, true, node_ref(r)?, 1, evidence);
                    rel.last = k.ts;
                    out.push(rel);
                }
            }
            Subject::Node(id) if self.me.kind == "ticket" => {
                let st = self.c.prepare_cached(
                    "SELECT e.id, e.ts, e.title, k.sha FROM event_nodes en
                     JOIN events e ON e.id = en.event_id AND e.kind = 'commit'
                     JOIN commits k ON k.event_id = e.id
                     WHERE en.node_id = ?1 AND en.source = 'capture'
                     ORDER BY e.ts DESC, e.id DESC LIMIT ?2",
                )?;
                self.commits_into(st, *id, &mut out)?;
            }
            // A thread is a workstream: the commits on it are its implementation.
            Subject::Thread(id) => {
                let st = self.c.prepare_cached(
                    "SELECT e.id, e.ts, e.title, k.sha FROM event_threads et
                     JOIN events e ON e.id = et.event_id AND e.kind = 'commit'
                     JOIN commits k ON k.event_id = e.id
                     WHERE et.thread_id = ?1
                     ORDER BY e.ts DESC, e.id DESC LIMIT ?2",
                )?;
                self.commits_into(st, *id, &mut out)?;
            }
            _ => {}
        }
        Ok(out)
    }

    /// (event id, ts, title, sha) rows as incoming `implements` rows.
    fn commits_into(
        &self,
        mut st: rusqlite::CachedStatement<'_>,
        id: i64,
        out: &mut Vec<Related>,
    ) -> Result<()> {
        let mut rows = st.query(params![id, self.limit as i64])?;
        while let Some(r) = rows.next()? {
            let (event, title, sha): (i64, String, String) = (r.get(0)?, r.get(2)?, r.get(3)?);
            let node = NodeRef {
                kind: "commit".into(),
                label: format!("{} {}", short(&sha), title).trim().to_string(),
                key: sha.clone(),
                id: None,
            };
            let evidence = vec![format!("commit {}", short(&sha)), format!("#{event}")];
            let mut rel = row(Rel::Implements, false, node, 1, evidence);
            rel.last = r.get(1)?;
            out.push(rel);
        }
        Ok(())
    }

    /// prompt → file: for each agent edit of this file, the last prompt the same agent was
    /// given in the half hour before it.
    fn asked_for(&self) -> Result<Vec<Related>> {
        let Some(id) = self.is_node("file") else {
            return Ok(vec![]);
        };
        let mut st = self.c.prepare_cached(
            "SELECT p.id, p.ts, p.title, e.id FROM event_nodes en
             JOIN events e ON e.id = en.event_id AND e.kind = 'agent' AND e.title LIKE '% edited %'
             JOIN events p ON p.id = (
               SELECT q.id FROM events q
               WHERE q.kind = 'agent' AND q.app = e.app AND q.title LIKE 'Asked %'
                 AND q.ts <= e.ts AND q.ts >= e.ts - ?3
               ORDER BY q.ts DESC, q.id DESC LIMIT 1)
             WHERE en.node_id = ?1 AND en.source = 'capture'
             ORDER BY e.ts DESC, e.id DESC LIMIT ?2",
        )?;
        let mut rows = st.query(params![id, SCAN_MAX, ASKED_WINDOW_MS])?;
        let mut g = Groups::new(Rel::AskedFor, false);
        while let Some(r) = rows.next()? {
            let (prompt, title, edit): (i64, String, i64) = (r.get(0)?, r.get(2)?, r.get(3)?);
            let row = g.add(
                why_ref("prompt", prompt, &title),
                r.get(1)?,
                format!("#{prompt}"),
            );
            let edit = format!("#{edit}");
            if row.evidence.len() < EVIDENCE_MAX + 1 && !row.evidence.contains(&edit) {
                row.evidence.push(edit);
            }
        }
        Ok(g.done())
    }

    /// commit → where it was decided (probable): notes, and the conversations, meetings and
    /// documents of captures that name the commit's tickets or files in the days before it.
    fn decided_in(&self) -> Result<Vec<Related>> {
        let Subject::Commit(sha) = self.subject else {
            return Ok(vec![]);
        };
        let Some(k) = commit_of(self.c, sha)? else {
            return Ok(vec![]);
        };
        let mut st = self.c.prepare_cached(&format!(
            "SELECT DISTINCT e.id, e.ts, e.kind, e.title, d.id, d.kind, d.key, d.label
             FROM event_nodes mine
             JOIN nodes m ON m.id = mine.node_id AND m.kind IN ('ticket', 'file')
             JOIN event_nodes other ON other.node_id = mine.node_id AND other.source = 'capture'
             JOIN events e ON e.id = other.event_id
             LEFT JOIN event_nodes dn ON dn.event_id = e.id AND dn.source = 'capture'
               AND dn.node_id IN (SELECT id FROM nodes WHERE kind IN ({DECISION_KINDS}))
             LEFT JOIN nodes d ON d.id = dn.node_id
             WHERE mine.event_id = ?1 AND mine.source = 'capture'
               AND e.id != ?1 AND e.ts <= ?2 AND e.ts >= ?2 - ?3
               AND (e.kind = 'note' OR d.id IS NOT NULL)
             ORDER BY e.ts DESC, e.id DESC LIMIT ?4"
        ))?;
        let mut rows = st.query(params![k.event_id, k.ts, DECIDED_WINDOW_MS, SCAN_MAX])?;
        let mut g = Groups::new(Rel::DecidedIn, true);
        while let Some(r) = rows.next()? {
            let (event, ts, kind, title): (i64, i64, String, String) =
                (r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?);
            let decision: Option<i64> = r.get(4)?;
            let node = match decision {
                Some(id) => NodeRef {
                    id: Some(id),
                    kind: r.get(5)?,
                    key: r.get(6)?,
                    label: r.get(7)?,
                },
                None if kind == "note" => why_ref("note", event, &title),
                None => continue,
            };
            g.add(node, ts, format!("#{event}")).derived = true;
        }
        let mut out = g.done();
        out.truncate(self.limit);
        Ok(out)
    }
}

/// error → symbol: stack frames in the captures that mention the error, resolved against the
/// code index. Runs outside the store lock because `symbols_in_text` takes it itself.
fn points_at(store: &Store, subject: &Subject, me: &NodeRef) -> Result<Vec<Related>> {
    let Subject::Node(id) = subject else {
        return Ok(vec![]);
    };
    if me.kind != "error" {
        return Ok(vec![]);
    }
    let captures: Vec<(i64, i64, String)> = store.with_conn(|c| {
        let mut st = c.prepare_cached(
            "SELECT e.id, e.ts, e.text FROM event_nodes en JOIN events e ON e.id = en.event_id
             WHERE en.node_id = ?1 AND en.source = 'capture' AND e.text != ''
             ORDER BY e.ts DESC, e.id DESC LIMIT 20",
        )?;
        let v = st
            .query_map([id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
            .collect::<rusqlite::Result<_>>()?;
        Ok(v)
    })?;
    let mut found = Vec::new();
    for (event, ts, text) in &captures {
        for sym in symbols_in_text(store, text)? {
            found.push((sym, *event, *ts));
        }
    }
    store.with_conn(|c| {
        let mut g = Groups::new(Rel::PointsAt, true);
        for (sym, event, ts) in &found {
            g.add(symbol_ref(c, sym)?, *ts, format!("#{event}"));
        }
        Ok(g.done())
    })
}

/// Nodes (matching `filter`) linked by the captures that link node ?1.
fn co_linked(filter: &str) -> String {
    format!(
        "SELECT n.id, n.kind, n.key, n.label, e.id, e.ts FROM event_nodes a
         JOIN event_nodes b ON b.event_id = a.event_id AND b.node_id != a.node_id
                           AND b.source = 'capture'
         JOIN nodes n ON n.id = b.node_id
         JOIN events e ON e.id = a.event_id
         WHERE a.node_id = ?1 AND a.source = 'capture' AND {filter}
         ORDER BY e.ts DESC, e.id DESC LIMIT ?2"
    )
}

/// Nodes (matching `filter`) linked by the captures on thread ?1.
fn on_thread(filter: &str) -> String {
    format!(
        "SELECT n.id, n.kind, n.key, n.label, e.id, e.ts FROM event_threads et
         JOIN event_nodes en ON en.event_id = et.event_id AND en.source = 'capture'
         JOIN nodes n ON n.id = en.node_id
         JOIN events e ON e.id = et.event_id
         WHERE et.thread_id = ?1 AND {filter}
         ORDER BY e.ts DESC, e.id DESC LIMIT ?2"
    )
}

/// A two-hop neighbourhood for drawing: the subject, what it's related to, and what those are
/// related to. Captures are evidence, not places: they are listed in `captures` and never become
/// nodes, except a commit capture, which is drawn as the commit it records.
#[derive(Debug, Serialize)]
pub struct Map {
    /// `id` of the subject's node.
    pub start: String,
    pub nodes: Vec<MapNode>,
    pub edges: Vec<MapEdge>,
    /// Evidence captures by id ("34" for "#34").
    pub captures: std::collections::BTreeMap<String, MapCapture>,
}

#[derive(Debug, Serialize)]
pub struct MapNode {
    /// "kind:id" (or "kind:key" when there is no row id).
    pub id: String,
    pub kind: String,
    pub label: String,
    /// What to look up to make this node the subject.
    #[serde(rename = "ref")]
    pub at: NodeRef,
}

#[derive(Debug, Serialize)]
pub struct MapEdge {
    pub from: String,
    pub to: String,
    pub rel: Rel,
    /// `rel` read from `from`'s side.
    pub heading: &'static str,
    pub count: i64,
    pub last: i64,
    pub evidence: Vec<String>,
    pub derived: bool,
}

#[derive(Debug, Serialize)]
pub struct MapCapture {
    pub id: i64,
    pub ts: i64,
    pub kind: String,
    pub app: String,
    pub title: String,
}

/// Neighbours of the subject looked up again for the second hop.
const MAP_FRONTIER: usize = 16;
/// Rows per relation on the first hop and on each second-hop lookup.
const MAP_FIRST: usize = 12;
const MAP_SECOND: usize = 6;
/// Evidence captures resolved for one map.
const MAP_CAPTURES: usize = 200;

/// The map around a subject; None when the lookup matches nothing. `max_nodes` caps the nodes.
pub fn map(store: &Store, q: &Lookup, max_nodes: usize) -> Result<Option<Map>> {
    let first = Lookup {
        limit: Some(MAP_FIRST),
        rels: None,
        ..q.clone()
    };
    let Some(answer) = lookup(store, &first)? else {
        return Ok(None);
    };
    let mut m = MapBuilder {
        store,
        nodes: Vec::new(),
        index: HashMap::new(),
        edges: Vec::new(),
        seen: std::collections::HashSet::new(),
        max_nodes: max_nodes.max(1),
    };
    let start = m
        .node(&answer.subject)?
        .expect("a subject is never a plain capture");
    let mut frontier: Vec<(i64, NodeRef)> = Vec::new();
    for r in &answer.related {
        if let Some(id) = m.edge(&start, r)? {
            if id != start && !frontier.iter().any(|(_, n)| map_id(n) == id) {
                // A commit capture is looked up as the commit it was drawn as.
                let n = match id.strip_prefix("commit:") {
                    Some(sha) if r.node.kind == "capture" => NodeRef {
                        kind: "commit".into(),
                        key: sha.to_string(),
                        label: r.node.label.clone(),
                        id: None,
                    },
                    _ => r.node.clone(),
                };
                frontier.push((r.count, n));
            }
        }
    }
    frontier.sort_by_key(|a| std::cmp::Reverse(a.0));
    for (_, n) in frontier.into_iter().take(MAP_FRONTIER) {
        let Some(next) = subject_lookup(&n) else {
            continue;
        };
        let Some(a) = lookup(store, &next)? else {
            continue;
        };
        let me = map_id(&n);
        for r in &a.related {
            m.edge(&me, r)?;
        }
    }
    let mut captures = std::collections::BTreeMap::new();
    for e in &m.edges {
        for ev in &e.evidence {
            if captures.len() >= MAP_CAPTURES {
                break;
            }
            let Some(id) = ev.strip_prefix('#').and_then(|n| n.parse::<i64>().ok()) else {
                continue;
            };
            if captures.contains_key(&id.to_string()) {
                continue;
            }
            if let Some(ev) = store.get_event(id)? {
                captures.insert(
                    id.to_string(),
                    MapCapture {
                        id,
                        ts: ev.ts,
                        kind: ev.kind,
                        app: ev.app,
                        title: ev.title.chars().take(160).collect(),
                    },
                );
            }
        }
    }
    Ok(Some(Map {
        start,
        nodes: m.nodes,
        edges: m.edges,
        captures,
    }))
}

fn map_id(n: &NodeRef) -> String {
    match n.id {
        Some(id) if n.kind != "capture" => format!("{}:{id}", n.kind),
        _ => format!("{}:{}", n.kind, n.key),
    }
}

/// The lookup that makes `n` the subject, for kinds that can be one.
fn subject_lookup(n: &NodeRef) -> Option<Lookup> {
    let base = Lookup {
        node: None,
        thread: None,
        commit: None,
        name: None,
        rels: None,
        limit: Some(MAP_SECOND),
    };
    match (n.kind.as_str(), n.id) {
        ("thread", Some(id)) => Some(Lookup {
            thread: Some(id),
            ..base
        }),
        ("commit", _) => Some(Lookup {
            commit: Some(n.key.clone()),
            ..base
        }),
        ("capture", _) => None,
        (_, Some(id)) => Some(Lookup {
            node: Some(id),
            ..base
        }),
        _ => None,
    }
}

struct MapBuilder<'a> {
    store: &'a Store,
    nodes: Vec<MapNode>,
    index: HashMap<String, usize>,
    edges: Vec<MapEdge>,
    seen: std::collections::HashSet<(String, String, Rel)>,
    max_nodes: usize,
}

impl MapBuilder<'_> {
    /// Adds `n` if there is room; its id, or None for a capture that isn't a commit (evidence,
    /// not a place) or when the map is full.
    fn node(&mut self, original: &NodeRef) -> Result<Option<String>> {
        let mut n = original.clone();
        if n.kind == "capture" {
            let id = n.key.trim_start_matches('#').parse::<i64>().ok();
            let is_commit = match id {
                Some(id) => self
                    .store
                    .get_event(id)?
                    .is_some_and(|e| e.kind == "commit"),
                None => false,
            };
            if !is_commit {
                return Ok(None);
            }
            n.kind = "commit".into();
            // Keyed by SHA when known, so it is the same stop as the commit `modifies` reaches
            // and can be looked up for its own relations on the second hop.
            if let Some(id) = id {
                let sha: Option<String> = self.store.with_conn(|c| {
                    Ok(
                        c.query_row("SELECT sha FROM commits WHERE event_id = ?1", [id], |r| {
                            r.get(0)
                        })
                        .optional()?,
                    )
                })?;
                if let Some(sha) = sha {
                    n.key = sha;
                }
            }
            n.label = n
                .label
                .split_once(": ")
                .map_or(n.label.clone(), |(_, t)| t.to_string());
        }
        let id = map_id(&n);
        if self.index.contains_key(&id) {
            return Ok(Some(id));
        }
        if self.nodes.len() >= self.max_nodes {
            return Ok(None);
        }
        self.index.insert(id.clone(), self.nodes.len());
        self.nodes.push(MapNode {
            id: id.clone(),
            kind: n.kind.clone(),
            label: n.label.clone(),
            // A commit drawn from its capture still opens as that capture.
            at: original.clone(),
        });
        Ok(Some(id))
    }

    /// Adds the relation `r` of `me`; the other end's id when it's on the map.
    fn edge(&mut self, me: &str, r: &Related) -> Result<Option<String>> {
        let Some(other) = self.node(&r.node)? else {
            return Ok(None);
        };
        if other == me {
            return Ok(Some(other));
        }
        let (from, to) = if r.outgoing {
            (me.to_string(), other.clone())
        } else {
            (other.clone(), me.to_string())
        };
        if self.seen.insert((from.clone(), to.clone(), r.rel)) {
            self.edges.push(MapEdge {
                from,
                to,
                rel: r.rel,
                heading: r.rel.heading(true),
                count: r.count,
                last: r.last,
                evidence: r.evidence.clone(),
                derived: r.derived,
            });
        }
        Ok(Some(other))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::extract::{self, Entity};
    use crate::threads;

    fn node(s: &Store, kind: &str, key: &str) -> Subject {
        Subject::Node(
            s.with_conn(|c| {
                Ok(c.query_row(
                    "SELECT id FROM nodes WHERE kind = ?1 AND key = ?2",
                    params![kind, key],
                    |r| r.get(0),
                )?)
            })
            .unwrap_or_else(|_| panic!("no node {kind}:{key}")),
        )
    }

    fn event(
        s: &Store,
        ts: i64,
        kind: &str,
        app: &str,
        title: &str,
        ms: i64,
        ents: &[Entity],
    ) -> i64 {
        let id = s.insert_event_at(ts, kind, app, title, "", ms).unwrap();
        s.link_event(id, ents, 0.5).unwrap();
        threads::assign(s, id, true).unwrap();
        id
    }

    #[test]
    fn map_reaches_two_hops_and_keeps_captures_as_evidence() {
        let s = Store::open_in_memory().unwrap();
        crate::demo::seed(&s).unwrap();
        threads::backfill(&s).unwrap();
        let thread = s
            .with_conn(|c| {
                Ok(
                    c.query_row("SELECT id FROM threads WHERE name = 'CLM-482'", [], |r| {
                        r.get::<_, i64>(0)
                    })?,
                )
            })
            .unwrap();
        let q = Lookup {
            node: None,
            thread: Some(thread),
            commit: None,
            name: None,
            rels: None,
            limit: None,
        };
        let m = map(&s, &q, 60).unwrap().unwrap();
        assert_eq!(m.start, format!("thread:{thread}"));
        let ids: std::collections::HashSet<&str> = m.nodes.iter().map(|n| n.id.as_str()).collect();
        assert!(
            m.nodes.iter().all(|n| n.kind != "capture"),
            "captures are evidence"
        );
        for e in &m.edges {
            assert!(
                ids.contains(e.from.as_str()) && ids.contains(e.to.as_str()),
                "{e:?}"
            );
            assert!(!e.evidence.is_empty(), "{e:?}");
        }
        let label = |kind: &str, l: &str| {
            m.nodes
                .iter()
                .any(|n| n.kind == kind && n.label.contains(l))
        };
        assert!(label("ticket", "CLM-482"));
        assert!(label("file", "RetryPolicy.java"));
        // Second hop: the repo is reached from the thread, and its own relations come along.
        let off_start = m
            .edges
            .iter()
            .filter(|e| e.from != m.start && e.to != m.start)
            .count();
        assert!(off_start > 0, "no second-hop edges");
        assert!(
            label("commit", "guard retries"),
            "a commit capture is drawn as a commit"
        );
        assert!(m.captures.values().any(|c| c.kind == "commit"));
        // The cap holds.
        let small = map(&s, &q, 5).unwrap().unwrap();
        assert!(small.nodes.len() <= 5);
    }

    #[test]
    fn why_links_chain_reasons_to_changes() {
        const MIN: i64 = 60_000;
        const DAY: i64 = 24 * 60 * MIN;
        let s = Store::open_in_memory().unwrap();
        let t0 = 10 * DAY;
        let ticket = extract::from_text("CLAIM-91");
        let mut file = vec![Entity::new("file", "Filter.java")];
        // Too old to have led to the commit.
        let stale = event(
            &s,
            t0 - 5 * DAY,
            "note",
            "",
            "CLAIM-91 first idea",
            0,
            &ticket,
        );
        let note = event(
            &s,
            t0 - DAY,
            "note",
            "",
            "CLAIM-91: dedupe by idempotency key",
            0,
            &ticket,
        );
        let mut ents = ticket.clone();
        ents.push(Entity::new("conversation", "RE: CLAIM-91 hotfix window"));
        let mail = event(
            &s,
            t0 - 2 * 60 * MIN,
            "focus",
            "Outlook",
            "RE: CLAIM-91 hotfix window",
            0,
            &ents,
        );
        let asked = event(
            &s,
            t0 - 40 * MIN,
            "agent",
            "Claude Code",
            "Asked Claude Code: add an idempotency filter",
            0,
            &ticket,
        );
        // Another agent's prompt, closer to the edit, is not what Claude Code was asked.
        event(
            &s,
            t0 - 35 * MIN,
            "agent",
            "Copilot",
            "Asked Copilot: rename a test",
            0,
            &[],
        );
        let edit = event(
            &s,
            t0 - 30 * MIN,
            "agent",
            "Claude Code",
            "Claude Code edited src/Filter.java",
            0,
            &file,
        );
        // An edit with no prompt in the half hour before it.
        event(
            &s,
            t0 + DAY,
            "agent",
            "Claude Code",
            "Claude Code edited src/Filter.java",
            0,
            &file,
        );
        file.extend(ticket.clone());
        let commit = event(
            &s,
            t0,
            "commit",
            "git",
            "svc: fix(intake): filter CLAIM-91",
            0,
            &file,
        );
        s.insert_commit("abcdef1234567", commit, "svc", "main", t0)
            .unwrap();
        let sha = Subject::Commit("abcdef1234567".into());
        let claim = node(&s, "ticket", "claim-91");
        let filter = node(&s, "file", "filter.java");

        // The commit implements the ticket it names; the ticket lists it.
        assert_eq!(
            rows(&s, &sha, Rel::Implements),
            [(
                "ticket:claim-91".to_string(),
                vec!["commit abcdef1".to_string(), format!("#{commit}")]
            )]
        );
        let back = related(&s, &claim, &[Rel::Implements], 25).unwrap();
        assert_eq!(back.len(), 1);
        assert_eq!(
            (back[0].node.key.as_str(), back[0].heading),
            ("abcdef1234567", "Implemented by")
        );

        // The file was asked for by Claude Code's prompt, not Copilot's.
        let a = related(&s, &filter, &[Rel::AskedFor], 25).unwrap();
        assert_eq!(a.len(), 1, "{a:?}");
        assert_eq!(
            (a[0].node.kind.as_str(), a[0].node.label.as_str()),
            ("prompt", "add an idempotency filter")
        );
        assert_eq!(a[0].evidence, [format!("#{asked}"), format!("#{edit}")]);
        assert!(!a[0].outgoing && !a[0].derived);

        // Where it was decided: the note and the email thread, as probable; not the stale note.
        let d = related(&s, &sha, &[Rel::DecidedIn], 25).unwrap();
        let got: Vec<(String, String, Vec<String>)> = d
            .iter()
            .map(|r| (r.node.kind.clone(), r.node.key.clone(), r.evidence.clone()))
            .collect();
        assert_eq!(
            got,
            [
                (
                    "conversation".to_string(),
                    "re: claim-91 hotfix window".to_string(),
                    ev(&[mail])
                ),
                ("note".to_string(), format!("#{note}"), ev(&[note])),
            ]
        );
        assert!(d
            .iter()
            .all(|r| r.derived && r.outgoing && r.heading == "Decided in"));
        assert!(!got.iter().any(|g| g.1 == format!("#{stale}")));

        // On the thread's map the chain is there: prompt → file, commit → ticket, commit → note,
        // and the commit is one stop, keyed by its SHA.
        let thread = s
            .with_conn(|c| {
                Ok(c.query_row(
                    "SELECT thread_id FROM event_threads WHERE event_id = ?1",
                    [commit],
                    |r| r.get::<_, i64>(0),
                )?)
            })
            .unwrap();
        let q = Lookup {
            thread: Some(thread),
            ..Default::default()
        };
        let m = map(&s, &q, 60).unwrap().unwrap();
        let has = |rel: Rel| {
            m.edges
                .iter()
                .any(|e| e.rel == rel && !e.evidence.is_empty())
        };
        assert!(
            has(Rel::Implements) && has(Rel::AskedFor) && has(Rel::DecidedIn),
            "{:?}",
            m.edges
        );
        assert_eq!(m.nodes.iter().filter(|n| n.kind == "commit").count(), 1);
        assert!(m.nodes.iter().any(|n| n.id == "commit:abcdef1234567"));
    }

    /// `rel` rows as "kind:key" with their evidence.
    fn rows(s: &Store, subject: &Subject, rel: Rel) -> Vec<(String, Vec<String>)> {
        related(s, subject, &[rel], 25)
            .unwrap()
            .into_iter()
            .map(|r| {
                assert_eq!(r.rel, rel);
                (format!("{}:{}", r.node.kind, r.node.key), r.evidence)
            })
            .collect()
    }

    fn ev(ids: &[i64]) -> Vec<String> {
        ids.iter().map(|i| format!("#{i}")).collect()
    }

    /// A small world: a ticket with notes, a Teams chat about it, a document, a clipboard copy.
    struct World {
        s: Store,
        note1: i64,
        note2: i64,
        chat: i64,
        doc1: i64,
        doc2: i64,
        clip: i64,
        thread: i64,
    }

    fn world() -> World {
        let s = Store::open_in_memory().unwrap();
        let t = extract::from_text("CLAIM-482");
        let note1 = event(&s, 1_000, "note", "", "retry storm CLAIM-482", 0, &t);
        let mut ents = t.clone();
        ents.push(Entity::new("page", "Retry design"));
        let note2 = event(&s, 2_000, "note", "", "more on CLAIM-482", 0, &ents);
        // A Teams chat window; its screen text names the ticket.
        let title = "Chat | Ross | Microsoft Teams";
        let chat = s
            .insert_event_at(3_000, "focus", "Teams", title, "", 60_000)
            .unwrap();
        s.link_event(chat, &extract::from_window("ms-teams.exe", title), 0.0)
            .unwrap();
        s.link_event(
            chat,
            &extract::from_screen("Ross: is CLAIM-482 fixed yet?"),
            0.25,
        )
        .unwrap();
        threads::assign(&s, chat, false).unwrap();
        // Two spans in front of a document, and a copy taken from it.
        let word = extract::from_window("WINWORD.EXE", "Q3 pricing.docx - Word");
        let doc1 = event(
            &s,
            100_000,
            "focus",
            "Word",
            "Q3 pricing.docx - Word",
            120_000,
            &word,
        );
        let clip = s
            .insert_event_at(
                101_000,
                "clipboard",
                "Word",
                "text from Q3 pricing.docx - Word",
                "rates",
                0,
            )
            .unwrap();
        let doc2 = event(
            &s,
            400_000,
            "focus",
            "Word",
            "Q3 pricing.docx - Word",
            180_000,
            &word,
        );
        let thread = s
            .with_conn(|c| {
                Ok(c.query_row(
                    "SELECT thread_id FROM event_threads WHERE event_id = ?1",
                    [note1],
                    |r| r.get(0),
                )?)
            })
            .unwrap();
        World {
            s,
            note1,
            note2,
            chat,
            doc1,
            doc2,
            clip,
            thread,
        }
    }

    #[test]
    fn mentions_lists_captures_with_event_evidence() {
        let w = world();
        let ticket = node(&w.s, "ticket", "claim-482");
        let r = related(&w.s, &ticket, &[Rel::Mentions], 2).unwrap();
        // Newest first, one row per capture, capped.
        assert_eq!(
            r.iter().map(|r| r.evidence.clone()).collect::<Vec<_>>(),
            [ev(&[w.chat]), ev(&[w.note2])]
        );
        assert!(r
            .iter()
            .all(|r| r.node.kind == "capture" && !r.outgoing && !r.derived));
        assert_eq!(r[1].node.label, "more on CLAIM-482");
        let all = rows(&w.s, &ticket, Rel::Mentions);
        assert_eq!(all.len(), 3);
        assert_eq!(all[2], (format!("capture:#{}", w.note1), ev(&[w.note1])));
    }

    #[test]
    fn part_of_and_anchors_for_a_thread() {
        let w = world();
        let thread = Subject::Thread(w.thread);
        assert_eq!(
            rows(&w.s, &thread, Rel::Anchors),
            [(
                "ticket:claim-482".to_string(),
                ev(&[w.chat, w.note2, w.note1])
            )]
        );
        // Its captures' subjects, without the anchor itself or what other relations list.
        assert_eq!(
            rows(&w.s, &thread, Rel::PartOf),
            [("page:retry design".to_string(), ev(&[w.note2]))]
        );
        // And from the other side.
        let ticket = node(&w.s, "ticket", "claim-482");
        let key = format!("thread:{}", w.thread);
        assert_eq!(rows(&w.s, &ticket, Rel::Anchors)[0].0, key);
        let page = node(&w.s, "page", "retry design");
        assert_eq!(rows(&w.s, &page, Rel::PartOf), [(key, ev(&[w.note2]))]);
        let r = &related(&w.s, &ticket, &[Rel::PartOf], 5).unwrap()[0];
        assert_eq!((r.count, r.last, r.outgoing), (3, 3_000, true));
    }

    #[test]
    fn discussed_in_links_a_ticket_to_a_teams_conversation() {
        let w = world();
        let ticket = node(&w.s, "ticket", "claim-482");
        let chat = node(&w.s, "conversation", "ross");
        let person = node(&w.s, "person", "ross");
        assert_eq!(
            rows(&w.s, &ticket, Rel::DiscussedIn),
            [("conversation:ross".to_string(), ev(&[w.chat]))]
        );
        assert_eq!(
            rows(&w.s, &chat, Rel::DiscussedIn),
            [("ticket:claim-482".to_string(), ev(&[w.chat]))]
        );
        assert_eq!(
            rows(&w.s, &chat, Rel::With),
            [("person:ross".to_string(), ev(&[w.chat]))]
        );
        assert_eq!(
            rows(&w.s, &person, Rel::With),
            [("conversation:ross".to_string(), ev(&[w.chat]))]
        );
        // The thread the chat joined shows both.
        let thread = Subject::Thread(w.thread);
        assert_eq!(
            rows(&w.s, &thread, Rel::DiscussedIn)[0].0,
            "conversation:ross"
        );
        assert_eq!(rows(&w.s, &thread, Rel::With)[0].0, "person:ross");
    }

    #[test]
    fn worked_on_sums_focus_minutes() {
        let w = world();
        let doc = node(&w.s, "document", "q3 pricing.docx");
        let r = related(&w.s, &doc, &[Rel::WorkedOn], 25).unwrap();
        assert_eq!(r.len(), 1);
        assert_eq!((r[0].count, r[0].minutes, r[0].last), (2, Some(5), 400_000));
        assert_eq!(r[0].evidence, ev(&[w.doc2, w.doc1]));
        assert_eq!(
            (r[0].node.kind.as_str(), r[0].node.label.as_str()),
            ("app", "Word")
        );
        // A thread's focus time, by app.
        let r = related(&w.s, &Subject::Thread(w.thread), &[Rel::WorkedOn], 25).unwrap();
        assert_eq!((r[0].node.label.as_str(), r[0].minutes), ("Teams", Some(1)));
    }

    #[test]
    fn copied_from_uses_the_window_in_front() {
        let w = world();
        let doc = node(&w.s, "document", "q3 pricing.docx");
        let r = related(&w.s, &doc, &[Rel::CopiedFrom], 25).unwrap();
        assert_eq!(r.len(), 1);
        assert_eq!(r[0].node.key, format!("#{}", w.clip));
        assert_eq!(r[0].evidence, ev(&[w.clip, w.doc1]));
        assert!(!r[0].outgoing);

        // A copy made after another window took focus belongs to that window, and one made
        // long after a span ended belongs to nothing.
        let other = extract::from_window("EXCEL.EXE", "Rates.xlsx - Excel");
        let xl = event(
            &w.s,
            410_000,
            "focus",
            "Excel",
            "Rates.xlsx - Excel",
            2_000,
            &other,
        );
        let c2 =
            w.s.insert_event_at(
                411_000,
                "clipboard",
                "Excel",
                "text from Rates.xlsx - Excel",
                "1.2",
                0,
            )
            .unwrap();
        w.s.insert_event_at(900_000, "clipboard", "", "text from ?", "late", 0)
            .unwrap();
        assert_eq!(
            related(&w.s, &doc, &[Rel::CopiedFrom], 25).unwrap().len(),
            1
        );
        let rates = node(&w.s, "document", "rates.xlsx");
        assert_eq!(
            rows(&w.s, &rates, Rel::CopiedFrom),
            [(format!("capture:#{c2}"), ev(&[c2, xl]))]
        );
    }

    #[test]
    fn model_links_are_never_endpoints() {
        let w = world();
        w.s.link_event_model(
            w.chat,
            &[
                Entity::new("person", "Monica"),
                Entity::new("topic", "pricing"),
            ],
        )
        .unwrap();
        let chat = node(&w.s, "conversation", "ross");
        assert_eq!(
            rows(&w.s, &chat, Rel::With),
            [("person:ross".to_string(), ev(&[w.chat]))]
        );
        let monica = node(&w.s, "person", "monica");
        for rel in Rel::ALL {
            let r = related(&w.s, &monica, &[rel], 25).unwrap();
            if rel == Rel::Mentions {
                // Shown as a mention, flagged.
                assert_eq!(r.len(), 1);
                assert!(r[0].derived);
            } else {
                assert!(r.is_empty(), "{rel:?}");
            }
        }
        // Nor does a model link put a subject on a thread's lists.
        let all = related(&w.s, &Subject::Thread(w.thread), &[], 25).unwrap();
        assert!(all
            .iter()
            .all(|r| r.node.key != "monica" && r.node.key != "pricing"));
    }

    fn subjects(w: &World) -> Vec<Subject> {
        let mut v: Vec<Subject> =
            w.s.with_conn(|c| {
                let mut st = c.prepare("SELECT id FROM nodes")?;
                let v = st
                    .query_map([], |r| Ok(Subject::Node(r.get(0)?)))?
                    .collect::<rusqlite::Result<_>>()?;
                Ok(v)
            })
            .unwrap();
        v.push(Subject::Thread(w.thread));
        v
    }

    #[test]
    fn every_row_has_evidence() {
        let w = world();
        let mut seen = std::collections::HashSet::new();
        for subject in subjects(&w) {
            assert!(describe(&w.s, &subject).unwrap().is_some());
            for rel in Rel::ALL {
                for r in related(&w.s, &subject, &[rel], 25).unwrap() {
                    assert!(!r.evidence.is_empty(), "{subject:?} {rel:?}");
                    assert!(r.evidence.iter().all(|e| !e.trim().is_empty()));
                    assert!(!r.node.label.is_empty() && r.count > 0);
                    seen.insert(rel);
                }
            }
            // Asking for everything is the same rows as asking one by one.
            let all = related(&w.s, &subject, &[], 25).unwrap();
            let one: usize = Rel::ALL
                .iter()
                .map(|r| related(&w.s, &subject, &[*r], 25).unwrap().len())
                .sum();
            assert_eq!(all.len(), one);
        }
        for rel in [
            Rel::Mentions,
            Rel::PartOf,
            Rel::Anchors,
            Rel::WorkedOn,
            Rel::DiscussedIn,
            Rel::With,
            Rel::CopiedFrom,
        ] {
            assert!(seen.contains(&rel), "{rel:?} never produced a row");
        }
    }

    #[test]
    fn unsupported_pairs_are_empty() {
        let w = world();
        let ticket = node(&w.s, "ticket", "claim-482");
        let none = |subject: &Subject, rel: Rel| {
            assert!(
                related(&w.s, subject, &[rel], 25).unwrap().is_empty(),
                "{subject:?} {rel:?}"
            );
        };
        none(&ticket, Rel::With);
        none(&ticket, Rel::Defines);
        none(&node(&w.s, "person", "ross"), Rel::DiscussedIn);
        none(&Subject::Thread(w.thread), Rel::CopiedFrom);
        none(&Subject::Thread(w.thread), Rel::Mentions);
        // Subjects that don't exist: nothing, not an error.
        for rel in Rel::ALL {
            none(&Subject::Node(9_999), rel);
            none(&Subject::Thread(9_999), rel);
            none(
                &Subject::Commit("0123456789abcdef0123456789abcdef01234567".into()),
                rel,
            );
        }
        assert!(describe(&w.s, &Subject::Node(9_999)).unwrap().is_none());
        assert!(describe(&w.s, &Subject::Thread(9_999)).unwrap().is_none());
        assert!(describe(&w.s, &Subject::Commit("0123456".into()))
            .unwrap()
            .is_none());
        assert!(related(&w.s, &ticket, &[Rel::Mentions], 0)
            .unwrap()
            .is_empty());
    }

    #[test]
    fn busy_subject_stays_fast() {
        let s = Store::open_in_memory().unwrap();
        let chat = extract::from_window("ms-teams.exe", "Chat | Ross | Microsoft Teams");
        for i in 0..5_000i64 {
            let kind = ["focus", "clipboard", "note", "agent"][(i % 4) as usize];
            let id = s
                .insert_event_at(
                    i * 1_000,
                    kind,
                    "Teams",
                    &format!("capture {i} CLAIM-482"),
                    "",
                    500,
                )
                .unwrap();
            let mut ents = vec![
                Entity::new("ticket", "CLAIM-482"),
                Entity::new("page", &format!("Page {}", i % 300)),
                Entity::new("file", &format!("f{}.rs", i % 200)),
            ];
            if i % 4 == 0 {
                ents.extend(chat.clone());
            }
            s.link_event(id, &ents, 0.1).unwrap();
            if i % 500 == 0 {
                threads::assign(&s, id, true).unwrap();
            }
        }
        s.with_conn(|c| {
            // Every capture is on the ticket's thread, as on a long-running piece of work.
            c.execute_batch(
                "INSERT OR IGNORE INTO event_threads(event_id, thread_id)
                 SELECT id, (SELECT MIN(id) FROM threads) FROM events",
            )?;
            Ok(())
        })
        .unwrap();
        let limit_ms = if cfg!(debug_assertions) { 500 } else { 100 };
        let thread = Subject::Thread(1);
        for subject in [
            node(&s, "ticket", "claim-482"),
            node(&s, "conversation", "ross"),
            thread,
        ] {
            let t = std::time::Instant::now();
            let r = related(&s, &subject, &[], 25).unwrap();
            let took = t.elapsed().as_millis();
            assert!(took < limit_ms, "{subject:?} took {took} ms");
            assert!(!r.is_empty());
            for rel in Rel::ALL {
                let n = r.iter().filter(|x| x.rel == rel).count();
                assert!(n <= 25, "{rel:?} returned {n} rows");
            }
        }
    }

    #[test]
    fn resolve_prefers_code_then_recency() {
        let s = Store::open_in_memory().unwrap();
        event(
            &s,
            1_000,
            "focus",
            "Edge",
            "ocr.rs - Profile 1 - Microsoft Edge",
            0,
            &[Entity::new("page", "ocr.rs")],
        );
        event(
            &s,
            2_000,
            "note",
            "",
            "n",
            0,
            &[
                Entity::new("file", "ocr.rs"),
                Entity::new("file", "ocr.rs.bak"),
            ],
        );
        event(
            &s,
            3_000,
            "note",
            "",
            "n",
            0,
            &[Entity::new("page", "ocr.rs explained")],
        );
        let file = node(&s, "file", "ocr.rs");
        let page = node(&s, "page", "ocr.rs");
        let found = resolve(&s, "ocr.rs").unwrap();
        assert_eq!(found[..2], [file.clone(), page]);
        assert_eq!(found.len(), 4, "partial matches follow: {found:?}");
        // A path names its file; case and spaces don't matter.
        assert_eq!(resolve(&s, " src/OCR.rs ").unwrap()[0], file);

        // Same kind twice over: the most recently seen first.
        event(
            &s,
            4_000,
            "note",
            "",
            "n",
            0,
            &[Entity::new("person", "Ross Geller")],
        );
        event(
            &s,
            5_000,
            "note",
            "",
            "n",
            0,
            &[Entity::new("conversation", "Ross Geller")],
        );
        s.with_conn(|c| {
            c.execute(
                "UPDATE nodes SET last_seen = 4000 WHERE kind = 'person'",
                [],
            )?;
            c.execute(
                "UPDATE nodes SET last_seen = 5000 WHERE kind = 'conversation'",
                [],
            )?;
            Ok(())
        })
        .unwrap();
        let found = resolve(&s, "ross geller").unwrap();
        assert_eq!(
            found,
            [
                node(&s, "conversation", "ross geller"),
                node(&s, "person", "ross geller")
            ]
        );

        // Threads by name; commits by SHA or prefix.
        let e = event(
            &s,
            6_000,
            "note",
            "",
            "CLAIM-482 fix",
            0,
            &extract::from_text("CLAIM-482"),
        );
        let found = resolve(&s, "CLAIM-482").unwrap();
        assert_eq!(found[0], node(&s, "ticket", "claim-482"));
        assert!(matches!(found[1], Subject::Thread(_)), "{found:?}");
        let sha = "0123456789abcdef0123456789abcdef01234567";
        s.insert_commit(sha, e, "gizmo", "main", 6_000).unwrap();
        assert_eq!(resolve(&s, sha).unwrap(), [Subject::Commit(sha.into())]);
        assert_eq!(
            resolve(&s, "0123456").unwrap(),
            [Subject::Commit(sha.into())]
        );
        let c = describe(&s, &Subject::Commit(sha.into())).unwrap().unwrap();
        assert_eq!(
            (c.kind.as_str(), c.key.as_str(), c.label.as_str()),
            ("commit", sha, "0123456 CLAIM-482 fix")
        );

        // Nothing, and nothing odd for wildcards or empty names.
        assert!(resolve(&s, "no such thing").unwrap().is_empty());
        assert!(resolve(&s, "%").unwrap().is_empty());
        assert!(resolve(&s, "  ").unwrap().is_empty());
    }

    #[test]
    fn callers_survive_a_limit_the_callees_fill() {
        let w = code_world();
        let check = node(&w.s, "symbol", "svc/src/filter.java#filter.check");
        let rows = related(&w.s, &check, &[Rel::Calls], 1).unwrap();
        let dirs: Vec<bool> = rows.iter().map(|r| r.outgoing).collect();
        assert_eq!(dirs, [true, false], "{rows:?}");
    }

    #[test]
    fn a_repo_name_does_not_match_every_symbol_under_it() {
        let s = Store::open_in_memory().unwrap();
        s.with_conn(|c| {
            c.execute_batch(
                "INSERT INTO nodes (kind, key, label, weight, first_seen, last_seen) VALUES
                 ('repo', 'svc', 'acme/svc', 1, 10, 10),
                 ('symbol', 'svc/src/a.rs#run', 'run', 1, 30, 30),
                 ('symbol', 'other/src/b.rs#svc_client', 'svc_client', 1, 20, 20);",
            )?;
            Ok(())
        })
        .unwrap();
        let found = resolve(&s, "svc").unwrap();
        // The repo, then the symbol whose own name contains it; not `run`, which only lives there.
        assert_eq!(
            found,
            [
                node(&s, "repo", "svc"),
                node(&s, "symbol", "other/src/b.rs#svc_client")
            ]
        );
    }

    // ------------------------------------------------------------ code relations

    struct Quiet;
    #[async_trait::async_trait]
    impl crate::llm::Llm for Quiet {
        fn name(&self) -> String {
            "quiet".into()
        }
        async fn chat(&self, _s: &str, _u: &str) -> Result<String> {
            Ok(String::new())
        }
    }

    const SHA: &str = "0123456789abcdef0123456789abcdef01234567";
    const SESSION: &str = "0a1b2c3d4e5f60718293";

    /// A real indexed git repo (as in `pack::tests`) with one piece of work on it: a commit
    /// for DEV-9, a stack trace in a note, a pack handed to an agent and an edit by it.
    struct CodeWorld {
        s: Store,
        _tmp: tempfile::TempDir,
        commit: i64,
        note: i64,
        edit: i64,
        pack: i64,
        thread: i64,
    }

    fn code_world() -> CodeWorld {
        use crate::code::{index, pack};
        let git = |dir: &std::path::Path, args: &[&str]| {
            let ok = std::process::Command::new("git")
                .args(["-c", "user.name=t", "-c", "user.email=t@t"])
                .args(args)
                .current_dir(dir)
                .status()
                .map(|s| s.success())
                .unwrap_or(false);
            assert!(ok, "git {args:?}");
        };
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
        git(&root, &["init", "-q"]);
        git(&root, &["add", "-A"]);
        git(&root, &["commit", "-qm", "init"]);
        for i in 0..2 {
            for f in ["Retry.java", "Filter.java"] {
                let text = std::fs::read_to_string(src.join(f)).unwrap();
                std::fs::write(src.join(f), format!("{text}// {i}\n")).unwrap();
            }
            git(&root, &["commit", "-qam", "both"]);
        }
        let s = Store::open_in_memory().unwrap();
        index::register(&s, &src).unwrap().unwrap();
        let repo = index::repos(&s).unwrap().remove(0);
        index::index_repo(&s, &repo).unwrap();
        index::mine_cochange(&s, &repo).unwrap();
        let cwd = root.to_str().unwrap().to_string();

        let a = crate::assist::Assistant::new(
            s.clone(),
            std::sync::Arc::new(Quiet),
            std::sync::Arc::new(extract::Redactor::new(&[])),
        );
        let commit = a
            .commit(&crate::assist::CommitIn {
                repo: "svc".into(),
                branch: "feature/DEV-9-retry".into(),
                sha: SHA.into(),
                subject: "DEV-9 guard retries".into(),
                body: String::new(),
                files: vec!["src/Filter.java".into(), "src/Retry.java".into()],
                root: Some(cwd.clone()),
                hunks: vec![crate::code::join::Hunk {
                    path: "src/Filter.java".into(),
                    start: 3,
                    count: 1,
                }],
            })
            .unwrap();
        let text = "IllegalStateException\n  at Filter.check(Filter.java:3)\n DEV-9";
        let note = s.insert_event("note", "", "boom", text, 0).unwrap();
        s.link_event(note, &extract::from_text(text), 1.0).unwrap();
        threads::assign(&s, note, true).unwrap();
        let pack = pack::build(
            &s,
            &pack::Request {
                task: "DEV-9 is failing again",
                cwd: Some(&cwd),
                budget_tokens: 2000,
                session: SESSION,
                agent: "claude",
            },
        )
        .unwrap()
        .id;
        let hook = crate::agent::HookEvent {
            agent: "claude".into(),
            event: "PostToolUse".into(),
            session: SESSION.into(),
            cwd: cwd.clone(),
            tool: "Edit".into(),
            edited: vec![format!("{cwd}/src/Filter.java")],
            ..Default::default()
        };
        assert_eq!(
            crate::agent::record_edits(&s, &hook).unwrap(),
            ["src/Filter.java"]
        );
        let edit = event(
            &s,
            store_now(),
            "agent",
            "Claude Code",
            "Claude Code edited src/Filter.java",
            0,
            &[
                Entity::new("file", "Filter.java"),
                Entity::new("ticket", "DEV-9"),
            ],
        );
        let thread = s
            .with_conn(|c| {
                Ok(c.query_row(
                    "SELECT thread_id FROM event_threads WHERE event_id = ?1",
                    [commit],
                    |r| r.get(0),
                )?)
            })
            .unwrap();
        CodeWorld {
            s,
            _tmp: tmp,
            commit,
            note,
            edit,
            pack,
            thread,
        }
    }

    fn store_now() -> i64 {
        crate::store::now_ms()
    }

    fn keys(s: &Store, subject: &Subject, rel: Rel, outgoing: bool) -> Vec<String> {
        related(s, subject, &[rel], 25)
            .unwrap()
            .into_iter()
            .filter(|r| r.outgoing == outgoing)
            .map(|r| format!("{}:{}", r.node.kind, r.node.key))
            .collect()
    }

    #[test]
    fn defines_and_calls_for_a_file() {
        let w = code_world();
        let filter = node(&w.s, "file", "filter.java");
        let defs = related(&w.s, &filter, &[Rel::Defines], 25).unwrap();
        let names: Vec<&str> = defs.iter().map(|r| r.node.label.as_str()).collect();
        assert!(
            names.contains(&"Filter.check") && names.contains(&"Filter.seen"),
            "{names:?}"
        );
        assert!(defs
            .iter()
            .all(|r| r.outgoing && !r.derived && r.evidence[0] == "code index"));
        assert!(defs
            .iter()
            .any(|r| r.evidence.contains(&"src/Filter.java:2".to_string())));
        // The symbol the commit changed has a node, so the row can be opened.
        let check = defs
            .iter()
            .find(|r| r.node.label == "Filter.check")
            .unwrap();
        assert_eq!(check.node.key, "svc/src/filter.java#filter.check");
        assert!(check.node.id.is_some());

        // Who calls into this file; what Retry.java calls. Name-based, and labelled so.
        let calls = related(&w.s, &filter, &[Rel::Calls], 25).unwrap();
        let run = calls
            .iter()
            .find(|r| r.node.label == "Retry.run")
            .expect("caller");
        assert!(!run.outgoing && run.derived);
        assert_eq!(run.evidence, ["code index (name-based)"]);
        assert!(
            calls.iter().all(|r| r.node.label != "Filter.seen"),
            "calls inside the file are not listed"
        );
        let retry = node(&w.s, "file", "retry.java");
        assert_eq!(
            keys(&w.s, &retry, Rel::Calls, true),
            ["symbol:svc/src/filter.java#filter.check"]
        );

        // The same from a symbol.
        let sym = node(&w.s, "symbol", "svc/src/filter.java#filter.check");
        assert_eq!(
            keys(&w.s, &sym, Rel::Calls, true),
            ["symbol:svc/src/filter.java#filter.seen"]
        );
        assert_eq!(
            keys(&w.s, &sym, Rel::Calls, false),
            ["symbol:svc/src/retry.java#retry.run"]
        );
        let def = related(&w.s, &sym, &[Rel::Defines], 25).unwrap();
        assert_eq!(def.len(), 1);
        assert_eq!(
            (
                def[0].node.kind.as_str(),
                def[0].node.label.as_str(),
                def[0].outgoing
            ),
            ("file", "src/Filter.java", false)
        );
        assert_eq!(Subject::Node(def[0].node.id.unwrap()), filter);
    }

    #[test]
    fn edited_and_given_for_a_file() {
        let w = code_world();
        let filter = node(&w.s, "file", "filter.java");
        let edited = related(&w.s, &filter, &[Rel::Edited], 25).unwrap();
        assert_eq!(edited.len(), 1);
        assert_eq!(edited[0].evidence, ["session 0a1b2c3d"]);
        assert_eq!(
            (edited[0].node.kind.as_str(), edited[0].node.key.as_str()),
            ("session", SESSION)
        );
        assert!(
            edited[0].node.label.contains("claude"),
            "{}",
            edited[0].node.label
        );
        assert!(!edited[0].outgoing && edited[0].last > 0);
        assert_eq!(
            rows(&w.s, &filter, Rel::Given),
            [(
                format!("pack:#{}", w.pack),
                vec![format!("pack #{}", w.pack)]
            )]
        );
        let given = &related(&w.s, &filter, &[Rel::Given], 25).unwrap()[0];
        assert_eq!(given.node.label, "DEV-9 is failing again");
        // A file no agent touched has neither.
        w.s.link_event(w.note, &[Entity::new("file", "Other.java")], 0.0)
            .unwrap();
        let other = node(&w.s, "file", "other.java");
        assert!(related(&w.s, &other, &[Rel::Edited, Rel::Given], 25)
            .unwrap()
            .is_empty());
    }

    #[test]
    fn modifies_by_commit_subject() {
        let w = code_world();
        let commit = Subject::Commit(SHA.into());
        assert_eq!(resolve(&w.s, &SHA[..10]).unwrap()[0], commit);
        let mut files = keys(&w.s, &commit, Rel::Modifies, true);
        files.sort();
        assert_eq!(
            files,
            [
                "file:filter.java",
                "file:retry.java",
                "symbol:svc/src/filter.java#filter.check"
            ]
        );
        let r = &related(&w.s, &commit, &[Rel::Modifies], 25).unwrap()[0];
        assert_eq!(
            r.evidence,
            ["commit 0123456".to_string(), format!("#{}", w.commit)]
        );
        // What its message names is a mention; what it changed is not repeated there.
        let mut named = keys(&w.s, &commit, Rel::Mentions, true);
        named.sort();
        assert_eq!(
            named,
            ["branch:svc@feature/dev-9-retry", "repo:svc", "ticket:dev-9"]
        );
        assert_eq!(
            keys(&w.s, &commit, Rel::PartOf, true),
            [format!("thread:{}", w.thread)]
        );
        // And from the file: the commits that changed it.
        let filter = node(&w.s, "file", "filter.java");
        assert_eq!(
            rows(&w.s, &filter, Rel::Modifies),
            [(
                format!("commit:{SHA}"),
                vec!["commit 0123456".to_string(), format!("#{}", w.commit)]
            )]
        );
        // A commit capture with no SHA (older data) is still listed, as a capture.
        let old = event(
            &w.s,
            5,
            "commit",
            "git",
            "svc: old",
            0,
            &[Entity::new("file", "Filter.java")],
        );
        let m = rows(&w.s, &filter, Rel::Modifies);
        assert_eq!(m[1], (format!("capture:#{old}"), ev(&[old])));
    }

    #[test]
    fn touches_counts_by_kind_for_a_thread() {
        let w = code_world();
        let r = related(&w.s, &Subject::Thread(w.thread), &[Rel::Touches], 25).unwrap();
        let filter = r
            .iter()
            .find(|r| r.node.key == "filter.java")
            .expect("Filter.java");
        assert_eq!(filter.count, 3);
        assert!(filter.outgoing);
        assert_eq!(
            filter.evidence,
            [
                "edited ×1".to_string(),
                "noted ×1".into(),
                "committed ×1".into(),
                format!("#{}", w.edit),
                format!("#{}", w.note),
                format!("#{}", w.commit)
            ]
        );
        let retry = r
            .iter()
            .find(|r| r.node.key == "retry.java")
            .expect("Retry.java");
        assert_eq!(
            retry.evidence,
            ["committed ×1".to_string(), format!("#{}", w.commit)]
        );
        assert!(r.iter().all(|r| r.node.kind == "file"));
    }

    #[test]
    fn points_at_resolves_a_stack_frame() {
        let w = code_world();
        let err = node(&w.s, "error", "illegalstateexception");
        assert_eq!(
            rows(&w.s, &err, Rel::PointsAt),
            [(
                "symbol:svc/src/filter.java#filter.check".to_string(),
                ev(&[w.note])
            )]
        );
        // An error seen with no frame that resolves points at nothing.
        let e = event(
            &w.s,
            9,
            "note",
            "",
            "x",
            0,
            &[Entity::new("error", "TimeoutError")],
        );
        w.s.set_event_text(e, "TimeoutError at Nowhere.java:1")
            .unwrap();
        let other = node(&w.s, "error", "timeouterror");
        assert!(related(&w.s, &other, &[Rel::PointsAt], 25)
            .unwrap()
            .is_empty());
    }

    #[test]
    fn cochanges_from_git_log() {
        let w = code_world();
        let filter = node(&w.s, "file", "filter.java");
        let r = related(&w.s, &filter, &[Rel::Cochanges], 25).unwrap();
        assert_eq!(r.len(), 1);
        assert_eq!(
            (r[0].node.key.as_str(), r[0].node.label.as_str()),
            ("retry.java", "src/Retry.java")
        );
        assert_eq!(r[0].evidence, [format!("git log ×{}", r[0].count)]);
        assert!(r[0].count >= 2 && r[0].node.id.is_some());
    }

    #[test]
    fn code_rows_all_carry_evidence() {
        let w = code_world();
        let mut seen = std::collections::HashSet::new();
        let mut all: Vec<Subject> =
            w.s.with_conn(|c| {
                let mut st = c.prepare("SELECT id FROM nodes")?;
                let v = st
                    .query_map([], |r| Ok(Subject::Node(r.get(0)?)))?
                    .collect::<rusqlite::Result<_>>()?;
                Ok(v)
            })
            .unwrap();
        all.push(Subject::Thread(w.thread));
        all.push(Subject::Commit(SHA.into()));
        for subject in all {
            for r in related(&w.s, &subject, &[], 25).unwrap() {
                assert!(!r.evidence.is_empty(), "{subject:?} {:?}", r.rel);
                assert!(!r.node.label.is_empty() && !r.node.key.is_empty() && r.count > 0);
                seen.insert(r.rel);
            }
        }
        for rel in [
            Rel::Given,
            Rel::Edited,
            Rel::Defines,
            Rel::Calls,
            Rel::Cochanges,
            Rel::Modifies,
            Rel::Touches,
            Rel::PointsAt,
        ] {
            assert!(seen.contains(&rel), "{rel:?} never produced a row");
        }
    }

    // ------------------------------------------------------------ /api/related

    #[test]
    fn lookup_by_name_gives_subject_alternatives_and_relations() {
        let w = world();
        let a = lookup(
            &w.s,
            &Lookup {
                name: Some("CLAIM-482".into()),
                ..Default::default()
            },
        )
        .unwrap()
        .expect("found");
        assert_eq!(
            (a.subject.kind.as_str(), a.subject.key.as_str()),
            ("ticket", "claim-482")
        );
        assert_eq!(a.alternatives.len(), 1);
        assert_eq!(a.alternatives[0].kind, "thread");
        assert!(a.related.iter().any(|r| r.rel == Rel::DiscussedIn));
        let v = serde_json::to_value(&a).unwrap();
        let first = &v["related"][0];
        assert_eq!(first["rel"], "mentions");
        assert_eq!(first["heading"], "Mentioned in");
        assert!(first["evidence"][0].as_str().unwrap().starts_with('#'));
        assert!(first.get("minutes").is_none());

        // rels and limit narrow it; unknown relation names are ignored unless none is left.
        let q = Lookup {
            name: Some("claim-482".into()),
            rels: Some("mentions, nonsense".into()),
            limit: Some(1),
            ..Default::default()
        };
        let a = lookup(&w.s, &q).unwrap().unwrap();
        assert_eq!(a.related.len(), 1);
        let q = Lookup {
            name: Some("claim-482".into()),
            rels: Some("nonsense".into()),
            ..Default::default()
        };
        assert!(lookup(&w.s, &q).is_err());
    }

    #[test]
    fn lookup_by_id_and_misses() {
        let w = world();
        let Subject::Node(id) = node(&w.s, "document", "q3 pricing.docx") else {
            unreachable!()
        };
        let a = lookup(
            &w.s,
            &Lookup {
                node: Some(id),
                ..Default::default()
            },
        )
        .unwrap()
        .unwrap();
        assert_eq!(a.subject.label, "Q3 pricing.docx");
        assert!(a.alternatives.is_empty());
        let a = lookup(
            &w.s,
            &Lookup {
                thread: Some(w.thread),
                ..Default::default()
            },
        )
        .unwrap()
        .unwrap();
        assert_eq!(a.subject.kind, "thread");
        for q in [
            Lookup {
                name: Some("no such thing".into()),
                ..Default::default()
            },
            Lookup {
                node: Some(9_999),
                ..Default::default()
            },
            Lookup {
                thread: Some(9_999),
                ..Default::default()
            },
            Lookup {
                commit: Some("0123456789".into()),
                ..Default::default()
            },
            Lookup::default(),
        ] {
            assert!(lookup(&w.s, &q).unwrap().is_none());
        }
    }

    #[test]
    fn lookup_by_commit_prefix() {
        let w = code_world();
        let a = lookup(
            &w.s,
            &Lookup {
                commit: Some(SHA[..8].into()),
                ..Default::default()
            },
        )
        .unwrap()
        .unwrap();
        assert_eq!(
            (a.subject.kind.as_str(), a.subject.key.as_str()),
            ("commit", SHA)
        );
        assert!(a
            .related
            .iter()
            .any(|r| r.rel == Rel::Modifies && r.heading == "Modifies"));
    }
}
