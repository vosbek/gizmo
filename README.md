# Gizmo

An always-on Rust companion for your Windows workstation. It quietly records what you work on
(the window in front, what you copy, what you commit, notes you paste in), builds a local
work graph from it (typed relations, each with the capture that proves it), and gives you one place to pick up where you left off, ask about your
own history, and run code actions on whatever you paste.

It is also a **personal context engine** for coding agents. Gizmo indexes the repos you work in,
joins that code to what you've been doing (errors you hit, commits, decisions, attention), and
hands your coding agent a ranked, budgeted context pack on every prompt, then measures whether
the files the agent edited were in it.

**Any agent harness.** Gizmo isn't tied to one agent. Claude Code, GitHub Copilot (VS Code agent
mode and the Copilot CLI) and Codex CLI share the same paradigm: they run a hook command at
session start, on each prompt and after each edit, and they can call MCP tools. Gizmo plugs into
exactly those two points, with one handler (`gizmo agent-hook`) and one MCP server (`gizmo mcp`), so
every agent gets the same pack and is measured the same way. Use one, or switch between them
mid-task: the history carries over. See [Hooks: install and remove](#hooks-install-and-remove).

One `gizmo.exe`. One SQLite file. A tray icon and a native window. The UI is built with [Effect UI](https://ui.effect.website).
Nothing leaves the machine unless you click an AI action.

![Today](docs/today.png)

## Morning install

All you need is `gizmo.exe` (the build in `dist\gizmo.exe`). No Rust, no Node, no installer.
Windows 10 or 11 with the WebView2 runtime (part of Windows 11 and of Edge).

1. **Put the exe somewhere it can stay**, for example
   `%LOCALAPPDATA%\Programs\Gizmo\gizmo.exe`. The exe isn't code-signed yet, so the first run
   shows a SmartScreen warning: **More info → Run anyway** (or right-click the file →
   Properties → Unblock).
2. **Look around with fake data first:** `gizmo.exe --demo --open`. That uses a separate
   database seeded with two fictional days, with capture off. Click through every page; on
   Graph, try `CLM-482`.
3. **Run it for real:** `gizmo.exe --open`, then `gizmo.exe --install-autostart` so it starts at
   login. It lives in the tray. The first-run notice says what is captured.
4. **Point it at a model** (optional). Open **Settings** (the gear beside `?`, the Settings tab
   with `Alt 9`, or `Ctrl+,`) and go to **Model**: paste a Claude API key, or sign in with AWS for
   Bedrock (see [Models](#models)). **Test connection** checks it. With no model, capture, the
   timeline, graph, search and agent hooks still work.
5. **Hooks, one click:** Context page, **Install hooks everywhere** (or
   `gizmo.exe hook install all`). Whichever agents you have (Claude Code, Codex, Copilot) get
   context hooks in your user settings, and every repo Gizmo knows, now or later, gets commit and
   push hooks (team threads). **Remove all hooks** (`gizmo.exe hook remove all`) takes out only
   Gizmo's entries. Want hooks only for this user, or only in one repo? See
   [Hooks: install and remove](#hooks-install-and-remove).

**Upgrading:** quit Gizmo from the tray, replace the exe, start it again. The first start converts
the old graph once (see [The work graph](#the-work-graph)); captures, threads and settings stay.
To try a new build without touching your real data, set `GIZMO_HOME` to an empty folder first.

**Building it yourself:** `cargo build --release --features embedded` (rustup + VS Build Tools
"Desktop development with C++"); the UI bundle is committed, so Node isn't needed. Or push to
GitHub: the `build` workflow builds `gizmo.exe` and `gizmo-embedded.exe` on `windows-latest`.
Art is optional: `cd web && pnpm install && pnpm art && pnpm build`, then rebuild (see [Art](#art)).

`Ctrl+Alt+Space` opens Gizmo from anywhere. `Ctrl+Alt+K` stashes the clipboard as a pinned note.
Both are configurable in Settings, under Hotkeys, and chosen to avoid VS Code, IntelliJ and Office
bindings.

### Settings

Everything a user changes is on the Settings page: **Model**, **Capture**, **Privacy**, **Hotkeys**,
**Code**, **Team**, **Appearance and accessibility**, **This install** (version, folders, log folder,
start at sign-in) and **Delete my data**. Save writes the user's `config.toml`, keeping comments and
keys the page doesn't show.

- Fields marked **Applies after restart** (port, hotkeys, capture, privacy, code) take effect when
  Gizmo restarts; a **Restart Gizmo** button appears once one is saved.
- Fields the admin policy sets are locked and say **Set by your administrator**.
- **Appearance and accessibility**: text size 90–150 %, reduce motion (follow Windows, on, off),
  stronger contrast, density, underline links, and which pages show in the rail (Settings and
  Help always show). The theme is always light.

## What's in it

| Page | What it does |
|---|---|
| **Today** | Greets you with *where you left off*: your last working day's top threads, its final moves, and a **Brief me** button that writes "where you were, open loops, first three things to do". Below that: today's focus line (active time, app switches per hour, time in Teams/Outlook, longest deep-work run and where), a ribbon of the day colored by building / meetings / everything else, minutes per app, **Write my standup**, and the timeline. |
| **Workbench** | Paste anything. Save it as a note, or run Explain / Review / Write tests / Diagnose / Refactor / Summarize / Commit message / Jira story. It recognizes stack traces, diffs and code and suggests the action (`Ctrl+Enter` runs it). Actions get what you had open in the last 30 minutes as context. It offers your latest clipboard capture with one click. Saved notes can be enriched with AI-extracted topics, people, systems and decisions. |
| **Ask** | Questions over your own history, answered from what was captured, with citations you can open. |
| **Context** | The context engine: indexed repos, a "Build a pack" box that shows exactly what an agent would receive for a task, recent packs, and **Is it helping?**: packs served, and what share of the files agents edited were in a pack first, per agent. |
| **Graph** | A list inspector. Pick a subject (a thread, ticket, file, document, design, conversation, person, commit) from the find box and read what it is related to, grouped by relation, with counts, dates and the captures that prove each line. Click a row to move to that subject; click `#123` to open the capture. A thread also shows its history as a timeline. Opens on your most recent thread. |
| **Search** | Full text over every capture, plus matching graph nodes. `#123` opens one capture. |

Everything links: a chip on Today or Search and **Relations** on a thread open the Graph, a subject asks a question,
a citation opens the capture, and **Open** on any row drops it into the Workbench.
Pages keep their state when you switch tabs (`Alt+1`…`Alt+5`).

![Graph](docs/graph.png)

### How the graph is built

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

### The work graph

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

Links a model made (Workbench "enrich") show only under Mentions, marked probable, and are never
used as a relation's endpoint. Agents read the same relations through `gizmo_related`.

Upgrading from an earlier build converts the old graph once, on first start: the co-occurrence
edges go, `app` and `domain` nodes go, Teams/Outlook `thread` nodes become `conversation`, and
stored window titles are re-read for meetings, documents, designs and people. Threads and capture
links are kept.

### Threads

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

### Team threads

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

```
 activity (windows, clips, notes, commits)      code index (tree-sitter, per repo)
                 │                                         │
                 └──────── join ───────────────────────────┘
   stack frames → exact methods · commit hunks → changed methods · files ↔ attention
                                   │
                              rank for a task
   named in task · in a stack trace · matching history · recent focus · git co-change · calls
                                   │
                     context pack (budgeted, every item with "why")
                                   │
         hooks on every prompt ── Claude Code · Copilot · Codex CLI ── MCP on demand
                                   │
               agent edits recorded → "was it in the pack?" → hit rate
```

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

### Hooks: install and remove

Two scopes. **This user** puts the hooks in your user settings, so they run in every repo you
open. **This repo** (`--repo`) puts them in files inside the repo you're in (run it anywhere in the
repo; Gizmo finds the root), so only that repo gets them. Pick one per agent; having both
means the hook runs twice.

| To | Run |
|---|---|
| Install for this user (every repo) | `gizmo hook install agents` |
| Install in this repo only | `gizmo hook install agents --repo` |
| Remove for this user | `gizmo hook remove agents` |
| Remove from this repo | `gizmo hook remove agents --repo` |
| One agent only | replace `agents` with `claude`, `codex` or `copilot` |
| Commit and push hooks in this repo (team threads) | `gizmo hook install git` / `gizmo hook remove git` |
| Everything: agents for this user, git hooks in every known repo and new ones | `gizmo hook install all` / `gizmo hook remove all` |

Where each one writes:

| Agent | This user | This repo (`--repo`) |
|---|---|---|
| Claude Code | `~/.claude/settings.json` | `<repo>/.claude/settings.json` |
| Codex CLI | `~/.codex/hooks.json`, plus the MCP server in `~/.codex/config.toml` | `<repo>/.codex/hooks.json` |
| Copilot | `~/.copilot/hooks/gizmo.json` | `<repo>/.github/hooks/gizmo.json` |
| git | (every known repo, with `install all`) | `<repo>/.git/hooks/post-commit` and `pre-push` |

Removing takes out only Gizmo's entries (any handler that runs `gizmo agent-hook`, and Gizmo's own
Copilot file); your other hooks and settings stay. `gizmo hook` with nothing after it prints all of
this. The older spellings (`install-agents --project`, `install-claude`, `install-all`, ...) still
work.

Repo files name `gizmo.exe` by its full path on your machine. Commit them only if your teammates
install Gizmo at the same path; otherwise leave them uncommitted.

**Other harnesses.** Any agent that can run a command on session start, prompt submit or after a
tool call can use Gizmo the same way: run `gizmo agent-hook <name> <event>` with the hook's JSON on
stdin. It prints the context as `hookSpecificOutput.additionalContext` (the Claude Code and Codex
shape), or as top-level `additionalContext` when `<name>` is `copilot`. One that only speaks MCP can use
`gizmo mcp` for context on demand.

**Is it helping?** Every pack records the files it contained; every agent edit records whether
that file was in a pack earlier in the same session. The Context page reports the hit rate per
agent. That's the evidence for whether personal context improves agent work.

### Claude Code integration (MCP)

`gizmo.exe mcp` is a stdio MCP server that talks to the running Gizmo. Tools:

| Tool | Use |
|---|---|
| `gizmo_context` | A ranked context pack for a task, with code and reasons |
| `gizmo_recent_context` | What the user's been doing for the last N hours: focus stats, most-touched entities, timeline with clips and notes |
| `gizmo_search` | Full-text search over everything captured |
| `gizmo_related` | What a subject (ticket, file, thread, document, person, commit, symbol, error) is related to, by named relation, with the captures that prove each line. Optional `relations` narrows it. |
| `gizmo_save_note` | Log a decision or session summary into the timeline (only when asked) |

So "fix the error I hit in claims-intake-api this morning" works without pasting anything.

## Models

Pick one in Settings, under Model, and save; the next model call uses it, no restart needed.
A model is called only when you click (Workbench, Ask, Test connection).

### Claude API (`anthropic`)

Choose **Claude API**, set the model (default `claude-sonnet-5-5`; `claude-haiku-5-5` is cheaper
and faster), paste the key and click **Save key**. The key is stored in Windows Credential Manager
as `Gizmo/anthropic-api-key`, never in `config.toml`, and Settings only shows it masked
(`sk-ant-…a1b2`). **Remove** deletes it. With no saved key, Gizmo falls back to a legacy
`api_key` in `config.toml` if one is still there, then to the `ANTHROPIC_API_KEY` environment
variable (process or user). Settings never writes `api_key`.
API keys (`sk-ant-…`, `sk-…`, GitHub and Slack tokens) are always redacted from captures,
whatever `redact_patterns` says.

### Bedrock via an application inference profile (`bedrock`)

The AIP ARN goes where a model ID would, costs are tagged to the profile, and the profile can be
repointed without touching the app.

In Settings, choose **Amazon Bedrock** and paste the **Inference profile ARN**. It starts empty, and
until it's set Settings and Test connection say "Set an inference profile first". Then
**Sign in with AWS**:

1. Enter your company's **AWS access portal URL** (`https://<company>.awsapps.com/start`) and the
   **access portal region**, then click **Sign in with AWS**.
2. Your browser opens the AWS device sign-in page; check the code matches the one in Settings and
   approve it.
3. Pick the **account** and **role**, then **Save**.

Gizmo writes two sections to `~/.aws/config`, `[profile gizmo]` and `[sso-session gizmo]`, and
leaves every other line alone. The session token goes to the standard cache in `~/.aws/sso/cache`,
so the AWS SDK renews it by itself and the AWS CLI can use the same profile
(`aws --profile gizmo ...`). The AWS CLI isn't needed. When your company's session limit ends,
Settings says so and shows **Sign in again**. Offline, it says "Couldn't reach AWS" instead.
**Sign out** clears the cached token; clearing the portal URL and saving puts back the profile you
used before.

Setting up the profile itself (once, by you or your platform team):

```powershell
aws bedrock create-inference-profile `
  --inference-profile-name gizmo-$env:USERNAME `
  --model-source '{"copyFrom":"arn:aws:bedrock:us-east-1::foundation-model/<model-id>"}' `
  --tags '[{"key":"app","value":"gizmo"},{"key":"team","value":"devxp"}]'
```

IAM needs `bedrock:InvokeModel` on the profile and its underlying model.

On Titan: Titan Text G1 is small-context and older. It's fine for digests and tagging, weak for
code review, and it needs `fold_system_prompt = true`. Check `modelLifecycle` for it in your region
before standardizing on it. **Titan Text Embeddings V2** is the Titan model worth using here: set
`embed_model` and Ask adds semantic matches to keyword search. Use a stronger chat model (Nova or a
Claude Haiku AIP) for the Workbench actions. Embeddings work with only the embeddings profile set.

### Local OpenAI-compatible server (`local`)

llama.cpp `llama-server`, Ollama, Foundry Local or LM Studio on localhost: choose **Local server**
and set the server URL and model. Calls to localhost bypass any corporate proxy settings.

### Embedded in Rust (`embedded`)

The model runs inside the exe via [candle](https://github.com/huggingface/candle): no Python, no
sidecar. It loads on first use and runs on CPU. Use `gizmo-embedded.exe` from CI, or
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

### config.toml reference (admins)

Settings writes the same `config.toml` (`gizmo.exe --paths` prints where it is), so it can still be
pre-seeded or scripted. Comments and unknown keys survive a save from Settings. The model part:

```toml
[llm]
provider = "bedrock"               # anthropic | bedrock | local | embedded | none

[llm.anthropic]
model = "claude-sonnet-5-5"        # the key lives in Credential Manager or ANTHROPIC_API_KEY

[llm.bedrock]
region = "us-east-1"
chat_model = "arn:aws:bedrock:us-east-1:<acct>:application-inference-profile/<id>"
embed_model = ""                   # optional: Titan Text Embeddings V2 (ID or AIP) for semantic recall
fold_system_prompt = false         # true for models that reject system prompts in Converse (Titan Text G1)
aws_profile = ""                   # "gizmo" after Sign in with AWS; empty = default credential chain
sso_start_url = ""                 # set by Sign in with AWS, with sso_region, sso_account_id, sso_role_name

[llm.local]
base_url = "http://127.0.0.1:8080/v1"
model = "qwen2.5-coder-1.5b-instruct"
```

Other sections (`[capture]`, `[privacy]`, `[hotkeys]`, `[code]`, `[team]`, `[ui]`, `port`) match
the Settings sections of the same names. To enforce a value for everyone, use the admin policy
below rather than `config.toml`; locked fields show **Set by your administrator**.

## Art

The UI's illustrations are generated with **Codex CLI's built-in `$imagegen`**. Every art slot (the
Today hero for morning, afternoon and evening; the Workbench and Context headers; empty states) has
a prompt in `web/src/art/prompts.json`, all sharing one style: ink line and gray wash on white
paper with a single Nationwide-blue accent, no text.

```powershell
npm i -g @openai/codex; codex login      # once
cd web
pnpm art                  # generate every slot that has no image yet (~1 min each)
pnpm art today-morning    # regenerate one slot
pnpm build                # bake the images into ui/dist/index.html, then cargo build
```

Images land in `web/src/art/generated/` and are inlined into the single HTML file the exe embeds.
Until a slot has an image, it draws generative art with Effect UI's Canvas instead: a drafted
gear train built from your real work, one gear per thread, sized by attention, on a faint
drafting grid. On Today, the train is yesterday's work, so it changes every day and needs no network.

## Privacy and governance

Conservative defaults, because this is a workstation monitor at an insurer:

- **No keystrokes, no stored screenshots.** It reads the foreground window title and process,
  clipboard text (≤ 20k chars), the idle timer, commits you opt in per repo, and (with
  `[capture] ocr = true`, the default) the text in each window you switch to via on-device Windows
  OCR. The screenshot is discarded; only redacted text is kept. Turn off **Read the text on screen**
  in Settings, under Capture, for title-only capture.
- **Excluded apps and titles** (password managers, lock screen, credential prompts, Edge InPrivate,
  Chrome incognito, Firefox private browsing) are never recorded or read. Add yours in Settings, under Privacy.
- **Clipboard copies made while recording is blocked are dropped, not deferred**: paused, an excluded
  app in front, the lock screen, or a copy the source marked private
  (`ExcludeClipboardContentFromMonitorProcessing`, which password managers set).
- **Redaction before storage**: SSNs, card-like numbers, AWS keys, JWTs, `password=`/`token=` pairs,
  and always (whatever the config says) `sk-…` API keys and GitHub and Slack tokens.
  Add patterns for policy or claim numbers.
- **Models are called only when you click.** `auto_enrich = false`.
- **Local-only API** on `127.0.0.1` with a Host-header check (blocks DNS rebinding) and JSON-only
  POSTs, which other websites can't send without a CORS preflight Gizmo never answers.
- **Pause** from the header switch or the tray. Delete any capture from any list.
- **Code stays local.** The index stores symbol names, signatures and line ranges in the local
  SQLite file; code bodies are read from disk only when a pack is built, and only go to the agent
  you are already using in that repo.
- **Retention**: unpinned captures older than `[capture] retention_days` (default 90; 0 keeps
  everything) are deleted every six hours, then the search index and database file are compacted.
  Settings → Delete my data removes every capture, the graph, threads and agent logs at once.
- **First-run notice** in the window says what's captured, kept and shared until it's dismissed.
  Help (the `?` button, or F1) repeats it with instructions and a FAQ.
- **Admin policy**: `%ProgramData%\Gizmo\policy.toml` wins over each user's config, and Settings
  shows the fields it locks as **Set by your administrator**:

  ```toml
  allow_ocr = false          # no screen text, whatever config.toml says
  allow_team_share = false   # no thread handovers pushed to remotes ([team] share)
  max_retention_days = 30    # cap retention_days
  ```

  A file that doesn't parse turns OCR and sharing off until it's fixed.
- **Logs**: the background process writes `%LOCALAPPDATA%\gizmo\data\logs\gizmo.log` (2 MB, one
  rolled copy). Errors and paths only, never capture text. Settings → This install → Open log folder.

Run clipboard capture past InfoSec before sharing Gizmo beyond yourself.

## Architecture

### Staying light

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


```
┌──────────────────────────── gizmo.exe ─────────────────────────────┐
│ capture thread (1.5s)            tokio runtime                     │
│  window · clipboard · idle        axum on 127.0.0.1:7878            │
│  redact → extract → graph          ├─ UI (Effect UI, embedded)     │
│                │                   ├─ JSON API                     │
│                ▼                   └─ LLM: Bedrock · local · candle│
│   SQLite (WAL): events · nodes · commits · FTS5 · embeddings       │
│ main thread: tray + global hotkeys (tao event loop)                │
└────────────────────────────────────────────────────────────────────┘
  gizmo window        the UI: a native window (WebView2 via wry), its own
                      process, started from the tray or hotkey, gone on close
  gizmo mcp           stdio MCP server → localhost API
  gizmo commit        post-commit hook → localhost API
  gizmo agent-hook    Claude Code / Copilot / Codex hooks → localhost API
```

```
src/
  main.rs      wiring, CLI, autostart          capture.rs   window/clipboard/idle loop
  store.rs     SQLite schema, nodes, FTS        extract.rs   entities, classification, redaction
  assist.rs    ask/act/digest/brief/focus      server.rs    API + embedded UI
  mcp.rs       MCP server for Claude Code      gitcap.rs    commit hook
  agent.rs     agent hooks, installers, stats  demo.rs      fictional demo days
  shell.rs     tray, hotkeys, native window
  code/        parse.rs (tree-sitter) · index.rs · join.rs · pack.rs (ranking)
  llm/         bedrock.rs · local.rs · embedded.rs
web/           the UI source (Effect UI + TypeScript), builds to ui/dist/index.html
web/src/art/   Codex art prompts, generated images, and the generative Canvas fallback
```

### Working on the UI

The UI is an [Effect UI](https://ui.effect.website) app: each page is a component with Schema-typed
Model and messages, I/O happens in Commands, and reads are cached Queries that refetch when a
Command invalidates them. Components from `@effect/ui-kit` (Tabs, Switch, Button) are headless; all
styling is `web/src/styles.css`. The Graph page is a list inspector over `GET /api/related`.

```powershell
cd web
pnpm install          # Effect UI is installed from pkg.pr.new snapshots pinned to one commit
pnpm dev              # http://localhost:5173, proxies /api to a running gizmo.exe
pnpm build            # type-check, then write ../ui/dist/index.html (commit it)
```

The built bundle is committed, so `cargo build` never needs Node. `@effect/ui` ships its own agent
guide at `web/node_modules/@effect/ui/AGENTS.md` once installed; `CLAUDE.md` points at it.

### Tests

`cargo test` covers extraction, redaction, repo merging, window-title parsing, every graph relation and the one-time graph migration, grounded Q&A with a fake
model, commit capture, resume/focus stats on the demo days, tree-sitter parsing for all seven
languages, stack-frame and diff-hunk joins, hook payloads from all three agents, hook-config merging,
and an end-to-end context pack built from a real temporary git repo.

## CLI

```
gizmo                      run (tray + capture + UI)
gizmo --open               run and open the UI
gizmo --demo --open        fictional data, separate db, no capture
gizmo --paths              config and database locations
                           (GIZMO_HOME=<folder> keeps config.toml and data\ in that folder:
                            a portable install, or a second copy that leaves your real one alone)
gizmo --install-autostart  start at login (HKCU Run key, no admin)
gizmo index [path]         index a repo for context packs
gizmo hook install agents  context hooks for Claude Code, Codex CLI and Copilot, this user
gizmo hook remove agents   take them out again
     ... --repo            the same, in the repo you're in instead of your user settings
     ... claude|codex|copilot   one agent instead of all three
gizmo hook install git     commit and push hooks in this repo (remove git to undo)
gizmo hook install all     everything: agents for this user, git hooks in every known repo
gizmo hook remove all      take every Gizmo hook out (other hooks are kept)
gizmo hook                 the full list, with the file each one writes
gizmo mcp                  MCP server over stdio
gizmo window --url <url>   just the window (the tray starts this for you)
```

## Next

1. **SCIP import** for exact cross-references where a repo can produce an index (scip-java,
   scip-typescript), replacing name-based call resolution.
2. **Learn the ranking** from the hit-rate data: weight the signals that predicted the files agents
   actually edited.
3. **Team context engine**: query a shared code index as one more source, and optionally report
   pack hit rates upward as AI-DLC evidence.
4. **Weekly retro**: the digest over seven days, with trends per repo and focus.
5. **Better sources**: the active browser URL via UI Automation, and Outlook/Teams metadata via Graph if allowed.
6. **Opt-in OCR** with `Windows.Media.Ocr` for apps whose titles say nothing (mainframe emulators, Citrix).
7. **Proactive nudges**: a toast when you've context-switched 30 times in an hour, or when today's
   commits touch a file tied to an open error from yesterday.
