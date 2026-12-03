# Gizmo user guide

Everything about using Gizmo day to day. New here? Start with the [quick start](../README.md#quick-start).

- [Pages](#pages)
- [Settings](#settings)
- [Connecting agents: hooks](#hooks-install-and-remove)
- [MCP tools](#mcp-tools)
- [Models](#models)
- [Privacy and governance](#privacy-and-governance)
- [Command line](#command-line)

## Pages

| Page | What it does |
|---|---|
| **Today** | Greets you with *where you left off*: your last working day's top threads, its final moves, and a **Brief me** button that writes "where you were, open loops, first three things to do". Below that: today's focus line (active time, app switches per hour, time in Teams/Outlook, longest deep-work run and where), a ribbon of the day colored by building / meetings / everything else, minutes per app, **Write my standup**, and the timeline. |
| **Threads** | Work grouped by ticket and branch, tagged into workstreams, with handovers from teammates on the same branch. |
| **Workbench** | Paste anything. Save it as a note, or run Explain / Review / Write tests / Diagnose / Refactor / Summarize / Commit message / Jira story. It recognizes stack traces, diffs and code and suggests the action (`Ctrl+Enter` runs it). Actions get what you had open in the last 30 minutes as context. It offers your latest clipboard capture with one click. Saved notes can be enriched with AI-extracted topics, people, systems and decisions. |
| **Ask** | Questions over your own history, answered from what was captured, with citations you can open. |
| **Context** | The context engine: indexed repos, a "Build a pack" box that shows exactly what an agent would receive for a task, recent packs, and **Is it helping?**: packs served, and what share of the files agents edited were in a pack first, per agent. |
| **Graph** | **Map** (the default) draws the subject as a transit map: it is the interchange, and each family of relations (Code, Commit, Agent, Ticket, Conversation, Incident, Desk) is a line, with second-hop stops further out. Stops on two lines are interchanges; dashed track is a probable link. Hover a station for its departure board (every relation with its evidence), click one to make it the subject, and drag the time bar or press **Replay** to watch the network build in the order the work happened. **Lineage** lays the same relations out as five columns, Why (tickets, pages, notes) → Work (sessions, conversations, apps) → the subject → Code (repos, files, symbols) → Outcome (commits, follow-on threads), with the commits your files led to. Why links draw darker: the ticket a commit implements, the prompt that asked an agent for a file, and the notes and conversations where a commit was probably decided (dashed); filter by kind, open the inspector, or copy the subject and its evidence as context for an agent. **List** is the full inspector. Pick a subject (a thread, ticket, file, document, design, conversation, person, commit) from the find box and read what it is related to, grouped by relation, with counts, dates and the captures that prove each line. Click a row to move to that subject; click `#123` to open the capture. A thread also shows its history as a timeline. Opens on your most recent thread. |
| **Search** | Full text over every capture, plus matching graph nodes. `#123` opens one capture. |
| **Help** | How to use Gizmo, what it captures and shares, and a FAQ. Also `?` or F1. |
| **Settings** | The model and signing in to it, capture, privacy, hotkeys, code, team, appearance and accessibility. Also the gear, or `Ctrl+,`. |

Everything links: a chip on Today or Search and **Relations** on a thread open the Graph, a subject asks a question,
a citation opens the capture, and **Open** on any row drops it into the Workbench.
Pages keep their state when you switch tabs (`Alt+1`…`Alt+9`).

![Graph, Map view: CLM-482 as a transit map](graph-map.png)

![Graph, List view: the same subject as a list of relations with evidence](graph.png)

## Settings

![Settings](settings.png)

Everything a user changes is on the Settings page: **Model**, **Capture**, **Privacy**, **Hotkeys**,
**Code**, **Team**, **Appearance and accessibility**, **This install** (version, folders, log folder,
start at sign-in) and **Delete my data**. Save writes the user's `config.toml`, keeping comments and
keys the page doesn't show.

- Fields marked **Applies after restart** (port, hotkeys, capture, privacy, code) take effect when
  Gizmo restarts; a **Restart Gizmo** button appears once one is saved.
- Fields the admin policy sets are locked and say **Set by your administrator**.
- **Model → Usage and cost**: model calls, tokens in and out, and an estimated cost for today, the
  last 7 days, the last 30 days and all time, plus the last 30 days by model. Gizmo records the tokens
  each call reports and prices them at Claude API list prices; local and embedded models cost
  nothing. A model with no known price (a Bedrock application inference profile ARN) is counted but
  marked `*` until you set `price_input_per_mtok` / `price_output_per_mtok` under `[llm]`.
- **Appearance and accessibility**: text size 90–150 %, reduce motion (follow Windows, on, off),
  stronger contrast, density, underline links, and which pages show in the rail (Settings and
  Help always show). The theme is always light.

## Hooks: install and remove

```mermaid
%%{init: {"theme": "base", "themeVariables": {"primaryColor": "#e8eff9", "primaryBorderColor": "#1c57a5", "primaryTextColor": "#15191f", "lineColor": "#5a6370", "secondaryColor": "#f3f5f8", "tertiaryColor": "#ffffff", "clusterBkg": "#f3f5f8", "clusterBorder": "#d8dde4"}}}%%
flowchart LR
  U["gizmo hook install<br/>agents"] --> UF["Your user settings<br/>~/.claude, ~/.codex, ~/.copilot"] --> ALL["Every repo you open"]
  RP["gizmo hook install<br/>agents --repo"] --> RF["Files in this repo<br/>.claude, .codex, .github/hooks"] --> ONE["Only this repo"]
```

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

## MCP tools

You don't need MCP for context on every prompt: the hooks deliver that. MCP adds tools the agent
can call when it wants more. Codex gets the server from `gizmo hook install`. For Claude Code run
`claude mcp add --scope user gizmo -- "C:\path\to\gizmo.exe" mcp`; for Copilot in VS Code add
`{"servers": {"gizmo": {"type": "stdio", "command": "C:\\path\\to\\gizmo.exe", "args": ["mcp"]}}}` to
`.vscode/mcp.json` or your user MCP settings; in Copilot CLI use `/mcp add`.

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
price_input_per_mtok = 0.0         # optional: $ per million tokens for Usage and cost, when the
price_output_per_mtok = 0.0        # model has no list price (e.g. an inference profile ARN)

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

## Privacy and governance

Conservative defaults, because Gizmo runs on a work machine all day:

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

## Command line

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
