# How Gizmo works

The internals: how captures become a work graph, how threads form, how a context pack is built,
and why the background process stays small. For using Gizmo, see the [user guide](guide.md).

## Processes

```mermaid
%%{init: {"theme": "base", "themeVariables": {"primaryColor": "#e8eff9", "primaryBorderColor": "#1c57a5", "primaryTextColor": "#15191f", "lineColor": "#5a6370", "secondaryColor": "#f3f5f8", "tertiaryColor": "#ffffff", "clusterBkg": "#f3f5f8", "clusterBorder": "#d8dde4"}}}%%
flowchart LR
  subgraph helpers["Short-lived copies of gizmo.exe"]
    direction TB
    WIN["gizmo window<br/>native WebView2 window,<br/>exits on close"]
    HOOK["gizmo agent-hook<br/>run by your agent"]
    MCP["gizmo mcp<br/>agent tools on demand"]
    GIT["gizmo commit, team-push<br/>run by git hooks"]
  end
  subgraph bg["gizmo.exe in the background, about 20 MB"]
    direction TB
    T["Tray icon and hotkeys"]
    API["Local API, 127.0.0.1 only"]
    CAP["Capture loop, every 1.5 s<br/>window, clipboard, idle"]
    DB[("SQLite: captures, graph,<br/>code index, search")]
    API <--> DB
    CAP --> DB
  end
  OCR["gizmo ocr<br/>on-device Windows OCR,<br/>exits after each read"]
  LLM[("Model: Claude API,<br/>Bedrock or local")]
  WIN <--> API
  HOOK <--> API
  MCP <--> API
  GIT --> API
  CAP -- "starts" --> OCR
  API -. "on click" .-> LLM
```

```mermaid
%%{init: {"theme": "base", "themeVariables": {"primaryColor": "#e8eff9", "primaryBorderColor": "#1c57a5", "primaryTextColor": "#15191f", "lineColor": "#5a6370", "secondaryColor": "#f3f5f8", "tertiaryColor": "#ffffff", "clusterBkg": "#f3f5f8", "clusterBorder": "#d8dde4"}}}%%
sequenceDiagram
  autonumber
  actor You
  participant Agent as Claude Code, Copilot or Codex
  participant Hook as gizmo agent-hook
  participant Gizmo as Gizmo (127.0.0.1)
  You->>Agent: fix the retry bug in claims-intake-api
  Agent->>Hook: prompt submitted (hook JSON on stdin)
  Hook->>Gizmo: the event
  Gizmo->>Gizmo: rank code and history for the task
  Gizmo-->>Hook: context pack, about 1,800 tokens
  Hook-->>Agent: additionalContext
  Agent->>Agent: works with the pack in view
  Agent->>Hook: file edited
  Hook->>Gizmo: record the edit, and whether it was in the pack
  Note over Hook,Gizmo: If Gizmo isn't running the hook prints nothing<br/>and the agent carries on as usual.
```

## How the graph is built

Every capture runs a cheap, deterministic extractor (no model):

- **Window titles**: VS Code/Cursor (`file - repo - …`), JetBrains, Visual Studio, Teams chats and
  meetings, Outlook subjects, browser page titles.
- **Screen text**: when a window takes focus, Gizmo reads the text in it with Windows' built-in
  OCR (`Windows.Media.Ocr`, on-device, no model download, nothing sent anywhere) and runs the text
  extractor below on it. Each read runs in a short-lived `gizmo ocr` child process (about 30-45 MB
  peak, 30-80 ms of CPU, then exits), so the background process doesn't grow. The same window is
  re-read at most once a minute, excluded apps and titles are never read, and the screenshot is
  never stored: only the redacted text, capped by `[capture] ocr_max_chars`. Lines an app shows on
  every page (browser tabs and bookmarks, menus, sidebars) are learned per app and dropped, and
  links on screen don't become graph nodes (the page comes from the window title). Turn it off
  with `[capture] ocr = false`.
- **Text**: Jira-style keys, GitHub repos/PRs/issues, URLs to domains, Windows paths, source file
  names, error signatures (`NullPointerException`, `error[E0308]`, `ORA-00942`, HTTP 4xx/5xx).
- **Commits** (via the hook): repo, branch, files and any ticket keys in branch, subject or body.

A repo from git (`acme/claims-api`) and from a VS Code title (`claims-api`) are the same node.

Gizmo learns only from the screen in front of you, what you copy, notes you stash, and the git and
agent hooks you install. It doesn't connect to Microsoft 365, Figma, Jira or any other service.

## The work graph

Nothing is stored as an edge. Each relation is a named query over facts Gizmo already holds
(captures, thread membership, commits, agent edits, the code index), and every result names its
evidence: capture ids (`#123`), a commit SHA, or the index. The vocabulary is closed and lives in
`src/graph.rs`.

Subjects from any tool: `thread`, `ticket`, `pr`, `issue`, `conversation` (a Teams chat or channel,
an email thread), `meeting`, `document` (Word, Excel, PowerPoint, PDF, Confluence, SharePoint,
Google Docs), `design` (Figma), `page`, `file`, `note`, `person` (from a 1:1 Teams chat or a
"Meeting with …" title). Code adds `repo`, `branch`, `symbol`, `commit`, `error`.

| Relation | Meaning |
|---|---|
| `worked_on` | time in front of a subject, per app |
| `mentions` | a capture names a subject |
| `part_of`, `anchors` | a subject belongs to a thread; a ticket or branch anchors one |
| `discussed_in` | a subject was named in a conversation or meeting |
| `with` | a person was in a conversation or meeting |
| `copied_from` | clipboard text taken while a subject was in front |
| `touches`, `edited`, `given` | files a thread's commits and agents touched; agent edits; what packs gave agents |
| `modifies` | commits that changed a file |
| `defines`, `calls`, `cochanges` | from the code index and git history (`calls` is name-based) |
| `points_at` | an error's stack frames or paths, resolved to indexed code |
| `implements` | why: a commit and the tickets it names; a thread and the commits on it |
| `asked_for` | why: the last prompt the same agent was given in the 30 minutes before it edited a file |
| `decided_in` | why, probable: notes, and the conversations, meetings and documents of captures that name a commit's ticket or files in the 3 days before it |

One thread from the demo data, as the Graph page shows it (open Graph in `--demo` and pick `CLM-482`):

```mermaid
%%{init: {"theme": "base", "themeVariables": {"primaryColor": "#e8eff9", "primaryBorderColor": "#1c57a5", "primaryTextColor": "#15191f", "lineColor": "#5a6370", "secondaryColor": "#f3f5f8", "tertiaryColor": "#ffffff", "clusterBkg": "#f3f5f8", "clusterBorder": "#d8dde4"}}}%%
flowchart LR
  T(("Thread<br/>CLM-482"))
  K["ticket CLM-482"]
  P["page: CLM-482 Intake retries<br/>double-post claims (Edge)"]
  R["repo claims-intake-api"]
  C["commit: guard retries<br/>with idempotency key"]
  F1["file RetryPolicy.java"]
  F2["file IdempotencyKeyFilter.java"]
  E["conversation: RE: CLM-482<br/>hotfix window (Outlook)"]
  K -- "anchors" --> T
  P -- "part_of" --> T
  R -- "part_of" --> T
  C -- "part_of" --> T
  T -- "touches" --> F1
  T -- "touches" --> F2
  K -- "discussed_in" --> E
  Q["prompt: why do intake retries<br/>double-post? (Claude Code)"]
  N["note: Decision: retries move<br/>behind an idempotency key"]
  Q -- "asked_for" --> F2
  C -- "implements" --> K
  C -. "decided_in (probable)" .-> N
```

The last three arrows are the why links: what a change was for, what an agent was asked, and
where it was probably decided. The Graph page draws them darker in Lineage, and dashed when
probable. Every arrow is a query result with its evidence (the capture or commit that proves it), not a
stored edge.

Links a model made (Workbench "enrich") show only under Mentions, marked probable, and are never
used as a relation's endpoint. Agents read the same relations through `gizmo_related`.

Upgrading from an earlier build converts the old graph once, on first start: the co-occurrence
edges go, `app` and `domain` nodes go, Teams/Outlook `thread` nodes become `conversation`, and
stored window titles are re-read for meetings, documents, designs and people. Threads and capture
links are kept.

## Threads

A thread is one workstream: a branch, a ticket, or something you name yourself. Gizmo files each
capture into one, with no model:

- A capture that names a ticket (`PAY-142`) or a non-default branch (`claims-api@feature/retry`)
  joins the thread anchored on it, or starts one. A branch named after a ticket joins that ticket's
  thread. `main`, `master`, `develop` and similar don't start threads.
- Agent prompts and edits carry the branch checked out in their working directory; commits carry
  theirs; focused windows carry the branch of the repo in their title.
- Anything else (a page, a file, an error) joins the thread it has been seen with most, if any.
  Screen text can join a thread but never starts one.
- Threads are renamed, parked, closed and merged on Today. A capture you move by hand stays put.

Threads add three small tables and no background work.

## Team threads

`gizmo hook install git` in a repo shares its threads with everyone who can read the repo, through
git, with no server:

- **Publish**: when you push a branch, the pre-push hook writes a handover for that branch's thread
  to `refs/gizmo/threads/<branch>/<you>` and pushes it alongside (in the background; the push
  never waits). The ref holds a single `handover.json`, it never appears in branch history or PRs,
  and each update keeps the previous one as its parent.
- **What's in it**: the agent prompts on that branch (redacted when they were captured), the files
  agents edited, and your commits. Nothing personal: no window titles, screen text, clipboard or
  browsing.
- **Fetch**: the install adds `+refs/gizmo/*:refs/gizmo/*` to origin's fetch refspecs, so your
  normal `git fetch` or `git pull` brings teammates' handovers.
- **Use**: an agent starting on a branch gets "From your team on this branch" in its context
  (teammates' commits, files and recent prompts), and the thread on Today shows it.

To stop sharing a repo, delete the `# gizmo` line from `.git/hooks/pre-push`.

## Context engine

```mermaid
%%{init: {"theme": "base", "themeVariables": {"primaryColor": "#e8eff9", "primaryBorderColor": "#1c57a5", "primaryTextColor": "#15191f", "lineColor": "#5a6370", "secondaryColor": "#f3f5f8", "tertiaryColor": "#ffffff", "clusterBkg": "#f3f5f8", "clusterBorder": "#d8dde4"}}}%%
flowchart TB
  ACT["Activity<br/>windows, clips, notes, commits"] --> J{"Join"}
  IDX["Code index<br/>tree-sitter, per repo"] --> J
  J -- "stack frames to methods,<br/>diff hunks to changed methods" --> RK["Rank for the task"]
  RK -- "named in the task, stack traces, matching history,<br/>recent focus, git co-change, calls" --> PK["Context pack<br/>budgeted, every item with a reason"]
  PK --> H["Hooks, on every prompt<br/>Claude Code, Copilot, Codex"]
  PK --> M["MCP, on demand"]
  H --> ED["Agent edits recorded"]
  M --> ED
  ED --> HR["Hit rate on the Context page"]
```

![Context](context.png)

**Code index.** Java, C#, TypeScript/TSX, JavaScript, Python, Go and Rust are parsed with
tree-sitter into classes, methods and functions (with signatures and line ranges) and call sites.
Repos are discovered automatically: when an agent hook fires in a folder, or a commit hook runs,
Gizmo registers that repo and indexes it in the background (incremental by mtime, respects
`.gitignore`). `gizmo index <path>` or the Context page adds one by hand. Git history is mined for
files that change together.

**The join.** A stack trace in a clip or note (`at ClaimService.load(ClaimService.java:88)`,
Python, C#, JS/TS, Go and Rust frame shapes) resolves to the exact method. A commit's diff hunks
resolve to the methods it changed. So a ticket links to commits, and through them to real code.

**Ranking.** For a task, candidates are scored by: what the task names (identifiers, files,
tickets, errors), stack traces in matching captures, notes/clips/commits that match, recent
attention (decays over ~12h), git co-change with the seeds, and callers/callees (name-resolved,
so approximate; SCIP import is the planned upgrade). The pack includes full code for the top
methods, signatures for the next ones, related history, and a one-line reason for every item.

**Hooks.** `gizmo agent-hook <agent> <event>` is the single handler every agent calls:

| Tool | Installed to | On session start | On each prompt | After an edit |
|---|---|---|---|---|
| Claude Code | `~/.claude/settings.json` | primer pack (~700 tokens) | task pack (`prompt_budget_tokens`, default 1800) | records the file |
| Codex CLI | `~/.codex/hooks.json` (+ MCP in `config.toml`) | same | same | records `apply_patch` files |
| Copilot (VS Code agent, CLI) | `~/.copilot/hooks/gizmo.json` | same | same (where Copilot honors it) | records the file |

Hooks time out after 10 seconds and print nothing if Gizmo isn't running, so they never block an
agent. Re-running the installer updates the exe path and leaves your other hooks alone; the first
run backs up the original file as `*.gizmo-bak`.

## Staying light

Gizmo runs all day, so the background process does as little as it can:

- **No web engine in the background.** The tray, hotkeys, capture loop and API are one small
  process. The UI opens in a native window (Windows' built-in WebView2) that runs as a *separate*
  process from the same exe. Closing the window ends that process and returns its memory.
- **Two worker threads.** The async runtime is capped at 2 workers and 4 blocking threads.
- **No model calls while capturing.** Capture is a title/clipboard poll every 1.5s plus regex
  extraction. Models run only when you ask for something.
- **Measured, not claimed.** Every CI run on `windows-latest` starts `gizmo.exe --demo`, opens and
  closes the window, and writes background working set, private bytes, thread count and window
  memory to the run summary.


The process picture is in [How it runs](#processes).

```
src/
  main.rs      wiring, CLI, autostart, restart  capture.rs   window/clipboard/idle loop
  store.rs     SQLite schema, nodes, FTS        extract.rs   entities, classification, redaction
  graph.rs     relations as named queries       threads.rs   filing captures into threads
  team.rs      team handovers through git refs  setup.rs     hook install and remove
  assist.rs    ask/act/digest/brief/focus       server.rs    API + embedded UI
  mcp.rs       MCP server                       gitcap.rs    commit and push hooks
  agent.rs     agent hooks, installers, stats   demo.rs      fictional demo days
  config.rs    config, policy, paths, settings  shell.rs     tray, hotkeys, native window
  ocr.rs       on-device screen text (child)    secret.rs    API key in Credential Manager
  sso.rs       AWS SSO sign-in for Bedrock      logfile.rs   rolling log
  code/        parse.rs (tree-sitter) · index.rs · join.rs · pack.rs (ranking)
  llm/         anthropic.rs · bedrock.rs · local.rs · embedded.rs
web/           the UI source (Effect UI + TypeScript), builds to ui/dist/index.html
web/src/art/   Codex art prompts, generated images, and the generative Canvas fallback
```
