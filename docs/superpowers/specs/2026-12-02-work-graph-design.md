# Work graph: a typed ontology for everything Gizmo sees, with code as the first deep pack

Status: design, awaiting approval. Detailed evidence and the code-pack decisions are in
[`docs/graph-review.md`](../../graph-review.md) (the "review"); this document is the decision record
and adds the cross-tool core the review didn't cover.

## Intent

Gizmo's graph should tell an agent, when it's asked about something, what that thing is related to,
by named relation, with the capture that proves it. Today it is a co-occurrence hairball (96% of
5,782 edges are "appeared in the same capture", nearly all from 18 commits) that no agent reads and no
person can click.

People work across code, Teams, email, documents, Figma and files. One piece of work (ticket
CLAIM-482) is discussed in a Teams channel, specified in a Confluence page, designed in Figma and
implemented on a branch. The graph should hold that together, so the agent asked about CLAIM-482 sees
all of it. Code is the domain where the deepest structure matters (definitions, calls, edits,
verification), so it gets the first detailed vocabulary.

## Goals

- A small, closed vocabulary of node kinds and relations shared by every tool (the **core**), and a
  deeper vocabulary for code (the **code pack**). Other packs (design, documents) can follow the same
  pattern later.
- Agents first: better context packs, a thread digest at session start, one `gizmo_related` MCP tool.
- More capture of agent exploration and verification (review §4).
- People get a list inspector: pick a subject, see its relations grouped by type, with evidence.

## Non-goals

- Connecting to Microsoft 365, Figma, Jira or any other service API. Gizmo learns only from the
  screen in front of the user (window titles, on-device OCR text), what they copy, notes they stash,
  and the git and agent hooks they install.
- Replacing or modifying git, or storing patches. Git stays the authority for code history; Gizmo
  stores commit SHAs and the names of what a commit touched.
- Reusing atomic's code. Ideas only (closed vocabulary, read model rebuilt from facts, "membership is
  not neighbourhood", step kinds, inspector pane, full hashes); atomic is Apache-2.0.
- A whole-graph picture. The force layout goes.

## Anti-goals (it fails even if it works)

- Anything that captures keystrokes, stores screenshots, or calls a model on a capture path.
- A graph that grows quadratically with captures or slows the background process (~20 MB, 2 workers).
- Personal captures (window titles, screen text, clipboard) leaving the machine through team
  sharing. People's names are not personal captures and may be shared.

## Constraints

From CLAUDE.md: Redactor before storage; Windows-only code behind `cfg(windows)`; hooks never block
or fail the agent; every pack item has non-empty `reasons`; UI naming rules for Effect UI; rebuilt
`ui/dist` committed. `node scripts/verify.mjs` must pass.

## Approaches considered (for relation storage)

- **Named queries over existing fact tables, no stored edges** (chosen). Each relation is one SQL
  query over the table that already holds the fact; results carry evidence. Zero writes on capture
  paths; removes ~5,800 rows; a relation that turns out slow can get a cache later.
- One typed `edges` table rebuilt from facts: one generic neighbour query, but a second copy of every
  fact that can drift, plus a rebuild job.
- Keep `co_occurs`, capped: smallest change, but relations stay untyped, so agents gain nothing.

The owner accepted every call in the review (§10), including: drop `app`/`domain` node kinds; rename
the Teams/Outlook entity `thread` to `conversation`; list inspector instead of a canvas; one
`gizmo_related` tool; file identity in phase 2.

## The core (all tools)

Node kinds:

| Kind | What | Seen from (screen only) |
|---|---|---|
| `thread` | a unit of work, anchored by a ticket or branch, or named by the user | existing `threads` |
| `ticket` | Jira-style key | any text |
| `pr`, `issue` | pull requests and issues, kept as their own kinds (review §3) | any text |
| `conversation` | a Teams chat/channel or an email thread | Teams and Outlook window titles |
| `meeting` | a Teams meeting or call | Teams window titles ("Meeting with …", "… \| Meeting") |
| `document` | Word, Excel, PowerPoint, PDF, Confluence, SharePoint, Google Docs pages | desktop app titles ("Doc.docx - Word"), browser titles for web editors |
| `design` | a Figma file (frame names when visible in the title) | Figma desktop and browser titles ("File – Figma") |
| `page` | any other web page | browser titles |
| `file` | any file on disk; one kind for code and non-code | editor, Explorer and viewer titles |
| `note` | something the user stashed | notes |
| `person` | a named colleague in a conversation or meeting title | Teams/Outlook/meeting titles |

Relations (each a named query; captured facts live in `events` and `event_nodes`):

| Relation | Meaning | Evidence |
|---|---|---|
| `worked_on` | time in front of a subject | focus captures, with durations |
| `mentions` | a capture names a subject (ticket, file, link) | the capture |
| `part_of` | a capture or subject belongs to a thread | `event_threads`, thread anchors |
| `discussed_in` | a subject was mentioned in a conversation or meeting | the conversation/meeting capture that mentions it |
| `with` | a person appears in a conversation or meeting | the capture |
| `copied_from` | clipboard text taken while a subject was in front | the clipboard capture and the focus capture around it |

**People (owner's decision):** names can be shared anywhere. `person` nodes are ordinary subjects:
they appear in packs, `gizmo_related` results and the inspector like any other subject, and names
inside shared prompts and commits are not filtered (handovers: see the calls below). Retention and "Delete my data" cover them like everything else. (The rule that personal
captures such as window titles, screen text and clipboard are never shared still stands; a name is
not a capture.)

**Threads span tools.** The existing `threads::assign` already attaches captures to a thread by ticket
or branch. A Teams message, a Confluence page or a Figma file that names CLAIM-482 joins its thread,
so `part_of` connects code and non-code work with no new mechanism.

## Calls made after the builder check

- **1:1 Teams chats.** A chat is a `conversation`; its key stays the chat title (for a 1:1 chat, the
  colleague's name). The person also gets a `person` node linked by `with`. Names may be shared, so
  no filtering is needed anywhere.
- **When core subjects reach agents.** In the first release only through `gizmo_related` and the
  existing "Related history" lines in packs, which already include Teams, Outlook and browser
  captures. Pack *ranking* changes wait for phase 4, so release 1 keeps a clean baseline for the 36%
  `agent_edits.in_pack` hit rate.
- **Kinds where this doc and the review differ.** The review wins: `pr` and `issue` stay separate from
  `ticket`, and only `ticket` and `branch` anchor threads, as in `threads::anchor_kind` today. New
  kinds (`conversation`, `meeting`, `document`, `design`, `person`) get a thread member weight of 0:
  they join a thread only through a capture that also names its ticket or branch. No new joining
  mechanism, and no guard test beyond the existing ones.
- **Existing `page` nodes.** Phase 1 re-runs the new title parsers once over stored focus captures and
  moves matching nodes from `page` to `document`/`design`/`meeting`, keeping their `event_nodes`
  links. A unit test covers the migration on a seeded in-memory store.
- **People from titles versus people from Enrich.** `event_nodes` gets a `source` column
  (`capture` default, `model` for Enrich). Model-made links are shown as mentions, flagged, and never
  used as relation endpoints (review call `enrich-entities`). Title-derived and model-derived "Ross"
  share one node; only capture links feed `with`.
- **Team handovers don't change.** `team::build` keeps sharing only agent and commit facts. Names that
  appear in those (a prompt that says "ask Ross") are not filtered, since names may be shared. Person,
  conversation, meeting, document and design subjects are *not* added to handovers, because they
  come from window titles, which never leave the machine. A person node in a handover would have to
  carry its `with` relation, which is a window title.
- **One `file` kind.** Whether a file is code is whether it resolves into an indexed repo. Phase 2's
  `repo/path` resolver covers every file inside a known repo; others keep basename keys.

## The code pack

As in the review's "Recommended design": node kinds `repo`, `branch`, `file`, `symbol`, `commit`,
`session`, `turn`, `step`, `pack`, `error`; captured relations `asked_in`, `given`, `explored`,
`edited`, `verified`, `ran`, `committed`; derived `defines`, `calls`, `cochanges`, `modifies`,
`touches`, `points_at`, `read_before_edit`, `verified_by`, `produced` (labelled "probable" when
inferred). New tables `agent_steps`, `agent_turns`, `commits` (full SHA). Step classification in the
hook process, no model, tool output never stored.

## What agents get

Unchanged from the review §5, plus: pack items and `gizmo_related` results may include core subjects
(a conversation, document or design on the same thread), each with a reason such as
`discussed in Teams "Claims intake" (Tue)` or `same thread: CLAIM-482`. Text is redacted and capped
as today.

## What people see

The Graph page becomes the list inspector from the review §6 (find box, subject header, relations
grouped by type with counts, evidence rows that open the capture; a thread shows its history as an
indented timeline). Core and code subjects use the same inspector.

## Phases

0+1 (first release): stop writing edges and drop the table; the vocabulary as a Rust module (one
source of truth for kinds and relations); core and code relations as named queries over existing
facts; window-title parsers for meetings, documents and designs; rename `conversation`; `gizmo_related`;
the inspector. 2: file identity (`repo/path`). 3: agent step capture. 4: pack signals and thread
digest. 5: optional (columns view, design/document packs).

Each phase passes `node scripts/verify.mjs`; title parsers and every relation query get unit tests
against `Store::open_in_memory`.

## Left to the builder

Exact SQL per relation, module layout, title-parser patterns per app version, inspector styling within
the existing palette, and how evidence rows are paged.
