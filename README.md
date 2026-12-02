# Cairn

An always-on Rust companion for your Windows workstation. It quietly records what you work on
(the window in front, what you copy, what you commit, notes you paste in), builds a local
knowledge graph from it, and gives you one place to pick up where you left off, ask about your
own history, and run code actions on whatever you paste. Claude Code can query it too.

One `cairn.exe`. One SQLite file. A tray icon. The UI is built with [Effect UI](https://ui.effect.website).
Nothing leaves the machine unless you click an AI action.

![Today](docs/today.png)

## Morning install

1. **Get the exe.** Push this repo to GitHub: the `build` workflow tests and builds `cairn.exe`
   and `cairn-embedded.exe` on `windows-latest` (Actions → latest run → `cairn-windows`
   artifact). Tag `v0.1.0` to attach them to a release. Or build locally with
   `cargo build --release` (rustup + VS Build Tools "Desktop development with C++").
2. **Look around with fake data first:** `cairn.exe --demo --open`. That uses a separate
   database seeded with two fictional days, with capture off. Click through every page.
3. **Point it at a model.** Run `cairn.exe --paths`, open the `config.toml` it prints, and set
   `[llm]` (see [Models](#models)). With no model, capture, the timeline, graph and search still work.
4. **Run it for real:** `cairn.exe --open`, then `cairn.exe --install-autostart` so it starts at login.
5. **Give Claude Code your context:** `claude mcp add cairn -- "C:\path\to\cairn.exe" mcp`
6. **Capture commits:** in each repo you care about, `cairn.exe hook install`.

`Ctrl+Alt+Space` opens Cairn from anywhere. `Ctrl+Alt+K` stashes the clipboard as a pinned note.
Both are configurable under `[hotkeys]` and chosen to avoid VS Code, IntelliJ and Office bindings.

## What's in it

| Page | What it does |
|---|---|
| **Today** | Greets you with *where you left off*: your last working day's top threads, its final moves, and a **Brief me** button that writes "where you were, open loops, first three things to do". Below that: today's focus line (active time, app switches per hour, time in Teams/Outlook, longest deep-work run and where), a ribbon of the day colored by building / meetings / everything else, minutes per app, **Write my standup**, and the timeline. |
| **Workbench** | Paste anything. Save it as a note, or run Explain / Review / Write tests / Diagnose / Refactor / Summarize / Commit message / Jira story. It recognizes stack traces, diffs and code and suggests the action (`Ctrl+Enter` runs it). Actions get what you had open in the last 30 minutes as context. It offers your latest clipboard capture with one click. Saved notes can be enriched with AI-extracted topics, people, systems and decisions. |
| **Ask** | Questions over your own history, answered from what was captured, with citations you can open. |
| **Graph** | A live force layout of repos, files, tickets, PRs, errors, Teams/Outlook threads, pages and topics. Size is minutes of attention. Click a node for neighbors and recent mentions, then **Ask Cairn about this**. Drag to rearrange. |
| **Search** | Full text over every capture, plus matching graph nodes. `#123` opens one capture. |

Everything links: a thread chip on Today opens it in the Graph, a node asks a question,
a citation opens the capture, and **Open** on any row drops it into the Workbench.
Pages keep their state when you switch tabs (`Alt+1`…`Alt+5`).

![Graph](docs/graph.png)

### How the graph is built

Every capture runs a cheap, deterministic extractor (no model):

- **Window titles**: VS Code/Cursor (`file - repo - …`), JetBrains, Visual Studio, Teams chats and
  meetings, Outlook subjects, browser page titles.
- **Text**: Jira-style keys, GitHub repos/PRs/issues, URLs to domains, Windows paths, source file
  names, error signatures (`NullPointerException`, `error[E0308]`, `ORA-00942`, HTTP 4xx/5xx).
- **Commits** (via the hook): repo, branch, files and any ticket keys in branch, subject or body.

Edges are `co_occurs` (seen together), `followed_by` (you moved from A to B), and `mentions` (a clip
tied to where you copied it). A repo from git (`acme/claims-api`) and from a VS Code title
(`claims-api`) are the same node.

### Claude Code integration (MCP)

`cairn.exe mcp` is a stdio MCP server that talks to the running Cairn. Tools:

| Tool | Use |
|---|---|
| `cairn_recent_context` | What the user's been doing for the last N hours: focus stats, most-touched entities, timeline with clips and notes |
| `cairn_search` | Full-text search over everything captured |
| `cairn_entity` | Everything connected to a repo, file, ticket, error or person |
| `cairn_save_note` | Log a decision or session summary into the timeline (only when asked) |

So "fix the error I hit in claims-intake-api this morning" works without pasting anything.

## Models

Pick one with `[llm] provider = "..."`. Switching is a config change.

### Bedrock via an application inference profile (`bedrock`)

The AIP ARN goes where a model ID would, costs are tagged to the profile, and the profile can be
repointed without touching the app.

```powershell
aws bedrock create-inference-profile `
  --inference-profile-name cairn-$env:USERNAME `
  --model-source '{"copyFrom":"arn:aws:bedrock:us-east-1::foundation-model/<model-id>"}' `
  --tags '[{"key":"app","value":"cairn"},{"key":"team","value":"devxp"}]'
```

```toml
[llm]
provider = "bedrock"

[llm.bedrock]
region = "us-east-1"
aws_profile = "your-sso-profile"   # empty = default credential chain
chat_model = "arn:aws:bedrock:us-east-1:<acct>:application-inference-profile/<id>"
embed_model = ""                   # optional: Titan Text Embeddings V2 (ID or AIP) for semantic recall
fold_system_prompt = false         # true for models that reject system prompts in Converse (Titan Text G1)
```

IAM needs `bedrock:InvokeModel` on the profile and its underlying model.

On Titan: Titan Text G1 is small-context and older. It's fine for digests and tagging, weak for
code review, and it needs `fold_system_prompt = true`. Check `modelLifecycle` for it in your region
before standardizing on it. **Titan Text Embeddings V2** is the Titan model worth using here: set
`embed_model` and Ask adds semantic matches to keyword search. Use a stronger chat model (Nova or a
Claude Haiku AIP) for the Workbench actions.

### Local OpenAI-compatible server (`local`)

llama.cpp `llama-server`, Ollama, Foundry Local or LM Studio on localhost. Calls to localhost bypass
any corporate proxy settings.

```toml
[llm]
provider = "local"
[llm.local]
base_url = "http://127.0.0.1:8080/v1"
model = "qwen2.5-coder-1.5b-instruct"
```

### Embedded in Rust (`embedded`)

The model runs inside the exe via [candle](https://github.com/huggingface/candle): no Python, no
sidecar. It loads on first use and runs on CPU. Use `cairn-embedded.exe` from CI, or
`cargo build --release --features embedded`.

```toml
[llm]
provider = "embedded"
max_tokens = 600
[llm.embedded]
gguf_path = "C:\\models\\qwen2.5-1.5b-instruct-q4_k_m.gguf"
tokenizer_path = "C:\\models\\qwen2.5-1.5b-instruct\\tokenizer.json"
```

Qwen2.5 Instruct GGUFs: 0.5B is instant but limited, 1.5B is the sweet spot on a laptop CPU, 3B if
you can wait. Good for briefs, digests and tagging. Keep Review and Tests on Bedrock.

## Privacy and governance

Conservative defaults, because this is a workstation monitor at an insurer:

- **No keystrokes, no screenshots.** It reads the foreground window title and process, clipboard
  text (≤ 20k chars), the idle timer, and commits you opt in per repo.
- **Excluded apps and titles** (password managers, lock screen, credential prompts, InPrivate/incognito)
  are never recorded. Add yours in `[privacy]`.
- **Redaction before storage**: SSNs, card-like numbers, AWS keys, JWTs, `password=`/`token=` pairs.
  Add patterns for policy or claim numbers.
- **Models are called only when you click.** `auto_enrich = false`.
- **Local-only API** on `127.0.0.1` with a Host-header check (blocks DNS rebinding) and JSON-only
  POSTs, which other websites can't send without a CORS preflight Cairn never answers.
- **Pause** from the header switch or the tray. Delete any capture from any list.

Run clipboard capture past InfoSec before sharing Cairn beyond yourself.

## Architecture

```
┌──────────────────────────── cairn.exe ─────────────────────────────┐
│ capture thread (1.5s)            tokio runtime                     │
│  window · clipboard · idle        axum on 127.0.0.1:7878            │
│  redact → extract → graph          ├─ UI (Effect UI, embedded)     │
│                │                   ├─ JSON API                     │
│                ▼                   └─ LLM: Bedrock · local · candle│
│   SQLite (WAL): events · nodes · edges · FTS5 · embeddings         │
│ main thread: tray + global hotkeys (Win32 message loop)            │
└────────────────────────────────────────────────────────────────────┘
  cairn mcp     stdio MCP server → localhost API
  cairn commit  post-commit hook → localhost API
```

```
src/
  main.rs      wiring, CLI, autostart          capture.rs   window/clipboard/idle loop
  store.rs     SQLite schema, graph, FTS       extract.rs   entities, classification, redaction
  assist.rs    ask/act/digest/brief/focus      server.rs    API + embedded UI
  mcp.rs       MCP server for Claude Code      gitcap.rs    commit hook
  demo.rs      fictional demo days             shell.rs     tray + hotkeys
  llm/         bedrock.rs · local.rs · embedded.rs
web/           the UI source (Effect UI + TypeScript), builds to ui/dist/index.html
```

### Working on the UI

The UI is an [Effect UI](https://ui.effect.website) app: each page is a component with Schema-typed
Model and messages, I/O happens in Commands, and reads are cached Queries that refetch when a
Command invalidates them. Components from `@effect/ui-kit` (Tabs, Switch, Button) are headless; all
styling is `web/src/styles.css`. The graph is a force layout kept in the component's Model, stepped
on animation frames and drawn with Effect UI's `Canvas`.

```powershell
cd web
pnpm install          # Effect UI is installed from pkg.pr.new snapshots pinned to one commit
pnpm dev              # http://localhost:5173, proxies /api to a running cairn.exe
pnpm build            # type-check, then write ../ui/dist/index.html (commit it)
```

The built bundle is committed, so `cargo build` never needs Node. `@effect/ui` ships its own agent
guide at `web/node_modules/@effect/ui/AGENTS.md` once installed; `CLAUDE.md` points at it.

### Tests

`cargo test` covers extraction, redaction, repo merging, the graph store, grounded Q&A with a fake
model, commit capture, and resume/focus stats on the demo days.

## CLI

```
cairn                      run (tray + capture + UI)
cairn --open               run and open the UI
cairn --demo --open        fictional data, separate db, no capture
cairn --paths              config and database locations
cairn --install-autostart  start at login (HKCU Run key, no admin)
cairn hook install         post-commit hook in the current repo
cairn mcp                  MCP server over stdio
```

## Next

1. **Weekly retro**: the digest over seven days, with trends per repo and focus.
2. **Better sources**: the active browser URL via UI Automation, and Outlook/Teams metadata via Graph if allowed.
3. **Opt-in OCR** with `Windows.Media.Ocr` for apps whose titles say nothing (mainframe emulators, Citrix).
4. **Proactive nudges**: a toast when you've context-switched 30 times in an hour, or when today's
   commits touch a file tied to an open error from yesterday.
