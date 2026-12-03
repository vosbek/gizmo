<div align="center">

<img src="docs/logo.svg" width="72" height="72" alt="Gizmo">

# Gizmo

**Your work, remembered. Your coding agent, briefed.**

A small, local Windows companion that remembers what you worked on, across the editor, Teams,
Outlook, Jira and the browser, and hands your coding agent the context it would otherwise ask you for.

[![Release](https://img.shields.io/github/v/release/vosbek/gizmo?label=release&style=flat-square&color=1c57a5)](https://github.com/vosbek/gizmo/releases/latest)
[![Build](https://img.shields.io/github/actions/workflow/status/vosbek/gizmo/build.yml?branch=main&label=build&style=flat-square)](https://github.com/vosbek/gizmo/actions/workflows/build.yml)
[![Platform](https://img.shields.io/badge/platform-Windows%2010%20%7C%2011-1c57a5?style=flat-square&logo=windows)](#requirements)
[![Rust](https://img.shields.io/badge/built%20with-Rust-15191f?style=flat-square&logo=rust)](https://www.rust-lang.org)
[![License](https://img.shields.io/badge/license-MIT-1c57a5?style=flat-square)](LICENSE)
<br>
[![Claude Code](https://img.shields.io/badge/Claude%20Code-supported-0d2f63?style=flat-square)](#works-with-your-agent)
[![GitHub Copilot](https://img.shields.io/badge/GitHub%20Copilot-supported-0d2f63?style=flat-square&logo=githubcopilot)](#works-with-your-agent)
[![Codex CLI](https://img.shields.io/badge/Codex%20CLI-supported-0d2f63?style=flat-square)](#works-with-your-agent)
[![MCP](https://img.shields.io/badge/MCP-server-0d2f63?style=flat-square)](docs/guide.md#mcp-tools)
[![Local first](https://img.shields.io/badge/data-stays%20on%20your%20machine-5a6370?style=flat-square)](#private-by-design)

[Quick start](#quick-start) · [Features](#features) · [How it works](#how-it-works) · [User guide](docs/guide.md) · [Internals](docs/how-it-works.md)

</div>

![Gizmo's Today page: where you left off yesterday, today's focus, and the timeline](docs/today.png)

## Your agent starts every task cold

You spent yesterday chasing a retry bug: a Jira ticket, a Teams thread with the on-call engineer,
a stack trace you copied, two files you changed and a commit. This morning you open your coding
agent and start again from zero: paste the trace, name the files, explain the decision.

Gizmo remembers all of it as you work, on your machine, and puts the part that matters in front of
your agent on every prompt. It also tells you where you left off, before you've opened anything.

## Features

### Pick up where you left off
**Today** opens with your last working day: the threads you touched, your final moves, and a
**Brief me** button for "where you were, open loops, first three things to do". Work is grouped
into **threads**, one per ticket or branch, without you filing anything.

### Context on every prompt, with any agent
When you ask your agent something, Gizmo hands it a ranked, budgeted **context pack**: the methods,
stack traces, decisions, notes and commits that matter for the task, each with the reason it was
picked. Claude Code, GitHub Copilot and Codex CLI all get the same pack, so you can switch agents
mid-task and lose nothing.

### See how your work connects
**Graph** draws whatever you pick (a ticket, file, conversation or person) as a transit map.
Your subject is the interchange in the middle, and each kind of link is a line running out of it:
code, commits, agent sessions, tickets, conversations. Click a station to change there. Drag the
time bar to watch the map build up in the order the work happened. **Lineage** lays the same
relations out as Why → Work → subject → Code → Outcome, and draws the *why* links darker: the
ticket a commit implements, the prompt an agent was given before it edited a file, and the note
or email thread where a change was probably decided. Every link names the capture or commit that
proves it, and your agent reads the same relations through MCP.

![Graph page: CLM-482 as a transit map, with lines for code, commits, tickets, conversations and apps, and a time bar across two days](docs/graph-map.png)

### Know whether it helps
Gizmo records whether the files your agent edited were in the pack it was given. **Context** shows
that hit rate per agent: evidence, not a feeling.

### Private by design
Everything stays in one SQLite file on your machine. Text is redacted before it's stored (keys,
tokens, card and social security numbers, your own patterns). No keystrokes, no stored
screenshots, no service connectors. A model is called only when you click, and admins can lock
settings with a policy file.

### Light enough to forget
About 20 MB in the background, two worker threads, no web engine, no model calls while capturing.
The window is a separate process that gives its memory back when you close it. CI measures the
footprint on every build.

## Works with your agent

Coding agents share one pattern: they run a hook command at session start, on each prompt and
after each edit, and they can call MCP tools. Gizmo plugs into exactly those points, with one hook
handler and one MCP server, so no agent is preferred.

| Agent | Context on each prompt (hooks) | Edits measured | MCP tools (optional) |
|---|---|---|---|
| **Claude Code** | yes, after `gizmo hook install` | yes | one command, [below](#do-i-need-to-set-up-mcp) |
| **GitHub Copilot** (VS Code agent mode, Copilot CLI) | yes, after `gizmo hook install` | yes | one config entry, [below](#do-i-need-to-set-up-mcp) |
| **Codex CLI** | yes, after `gizmo hook install` | yes | set up by `gizmo hook install` |
| Any other agent with hooks or MCP | yes, with [`gizmo agent-hook`](docs/guide.md#hooks-install-and-remove) | yes | `gizmo mcp` |

Install the hooks for yourself (every repo) or for one repo, and remove them the same way:

```powershell
gizmo hook install agents          # for you, in every repo
gizmo hook install agents --repo   # only the repo you're in
gizmo hook remove agents [--repo]  # take them out again
```

## Version history

### 0.1.2

- **Model usage and cost.** Settings → Model shows calls, tokens in and out, and the estimated
  cost for today, the last 7 days, the last 30 days and all time, plus the last 30 days by model.
  Costs are estimated at Claude API list prices; local and embedded models are free. For a
  Bedrock inference profile ARN, set `price_input_per_mtok` / `price_output_per_mtok` under
  `[llm]` to price it.
- **Docs.** The internals doc and Help describe the three Graph views and the why links.

### 0.1.1

- **Graph, drawn.** The Graph page has three views of the same relations: **Map** (a transit
  map, with replay over time), **Lineage** (Why → Work → subject → Code → Outcome) and **List**.
- **Why links.** Three new relations say why code changed: `implements` (a commit or a thread's
  commits and the ticket they name), `asked_for` (the prompt an agent was given before it edited
  a file) and `decided_in` (notes, emails, meetings and documents about the change's ticket or
  files in the three days before it; marked probable). Agents get them through `gizmo_related`.
- **Packs are scrubbed.** Context packs pass through the redactor before they leave Gizmo, so a
  secret in your source never reaches an agent.
- **Questions people ask** in the guide and in Help: sensitive data, whether MCP needs turning
  on, and how it works under the covers.

### 0.1.0

- First release.

All releases: [github.com/vosbek/gizmo/releases](https://github.com/vosbek/gizmo/releases).

## Quick start

### Requirements

Windows 10 or 11 with the WebView2 runtime (built into Windows 11 and installed with Edge). Nothing
else: no installer, no runtime, no admin rights.

### 1. Get Gizmo

Download `gizmo.exe` from the [latest release](https://github.com/vosbek/gizmo/releases/latest)
(or [build it yourself](docs/development.md#building-from-source)) and put it somewhere it can stay:

```powershell
mkdir $env:LOCALAPPDATA\Programs\Gizmo
move gizmo.exe $env:LOCALAPPDATA\Programs\Gizmo\
cd $env:LOCALAPPDATA\Programs\Gizmo
```

The exe isn't code-signed yet, so Windows SmartScreen asks the first time: **More info → Run anyway**.

### 2. Try it on sample data

```powershell
.\gizmo.exe --demo --open
```

A separate database with two fictional days and capture turned off. Click through the pages; on
**Graph**, search `CLM-482`.

### 3. Run it for real

```powershell
.\gizmo.exe --open                # starts in the tray and opens the window
.\gizmo.exe --install-autostart   # start at sign-in
```

Gizmo lives in the tray. `Ctrl+Alt+Space` opens it from anywhere; `Ctrl+Alt+K` saves the clipboard
as a pinned note. The first-run notice says exactly what is captured.

### 4. Connect your agents

On the **Context** page, click **Install hooks everywhere**, or:

```powershell
.\gizmo.exe hook install all      # agents for you, plus commit hooks in every repo Gizmo knows
```

That's all your agent needs: use Claude Code, Copilot or Codex as usual and each prompt carries
its context pack. MCP tools are optional; see [Do I need to set up MCP?](#do-i-need-to-set-up-mcp).

### 5. Connect a model (optional)

Workbench actions, Ask and **Brief me** use a model. Open **Settings** (the gear, or `Ctrl+,`) →
**Model**: paste a Claude API key (kept in Windows Credential Manager), or sign in with AWS SSO for
Amazon Bedrock. Capture, the timeline, graph, search and agent context all work without one.
**Usage and cost**, under the same section, shows calls, tokens and the estimated spend for today,
the last 7 and 30 days, and all time.

**Upgrade:** quit from the tray, replace `gizmo.exe`, start it again. Your data and settings stay.
**Uninstall:** `gizmo hook remove all`, turn off *Start at sign-in* in Settings (and *Delete my
data* if you want), quit, delete the exe.

## Questions people ask

### What about sensitive data?

Gizmo is built for a work machine, so the defaults are conservative.

**What it never captures:** keystrokes, screenshots (on-screen text is read on-device and the
image is discarded), password managers, credential prompts, the lock screen, private browser
windows, and clipboard copies an app marks private. Add your own apps and window titles to the
exclusion list in Settings.

**What it does with what it keeps:** everything is redacted before it's stored: API keys, GitHub
and Slack tokens, AWS keys, JWTs, `password=` and `token=` pairs, card and social security numbers,
plus any patterns you or your admin add (policy or claim numbers, say). It lives in one SQLite file
in your user profile. Retention defaults to 90 days, and **Delete my data** in Settings removes
everything at once.

**What leaves your machine, and only these:**

| What | Where it goes | When |
|---|---|---|
| A context pack: code from the repo, plus matching notes, clips, commits and earlier prompts, redacted again on the way out | Your coding agent, and so its model provider (Anthropic, GitHub, OpenAI), as part of the prompt you're sending anyway | Each prompt, once hooks are installed |
| What a Workbench, Ask or Brief me action needs | The model you set up: the Claude API, Amazon Bedrock in your own AWS account, or a local model | Only when you click |
| A branch's thread handover: agent prompts, files edited, commits | Your repo's own git remote | When you push, if team sharing is on |

Window titles, on-screen text and browsing never go into a pack or a handover. There is no
telemetry and no Gizmo service. The local API answers only on `127.0.0.1` and refuses requests
from web pages. Admins can turn off on-screen text and team sharing, and cap retention, with a
[policy file](docs/guide.md#privacy-and-governance) that users can't override.

### Do I need to set up MCP?

No. The main feature, context on every prompt, comes through **hooks**, not MCP: once
`gizmo hook install agents` has run, your agent gets the pack automatically, with nothing to
enable inside the agent.

MCP is an optional extra. It lets the agent *ask* Gizmo things mid-task: search your history, see
what a ticket is related to, or log a decision (`gizmo_context`, `gizmo_search`, `gizmo_related`,
`gizmo_recent_context`, `gizmo_save_note`). Codex gets it from `gizmo hook install`; the others
take one step:

| Agent | Turn on Gizmo's MCP tools |
|---|---|
| Claude Code | `claude mcp add --scope user gizmo -- "%LOCALAPPDATA%\Programs\Gizmo\gizmo.exe" mcp` |
| Copilot in VS Code | Add to `.vscode/mcp.json` (one repo) or your user MCP settings: `{"servers": {"gizmo": {"type": "stdio", "command": "C:\\path\\to\\gizmo.exe", "args": ["mcp"]}}}` |
| Copilot CLI | `/mcp add`, command `gizmo.exe`, argument `mcp` |
| Codex CLI | nothing to do: `gizmo hook install` adds it to `~/.codex/config.toml` |

### Does it slow my agent down, or break it if Gizmo isn't running?

No. A hook gives up after 10 seconds and prints nothing if Gizmo isn't running, so the agent
carries on exactly as it would without Gizmo. Building a pack takes milliseconds; it's a local
SQLite query, not a model call.

### How does it work under the covers?

- **Capture.** Every 1.5 seconds the background process reads the window in front, the clipboard
  and the idle timer. When a window takes focus it can read the text in it with Windows' built-in
  OCR, in a separate short-lived process. Each capture is redacted, then run through a
  deterministic extractor (no model) that pulls out tickets, repos, files, errors, people,
  meetings and documents.
- **Store.** One SQLite file: captures, the entities found in them, threads, commits, agent
  sessions and full-text search. Relations such as *discussed in* or *touches* are queries over those
  facts, each returning the capture that proves it, rather than stored edges.
- **Code index.** Repos you work in are found automatically and parsed with tree-sitter (Java, C#,
  TypeScript, JavaScript, Python, Go, Rust) into classes, methods and call sites, with git history
  mined for files that change together. Code isn't copied into the database; it's read from disk
  when a pack needs it.
- **Ranking.** For a prompt, candidates score on what the prompt names, stack traces in your recent
  history, matching notes and commits, what you've had open lately, git co-change and calls. The
  pack fills a token budget (1,800 by default) and says why each item is there.
- **Delivery.** The agent's hook runs `gizmo agent-hook`, which asks the background process for a
  pack over `127.0.0.1` and prints it in the shape that agent reads. After an edit, the hook
  records whether the edited file was in the pack.

The diagrams below show the same thing; [How Gizmo works](docs/how-it-works.md) has the detail.

## How it works

```mermaid
%%{init: {"theme": "base", "themeVariables": {"primaryColor": "#e8eff9", "primaryBorderColor": "#1c57a5", "primaryTextColor": "#15191f", "lineColor": "#5a6370", "secondaryColor": "#f3f5f8", "tertiaryColor": "#ffffff", "clusterBkg": "#f3f5f8", "clusterBorder": "#d8dde4"}}}%%
flowchart TB
  day["Your workday<br/>windows in front and the text in them,<br/>what you copy, notes you stash,<br/>commits, agent prompts and edits"]
  subgraph gz["Gizmo, on your machine"]
    R["Redact"] --> S[("One SQLite file")]
    S --> WG["Work graph<br/>threads, tickets, files, people"]
    S --> CI["Code index<br/>symbols, calls, co-change"]
  end
  subgraph out["What you get"]
    UI["You: Today, Threads,<br/>Ask, Graph, Search"]
    PK["Context pack for your agent<br/>ranked, budgeted, with reasons"]
    HR["Hit rate: was the edited<br/>file in the pack?"]
  end
  day --> gz
  WG --> UI
  WG --> PK
  CI --> PK
  PK -- "agent edits" --> HR
```

One `gizmo.exe` plays every role. The background process lives in the tray, captures, and answers
on a local address that only your machine can reach. The window, your agent's hook, the MCP
server and the git hooks are short-lived copies of the same exe that talk to it there.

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

What happens on one prompt:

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

More in [How Gizmo works](docs/how-it-works.md): the work graph, threads, team handovers and the
context engine.

## Documentation

| | |
|---|---|
| [User guide](docs/guide.md) | Pages, Settings, hooks per user or repo, MCP tools, models (Claude API, Bedrock SSO, local), privacy and admin policy, the command line |
| [How Gizmo works](docs/how-it-works.md) | The work graph, threads, team threads over git, the context engine, staying light |
| [Developing Gizmo](docs/development.md) | Building, the Effect UI front end, generated art, tests |
| In the app | **Help** (`?` or F1) has a walkthrough and FAQ |

## Roadmap

- **Exact cross-references** with SCIP indexes where a repo can produce one.
- **A ranking that learns** from the hit-rate data: weight the signals that predicted real edits.
- **Team context**: a shared code index as one more source.
- **Weekly retro**: seven days of focus and trends per repo.
- **Better sources**: the browser's address via UI Automation, from the screen and never a service API.
- **Nudges**: a heads-up after 30 context switches in an hour, or when today's commit touches yesterday's open error.

## Contributing

Issues and pull requests are welcome. See [Developing Gizmo](docs/development.md);
`node scripts/verify.mjs` runs the same checks as CI.

## License

[MIT](LICENSE)
