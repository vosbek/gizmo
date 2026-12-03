# Work Graph, Release 1 Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Replace the co-occurrence graph with a typed, evidence-carrying read model over facts Gizmo already stores: a shared core for all tools plus the code relations, an MCP `gizmo_related` tool, and a list inspector on the Graph page.

**Architecture:** No relation is stored as an edge. `src/graph.rs` holds the closed vocabulary (`Rel`) and one SQL query per relation over existing tables (`events`, `event_nodes`, `event_threads`, `thread_members`, `context_packs`, `agent_edits`, `symbols`, `calls`, `cochange`, new `commits`). Every result row carries evidence. The server exposes it as `/api/related`; MCP and the UI both read that.

**Tech Stack:** Rust (rusqlite, axum, tokio), Effect UI (TypeScript), existing test patterns (`Store::open_in_memory`, temp git repos as in `pack::tests`).

**Spec:** `docs/superpowers/specs/2026-12-02-work-graph-design.md`, with detail in `docs/graph-review.md` (§3.2 relations, §5.1–5.2 query and MCP, §6.3 inspector, §7 deletions, §8 phases 0–1). This plan covers phases 0 and 1 only.

## Global Constraints

- `node scripts/verify.mjs` passes at the end of every task (fmt, clippy `-D warnings` with `--features embedded`, tests, CLAUDE.md rules, UI typecheck, bundle current).
- No model call on any capture path. Everything stored passes through `Redactor` first.
- No new background threads; background runtime stays at 2 workers / 4 blocking threads.
- Git is never modified; Gizmo stores commit SHAs and names only, never patch content.
- Screen-only learning: window titles, OCR text, clipboard, notes, git and agent hooks. No service APIs.
- Every `Related.evidence` is non-empty; every pack item's `reasons` stays non-empty.
- UI: Effect UI naming (`ClickedX`, `SucceededX`, Commands imperative); I/O in Query/Command services; commit rebuilt `ui/dist/index.html`. Palette and fonts per CLAUDE.md; no emoji, no colored card edges.
- Names of people may be shared anywhere. Window titles, screen text and clipboard are never added to team handovers (`team::build` is not changed in this release).
- Model-made links (`event_nodes.source = 'model'`) are shown as mentions only and never used as relation endpoints.

## Review Focus

1. A subject with thousands of captures (a busy repo or `page`): every relation is capped by `limit_per_rel` and returns in under 100 ms on the live-sized DB; test with 5,000 seeded events.
2. A name that matches several kinds (`ocr.rs` as file and page, "Ross" as person from a title and from Enrich): `resolve` prefers code kinds, then the most recently seen node, and the inspector lists the other matches.
3. Existing user data on upgrade: the migration drops `edges`, `app`/`domain` nodes and renames `thread`→`conversation` without losing `event_nodes` links or thread membership; idempotent on a second start.
4. Titles that don't match any parser (unknown app, empty title, "Inbox"): no entity, no panic.
5. "Delete my data" and retention after the change: no reference to `edges` remains; `prune` and `delete_all_captures` still pass.

---

### Task 1: Stop writing edges (phase 0)

**Files:**
- Modify: `src/store.rs` (schema, `link_event`, remove `link_sequence`, `link_nodes`, `bump_edge`, `Edge`, `Graph`, `graph`, `node_context`; `delete_all_captures`; tests)
- Modify: `src/capture.rs:121,228,358`, `src/demo.rs:345`, `src/assist.rs:257`, `src/server.rs:54-55,158-170`, `src/mcp.rs` (`gizmo_recent_context`)
- Modify: `src/gitcap.rs:37` (full SHA)

**Interfaces:**
- Produces: `Store::link_event(&self, event_id: i64, entities: &[Entity], weight: f64) -> Result<Vec<i64>>` (unchanged signature, no edge writes); `store::migrate(c: &Connection) -> Result<()>` called from `init_schema` after `threads::migrate`; route `GET /api/top?hours=<h>&limit=<n>` → `Vec<Node>` from `top_nodes_between(now - h, now, n)`.

- [ ] **Step 1: Write failing tests in `store::tests`**

```rust
#[test]
fn linking_many_entities_is_linear() {
    let s = Store::open_in_memory().unwrap();
    let id = s.insert_event_at(1_000, "commit", "git", "c", "", 0).unwrap();
    let ents: Vec<_> = (0..60).map(|i| Entity::new("file", &format!("f{i}.rs"))).collect();
    s.link_event(id, &ents, 1.0).unwrap();
    let (en, tables): (i64, i64) = s.with_conn(|c| Ok((
        c.query_row("SELECT COUNT(*) FROM event_nodes", [], |r| r.get(0))?,
        c.query_row("SELECT COUNT(*) FROM sqlite_master WHERE name = 'edges'", [], |r| r.get(0))?,
    ))).unwrap();
    assert_eq!((en, tables), (60, 0));
}

#[test]
fn top_nodes_respect_the_window() {
    // one node seen at t=1_000, another at t=9_000; window [5_000, 10_000) returns only the second
}
```

Delete `graph_roundtrip` (it asserts edges).

- [ ] **Step 2: Run** `cargo test store::` — Expected: FAIL (`edges` table exists / count 1770 pairs).
- [ ] **Step 3: Implement.** Remove the pair loop and edge functions; drop `edges` from `SCHEMA`; add `store::migrate` running `DROP TABLE IF EXISTS edges`; remove `DELETE FROM edges` from `delete_all_captures`; delete the three callers in capture/demo; `Assistant::ask` uses `top_nodes_between(start_of_today_ms(), now_ms(), 20)`; replace `/api/graph` and `/api/node/{id}` with `/api/top`; `gizmo_recent_context` reads `/api/top?hours={hours}&limit=30`; `gitcap::send_head` uses `rev-parse HEAD` (full SHA).
- [ ] **Step 4: Run** `cargo test` — Expected: all pass, including unchanged `threads::tests` and `pack::tests`.
- [ ] **Step 5: Commit** `git commit -m "Stop writing pairwise graph edges; drop the edges table"`

### Task 2: `commits` table with full SHA, and backfill

**Files:**
- Modify: `src/store.rs` (schema + `store::migrate` backfill), `src/assist.rs` (`Assistant::commit` inserts a row)

**Interfaces:**
- Produces: table `commits(sha TEXT PRIMARY KEY, event_id INTEGER NOT NULL REFERENCES events(id) ON DELETE CASCADE, repo TEXT NOT NULL, branch TEXT NOT NULL, ts INTEGER NOT NULL)`, index on `event_id`; `Store::commit_by_prefix(&self, prefix: &str) -> Result<Option<CommitRow>>` with `pub struct CommitRow { sha, event_id, repo, branch, ts }` (min prefix length 7).

- [ ] **Step 1: Failing tests:** `commit_rows_are_written_with_the_event` (calling `Assistant::commit` with sha `"0123456789abcdef0123456789abcdef01234567"` yields a `commits` row; `commit_by_prefix("0123456")` finds it); `backfill_parses_old_commit_events` (an event of kind `commit` with text `"cb1d17c on main (gizmo)\n\nsubject"` gains row `{sha: "cb1d17c", branch: "main", repo: "gizmo"}`; an unparseable text is skipped; running migrate twice leaves one row).
- [ ] **Step 2: Run** `cargo test commit` — FAIL.
- [ ] **Step 3: Implement** the table, the insert in `Assistant::commit` (redacted fields as today), and the backfill in `store::migrate` (`INSERT OR IGNORE`, parse `^(\S+) on (\S+) \((.+?)\)`).
- [ ] **Step 4: Run** `cargo test` — PASS.
- [ ] **Step 5: Commit** `"Commits table keyed by full SHA, backfilled from commit captures"`

### Task 3: Core vocabulary at capture: kinds, title parsers, provenance, migration

**Files:**
- Modify: `src/extract.rs` (`from_window`, `from_text`, new `work_entities`), `src/threads.rs` (`member_weight`), `src/store.rs` (`event_nodes.source`, `link_event_model`, migration), `src/assist.rs` (`enrich` uses `link_event_model`)

**Interfaces:**
- Produces: `pub fn work_entities(app: &str, title: &str) -> Vec<Entity>` where `app` is the friendly name (`friendly_app`); `Store::link_event_model(&self, event_id: i64, entities: &[Entity]) -> Result<Vec<i64>>` (writes `event_nodes.source = 'model'`); column `event_nodes.source TEXT NOT NULL DEFAULT 'capture'`.
- Node kinds after this task: no `app`, no `domain`; Teams/Outlook `thread` becomes `conversation`; new `meeting`, `document`, `design`, `person`.

- [ ] **Step 1: Failing tests in `extract::tests`:**

```rust
#[test]
fn work_titles() {
    let k = |app, t| kinds(&work_entities(app, t));
    assert_eq!(k("Teams", "Chat | Ross Geller | Microsoft Teams"), ["conversation:ross geller", "person:ross geller"]);
    assert_eq!(k("Teams", "Claims intake sync | Meeting | Microsoft Teams"), ["meeting:claims intake sync"]);
    assert_eq!(k("Outlook", "RE: CLAIM-482 pricing - matt@corp.com - Outlook"), ["conversation:re: claim-482 pricing"]);
    assert_eq!(k("Word", "Q3 pricing.docx - Word"), ["document:q3 pricing.docx"]);
    assert_eq!(k("Excel", "Rates.xlsx - Excel"), ["document:rates.xlsx"]);
    assert_eq!(k("Figma", "Claims flow – Figma"), ["design:claims flow"]);
    assert_eq!(k("Edge", "Claims flow – Figma - Profile 1 - Microsoft Edge"), ["design:claims flow"]);
    assert_eq!(k("Edge", "Intake spec - Claims - Confluence - Profile 1 - Microsoft Edge"), ["document:intake spec"]);
    assert!(work_entities("Outlook", "Inbox - matt@corp.com - Outlook").is_empty());
    assert!(work_entities("Notepad", "").is_empty());
}
#[test]
fn no_app_or_domain_entities() { /* from_window("ms-teams.exe", …) and from_text("see https://example.com/x") contain no kind "app" or "domain" */ }
```

(`kinds` already renders `kind:key`; adjust to that helper's exact format.) In `store::tests`: `migration_reshapes_old_nodes` — seed an old-shape store (`app`, `domain`, Teams `thread` nodes with `event_nodes` and `thread_members` rows, plus a focus event `app="Word"`, title `"Q3 pricing.docx - Word"` linked to a `page` node); after `store::migrate` twice: no `app`/`domain` nodes, the Teams node is `conversation` with its links kept, the Word event links a `document` node; `enrich_links_are_model_sourced` — `link_event_model` rows have `source = 'model'`.

- [ ] **Step 2: Run** `cargo test extract:: store::` — FAIL.
- [ ] **Step 3: Implement.** `from_window` stops emitting `app` and calls `work_entities(&friendly_app(process), title)` for non-editor apps (browser titles: strip the trailing ` - <profile> - <browser>` first; recognise `– Figma`, `- Confluence`, `- SharePoint`, `.docx/.xlsx/.pptx/.pdf` names, `- Google Docs`; otherwise `page` as today). `from_text` stops emitting `domain`. Add `friendly_app` entry `"figma" => "Figma"`. `threads::member_weight`: `conversation | meeting | document | design | person => Some(0)`; `page` unchanged. Migration in `store::migrate` (idempotent): add the `source` column via `pragma_table_info`; `DELETE FROM nodes WHERE kind IN ('app','domain')`; `UPDATE nodes SET kind='conversation' WHERE kind='thread'` (merge into an existing `conversation` node on key conflict by repointing `event_nodes`/`thread_members` first); re-run `work_entities(events.app, events.title)` over focus events linked to `page` nodes, link the result, and delete `page` nodes left with no `event_nodes` rows. `enrich` calls `link_event_model`.
- [ ] **Step 4: Run** `cargo test` — PASS.
- [ ] **Step 5: Commit** `"Core work kinds from titles: conversation, meeting, document, design, person; drop app and domain"`

### Task 4: `graph.rs` vocabulary and core relations

**Files:**
- Create: `src/graph.rs` (register `mod graph;` in `src/main.rs`)

**Interfaces:**
- Produces:

```rust
pub enum Subject { Node(i64), Thread(i64), Commit(String) }
#[derive(Serialize, Clone, Copy, PartialEq, Eq)] #[serde(rename_all = "snake_case")]
pub enum Rel { Mentions, PartOf, Anchors, WorkedOn, DiscussedIn, With, CopiedFrom,
               Given, Edited, Defines, Calls, Cochanges, Modifies, Touches, PointsAt }
#[derive(Serialize)] pub struct NodeRef { pub kind: String, pub key: String, pub label: String, pub id: Option<i64> }
#[derive(Serialize)] pub struct Related {
    pub rel: Rel, pub outgoing: bool, pub node: NodeRef,
    pub count: i64, pub last: i64, pub evidence: Vec<String>, pub derived: bool }
pub fn related(store: &Store, subject: &Subject, rels: &[Rel], limit_per_rel: usize) -> Result<Vec<Related>>;
pub fn describe(store: &Store, subject: &Subject) -> Result<Option<NodeRef>>;
pub fn resolve(store: &Store, name: &str) -> Result<Vec<Subject>>; // best first
```

Empty `rels` means all. Evidence strings: `"#<event id>"` for captures, `"commit <sha7>"`, `"pack #<id>"`, `"code index"`, `"git log ×<n>"`. Unsupported `(subject kind, Rel)` returns nothing.

- [ ] **Step 1: Failing tests in `graph::tests`** (seed with `Store::open_in_memory`, `link_event`, `threads::assign`):
  - `mentions_lists_captures_with_event_evidence` — ticket CLAIM-482 mentioned by 2 captures → captures-side rows with evidence `["#1","#2"]`.
  - `part_of_and_anchors_for_a_thread` — a thread anchored by CLAIM-482 lists the ticket under `Anchors` and its captures' subjects under `PartOf`.
  - `discussed_in_links_a_ticket_to_a_teams_conversation` — a Teams focus event titled `Chat | Ross | Microsoft Teams` whose OCR text names CLAIM-482 → ticket `DiscussedIn` conversation `ross`, evidence that event; conversation `With` person `ross`.
  - `worked_on_sums_focus_minutes` — two focus events (2 min, 3 min) on a document → `count` 2, evidence both ids.
  - `copied_from_uses_the_window_in_front` — clipboard event 1 s after a focus event on a document → document `CopiedFrom` (incoming) the clipboard capture.
  - `model_links_are_never_endpoints` — a `person` linked only via `link_event_model` appears in no `With` row.
  - `every_row_has_evidence` and `unsupported_pairs_are_empty` — iterate all `Rel` over each seeded subject.
  - `busy_subject_stays_fast` — 5,000 captures mentioning one ticket: `related(.., &[], 25)` returns ≤ 25 rows per relation in under 100 ms (debug build: 500 ms).
  - `resolve_prefers_code_then_recency` — `"ocr.rs"` with a `file` and a `page` node returns the file first; a 40-hex string resolves to `Subject::Commit`.
- [ ] **Step 2: Run** `cargo test graph::` — FAIL (module missing).
- [ ] **Step 3: Implement** one private `fn` per relation, each a single indexed query capped at `limit_per_rel`, joining `event_nodes` with `source = 'capture'`. `DiscussedIn`: captures of `conversation`/`meeting` nodes that also link the subject. `CopiedFrom`: clipboard events whose nearest preceding focus event (≤ 5 s) links the subject.
- [ ] **Step 4: Run** `cargo test graph::` — PASS.
- [ ] **Step 5: Commit** `"graph.rs: closed relation vocabulary and core relations with evidence"`

### Task 5: Code relations

**Files:**
- Modify: `src/graph.rs`

**Interfaces:**
- Consumes: Task 4 types; `commits` (Task 2); `context_packs.files`, `agent_edits`, `symbols`, `calls`, `cochange`, `code_files`; `crate::code::join::symbols_in_text`.
- Produces: implementations for `Given`, `Edited`, `Defines`, `Calls` (marked `derived: true`, evidence `"code index (name-based)"`), `Cochanges`, `Modifies` (commit → files via the commit event's `file` mentions), `Touches` (thread → files with counts by evidence kind), `PointsAt` (error → symbol).

- [ ] **Step 1: Failing tests** using a real temp git repo indexed as in `pack::tests`: `defines_and_calls_for_a_file`, `edited_and_given_for_a_file` (one `agent_edits` row + one pack containing the file → `Edited` evidence `"session <8 chars>"`, `Given` evidence `"pack #<id>"`), `modifies_by_commit_subject` (`Subject::Commit(full sha)` lists its files), `touches_counts_by_kind_for_a_thread`, `points_at_resolves_a_stack_frame`, `cochanges_from_git_log`.
- [ ] **Step 2: Run** `cargo test graph::` — FAIL.
- [ ] **Step 3: Implement** the eight queries.
- [ ] **Step 4: Run** `cargo test` — PASS; `pack::tests` unchanged.
- [ ] **Step 5: Commit** `"graph.rs: code relations"`

### Task 6: `/api/related` and MCP `gizmo_related`

**Files:**
- Modify: `src/server.rs` (route), `src/mcp.rs` (replace `gizmo_entity`)

**Interfaces:**
- Produces: `GET /api/related?node=<id>|thread=<id>|commit=<sha>|name=<text>&rels=<comma list>&limit=<n>` → `{ subject: NodeRef, alternatives: [NodeRef], related: [Related] }` (`name` uses `graph::resolve`; first match is the subject, the rest are alternatives; unknown name → 404 with "Nothing matches"). MCP tool `gizmo_related` with the input schema in review §5.2 (`name`, `relations`, `cwd`, `limit`), its `relations` enum limited to this release's `Rel` values in snake_case, rendering `# <label> (<kind>)` then one `## <Rel>` section per relation, each line `- <label> — <count>× · <evidence…>`, derived rows suffixed ` (name-based)` / ` (probable)`.

- [ ] **Step 1: Failing tests:** in `mcp` tests, `tools_list_has_related_not_entity`; a render test feeding a fixed `/api/related` JSON value to the renderer fn `render_related(v: &Value) -> String` and asserting the header, a section heading and an evidence line.
- [ ] **Step 2: Run** `cargo test mcp::` — FAIL.
- [ ] **Step 3: Implement** the handler (`spawn_blocking` around `graph::related`) and the tool.
- [ ] **Step 4: Run** `cargo test` — PASS.
- [ ] **Step 5: Commit** `"gizmo_related: typed relations for agents over /api/related"`

### Task 7: Graph page becomes the list inspector

**Files:**
- Rewrite: `web/src/pages/GraphPage.ts`; Delete: `web/src/domain/layout.ts`
- Modify: `web/src/domain/Api.ts` (remove `GraphData`, `GraphEdge`, `NodeContext`; add `Related`, `RelatedResponse`), `web/src/queries/Gizmo.ts` (remove `GetGraph`, `GetNodeContext`; add `GetRelated`), `web/src/App.ts` (graph seed carries `{ node?: number, thread?: number }`), `web/src/pages/TodayPage.ts`, `SearchPage.ts`, `ThreadsPage.ts` (a thread links to the inspector with `thread=<id>`), `web/src/styles.css`, `ui/dist/index.html`

**Interfaces:**
- Consumes: `/api/related` (Task 6), `/api/search` for the find box (its `nodes`).
- Produces: `GetRelated` Query (`args: { node?: number, thread?: number, commit?: string }`, tags `[EventsTag]`); messages `ChangedFind`, `SubmittedFind`, `ClickedRelated { node?: number, thread?: number }`, `ClickedEvidence { event: number }` (emits `RequestedSearch` with `#<id>`), `ClickedBack`.

- [ ] **Step 1: Build** the page per review §6.3: find box + breadcrumb of the last 5 subjects; header (label, kind, key); sections in fixed order — Work (part of, anchors, touches, edited, given), Discussed in / With, Worked on, Commits (modifies), Errors (points at), Code (defines, calls, changes with), Mentions — each row: label, count, date, evidence chips; derived rows show "name-based"/"probable" in muted text. A thread subject renders its captures as an indented timeline (time, title, evidence). Default subject: the most recently active thread. No canvas.
- [ ] **Step 2: Run** `cd web && pnpm check && pnpm build` — PASS; `grep -r "layout.ts\|GetGraph\|GetNodeContext" web/src` — no matches.
- [ ] **Step 3: Verify in the browser** (Gizmo running): open `/#graph`, click a thread, a file, a ticket; screenshots show grouped relations with evidence, and clicking evidence opens Search on that capture.
- [ ] **Step 4: Commit** with the rebuilt bundle: `"Graph page: list inspector over typed relations; remove the force layout"`

### Task 8: Docs, Help, and release check

**Files:**
- Modify: `README.md` (graph section: vocabulary, screen-only, `gizmo_related`), `web/src/pages/HelpPage.ts` (Pages table line for Graph; FAQ "How does the graph work?"), `src/main.rs` HELP if it names `gizmo_entity`, `CLAUDE.md` (one line: relations live in `graph.rs`; add a relation with a test there)

- [ ] **Step 1:** Update the docs and Help copy.
- [ ] **Step 2: Run** `node scripts/verify.mjs` — Expected: `verify: PASS`.
- [ ] **Step 3:** Install the release build, restart Gizmo, confirm the log shows the migration ran once and `/api/related?name=gizmo` returns relations on real data; record before/after DB size.
- [ ] **Step 4: Commit** `"Docs and Help for the work graph"`
