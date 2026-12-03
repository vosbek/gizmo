# Gizmo knowledge graph: review and redesign

Status: research only, no code changed. Written 2026-12-02 against branch `claude-ocr-hardening` (cb1d17c).

Numbers marked "measured" come from read-only aggregate queries against the owner's live database
(`%LOCALAPPDATA%\gizmo\data\gizmo.db`) on the day of writing. They are slightly newer than the
figures in the brief (5,806 edges rather than 5,782). Things I could not verify are marked "unsure". Revised the same day with a call on every decision
and an answer to every open question; read "Recommended design" first.

## Summary

- The `edges` table is a by-product, not a design. 96% of it is `co_occurs`, and essentially all of
  that comes from 18 commit events: `Store::link_event` links every pair of entities in one capture,
  and one commit carries up to 62 entities (1,891 pairs from a single commit).
- Nothing an agent sees depends on those edges. `pack.rs` never reads `edges`. Threads never read
  `edges`. The useful structure is the bipartite `event_nodes` table (1,076 rows) plus tables that are
  not in the "graph" at all: `agent_edits`, `context_packs`, `symbols`, `calls`, `cochange`,
  `thread_members`, `event_threads`.
- Recommendation: delete stored pairwise edges. Define a small closed vocabulary of typed relations
  and answer them with named queries over the facts Gizmo already records (a read model, in atomic's
  sense). Add one new captured fact family, agent steps (explore / edit / verify / run / commit),
  classified in the hook process without a model.
- Serve agents first: a typed `gizmo_related` MCP tool, three new pack signals, and a SessionStart
  primer built from thread facts instead of a full-text search for a canned sentence.
- For people: drop the global force view and the canvas. Replace it with a list inspector (one
  subject, its relations grouped by type, evidence underneath; a thread shows as its lineage in time
  order), which is the same query the agent gets.

---

## Recommended design

This is the design if every call in this document is accepted. Sections 1 to 8 hold the evidence and
the options behind it; section 9 answers the open questions; section 10 lists the calls.

### The goal it serves

- Low footprint, high value. Background process unchanged: no new thread, no new runtime work, no
  model call on any capture path, local SQLite only, everything stored redacted first.
- Git is untouched and stays the authority. Gizmo stores a commit's full SHA and the names of what it
  touched. It never stores patch content and never answers questions about history that git answers.
- Agents first. When an agent is asked about something, it sees what is related to it, by named
  relation, with the capture, step or commit that proves it. Code relations come first.
- More capture of exploration and verification, classified without a model.

### Vocabulary

Node kinds (closed set): `thread`, `ticket`, `branch`, `repo`, `session`, `turn`, `step`, `pack`,
`commit`, `file`, `symbol`, `error`, `page`, `conversation`, `pr`, `issue`, `note`.
Gone: `app`, `domain`. Teams and Outlook items are renamed from `thread` to `conversation`.

Relations (closed set). None is stored as an edge; each is one named query over the table that
holds the fact, and each result carries its evidence.

| | Relation | Meaning | Lives in |
|---|---|---|---|
| Captured | `mentions` | a capture names an entity | `event_nodes` |
| Captured | `part_of`, `anchors` | capture is on a thread; ticket or branch identifies it | `event_threads`, `thread_members` |
| Captured | `asked_in`, `given` | a prompt in a session; the files its pack showed | `agent_turns` (new), `context_packs` |
| Captured | `explored`, `edited`, `verified`, `ran` | what the agent read or searched, changed, tested or built, and ran | `agent_steps` (new), `agent_edits` |
| Captured | `committed` | a commit by full SHA, its repo and branch, and the turn that ran `git commit` when seen | `commits` (new) |
| Derived | `defines`, `calls`, `cochanges` | code structure and co-change | code index, git log |
| Derived | `modifies` | commit to files and symbols | commit hunks at capture, git by SHA |
| Derived | `touches` | thread to files and symbols, with counts by kind of evidence | join over the above |
| Derived | `points_at` | error to the symbol in its stack frame | `join::symbols_in_text` |
| Derived | `read_before_edit` | files explored before an edit to this file, in at least 2 turns | `agent_steps` order within a turn |
| Derived | `verified_by` | the command run after edits to this file, with its last outcome | `agent_steps` order within a turn |
| Derived | `produced` | turn to commit; captured when seen, otherwise labelled probable | `commits`, file overlap |

Files are identified as `repo/path` wherever the path is known, the same shape symbols already use;
bare names from screen text and the clipboard stay loose and are resolved when read.

### What is captured

Unchanged: windows, clipboard, OCR text, notes, commits, agent prompts and edits.

New, all from the hooks that already exist:

- **Steps.** Each agent tool call is classified in the short-lived hook process into `explore`,
  `edit`, `verify`, `run` or `commit` from the tool name and, for shell tools, the command. The
  background process receives the kind, the path, one redacted string of at most 200 characters, and
  pass / fail when the agent reports it. Tool output is never sent or stored.
- **Turns.** One row per prompt, tying the prompt capture to its session and to the pack it was given.
- **Commits.** Full SHA, repo and branch in a table, so anything can be joined to a commit by hash.

Measured cost: 14 ms median for the hook process, about 60 ms as an agent launches it; no wait on
Claude Code, where step hooks run in the background. About 100 bytes per distinct step.

### What agents get

1. **On every prompt, a better pack.** Same budget, three new sources of reasons: this thread's own
   files (`edited 3x on this thread`), what earlier turns read before editing the seed file, and a
   Verify block naming the command that checks this code and how it last went.
2. **At session start, a thread digest** for the branch in hand (last prompts, uncommitted edits,
   last verification, last commits, open errors) in place of a search for a fixed sentence.
3. **On request, `gizmo_related`**, replacing `gizmo_entity`: typed relations for a file, symbol,
   ticket, branch, thread, commit or error.

For the prompt *"the OCR gate still re-reads the same window too often, fix it"* in the gizmo repo on
`claude-ocr-hardening`, the pack would read (illustrative; `<- new` marks what does not exist today):

```text
# Context from Gizmo
- Task: the OCR gate still re-reads the same window too often, fix it
- Repo: gizmo (C:/devl/workspace/gizmo)
- Thread: gizmo · claude-ocr-hardening                                   <- new

## Related history
- [agent #401, Tue 20:48] Asked Claude Code: harden OCR against private windows ...
- [clipboard #388, Tue 20:55] stacktrace from gizmo - Visual Studio Code
  error[E0308]: mismatched types --> src/ocr.rs:212 ...

## Verify                                                                <- new
- `cargo test ocr::`  passed Tue 21:14  (ran after edits to src/ocr.rs in 3 turns)
- `cargo clippy --features embedded`  passed Tue 21:15

## Code
### Gate.allow — src/ocr.rs:118-141
Why: edited 3x on this thread (Claude Code, Tue); changed in cb1d17c on this thread; in the stack trace from #388
### OcrWorker.read — src/capture.rs:328-362
Why: calls Gate.allow; read before editing ocr.rs in 3 turns              <- new reason

## Also relevant
- `fn same_window(expected: isize, ...) -> bool` src/capture.rs:366 — changes with ocr.rs (4 commits)
- `pub ocr_max_chars: usize` src/config.rs:88 — read before editing ocr.rs in 2 turns   <- new
```

And if the agent then asks `gizmo_related {"name": "src/ocr.rs"}`:

```text
# src/ocr.rs (file, gizmo)
Work
- thread: gizmo · claude-ocr-hardening (edited 9x, read 14x, 2 commits)
- edited by Claude Code: session 7c1e turn 4, Tue 21:10 [pack #36 did not include it]
- committed: cb1d17c "Testing and verification report" (Gate.allow, Chrome.strip)
- seen with: error[E0308] in clipboard #388, Tue 20:55
Verified by
- `cargo test ocr::` passed Tue 21:14 (after 3 of the last 4 edits)
Read before editing it (2+ turns)
- src/capture.rs (3 turns), src/config.rs (2 turns)
Code
- defines: Gate.allow, Chrome.strip, clean, tidy, read_window_via_child (+6)
- changes with: src/capture.rs (4 commits)
- called from: OcrWorker.read (name-based, approximate)
```

### What people see

The Graph page stays on the rail and becomes a list inspector: a find box, one subject, its relations
grouped by name, and under each row the evidence, every node clickable to become the next subject.
When the subject is a thread the page is its lineage in time order: prompt, what was given, explored
and edited, how verification went, the commit. No canvas and no force layout. It is the same query
the agent gets, so it doubles as the place to check what the agent was told. Pack reasons on the
Context page link into it. A drawn column view (6.1) is designed but not built unless a picture is
wanted.

### What is deleted

- Pairwise `co_occurs`, `followed_by` and node-to-node `mentions` writes, and the `edges` table
  (5,806 rows today).
- `Store::graph`, `Store::node_context`, `/api/graph`, `/api/node/{id}`, MCP `gizmo_entity`.
- `web/src/domain/layout.ts` and the canvas in `GraphPage.ts`.
- `app` and `domain` as node kinds; symbols as top-level peers (they appear under their file).
- The fixed-sentence SessionStart pack; title parsing in `team::build`; short SHAs.

### Phase order and footprint

| Phase | What ships | Footprint |
|---|---|---|
| 0 + 1, one release | Stop writing edges and drop the table; fix "most-touched" to respect its time window; full SHA; `commits` table; `src/graph.rs` with `related()` over facts that exist today; `gizmo_related`; the list inspector | Net reduction. A 62-entity commit goes from about 2,000 row writes to about 125. No new capture, no hook change, no new thread. The window loses its per-frame simulation |
| 2 | File identity: one resolver, in-place key migration, guard test on thread assignment | One indexed lookup per file entity at capture. No new table |
| 3 | Step capture: classifier in the hook, `agent_turns`, `agent_steps`, wider matchers, failure events, background step hooks on Claude Code | One 14 ms process per agent tool call (about 60 ms as launched); one row per distinct step, under 200 KB on a heavy day; nothing new in the background process |
| 4 | Agents consume it: three pack signals, thread digest at session start, handover reads steps, per-candidate signal logging (roadmap 1a) | A few indexed queries per pack build. Pack size unchanged; Verify block 30 to 60 tokens |
| 5, optional | `tests` relation by naming; demotion of files given but never used; column drawing; `imports` only if the 1a log shows a need | Decided per item, with evidence |

Phases 2 and 3 are independent and can swap.

### Still uncertain

- How a failed shell command looks in a Codex hook payload. Until seen, Codex verification outcomes
  are recorded as unknown.
- That Claude Code sends a non-zero Bash exit to `PostToolUseFailure`. Its docs show this by example
  and do not state it as a rule; confirm on one real run.
- Whether Codex and Copilot can run a hook without the agent waiting. If not, they pay about 60 ms
  per tool call, which I judge acceptable.
- Whether `read_before_edit` improves the edit hit rate (36% today). It is cheap to try and the
  per-candidate log will show it; drop it if it does not.
- The file identity migration is the one step that can regress something that works (thread joining).

### Ideas taken from atomic

Concepts only, re-expressed in Gizmo's own tables and names. No atomic code, ontology file or format
is used. Atomic is Apache-2.0; details in 3.5.

- The graph is a rebuildable read model over authoritative records, and recording must capture what
  cannot be inferred later (captured versus derived).
- Membership is not neighbourhood: named relations, never "everything within N hops".
- A small closed vocabulary with a domain and range per relation.
- Classifying an agent's tool calls into kinds of step by rule (exploration, commitment,
  verification, execution, error), and reading causal links from their order within a turn.
- Keeping a captured association distinct from a later or inferred one.
- Every shortcut relation keeps its evidence; full hashes are identities, short ones are labels.
- The inspector: pin one node, list its relations by name in both directions, click through; say so
  when a list was cut short.

---

## 1. Diagnosis

### 1.1 Where the hairball comes from

`Store::link_event` (`src/store.rs:338`) upserts each entity, writes `event_nodes`, then runs a
nested loop that bumps a `co_occurs` edge for every pair. Cost is n(n-1)/2 per capture.

Measured, entities per event and the pairs they imply:

| Event kind | Events with entities | Avg entities | Max | Pairs implied |
|---|---|---|---|---|
| commit | 18 | 22.2 | 62 | 5,914 |
| focus | 342 | 1.5 | 10 | 259 |
| agent | 82 | 1.9 | 9 | 141 |
| clipboard | 4 | 3.0 | 4 | 15 |

The commit path is the cause. `Assistant::commit` (`src/assist.rs:140`) puts the repo, the branch,
any ticket, up to 25 file basenames, everything `extract::from_text` finds in the message, and every
symbol overlapping a diff hunk (`join::symbols_in_hunks`) into one `link_event` call. All 163 symbol
nodes in the database were created by commits (measured). `co_occurs` by endpoint kinds: file-symbol
1,897, symbol-symbol 1,693, file-file 1,032. That is "these things were in the same commit" stored
quadratically. Git already knows it linearly, and `cochange` (`index::mine_cochange`) already stores
the useful part of it (pairs that recur at least twice, commits of 2 to 25 files).

Other consequences:

- The highest-degree node in the graph is a `domain` (degree 265), and `domain`-`symbol` accounts for
  162 edges. Most likely this is the host of the session URL in commit trailers, extracted by
  `from_text` over the commit body (inferred from the counts, I did not read the row). A URL host in
  a trailer is "related" to every symbol the commit touched.
- 85% of `co_occurs` edges have weight between 0.5 and 1.0, that is, seen once. Weight carries almost
  no ranking information.
- Average node degree is 32. The 90 nodes the Graph page asks for (`web/src/queries/Gizmo.ts:72`)
  have 1,010 edges among them. No layout untangles that, and `layout.ts::step` runs an O(n squared)
  repulsion pass per frame on top.

### 1.2 What the stored graph is actually used for

| Structure | Readers | Verdict |
|---|---|---|
| `nodes` + `event_nodes` (entity mentioned by capture) | `threads::assign` (anchors, member overlap), `pack.rs::nodes_of_event` ("mentioned in clipboard #12"), `pack.rs::attention_nodes` (focus signal), `Store::top_nodes_between`, `pick_repo` | Load-bearing. Keep. |
| `thread_members`, `event_threads` | Threads page, `team::build`, hook team context | Load-bearing. Already typed (anchor vs member, manual vs auto). |
| `edges` (`co_occurs`, `followed_by`, `mentions`) | `Store::graph` (Graph page; `gizmo_recent_context` and `Assistant::ask`, which use only the node list), `Store::node_context` (`/api/node`, MCP `gizmo_entity`) | Only the picture and one MCP tool. Nothing ranks with it. |
| `agent_edits`, `context_packs`, `agent_sessions` | hit-rate stats only | Rich typed facts that the graph ignores. |
| `symbols`, `calls`, `cochange` | `pack.rs` | Real code relations, outside the graph. |

So the part named "graph" is the least useful relational data Gizmo has. The valuable relations
already exist as tables, they are just not presented as one vocabulary.

### 1.3 Specific defects

1. Untyped relation. `co_occurs` between a file and a symbol could mean defines, modified in the same
   commit, or copied next to each other. An agent cannot act on "connected to".
2. File identity is a basename. `Entity::new("file", ...)` keys on the lowercased label, and both
   `server.rs::agent_event` and `Assistant::commit` deliberately reduce a repo-relative path to its
   last segment so it matches window-title nodes. Measured: 14 basenames in the two indexed repos map
   to more than one path. Every `mod.rs` is one node. `pack.rs` then fans a basename back out through
   `index::files_named`, so a reason like "you were in it 2h ago" lands on every file with that name
   in the repo.
3. `nodes.weight` mixes units. Focus adds minutes (`Capture::flush`), mentions add 0.25 to 1.0
   (`link_event` weight argument). The Graph page prints it as "N of attention"
   (`GraphPage.ts:296`). 149 of 163 symbol nodes have weight at most 1.0: they were never looked at,
   only committed once.
4. `Store::graph(since, n)` filters by `last_seen >= since` but orders by lifetime `weight`.
   `gizmo_recent_context` ("Most-touched", last N hours) and `Assistant::ask` ("Today's most-touched
   things") therefore report lifetime attention, not the window. `top_nodes_between` computes the
   right thing and already exists.
5. `followed_by` (`link_sequence`, 172 edges) is a cross product of consecutive focus spans' entity
   sets. The sequence is already exact in `events.ts`. No reader.
6. `mentions` edges (`link_nodes`, 74 edges) duplicate what `attach_nodes` writes to `event_nodes`
   for clipboard captures, and for OCR they link window entities to everything on screen.
7. The commit SHA is stored only inside event text, abbreviated (`gitcap::send_head` uses
   `rev-parse --short`). There is no column to join a commit to anything by hash.
8. Agent prompts are not tied to their session. `events` has no session column; only
   `context_packs` carries `(session, task)`. Prompt, pack, edits and commit cannot be joined into
   one turn except by timestamp.
9. Name collision: `extract::from_window` emits kind `thread` for a Teams chat or Outlook subject,
   while `threads` (work threads) is a different concept.
10. `team::build` recovers edited files by string-splitting an event title on `" edited "`
    (`team.rs:128`). A typed step record would remove that coupling.
11. The SessionStart primer builds a pack for the literal task "What this engineer has been working
    on recently in this repo" (`server.rs:326`), which `pack::build` feeds to FTS. What matches is
    whatever captures contain those English words.

### 1.4 What is good and should survive

- Deterministic extraction with no model on the capture path (`extract.rs`).
- The bipartite capture-mentions-entity model. It is linear in size and every fact has an evidence
  row (the event).
- Thread assignment by anchors, with manual override preserved (`event_threads.manual`).
- `pack.rs` reasons. Each item says why it was picked. The redesign extends this, it does not
  replace it.
- The code index is rebuildable from the repos (the comment on `delete_all_captures` already says so).
  That is the read-model principle, already applied once.

---

## 2. Primary consumer

**Agents first.** The owner's instinct is right, for reasons visible in the code:

- The agent is the consumer that can use relations at volume and on every prompt. A person looks at a
  graph page occasionally; the hook fires on every `UserPromptSubmit`.
- Gizmo already has an outcome measure for the agent path and none for the person path:
  `agent_edits.in_pack`. Measured: 20 of 56 edits (36%) were to files a pack had already shown. Any
  graph change can be judged by whether that number moves. Nothing comparable exists for the canvas.
- What an agent needs is typed and directional: "which test verifies this file", "what did the last
  session read before it edited this", "which commit on this thread touched this symbol", "what
  error was on screen". None of those is a co-occurrence.

**What a person needs, and from where:**

| Question | Best page | Needs a graph drawing? |
|---|---|---|
| What did I do today, in order | Today | No |
| Where is each workstream up to | Threads | No |
| Where did I see X | Search | No |
| Why did the agent get this context, and was it right | Context | No, but needs relations with evidence |
| What is connected to this file / ticket / error, and how | Graph (redefined) | A small local one helps; a global one does not |

The one job left for a graph view is the last row: start from one thing and see its typed relations
with the captures that prove them. That is the same query the agent uses. So the person-facing view
should be a rendering of the agent-facing read model. This also makes it a debugging tool: if the
inspector shows nonsense for `store.rs`, the agent is getting nonsense too.

---

## 3. Proposed ontology

Design rules:

1. Closed vocabulary, defined once in Rust as two enums (`NodeKind`, `Rel`) with a domain and range
   per relation. No free-form `rel` strings.
2. Every relation is either **captured** (written once, when Gizmo observed the fact) or **derived**
   (computed from captured facts, the code index or git, and safe to drop and rebuild).
3. No stored pairwise edges. A relation is a named SQL query over the table that holds the fact.
   If one ever becomes too slow, materialise that one, as a cache.
4. Git is the authority for code history. Gizmo stores a full commit SHA and the names of what it
   touched, never patch content. Anything else about a commit is read from git by SHA when asked.
5. Every relation instance carries evidence: an event id, step id, pack id or SHA. The UI and the
   pack's `reasons` cite it.

### DECISION: edge-storage — How should relations between things be stored?
- **Option A (recommended): Named queries, no stored edges** — each relation in the vocabulary is one SQL query over the table that already holds the fact (`event_nodes`, `agent_steps`, `symbols`, `cochange`, ...); trade-off: every relation needs a hand-written query, and a slow one would need a cache later; footprint: zero writes on capture paths, removes about 5,800 rows and the quadratic growth.
- **Option B: One typed `edges` table, rebuilt from facts** — keep an `edges(src, dst, rel)` table but fill it only with vocabulary relations, by a rebuild job; trade-off: one generic neighbour query and simpler UI code, but a second copy of every fact that can drift, plus a rebuild step; footprint: linear rows (a few thousand), a periodic rebuild on a blocking thread.
- **Option C: Keep `co_occurs`, capped** — keep today's model but skip captures with more than about 8 entities and never link symbols; trade-off: smallest change and the picture gets sparser, but relations stay untyped so agents gain nothing; footprint: about 10% of today's edge writes.

**Call:** Option A — the facts already sit in typed tables, so a stored copy can only drift, and at this size (hundreds to low thousands of rows per table) an indexed query per relation is instant. Confidence high. I would change it only if a relation query measured over about 50 ms on a year of data; then cache that one relation, not all of them.

### 3.1 Node kinds

| Kind | Identity (key) | Source of truth | Notes |
|---|---|---|---|
| `thread` | `threads.id` | `threads` | Work thread. Has `workstream` tag. |
| `ticket` | key, e.g. `CLAIM-482` | extraction | Anchor of a thread. |
| `branch` | `repo@branch` | `.git/HEAD` | Anchor of a thread. |
| `repo` | repo name | `repos` | |
| `session` | agent session id | `agent_sessions` | |
| `turn` | `(session, n)` | new `agent_turns` | One user prompt (the idea of a goal node per prompt comes from atomic). Codex supplies a `turn_id`; the others get a counter. |
| `step` | `agent_steps.id` | new `agent_steps` | One classified tool call. Not drawn individually; aggregated. |
| `pack` | `context_packs.id` | `context_packs` | What the agent was given. |
| `commit` | full SHA | git | Row in new `commits` table holds SHA, repo, branch, event id. |
| `file` | `repo/path` when resolvable, else basename | `code_files` | See 3.4. |
| `symbol` | `repo/path#qualified` | `symbols` | Same key `join::symbol_entity` uses today. |
| `error` | signature | extraction | |
| `page` | title | extraction | Browser page. |
| `conversation` | title | extraction | Rename of today's `thread` entity kind (Teams, Outlook). |
| `pr`, `issue` | `org/repo#n` | extraction | |
| `note` | event id | `events` | Only notes and pinned captures are worth addressing as nodes. |

Not nodes any more: `app` (it is the `events.app` column; time per app comes from `app_time`),
`domain` (keep the host inside the URL text for search; it explains nothing as a node), and
model-extracted `topic` / `person` / `system` / `decision` from `Assistant::enrich`, which can stay as
plain mentions of the event that was enriched, flagged as model-derived, and never as relation
endpoints.

### DECISION: drop-app-domain-nodes — Should apps and web domains stop being graph nodes?
- **Option A (recommended): Drop both** — `app` stays as the `events.app` column and `domain` stays inside URL text for search; trade-off: no node for "everything on github.com", which nothing uses today; footprint: fewer node upserts on every focus capture, removes the highest-degree node in the graph.
- **Option B: Drop `domain`, keep `app`** — trade-off: keeps app nodes although no page reads them (checked, see section 7), still removes the trailer-URL noise; footprint: about the same as today minus domain rows.
- **Option C: Keep both as nodes, never as relation endpoints** — trade-off: no migration and no reader breaks, but two kinds in the vocabulary that mean nothing to an agent; footprint: unchanged.

**Call:** Option A — checked: no page or ranking path reads `app` or `domain` nodes except the canvas being removed, and the highest-degree node in the graph is a domain. Confidence high. I would change it if you want a "time by site" view; that is an aggregate over events and still needs no node.


### DECISION: rename-conversation — Rename the Teams / Outlook entity kind from `thread` to `conversation`?
- **Option A (recommended): Rename** — one `UPDATE nodes SET kind = 'conversation' WHERE kind = 'thread'` and one string in `extract::from_window`; trade-off: a small migration, in exchange for `thread` meaning only a work thread; footprint: none.
- **Option B: Leave it** — trade-off: no migration, but the vocabulary has two meanings of `thread` and the MCP output can confuse an agent; footprint: none.

**Call:** Option A — one `UPDATE` and one string; `threads::member_weight` does not know the kind, so thread assignment is unaffected. Confidence high. No realistic reason to change.


### DECISION: enrich-entities — What happens to model-extracted entities (topic, person, system, decision) from Enrich?
- **Option A (recommended): Keep as plain mentions, flagged model-derived** — they stay attached to the capture that was enriched and are never relation endpoints; trade-off: still searchable and shown on the capture, but they add nothing to ranking; footprint: none (Enrich is already an explicit user action).
- **Option B: Remove Enrich** — trade-off: the store becomes fully deterministic, at the cost of a feature a user may like; footprint: removes one model call path and some code.
- **Option C: Promote them to first-class nodes** — trade-off: topics could link threads together, but they are non-deterministic, unbounded in vocabulary and would need merging; footprint: more nodes, and pressure to call a model more often.

**Call:** Option A — Enrich is an explicit user action, so it breaks no rule; keeping its output as plain mentions costs nothing and keeps model-made facts out of the relations agents rely on. Confidence medium. I would switch to removing Enrich if usage shows nobody presses it.

### 3.2 Relations

Captured facts (cannot be reconstructed later, so they must be written when seen):

| Relation | From → To | Stored in | Exists today? |
|---|---|---|---|
| `mentions` | capture → entity | `event_nodes` | Yes |
| `part_of` | capture → thread | `event_threads` (+ `manual`) | Yes |
| `anchors` | ticket / branch → thread | `thread_members.anchor = 1` | Yes |
| `asked_in` | turn → session, with prompt event id and pack id | `agent_turns` | New (today only a counter, `agent_sessions.prompts`) |
| `given` | pack → file | `context_packs.files` | Yes |
| `explored` | step → file (read) or search pattern | `agent_steps` | New |
| `edited` | step → file | `agent_edits` (later folded into `agent_steps`) | Yes |
| `verified` | step → command, with outcome | `agent_steps` | New |
| `ran` | step → command | `agent_steps` | New |
| `committed` | commit (SHA) → repo, branch; commit ← turn when the agent ran `git commit` | `commits` | Partly (SHA only inside text) |
| `seen_with` | error → capture (stack trace on screen, in clipboard) | `event_nodes` | Yes, as a mention |

Derived facts (rebuildable; each has one query):

| Relation | From → To | Derived from | Confidence |
|---|---|---|---|
| `defines` | file → symbol | `symbols` (tree-sitter) | Exact |
| `calls` | symbol → symbol | `calls`, name-resolved (`pack.rs::callees` / `callers`) | Approximate; keep saying so |
| `cochanges` | file ↔ file | `cochange` (git log) | Exact count |
| `modifies` | commit → file, commit → symbol | `git show --name-only <sha>`; hunks → `join::symbols_in_hunks` | Exact for files; symbol mapping is as good as the index at commit time |
| `touches` | thread → file / symbol, with counts by evidence kind (edited, read, committed, focused) | join over the thread's events, steps and commits | Exact aggregate |
| `points_at` | error → symbol | `join::symbols_in_text` over captures that mention the error | Exact when the frame resolves |
| `read_before_edit` | file → file | steps in the same turn: files explored before an edit to X | Counted; needs at least 2 turns |
| `verified_by` | file → command | verify steps that followed edits to the file in the same turn | Counted, with last outcome |
| `tests` | file → file | naming convention (`foo_test`, `FooTest`, `tests/`), or a test file read / edited in turns that edit X | Heuristic; label it |
| `produced` | turn → commit | captured when the agent's own Bash step ran `git commit` (same cwd, commit hook arrives within seconds); otherwise derived by file overlap and time window | Captured or labelled "probable" |
| `imports` | file → file | Not available: `parse.rs` has no import queries | Leave out for now (see 9) |

Deleted: `co_occurs`, `followed_by`, and `mentions` as an edge between nodes.

### DECISION: turn-commit-link — May Gizmo link an agent turn to a commit it did not see the agent make?
- **Option A (recommended): Captured links, plus derived ones labelled "probable"** — captured when the agent's own shell step ran `git commit`; otherwise derived from file overlap and time window and worded as probable; trade-off: more complete lineage for threads, with a small chance of a wrong link that is visibly marked; footprint: one query at read time.
- **Option B: Captured links only** — trade-off: never wrong, but commits you make by hand after an agent session show no turn; footprint: none.
- **Option C: No turn → commit link** — trade-off: simplest; the thread still shows both in time order, but an agent cannot ask "which prompt produced this commit"; footprint: none.

**Call:** Option A — a thread that shows prompts and commits with no link between them loses the most useful line of the lineage, and Gizmo is a memory aid, not an audit record; the wording carries the uncertainty. Confidence medium. I would fall back to captured-only if a derived link is ever seen to be wrong in practice.

### 3.3 How code relations meet work relations

One chain, every link either captured or derived by a named rule:

```text
ticket ──anchors──▶ thread ◀──part_of── capture (focus, clipboard, note, page, error)
                      ▲
branch ──anchors──────┘
                      │ part_of
                      ▼
session ──▶ turn (prompt) ──given──▶ pack ──▶ files shown
              │
              ├─ step: explored ──▶ file
              ├─ step: edited   ──▶ file ──defines──▶ symbol ──calls──▶ symbol
              ├─ step: verified ──▶ command (pass / fail) ──▶ error (if failed)
              └─ step: committed ─▶ commit (SHA) ──modifies──▶ file, symbol
                                              (content and ancestry: ask git)
```

Code-side nodes (`file`, `symbol`) are the join points. A file reaches work through `edited`,
`explored`, `given`, `modifies` and `mentions`; it reaches other code through `defines`, `calls` and
`cochanges`. Sessions edit files (hooks see paths, not line ranges), commits modify symbols (hunks give
line ranges). I would not try to resolve session edits to symbols: it needs a re-read and re-parse of
the file inside the hook path for little gain, and the commit will give the exact answer later.

### 3.4 File identity

Give `file` the same key shape `symbol` already has: `repo/path`, lowercased. One resolver function
(suggested: `code::index::resolve_file(store, repo_hint, name_or_path) -> Entity`) used by every
capture path:

- Agent edit, commit: repo and path are both known. Qualified key.
- VS Code / JetBrains title: repo name and basename are known. If `files_named` returns exactly one
  path in that repo, qualified key; otherwise keep the basename key.
- OCR, clipboard, prompt text: basename only. Keep the basename key; resolve at read time as
  `pack.rs` does now.

This is the one change with a real migration risk (thread member overlap is by node id), so it gets
its own phase. See 8.

### DECISION: file-identity — How should a file be identified?
- **Option A (recommended): `repo/path` when resolvable, basename otherwise** — one resolver used by every capture path; trade-off: fixes the 14 same-name collisions and mis-attached reasons, but needs an in-place key migration and a guard test on thread assignment; footprint: one indexed lookup per file entity at capture.
- **Option B: Keep basename keys, resolve at read time** — today's behaviour; trade-off: no migration, but every `mod.rs` stays one node and typed relations inherit the ambiguity; footprint: unchanged.
- **Option C: Path only, drop what cannot be resolved** — trade-off: cleanest identity, but file names seen in OCR, clipboard and prompts for repos not yet indexed are lost, which weakens thread joining; footprint: slightly fewer nodes.

**Call:** Option A — code relations are the priority and a file that is really fourteen files cannot carry them; the resolver keeps loose names working for OCR and clipboard. Confidence high on the direction, medium on the migration. I would change it only if the thread-assignment guard test cannot be made to pass.

### 3.5 What to borrow from atomic, and what to leave

Borrow (ideas, not code or formats):

| From atomic | Where | How Gizmo uses it |
|---|---|---|
| The KG is a deterministic, rebuildable read model over authoritative records; recording must capture what cannot be inferred later | `docs/knowledge-graph-closure-rfc.md`, "Authoritative facts versus derived facts" | The captured / derived split above. Events, steps, turns, packs and SHAs are authoritative. Relations are queries. "Delete the graph" becomes free. |
| "Membership is not neighbourhood": expose named relations, never depth-N traversal | same RFC | `gizmo_related` takes relation names. Thread membership is `event_threads`, not "within two hops of the branch node". No transitive expansion anywhere. |
| Closed vocabulary generated as Rust enums with domain and range | `atomic-core/src/kg/ontology.rs` (`Class`, `Predicate`) | Two small enums in a new `src/graph.rs`. A relation that is not in the enum cannot be written or queried. |
| Turn step kinds | `atomic-agent/src/provenance/types.rs` `NodeKind`; rules in `provenance/classify.rs` | Goal → `turn`; Exploration → `explore`; Commitment → `edit`; Verification → `verify`; Execution → `run`; Error → `ok = 0` plus extracted `error` entities. |
| Causal edges within a turn (`ExploredVia`, `CommittedVia`, `VerifiedBy`, `FailedWith`) | same file, `EdgeKind` | Not stored. Steps are an ordered list per turn; "explorations since the last commitment" (atomic's accumulator keeps exactly that list) is a query by `ts`. This yields `read_before_edit` and `verified_by`. |
| Captured association versus retrospective declaration (`implements` vs `declaresImplementation`) | `docs/intent-graph.md` | Gizmo already has it as `event_threads.manual`. Apply the same honesty to `produced`: captured, or labelled probable. |
| Shortcut edges must agree with the authoritative path and keep their evidence | RFC, "Required edge model" | Every derived relation returns the event / step / SHA it came from. |
| Full hashes are canonical; short hashes are display only | RFC, "Canonical node model" | Store the full SHA in `commits`. `gitcap::send_head` currently sends `--short`. |
| Inspector pane: click pins details, relationships grouped incoming / outgoing by predicate, click a related node to navigate; asserted lineage, not a search neighbourhood; honest `truncated` flag | `docs/intent-graph.md` | The person-facing view in 6. |
| Storage-minimisation boundary: persistent growth proportional to recorded objects, not to possible analyses | RFC, "Storage-minimization boundary" | The direct argument against pairwise edges. |

Leave:

- Anything that makes atomic a version-control system: `Change` as an immutable patch, views,
  dependency closure, `directlyOnView`, patch evidence. Gizmo references git commits by SHA.
- RDF, IRIs, Turtle files, OWL inference, SHACL shapes, SPARQL, named graphs, federation. Gizmo has
  one user, one SQLite file and about fifteen relations; an enum and SQL are enough.
- Attestations, signatures, the review ontology, publication gates. Gizmo is a memory aid, not an
  audit trail. Its derived links are ranking hints and must be worded that way.
- Token and cost accounting.
- `Decision` nodes. In atomic they come from an LLM consolidation layer (Phase 3 of
  `provenance-graph-plan.md`). That is a model call on a capture path, which Gizmo forbids. If wanted
  later, it belongs behind an explicit button, like Recap's "Write it up".
- `HumanGate`, `Todo`, `PhaseTransition`, `Lesson`, `LlmResponse` (Sherpa-specific or low value here).
- The workflow classes `WorkIntent`, `Task`, `AcceptanceCriterion`, `ScopeItem`, `Constraint`. Gizmo's
  ticket is an opaque key from someone else's tracker; it should not model its insides.

Licence and provenance. Atomic is Apache-2.0 (`LICENSE`; `NOTICE` reads "Atomic VCS, Copyright
2025-2026 Atomic Software, Co."; `Cargo.toml` has `license = "Apache-2.0"`). That licence allows use,
modification and redistribution of the code provided the licence text, copyright notices and the
`NOTICE` content are kept and changed files are marked. Gizmo does not need any of that, because it
takes no code, no ontology file and no data format from atomic: only the ideas in the table above,
which are re-expressed in Gizmo's own names (`explore`, `edit`, `verify`, `run`, `commit`; relations
as SQL queries; two small enums). The tool and command tables in 4.1 are to be written from the
tools Gizmo's three agents actually send and the languages `parse.rs` supports, not transcribed from
atomic's `classify.rs`. If the README credits atomic for the ideas, that is a courtesy, not a
licence requirement.

---

## 4. Capture changes

### 4.1 Classifying agent tool calls

Where: in the hook process, inside `agent::normalize`, so the raw `tool_input` never reaches the
background process. `HookEvent` gains three fields: `step` (kind), `detail` (one capped string) and
`ok` (optional bool). `edited` is generalised to `paths`.

Rules, in order (no regex needed beyond `str::contains` on a lowercased name or command):

| Test | Step kind | `paths` | `detail` |
|---|---|---|---|
| Tool is a todo, task, plan or sub-agent tool | drop (exit before any HTTP call) | | |
| `is_edit_tool(tool)` (existing) | `edit` | `edited_paths` (existing) | |
| Tool name contains `read`, `view`, `open` | `explore` | `file_path` / `path` | |
| Tool name contains `grep`, `glob`, `search`, `find`, `list` | `explore` | `path` if given | the pattern, capped at 120 chars |
| Tool name contains `fetch`, `web` | `explore` | | URL host and path, no query string |
| Shell tool (`bash`, `shell`, `terminal`, `exec`, `run`): command contains `git commit` | `commit` | | |
| Shell: test, lint, typecheck or build pattern (`cargo test`, `cargo clippy`, `cargo build`, `pnpm test`, `pnpm build`, `pytest`, `go test`, `dotnet test`, `tsc`, `eslint`, `gradle test`, `mvn test`, ...) | `verify` | | first 200 chars of the command |
| Shell: read-like (`cat`, `ls`, `rg`, `grep`, `git log`, `git diff`, `git status`, `git show`) | `explore` | | first 200 chars |
| Any other shell command | `run` | | first 200 chars |
| Anything else (MCP tools and so on) | `run` | | tool name only |

The verify list should be a `const` table with a test per entry, the same discipline `parse::tests`
has per language. Repos can extend it later from config if the owner wants; start hard-coded.

The tool and command tables are Gizmo's own. Write them from what the three agents send (the shapes
in `agent::tests::normalizes_all_three_shapes`) and the toolchains of the languages `parse.rs` indexes.

Outcome (`ok`), settled from the agents' public hook documentation (read 2026-12-02):

| Agent | Success | Failure | What the payload holds |
|---|---|---|---|
| Claude Code | `PostToolUse` fires when a tool "completes successfully" | A separate `PostToolUseFailure` event with a top-level `error` string and optional `is_interrupt`. The documented example is a failed `npm test` whose `error` starts `Exit code 1` | `tool_response` for Bash has `stdout`, `stderr`, `interrupted`, `isImage`. No exit-code field. `duration_ms` is provided. `transcript_path` is a common field |
| Copilot | `postToolUse` with `toolResult.resultType: "success"` and `textResultForLlm` | A separate `postToolUseFailure` event | An optional `matcher` regex on the tool name is supported (full match). No transcript path on this event |
| Codex | `PostToolUse` fires for Bash, `apply_patch`, MCP and local tools | Same event: "For Bash, it also runs after commands that exit with a non-zero status". No failure field is documented | `tool_response` is "tool-specific output". `turn_id` and `tool_use_id` are provided. `transcript_path` exists but its format "isn't a stable interface" |

So: for Claude Code and Copilot, `ok` is the event name (success event = 1, failure event = 0), which
needs the failure event installed next to the success one and `agent::is_post_tool` accepting both.
For Codex, `ok` stays null unless the response text shows a failure; the shape of that text is not
documented, so treat Codex outcomes as unknown until a real payload has been looked at. In every
case, for `verify` steps run the existing `extract` `ERROR` regex over at most the last 4 KB of the
output or error string in the hook process and send only the matched signatures (at most 5, as
`from_text` does). Never send or store the output itself. One inference to confirm on a real run:
the Claude Code docs imply, by their example, that a non-zero Bash exit goes to `PostToolUseFailure`;
they do not state it as a rule.

Server side (`server.rs::agent_event`, PostToolUse branch): redact `detail` with
`s.assistant.redactor` before the insert (the rule "everything stored passes through `Redactor`
first" applies to commands, which can contain tokens), insert one `agent_steps` row, return an empty
context. No pack build, no FTS, no model.

Installer changes (`agent.rs`):

- Claude Code: widen the `PostToolUse` matcher from `Edit|Write|MultiEdit|NotebookEdit` to also
  include `Read|Grep|Glob|Bash`, add a `PostToolUseFailure` entry for `Bash`, and set `"async": true`
  on both handlers. Claude Code documents `async` as "runs in the background without blocking".
  Gizmo returns an empty context for these events already, so nothing is lost by not waiting, and the
  agent never waits on a step hook.
- Codex: widen the matcher to `Bash|Edit|Write` plus the read and search tool names it reports.
  Unsure whether Codex has a background option for hooks; assume it waits.
- Copilot: add `postToolUseFailure`. No matcher change is needed: `install_copilot_at` registers
  `postToolUse` with no matcher, so Gizmo already spawns a hook for every Copilot tool call and
  `record_edits` throws the non-edits away.

### DECISION: step-capture-scope — Which agent tool calls should Gizmo record as steps?
- **Option A (recommended): Edits, shell, reads and searches, after measuring** — widen the matcher to `Read|Grep|Glob|Bash`; trade-off: enables every new relation (`explored`, `read_before_edit`, `verified_by`), at the price of one hook process per tool call; footprint: measured 14 ms median for the hook process itself (start, no-op POST to the running server, exit; 15 runs), about 60 ms as an agent launches it through a shell; no wait at all on Claude Code with `async: true`; well under 200 KB of rows on a heavy day.
- **Option B: Edits and shell only** — add `Bash` to the matcher; trade-off: gets verification, commits and other commands (the highest value per call) and skips the high-volume reads, but loses `explored` and `read_before_edit`; footprint: a few extra hook processes per turn.
- **Option C: Read the transcript once per turn** — a `Stop` hook parses the agent's transcript; trade-off: one process per turn instead of per call, but a parser per agent over formats that are not contracts, and I am unsure all three agents expose one; footprint: lowest per call, most code.
- **Option D: No new capture** — trade-off: phases 0 and 1 still deliver the typed read model from existing facts, but there is no verification or exploration signal; footprint: none.

**Call:** Option A — you asked for more exploration and verification capture, and the cost is now measured: 14 ms for the hook process, about 60 ms as launched by an agent, and no wait at all on Claude Code with `async: true`. Confidence medium-high. I would drop to shell-and-edits only (Option B) for Codex or Copilot if a 40-call turn's added 2 to 3 seconds draws complaints there.

### 4.2 New tables

```sql
CREATE TABLE IF NOT EXISTS agent_turns (
  session  TEXT NOT NULL,
  turn     INTEGER NOT NULL,          -- agent_sessions.prompts after this prompt
  ts       INTEGER NOT NULL,
  event_id INTEGER,                   -- the "Asked <agent>: ..." event
  pack_id  INTEGER,                   -- context_packs.id served for it
  PRIMARY KEY (session, turn)
);
CREATE TABLE IF NOT EXISTS agent_steps (
  id       INTEGER PRIMARY KEY,
  ts       INTEGER NOT NULL,
  session  TEXT NOT NULL,
  turn     INTEGER NOT NULL,
  kind     TEXT NOT NULL,             -- explore | edit | verify | run | commit
  tool     TEXT NOT NULL,
  repo_id  INTEGER,
  path     TEXT NOT NULL DEFAULT '',  -- repo-relative when known
  detail   TEXT NOT NULL DEFAULT '',  -- redacted, capped
  ok       INTEGER,                   -- NULL unknown, 1 ok, 0 failed
  n        INTEGER NOT NULL DEFAULT 1,
  UNIQUE (session, turn, kind, path, detail)
);
CREATE INDEX IF NOT EXISTS agent_steps_path ON agent_steps(repo_id, path);
CREATE TABLE IF NOT EXISTS commits (
  event_id INTEGER PRIMARY KEY REFERENCES events(id) ON DELETE CASCADE,
  sha      TEXT NOT NULL,             -- full
  repo_id  INTEGER,
  branch   TEXT NOT NULL DEFAULT '',
  session  TEXT NOT NULL DEFAULT '',  -- set when a commit step in the same cwd preceded it by a few seconds
  turn     INTEGER NOT NULL DEFAULT 0
);
CREATE INDEX IF NOT EXISTS commits_sha ON commits(sha);
```

The `UNIQUE` constraint with an `n` counter means reading the same file ten times in a turn is one
row. `Store::prune` and `Store::delete_all_captures` must cover all three tables (each has a test
today; extend them).

### DECISION: verify-commands — Where does the list of test / lint / build commands come from?
- **Option A (recommended): Built-in table** — a `const` list with a test per entry; trade-off: nothing to configure, but a repo with an unusual runner (`just check`, `make verify`) is classified as `run` until the table grows; footprint: none.
- **Option B: Built-in table plus `[code] verify_commands` in config** — trade-off: covers house-specific runners, adds one config key and its docs; footprint: none.
- **Option C: Built-in table plus learned** — treat any command that repeatedly follows edits and precedes a commit as verification; trade-off: needs no configuration, but it is a heuristic that can mislabel `git add` style commands and needs data first; footprint: one extra query at read time.

**Call:** Option A — nothing to configure and nothing to get wrong; a missed runner degrades to `run`, which is still recorded. Confidence medium. I would add the config key (Option B) the first time a repo's real verification command is seen classified as `run`.


### DECISION: step-retention — How long are agent steps kept?
- **Option A (recommended): Same window as captures** — `Store::prune` treats them like `agent_edits`; trade-off: one retention rule to explain, but the learned ranker (roadmap 1b) has only that window of labels; footprint: bounded by retention.
- **Option B: Keep steps longer than captures** — trade-off: more history for `read_before_edit`, `verified_by` and ranker training, but a second retention setting, and redacted command text that outlives the captures around it; footprint: roughly 100 bytes per distinct step, so a few MB per year of heavy use.
- **Option C: Keep only aggregates after the window** — fold expired steps into per-file counts; trade-off: keeps the ranking signal without the command text, at the cost of an aggregation step and a table; footprint: smallest long-term.

**Call:** Option A — one retention rule for everything captured is easier to explain and to trust on a work laptop, and your window is 90 days, enough for the relations to fill. Confidence medium. I would move to aggregates-after-the-window (Option C) when the learned ranker (roadmap 1b) is actually being trained and needs more history.

### 4.3 Footprint of each capture change

| Change | Background process | Per-call cost | Storage |
|---|---|---|---|
| Stop writing `co_occurs`, `followed_by`, `mentions` edges | Less work: a 62-entity commit drops from 62 node upserts plus 1,891 edge upserts in one transaction to 62 plus 62 | none | Removes about 5,800 rows now; removes the quadratic term for good |
| Classify in hook, record steps | One `INSERT ... ON CONFLICT` per step on an existing blocking thread. No new thread, no new runtime work | One `gizmo agent-hook` process per matched tool call. Measured on this machine: 14 ms median, 19 ms p90 for the process itself with the server answering (15 runs, empty input, no rows written); about 60 ms as launched by an agent through a shell (coordinator's earlier measurement), so most of the cost is the agent's shell, not Gizmo. A 40-tool-call turn adds about 2.4 s of waiting on Codex and Copilot and none on Claude Code with `async: true`. About 28 s of CPU per 2,000 calls | On the order of 100 bytes per distinct step. A heavy day of 2,000 tool calls, most of them repeats, is well under 200 KB, and retention prunes it |
| `agent_turns` | One row per prompt | none (prompt hook exists) | negligible |
| `commits` with full SHA | One row per commit | none (commit hook exists) | negligible |
| Error signatures from failed verification | none | a regex over at most 4 KB in the hook process | a few `event_nodes` rows |

Two cheaper alternatives to widening the matcher, kept in reserve in case the wait is a problem
on Codex or Copilot:

- Record only `Bash` in addition to edits. That gets `verify`, `run` and `commit`, the three kinds
  with the highest value per call, and skips the high-volume `Read` / `Grep` calls. Cost: lose
  `explored` and `read_before_edit`.
- Read the agent's transcript once per turn from a `Stop` hook instead of hooking each tool call.
  One process per turn. I do not recommend starting here: transcript formats are per agent and
  undocumented as contracts, and it adds a parser per agent. Unsure whether all three agents expose
  a transcript path.

### 4.4 What else is worth recording

Worth it:

- Full commit SHA (one-line change in `gitcap::send_head`).
- Session to thread, as a column set when the first event of a session is assigned
  (`threads::assign` already returns the thread id). Saves a join on every primer.
- Whether a pack's file was then explored or edited in the same turn. That is a query over
  `agent_turns.pack_id` + `agent_steps`, not a new capture, but it is the label the roadmap's item 1a
  (per-candidate signal logging) needs, with reads as a softer positive than edits.

Not worth it now:

- Symbol-level session edits (see 3.3).
- Imports. Needs a tree-sitter query per language and a module resolver per language. `cochanges`
  and `calls` cover most of what imports would add to ranking. Revisit only with evidence.
- Permission prompts / human gates. Interesting for a recap, no use for ranking.
- Tool output. Never.

---

## 5. How agents consume it

### 5.1 A typed neighbourhood query

New module `src/graph.rs`:

```rust
pub enum Rel { Mentions, PartOf, Anchors, Given, Explored, Edited, Verified, Ran, Committed,
               Defines, Calls, Cochanges, Modifies, Touches, PointsAt, ReadBeforeEdit,
               VerifiedBy, Tests, Produced }

pub struct Related {
    pub rel: Rel,
    pub outgoing: bool,
    pub node: NodeRef,          // kind, key, label
    pub count: i64,
    pub last: i64,              // ms
    pub evidence: Vec<String>,  // "#412", "ab12cd3", "session 3 turn 2"; never empty
    pub derived: bool,
}

pub fn related(store: &Store, subject: &NodeRef, rels: &[Rel], limit_per_rel: usize)
    -> Result<Vec<Related>>;
```

One private function per `(subject kind, Rel)` pair that is in the vocabulary, each a single indexed
query. Unsupported pairs return nothing; they are not an error. No recursion and no depth parameter.

### 5.2 MCP

Replace `gizmo_entity` ("neighbors by strength", which today is `node_context` over `co_occurs`
weights) with:

```json
{ "name": "gizmo_related",
  "description": "Typed relations for one thing (file, symbol, ticket, branch, commit, error): who edited or read it, what verifies it, which commits changed it, what it calls, what changes with it. Each line cites its evidence.",
  "inputSchema": { "type": "object", "required": ["name"], "properties": {
    "name": { "type": "string", "description": "src/ocr.rs, Gate.allow, CLAIM-482, a commit SHA, an error signature" },
    "relations": { "type": "array", "items": { "enum": ["edited","explored","verified_by","modifies","touches","calls","cochanges","defines","points_at","read_before_edit","tests","mentions"] } },
    "cwd": { "type": "string" },
    "limit": { "type": "number" } } } }
```

Example result for `gizmo_related {"name": "src/ocr.rs"}` (illustrative, not real data):

```text
# src/ocr.rs (file, gizmo)

## Work
- thread: gizmo · claude-ocr-hardening (edited 9x, read 14x, 2 commits)
- edited by Claude Code: session 7c1e turn 4, Tue 21:10 [pack #36 did not include it]
- committed: cb1d17c "Testing and verification report" (Gate::allow, Chrome::strip)
- seen with: error[E0308] in clipboard #388, Tue 20:55

## Verified by
- `cargo test ocr::` passed Tue 21:14 (after 3 of the last 4 edits)
- `cargo clippy --features embedded` passed Tue 21:15

## Read before editing it (2+ turns)
- src/capture.rs (3 turns)
- src/config.rs (2 turns)

## Code
- defines: Gate::allow, Chrome::strip, clean, tidy, read_window_via_child (+6)
- changes with: src/capture.rs (4 commits)
- called from: OcrWorker::read (name-based, approximate)
```

No separate thread tool. A thread, branch or ticket is a valid subject for `gizmo_related`, which
then returns the thread digest of 5.4 (turns, files touched, last verification, commits, open
errors). Keep `gizmo_context`, `gizmo_search`, `gizmo_save_note`. Change `gizmo_recent_context` to use
`top_nodes_between` instead of `/api/graph`. Five tools, as today.

### DECISION: mcp-tools — What should the MCP server offer for relations?
- **Option A: Replace `gizmo_entity` with `gizmo_related`, add `gizmo_thread`** — trade-off: typed answers with evidence and a way to fetch the thread digest mid-session; six tools instead of five, and agents with `gizmo_entity` in a saved allow-list must re-approve; footprint: two request-time queries, no background work.
- **Option B (recommended): Replace `gizmo_entity` with `gizmo_related` only** — trade-off: tool count stays at five; the thread digest is available only at SessionStart; footprint: as A, minus one handler.
- **Option C: Keep the name `gizmo_entity`, change what it returns** — trade-off: no re-approval and no config churn, but the name and old description undersell a typed query and the `relations` argument is a silent schema change; footprint: as B.

**Call:** Option B — changed from A. A thread, branch or ticket is just another subject for `gizmo_related`, so a second tool would duplicate it; five tools, not six. Confidence medium-high. I would add `gizmo_thread` only if agents are seen failing to pass a branch or ticket as the subject.

### 5.3 Pack ranking (`pack.rs::build`)

Three new signals, each adding reasons through the existing `Cand::add`, so every item keeps a
non-empty `reasons`:

1. **thread** (weight about 2 to 4, between `history` and `focus`). Resolve the thread from the
   branch at `cwd` (`team::thread_for_branch` already does this). For files and symbols the thread
   `touches`: reason `"edited 3x on this thread (Claude Code, Tue)"`, `"changed in ab12cd3 on this
   thread"`, `"read 5x on this thread"`. Today the closest signal is `focus`, which takes the top 60
   file and symbol nodes by lifetime weight across everything (`attention_nodes`) and is not scoped
   to the work in hand.
2. **read_before_edit** (weight about 1 to 2, same tier as `cochange`). For the top seed files, add
   files that earlier turns explored before editing the seed: reason `"read before editing ocr.rs in
   3 turns"`. This is the principled replacement for co-occurrence: directional, typed, and learned
   from what agents needed.
3. **verified_by** (a signal item, not a code item). For the top seed files, one line under a new
   `## Verify` heading: the command, last outcome and when. `PackItem { kind: "signal", reasons:
   ["ran after edits to ocr.rs in 3 turns"] }`. It costs about 30 tokens and tells the agent how this
   repo checks this code, which is the most actionable line in the pack.

One demotion, later and only with data: files `given` in several packs for a thread and never
explored or edited afterwards. Do this as part of roadmap item 1a, not before.

Also fix, as part of the identity phase: stop fanning a basename out to every same-named file. With
qualified keys, `"you were in it 2h ago"` attaches to the one path.

### DECISION: pack-signals — Which new signals should pack ranking use?
- **Option A (recommended): thread, read_before_edit and verified_by** — trade-off: the full benefit of the step capture; three new sources of ranking error to watch, so ship it together with per-candidate signal logging (roadmap 1a); footprint: a few indexed queries per pack build, 30 to 60 tokens for the Verify block.
- **Option B: thread and verified_by** — trade-off: both work without `Read` / `Grep` capture, so this pairs with the shell-only capture option; no learned "what else to read"; footprint: slightly less than A.
- **Option C: thread only** — trade-off: needs no new capture at all (uses `agent_edits`, commits and `event_threads`), and is the lowest-risk ranking change; no verification hint; footprint: two queries per pack build.

**Call:** Option A — all three are cheap and each carries its own reason text, and `agent_edits.in_pack` (36% today) plus per-candidate logging will show whether they help. Confidence medium, because `read_before_edit` is unproven until there is data. I would cut that one signal if the hit rate does not move after a few weeks.

### 5.4 Hook context

- **UserPromptSubmit**: unchanged flow. `agent_event` additionally writes the `agent_turns` row with
  the prompt event id and the returned `pack.id`.
- **SessionStart**: replace the canned-sentence pack with a deterministic thread digest for the
  branch at `cwd`, inside the same 700-token budget: thread name and ticket; the last three prompts
  (already redacted); files edited since the last commit on the thread; the last verification and
  its outcome; the last two commits (short SHA, subject); any error seen since the last passing
  verification. This is roadmap item 3 (handover per thread, assembled without a model) built from
  typed facts, and `team::build` can switch from parsing titles to reading `agent_steps` at the same
  time.
- **PostToolUse**: still returns an empty context. No injection on tool calls.

### DECISION: session-primer — What should an agent get at SessionStart?
- **Option A (recommended): Deterministic thread digest** — thread, last prompts, uncommitted edits, last verification, last commits, open errors, within the current 700 tokens; trade-off: always relevant to the branch in hand, but shows nothing on a default branch with no thread; footprint: a handful of indexed queries, no FTS.
- **Option B: Thread digest, falling back to today's pack when there is no thread** — trade-off: never empty, at the cost of keeping the canned-sentence search path alive; footprint: as today in the fallback case.
- **Option C: Keep today's canned-task pack** — trade-off: no work, but the content is decided by which captures contain the words of a fixed English sentence; footprint: unchanged.

**Call:** Option A — a digest of the branch in hand beats a search for a fixed sentence. On a default branch with no thread, the digest falls back to the repo's most-touched files and last commits from `top_nodes_between`, still without FTS. Confidence high. No realistic reason to change.


### DECISION: handover-steps — Should step facts go into the team handover shared through git refs?
- **Option A (recommended): Verification command and outcome only** — teammates' agents see "verified by `cargo test ocr::` (passed)"; trade-off: useful to the team and reveals the test commands you run; other commands and search patterns stay local; footprint: a few lines per handover.
- **Option B: Nothing from steps** — the handover keeps prompts, edited files and commits as today (edited files read from `agent_steps` instead of parsed titles); trade-off: no new information leaves the machine; teammates do not learn how the branch is verified; footprint: none.
- **Option C: Verification plus files read** — trade-off: teammates' packs can use your `read_before_edit` signal, but it shares what your agent looked at, which is closer to personal activity than the current payload; footprint: up to about 30 more paths per handover.

**Call:** Option A — how a branch is verified is team knowledge of the same kind as the prompts and commits already shared; other commands and search patterns are closer to personal activity. Confidence medium. I would change it to nothing-from-steps if any teammate objects, since the sharing decision was made for prompts, not commands.

### 5.5 What an agent would see

Prompt, in the gizmo repo on `claude-ocr-hardening`: *"the OCR gate still re-reads the same window
too often, fix it"*. Illustrative pack (the first block exists today; the marked parts are new):

```text
# Context from Gizmo
- Task: the OCR gate still re-reads the same window too often, fix it
- Repo: gizmo (C:/devl/workspace/gizmo)
- Thread: gizmo · claude-ocr-hardening                                   <- new

## Related history
- [agent #401, Tue 20:48] Asked Claude Code: harden OCR against private windows ...
- [clipboard #388, Tue 20:55] stacktrace from gizmo - Visual Studio Code
  error[E0308]: mismatched types --> src/ocr.rs:212 ...

## Verify                                                                <- new
- `cargo test ocr::`  passed Tue 21:14  (ran after edits to src/ocr.rs in 3 turns)
- `cargo clippy --features embedded`  passed Tue 21:15

## Code
### Gate.allow — src/ocr.rs:118-141
Why: edited 3x on this thread (Claude Code, Tue); changed in cb1d17c on this thread; in the stack trace from #388
```rust
...
```
### OcrWorker.read — src/capture.rs:328-362
Why: calls Gate.allow; read before editing ocr.rs in 3 turns              <- new reason

## Also relevant
- `fn same_window(expected: isize, ...) -> bool` src/capture.rs:366 — changes with ocr.rs (4 commits)
- `pub ocr_max_chars: usize` src/config.rs:88 — read before editing ocr.rs in 2 turns   <- new
```

---

## 6. Person-facing view

Call: remove the global force layout and the canvas. Keep the Graph entry on the rail and make it a
focused list inspector with a thread lineage (6.3). The column drawing in 6.1 is Option A, kept
here as the design to build later if a picture is wanted.

### DECISION: graph-view — What graph view should people get?
- **Option A: Focused columns plus inspector pane** — one subject, one hop, relations grouped in fixed columns, evidence in a right-hand pane, a thread as subject gives the lineage picture; trade-off: the most UI work of the options, and no "whole graph" overview; footprint: removes the per-frame simulation from the window process, one request per subject.
- **Option B (recommended): List inspector only** — the right-hand pane and a find box, no drawing; trade-off: answers the same questions in a fraction of the work, but there is no picture for demos or the README; footprint: smallest.
- **Option C: Keep the force layout, fed with typed relations and filters** — trade-off: keeps the familiar look and the screenshot, but a global layout of typed relations is still dense, labels still collide and the O(n squared) step stays; footprint: as today.
- **Option D: Remove the Graph page** — relations appear only as links inside Threads and Context; trade-off: least to maintain; loses the place to start from an arbitrary file or error; footprint: negative.

**Call:** Option B — changed from A. The value is typed relations with evidence, which a list shows completely; a thread's lineage reads better as an indented timeline than as boxes; and it deletes the canvas and layout code instead of replacing them, which is the low-footprint answer. Confidence medium. I would build the columns (Option A) on the same API if you want a picture for the README or demos.

### 6.1 Layout of the column drawing (Option A, deferred)

Two panes.

**Left: subject and its neighbourhood, in fixed columns.** No simulation, no drag, positions are a
pure function of the data (so `layout.ts` shrinks to a column packer that is trivial to unit test).

```text
 WHY                 WORK                    SUBJECT              CODE                 OUTCOME
 ticket CLAIM-482    turn: "harden OCR…"                          defines (11)         commit cb1d17c
 thread gizmo · ocr  turn: "gate re-reads…"  [ src/ocr.rs ]       Gate.allow           commit 0fe8a7d
                     edited 9x                                    Chrome.strip         error[E0308]
                     read 14x                                     calls / called by
                     verified: cargo test                         changes with
                       ocr:: passed                                 capture.rs (4)
```

- One subject, one hop, named relations only. Each relation is a group in a column; a group shows
  at most 6 members and a "+12 more" row that expands in the right pane, not on the canvas.
- Lines go only from the subject to its groups (a star), so there are at most as many lines as
  groups. Nothing between neighbours.
- Steps are never drawn one by one. A turn is one node with counts (explored 6, edited 2, verified
  passed).
- Symbols appear only under their file (`defines`), collapsed by default.
- Derived relations are drawn with a dashed line and say "probable" or "name-based" in the label.
  No coloured edges on cards; kind is a small text label, consistent with the palette rules in
  `CLAUDE.md`.
- At most about 40 marks on screen. If a group is truncated the view says so (atomic's rule: a cap
  always reports that it capped).

**Right: inspector.** Modelled on atomic's `docs/intent-graph.md`:

- Header: label, kind, full identity (`gizmo/src/ocr.rs`, full SHA for a commit), first and last seen.
- Relations grouped by name, outgoing and incoming, with counts.
- Under each relation, the evidence rows: `#388 clipboard, Tue 20:55`, `session 7c1e turn 4`,
  `cb1d17c`. Clicking a capture opens it (Search already supports `#123`).
- Clicking any related node makes it the subject. A breadcrumb keeps the last few subjects.
- Actions: "Ask Gizmo about this" (exists), "Build a pack for this" (opens Context with the subject
  as the task), "Open thread".

### 6.2 Entry points

- Default subject: the most recently active thread. A thread as subject is the lineage view: ticket
  and branch on the left, turns in order, files touched, commits and failures on the right. This is
  the one picture that explains a piece of work, and it is the demo-worthy one.
- A find box (the existing `find_nodes`).
- Thread chips on Today and nodes in Search already link to the Graph; they now set the subject.
- Context page: each pack item's reason becomes a link to the inspector on that file or symbol. This
  is where a person checks whether the agent's context was right.

### DECISION: graph-page-placement — Where does the view live?
- **Option A (recommended): Stays on the rail as Graph** — same shortcut, new content, with links in from Today, Threads, Search and Context; trade-off: keeps the documented `Alt+1` to `Alt+5` layout and existing deep links; the name "Graph" slightly oversells an inspector; footprint: none.
- **Option B: Inside Threads and Context, no separate page** — a side panel that opens from a thread or a pack item; trade-off: one page fewer and the view is always in context, but there is no entry point for "look up this file" except Search; footprint: slightly less UI.
- **Option C: On the rail, renamed (for example "Related")** — trade-off: honest name; README, Help and screenshots need updating; footprint: none.

**Call:** Option A — keeps the documented shortcuts and every existing link into the page; entry from an arbitrary file or error stays possible. Confidence medium. I would rename it (Option C) if "Graph" for a list bothers you; that is a label change only.

### 6.3 The view to build: list inspector with thread lineage

One page, two parts, no canvas.

- **Top: find box and breadcrumb.** The existing `find_nodes`, plus the last few subjects.
- **Body: the inspector of 6.1's right pane, full width.** Header (label, kind, full identity),
  then one section per relation that has members, in a fixed order: Work (thread, turns, edited,
  explored), Verified by, Read before editing, Commits, Errors, Code (defines, calls, changes with).
  Each row is a related node with a count, a date and its evidence; clicking the node makes it the
  subject; clicking evidence opens the capture. Derived rows carry a small "probable" or
  "name-based" label.
- **When the subject is a thread, the body is its lineage, in time order:**

```text
gizmo · claude-ocr-hardening            ticket: none    branch: gizmo@claude-ocr-hardening

Tue 20:48  Asked Claude Code: harden OCR against private windows ...          [#401]
           given 6 files (pack #36)   explored 9   edited src/ocr.rs, src/capture.rs
           verified  cargo test ocr::  failed    error[E0308] src/ocr.rs:212   [#388]
Tue 21:10  Asked Claude Code: fix the mismatched types in Gate ...            [#405]
           explored 3   edited src/ocr.rs
           verified  cargo test ocr::  passed
Tue 21:16  commit cb1d17c  Testing and verification report   (Gate.allow, Chrome.strip)
```

This is the same data as `gizmo_related` on the thread. It is the view that explains a piece of
work, and it reads better as an indented list than as boxes and lines. It costs a list component
and one query; `layout.ts` is deleted outright rather than replaced.

Why not the columns now: the value is in typed relations with evidence, which a list shows fully.
A drawing adds layout code, hit-testing and label fitting for no extra information, and nothing an
agent uses. If a picture is later wanted for the README or a demo, 6.1 is the one to build, on top of
the same `/api/related` response.

Messages follow the Effect UI naming rules: `ClickedRelated`, `ClickedEvidence`, `ChangedSubject`,
`SucceededLoadRelated`. The query goes in `web/src/queries/Gizmo.ts` (`/api/related`).

---

## 7. What to delete or stop doing

| Stop / delete | Where | Why |
|---|---|---|
| Pairwise `co_occurs` loop | `Store::link_event` | Quadratic; 96% of edges; no reader that ranks |
| `followed_by` | `Store::link_sequence`, call in `capture.rs:121`, `demo.rs:345` | Sequence is in `events.ts`; no reader |
| `mentions` edges | `Store::link_nodes`, calls in `capture.rs:228` and `:358` | Duplicates `event_nodes` |
| The `edges` table | `store.rs` schema, `delete_all_captures`, `graph_roundtrip` test | After the three above it is empty |
| `Store::graph`, `/api/graph` | `store.rs:554`, `server.rs:158` | Callers move to `top_nodes_between` (fixes defect 4) or `/api/related` |
| `Store::node_context`, `/api/node/{id}`, MCP `gizmo_entity` | `store.rs:590`, `server.rs:166`, `mcp.rs` | Replaced by `graph::related` / `gizmo_related` |
| Force simulation | `web/src/domain/layout.ts` (whole file) and the canvas in `GraphPage.ts` | Replaced by a list inspector |
| `domain` entities from commit bodies and prompts | `Assistant::commit`, `agent_event` | Hosts in trailers and pasted links are not about the work. Simplest: drop `domain` as a node kind everywhere |
| `app` as a node | `extract::from_window` first entity | It is `events.app` already. Checked: no reader needs the node. `TodayPage.ts` uses event kinds and `app_time` only; `top_nodes_between` and `gizmo_recent_context` filter `app` out; `threads::member_weight` ignores `app` and `domain`; the only users are `GraphPage.ts` (colour) and `layout.ts` (the `showApps` toggle), both being replaced |
| Symbols as peers in the activity graph | commit path | Keep the commit → symbol fact (derive it by SHA, or keep the `event_nodes` rows, which `pack.rs::nodes_of_event` reads for "touched by commit #n"). Stop creating a clique among them and stop showing them at top level |
| Basename as a file key where the path is known | `server.rs:296`, `assist.rs:158` | Identity phase (phase 2) |
| Title parsing for edited files | `team.rs:128` | Read `agent_steps` |
| Canned-sentence SessionStart pack | `server.rs:326` | Thread digest |
| Short SHA | `gitcap.rs` `rev-parse --short` | Full SHA; shorten for display |

Leave alone: the `embeddings` table. It has 0 rows and costs nothing; whether to keep embeddings at
all is a separate question from the graph.

### DECISION: edges-table-removal — What happens to the existing `edges` table and its 5,806 rows?
- **Option A (recommended): Drop the table in phase 0** — `DROP TABLE IF EXISTS edges` in a migration; trade-off: clean and irreversible, which is safe because nothing but the old picture read it and it can be regenerated from `event_nodes` if ever wanted; footprint: frees the rows and their index.
- **Option B: Stop writing, keep the table for one release** — trade-off: allows a rollback to the old Graph page, but leaves dead data and code references (`delete_all_captures`) in place; footprint: unchanged until removed.
- **Option C: Stop writing, delete only `co_occurs` rows** — trade-off: keeps `followed_by` and `mentions` for a possible later use I cannot name; footprint: removes 96% of the rows.

**Call:** Option A — the table has no reader left after phase 0 and can be regenerated from `event_nodes` if ever wanted. Confidence high. No realistic reason to change.


### DECISION: symbol-mentions — How should "this commit touched these symbols" be kept?
- **Option A (recommended): Keep the commit's `event_nodes` rows, no clique, symbols shown only under their file** — trade-off: `pack.rs` keeps its "touched by commit #n" reason with no change, and symbols stop cluttering any view; symbol nodes still accumulate (163 today); footprint: linear, as today minus the edges.
- **Option B: Derive from git by SHA on demand** — store nothing per symbol and map hunks to symbols when asked; trade-off: git stays the only source and the mapping uses the current index, but it costs a `git show` per commit per query and gives wrong symbols once the code has moved; footprint: no rows, a child process at read time.
- **Option C: Stop mapping commits to symbols** — files only; trade-off: simplest, but loses the strongest link between a ticket and exact methods, which `join.rs` exists to provide; footprint: fewer rows and less work in the commit hook.

**Call:** Option A — it keeps the ticket-to-exact-method link that `join.rs` exists for, with zero change to `pack.rs`, and it stores names only, never patch content, so git stays the authority. Confidence high. I would revisit only if symbol nodes grow past tens of thousands.

---

## 8. Phased plan

Order is by value per unit of risk. Phases 0 and 1 need no new capture. Each phase leaves
`cargo test` and `cargo clippy --features embedded` clean, and any UI change commits the rebuilt
`ui/dist/index.html`.

### Phase 0: stop producing the hairball (small)

- Remove the pair loop from `link_event` (keep node upsert and `event_nodes`). Remove
  `link_sequence` and the edge-writing part of `link_nodes` (keep `attach_nodes`).
- `gizmo_recent_context` and `Assistant::ask` use `top_nodes_between`.
- `gitcap::send_head` sends the full SHA.
- Graph page: no interim state. Phases 0 and 1 ship as one release, so the canvas is replaced by
  the inspector in the same change that empties `edges`.
- Migration: `DROP TABLE IF EXISTS edges` in a `store::migrate` step (pattern exists in
  `threads::migrate`). Nothing else references it once the code above is gone. Threads, packs and
  search are untouched because they read `nodes` / `event_nodes`.
- Footprint: negative. Fewer writes on every capture; the largest transactions (commits) shrink by
  about 30x.
- Tests: replace `store::tests::graph_roundtrip` with one asserting that linking 60 entities writes
  60 `event_nodes` rows and nothing quadratic; a test that the "most-touched" list respects the time
  window; existing `threads::tests` and `pack::tests` must pass unchanged, which is the proof that
  nothing useful depended on edges.

### DECISION: interim-graph-page — What does the Graph page show between phase 0 and phase 1?
- **Option A (recommended): Ship phases 0 and 1 together, no interim state** — trade-off: one larger change instead of two, and the hairball stays a little longer; nobody sees a half-working page; footprint: none.
- **Option B: Hide the page for one release** — trade-off: phase 0 ships at once; the rail and shortcuts change twice; footprint: none.
- **Option C: Interim co-mention list** — entities that share captures with the subject, computed from `event_nodes`; trade-off: something useful straight away, but it is throwaway UI; footprint: one request-time query.

**Call:** Option A — with a list inspector, phase 1's UI is small enough that there is no reason to ship a gap. Confidence high. I would hide the page for a release (Option B) only if phase 1 slips.

### Phase 1: typed read model over existing facts (medium)

- `src/graph.rs`: `NodeKind`, `Rel`, `related()`. Relations available with no new capture:
  `mentions`, `part_of`, `anchors`, `given`, `edited` (from `agent_edits`), `defines`, `calls`,
  `cochanges`, `touches`, `points_at`, `modifies` (files via the commit event's file mentions for
  now).
- `commits` table. Backfill existing commit events by parsing the first token of `events.text`
  (`Assistant::commit` writes `"<sha> on <branch> (<repo>)"`); old rows keep their short SHA, which
  git still resolves. Rows that do not parse are skipped.
- `/api/related`; MCP `gizmo_related` replaces `gizmo_entity`.
- UI: the list inspector with thread lineage (6.3). `layout.ts` and the canvas are deleted.
- Footprint: one small table, no new writes on capture paths, no new threads. Queries run on
  request only. The window process loses the per-frame simulation and the bundle loses the canvas code.
- Tests: `graph::tests` builds a temp store and a real temp git repo, as `pack::tests` does. One test
  per relation; one asserting every `Related` has non-empty `evidence`; one asserting an unsupported
  `(kind, Rel)` pair returns empty rather than erroring. An MCP test for the tool list.

### Phase 2: file identity (small code, careful migration)

- `resolve_file` used by all capture paths (3.4).
- Migration: for each `file` node whose label resolves to exactly one indexed path, rewrite `key` to
  `repo/path` in place (same node id, so `event_nodes` and `thread_members` keep working). Leave
  ambiguous ones. No merges are needed because existing keys are basenames and at most one node per
  basename exists.
- Tests: `threads::tests` case where a focus capture (title-derived) and an agent edit (path-derived)
  of the same file still land on one node and one thread; a case with two `mod.rs` files staying
  separate; `pack::tests` that a focus reason attaches to one path only.
- Placed here, straight after the first release, because code relations are the priority and every
  later relation and pack reason should attach to one path. It is independent of phase 3 and can
  swap with it. Relations that come from `agent_edits`, `agent_steps` and the code index already
  use repo-relative paths; this phase fixes the ones that come from mentions (window titles,
  commit file lists, OCR, clipboard).
- Footprint: one indexed lookup per file entity at capture; no new table, no new thread.

### Phase 3: capture agent steps (medium)

- `agent::classify` plus a table-driven test per rule and per verify pattern. `normalize` fills
  `step`, `detail`, `ok`, `paths`. Tests for all three payload shapes, alongside the existing
  `normalizes_all_three_shapes`.
- `agent_turns`, `agent_steps`; `agent_event` writes them; redaction test (a command containing a
  `ghp_...` token is stored as `[REDACTED]`); `prune` and `delete_all_captures` tests extended.
- Installers widen their matchers; `setup.rs` status should report hooks installed with the old
  matcher as needing an update (re-install already rewrites Gizmo's entries via `merge_event`).
- Hooks must still never block: classification failures fall through to "drop", and the existing
  8-second timeout and exit-0 behaviour stay.
- Installers: `async: true` on the Claude Code step hooks, the failure events for Claude Code and
  Copilot (4.1). Test that `merge_event` writes them and that re-install replaces an old entry.
- Measured so far: the hook process takes 14 ms median (19 ms p90) with the server answering; about
  60 ms as an agent launches it. Still to measure in CI: background RSS after 2,000 steps (add it to
  the memory table), and one real Codex shell failure payload to see how failure shows.
- Migration: none needed. Optionally copy `agent_edits` rows into `agent_steps` as `kind = 'edit'`
  so relations have history from day one (56 rows today). Keep `agent_edits` and `stats()` as they
  are until a later cleanup.
- New relations switch on in `graph::related`: `explored`, `verified`, `ran`, `verified_by`,
  `read_before_edit`, `produced`.

### Phase 4: agents consume it (medium)

- `pack.rs`: `thread`, `read_before_edit` and `verified_by` signals. Tests in `pack::tests`: a
  fixture session that reads B before editing A makes B appear for a task naming A with the reason
  text; a verify step produces a `## Verify` line; an assertion over the whole pack that no item has
  empty `reasons` (add it once as a helper and call it from every pack test).
- SessionStart thread digest; `team::build` reads steps instead of titles (existing `team::tests`
  cover the handover shape).
- Do roadmap item 1a here: log per-candidate signals for each pack so the effect of the new signals
  on `in_pack` hit rate (36% today) can be read off rather than guessed.
- Footprint: a few more indexed queries per pack build, on the existing blocking pool. Pack size is
  unchanged (same budget); the Verify block is about 30 to 60 tokens.

### DECISION: identity-phase-order — When should file identity be fixed?
- **Option A: Last, after agents consume the new relations** — earlier phases use read-time resolution as `pack.rs` does now; trade-off: value arrives sooner and the riskiest migration goes last; mention-derived relations and pack reasons carry the basename ambiguity until then; footprint: none.
- **Option B: Before phase 1** — trade-off: every typed relation is exact from its first release and no query is written twice; the first visible improvement waits on a migration; footprint: none.
- **Option C: Never (keep read-time resolution)** — trade-off: no migration risk; same-named files stay merged for good; footprint: none.
- **Option D (recommended): Phase 2, straight after the first release** — the hairball fix and inspector ship first, identity next, then capture and ranking; trade-off: the first release is not held up by a migration, and everything built for agents afterwards is exact; one release shows mention-derived relations with basename ambiguity; footprint: none.

**Call:** Option D — changed from A. Code relations matter most, so identity should be fixed before capture and ranking are built on it, but not before the first release, whose value does not depend on it. Confidence medium. I would move it last again if the migration test turns up thread-assignment regressions that need more than a day to resolve.


### DECISION: first-release-scope — How much should the first release contain?
- **Option A (recommended): Phases 0 and 1** — stop the hairball, typed read model, `gizmo_related`, inspector; trade-off: visible improvement for people and agents with no new capture and no hook change; ranking is unchanged until phase 4; footprint: net reduction.
- **Option B: Phase 0 only** — trade-off: smallest and safest; the Graph page is empty or hidden until the next release; footprint: net reduction.
- **Option C: Phases 0 to 4 together** — trade-off: agents get the ranking benefit in one step, but hook changes, three tables, new signals and new UI land at once and are hard to judge separately; footprint: adds the per-tool-call hook cost at the same time.

**Call:** Option A — it removes the hairball and gives agents typed relations with no hook change and no new capture, so it is easy to judge on its own. Confidence high. No realistic reason to change.

### Phase 5: optional, only with evidence

- `tests` relation by naming convention.
- Demotion of repeatedly given, never used files (with 1a data).
- `imports`, if misses in the 1a log show call and co-change edges are not enough.

---

## 9. Risks, and the open questions answered

### 9.1 Open questions, answered

| Question | Answer | How it was settled | Still open |
|---|---|---|---|
| What does a step hook cost per tool call? | 14 ms median, 19 ms p90 for `gizmo.exe agent-hook claude PostToolUse` itself (process start, a no-op POST answered by the running server, exit). About 60 ms as an agent launches it through a shell, per the coordinator's earlier measurement. So roughly three quarters of the cost is the agent's shell wrapper, which Gizmo cannot shrink | Timed 15 runs with empty stdin from PowerShell on this machine. Empty input reaches `agent_event` and returns before any insert (`record_session` returns on an empty session id; `record_edits` returns for a non-edit tool); I confirmed afterwards that row counts were unchanged | Background RSS after thousands of steps (CI memory table) |
| Is that acceptable? | Yes. On Claude Code the step hooks run with `async: true`, so the agent does not wait. On Codex and Copilot a 40-call turn waits about 2.4 s in total, on turns that take minutes. Copilot already pays this today for every tool call | Claude Code hook docs: `async` "runs in the background without blocking"; `install_copilot_at` has no matcher | Whether Codex or Copilot can run a hook without waiting |
| Do hooks say whether a command failed? | Claude Code and Copilot: yes, by event (`PostToolUseFailure` / `postToolUseFailure`). Codex: no field; `PostToolUse` fires for non-zero exits too. No agent gives an exit code as a field | Public hook docs for the three agents (table in 4.1) | The shape of a failed Codex shell response; and that a non-zero Bash exit in Claude Code really arrives on the failure event (the docs show it by example only) |
| Can a transcript be read per turn instead? | Possible for Claude Code and Codex (`transcript_path`), not on Copilot's tool event, and Codex calls the format unstable. Not needed given the measured cost | Same docs | None |
| Does anything depend on `app` or `domain` nodes? | No. Only the Graph canvas (`GraphPage.ts` colour, `layout.ts` `showApps`), which is being replaced | Read `web/src` and `src`: `TodayPage.ts` uses event kinds and `app_time`; `top_nodes_between` and `gizmo_recent_context` filter `app` out; `threads::member_weight` ignores both kinds | None |
| What does atomic's licence allow? | Apache-2.0: use, modification and redistribution with notices kept. Not relevant in practice, because Gizmo takes ideas only and no code, schema file or format | Read `LICENSE`, `NOTICE`, `Cargo.toml` (section 3.5 lists each idea and where it came from) | None |
| What should people see? | A list inspector with a thread lineage, no canvas (6.3) | Design judgment: agent-first, least machinery, same query as the agent | Whether you want a drawn picture for demos or the README; if so, build 6.1 on the same API |
| Should steps leave the machine? | Only the verification command and its outcome, in the team handover | Judgment, consistent with the earlier decision to share prompts, edited files and commits and nothing personal | Your team's view on sharing commands |
| How long are steps kept? | Same window as captures (90 days in your configuration) | Judgment: one retention rule | Revisit when the ranker is trained |
| Where is the highest-degree `domain` node from? | Most likely the session URL host in commit trailers | Inferred from counts (162 domain-symbol edges, symbols come only from commits). I did not read the row | Not worth settling: the node kind is being dropped |

Method note, for the record: while timing, I ran `gizmo.exe --version` 15 times as a baseline. That
is not a subcommand, so each run started the main program, which opened the database, logged
"starting", failed to bind port 7878 (already in use by your running Gizmo) and exited within about
20 ms. I checked afterwards: the running instance still answers `/api/status`, no capture was
recorded by those runs, and row counts are unchanged. Opening the store runs the idempotent
`CREATE TABLE IF NOT EXISTS` schema and the retention check that the running instance performs
anyway. It was a mistake on my part and it had no effect on the data.

### 9.2 Risks that remain

1. **Derived links read as facts.** `produced`, `tests` and `calls` are approximations. Atomic's RFC
   forbids inferring authorisation from nearby timestamps; Gizmo may infer, because the use is
   ranking, but the wording in packs and the UI must say "probable" or "name-based".
2. **Secrets in commands.** Shell commands and search patterns are new stored text. They pass through
   `Redactor`, but patterns only catch what they know. Capping `detail` and never storing output
   limits the exposure.
3. **Identity migration** can split thread overlap if a path-derived and a title-derived capture of
   one file stop sharing a node. Covered by the phase 2 guard test; still the riskiest step.
4. **Codex outcomes** will be mostly unknown until its failure shape is seen, so `verified_by` will
   say "ran", not "passed" or "failed", for Codex sessions at first.
5. **Async step hooks arrive out of order.** With `async: true` two steps can reach the server in
   either order. Steps are stamped on arrival, so "read before edit" within a few milliseconds could
   flip. Use the `tool_use_id` or `duration_ms` only if this shows up; I expect it not to matter.
6. **Small data.** 3 sessions and 56 edits. `read_before_edit` and `verified_by` need repetition to
   say anything; thresholds (at least 2 turns) keep them silent for new users. That is correct
   behaviour, but the benefit shows only after some use.
7. **Losing the picture.** The force graph is in the README and a screenshot. Replacing it with a
   list is a visible change; the README section and `docs/graph.png` need redoing in the same release.

## 10. All decisions

Every decision block in this document, in order, with the call made. "Changed" marks calls that differ from the first draft.

| Id | Question | Call | Confidence | Section |
|---|---|---|---|---|
| `edge-storage` | How should relations between things be stored? | A: Named queries, no stored edges | high | 3 |
| `drop-app-domain-nodes` | Should apps and web domains stop being graph nodes? | A: Drop both | high | 3 |
| `rename-conversation` | Rename the Teams / Outlook entity kind from `thread` to `conversation`? | A: Rename | high | 3 |
| `enrich-entities` | What happens to model-extracted entities (topic, person, system, decision) from Enrich? | A: Keep as plain mentions, flagged model-derived | medium | 3 |
| `turn-commit-link` | May Gizmo link an agent turn to a commit it did not see the agent make? | A: Captured links, plus derived ones labelled "probable" | medium | 3 |
| `file-identity` | How should a file be identified? | A: `repo/path` when resolvable, basename otherwise | high / medium | 3 |
| `step-capture-scope` | Which agent tool calls should Gizmo record as steps? | A: Edits, shell, reads and searches, after measuring | medium-high | 4 |
| `verify-commands` | Where does the list of test / lint / build commands come from? | A: Built-in table | medium | 4 |
| `step-retention` | How long are agent steps kept? | A: Same window as captures | medium | 4 |
| `mcp-tools` | What should the MCP server offer for relations? | B: Replace `gizmo_entity` with `gizmo_related` only (changed) | medium-high | 5 |
| `pack-signals` | Which new signals should pack ranking use? | A: thread, read_before_edit and verified_by | medium | 5 |
| `session-primer` | What should an agent get at SessionStart? | A: Deterministic thread digest | high | 5 |
| `handover-steps` | Should step facts go into the team handover shared through git refs? | A: Verification command and outcome only | medium | 5 |
| `graph-view` | What graph view should people get? | B: List inspector only (changed) | medium | 6 |
| `graph-page-placement` | Where does the view live? | A: Stays on the rail as Graph | medium | 6 |
| `edges-table-removal` | What happens to the existing `edges` table and its 5,806 rows? | A: Drop the table in phase 0 | high | 7 |
| `symbol-mentions` | How should "this commit touched these symbols" be kept? | A: Keep the commit's `event_nodes` rows, no clique, symbols shown only under their file | high | 7 |
| `interim-graph-page` | What does the Graph page show between phase 0 and phase 1? | A: Ship phases 0 and 1 together, no interim state | high | 8 |
| `identity-phase-order` | When should file identity be fixed? | D: Phase 2, straight after the first release (changed) | medium | 8 |
| `first-release-scope` | How much should the first release contain? | A: Phases 0 and 1 | high | 8 |
