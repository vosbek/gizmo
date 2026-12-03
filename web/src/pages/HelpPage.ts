// Help: how to use Gizmo, what it captures and shares, and a FAQ. This install's details and
// deleting your data are on Settings.
import { ErrorNote } from "#components/Views"
import { GetAbout } from "#queries/Gizmo"
import { Component, UiSchema } from "@effect/ui"
import { Html } from "@effect/ui/html"
import { Schema } from "effect"
import { AsyncResult } from "effect/reactivity"

export const HelpPageMessage = UiSchema.TaggedEnum({
  ClickedSettings: {}
})

export const HelpPageEvents = UiSchema.TaggedEnum({
  RequestedSettings: {}
})

const STEPS: ReadonlyArray<readonly [string, string]> = [
  ["Leave it running.", "Gizmo lives in the tray. It notes the window in front, what you copy and, when it's on, the text on screen, then forgets the rest. Pause it any time with the switch at the top right."],
  ["Connect your coding agents.", "Any agent with hooks works: Claude Code, Copilot and Codex all get the same context, so you can switch between them. On Context, click Install hooks everywhere, or run gizmo hook install agents for your user, or add --repo for one repo only. gizmo hook remove agents (with --repo for a repo) takes them out."],
  ["Look back.", "Today shows where the day went. Threads groups work by ticket and branch; tag threads into workstreams. Search finds anything you captured, and Ask answers questions about it."],
  ["Work on something.", "Paste a stack trace, a diff or a ticket into Workbench and pick an action. That's the only time a model is called, and only with what you chose."],
  ["Hand over.", "When you push a branch, its thread (prompts, files touched, commits) is shared with teammates through the repo, and their agents see it on the same branch."]
]

const PAGES: ReadonlyArray<readonly [string, string, string]> = [
  ["Today", "Alt 1", "Your day as a timeline, with focus time and where to pick up."],
  ["Threads", "Alt 2", "Work grouped by ticket and branch, tagged into workstreams, with notes from your team."],
  ["Workbench", "Alt 3", "Paste something and run an action on it: explain, summarize, draft a reply."],
  ["Ask", "Alt 4", "Questions about what you've done, answered from your captures with sources."],
  ["Context", "Alt 5", "The code index, the hooks, and what your agents received and whether it helped."],
  ["Graph", "Alt 6", "Pick a thread, ticket, file, document or person and see what it is related to, with the captures that prove it. Map draws it as a transit map, Lineage as Why → Work → subject → Code → Outcome, List as rows."],
  ["Search", "Alt 7", "Full-text search over everything captured."],
  ["Settings", "Alt 9", "The model and signing in to it, capture, privacy, hotkeys, appearance and accessibility."]
]

const FAQ: ReadonlyArray<readonly [string, string]> = [
  ["Does anything leave my machine?", "Captures stay on this computer, in a local database. Three things can leave, all redacted. With hooks installed, each prompt to your coding agent carries a context pack (code from the repo plus matching notes, clips, commits and earlier prompts), which goes to that agent's model provider along with your prompt. A model you set up is called only when you click an action in Workbench, Ask or Brief me. And a branch's thread handover (agent prompts, files touched, commits) is pushed to the repo's own git remote when you push. Window titles, screen text and browsing never leave. There is no telemetry."],
  ["Do I need to set up MCP?", "No. Context on every prompt comes through the hooks, with nothing to enable inside your agent. MCP is an optional extra that lets the agent ask Gizmo things mid-task. Codex gets it from gizmo hook install. For Claude Code run claude mcp add --scope user gizmo -- \"<path to gizmo.exe>\" mcp. For Copilot, add a stdio server with the command gizmo.exe and the argument mcp to your MCP settings, or use /mcp add in Copilot CLI."],
  ["What does it redact?", "Everything is redacted before it's stored: card numbers, US social security numbers, cloud keys, tokens and password-style key=value pairs, plus any patterns you add in Settings, under Privacy. Password managers, private browsing windows and windows with 'password' in the title are never captured at all."],
  ["How does the graph work?", "Gizmo reads window titles, on-screen text, what you copy, your commits and what your agents do, and picks out tickets, files, repos, documents, designs, conversations, meetings and people. It doesn't connect to Teams, Outlook, Figma or Jira; it only sees your screen. The Graph page shows one subject at a time and what it is related to (worked on, discussed in, part of a thread, changed by a commit and so on), and why things changed: the ticket a commit implements, the prompt an agent was given before it edited a file, and the note or email where a change was probably decided. Every line lists the captures behind it, and clicking one opens it in Search. Lines marked probable or name-based are inferred."],
  ["How do I stop it capturing for a while?", "Flip the switch at the top right to Paused, or use Pause in the tray menu. Nothing is recorded until you turn it back on."],
  ["How long is my data kept?", "Unpinned captures older than the retention period (90 days unless you or your administrator changed it) are deleted every few hours. Pinned items stay. You can delete everything from Settings."],
  ["How do I turn off screen text (OCR)?", "In Settings, under Capture, turn off Read the text on screen, save, and restart Gizmo. OCR runs on-device with Windows OCR, in a short-lived process, and the screenshot is never stored."],
  ["How do I stop sharing threads with my team?", "In Settings, under Team, turn off sharing and save. Teammates' handovers stay readable. To take Gizmo out of a repo entirely, use Remove all hooks on Context."],
  ["Which coding agents work with Gizmo?", "Any agent that runs hooks. Claude Code, GitHub Copilot (VS Code agent mode and the CLI) and Codex CLI all run a command when a session starts, on each prompt and after an edit, and Gizmo answers all three the same way, so you can switch agents mid-task and keep the history. Agents that only speak MCP can use gizmo mcp for context on demand."],
  ["Should hooks go in my user settings or in one repo?", "User settings (gizmo hook install agents) make them run in every repo you open; most people want this. One repo (gizmo hook install agents --repo, run anywhere inside it) writes them into files in that repo, for when you only want Gizmo there. Use one or the other per agent, not both, or the hook runs twice. Repo files name gizmo.exe by its full path, so commit them only if your team installs Gizmo at the same place."],
  ["How do I remove hooks for one agent or one repo?", "gizmo hook remove agents takes them out of your user settings; add --repo to take them out of the repo you're in. Put claude, codex or copilot in place of agents for just one. gizmo hook remove git takes the commit and push hooks out of a repo, and gizmo hook remove all takes out everything. Only Gizmo's entries are removed; your other hooks stay."],
  ["My agent isn't getting context.", "Check Context: the Hooks line should say your agent is connected and the repo should be in the index. Gizmo must be running; if it isn't, hooks do nothing and your agent works as usual."],
  ["How do I connect a model?", "Open Settings (the gear beside ?, or Ctrl+,) and go to Model. For Claude, choose Claude API, paste your API key and click Save key; it's kept in Windows Credential Manager. For Bedrock, choose Amazon Bedrock, paste your inference profile ARN, click Sign in with AWS, enter your company's access portal URL and region, approve the code in your browser, pick an account and role, and save. Click Test connection to check. When your AWS sign-in ends, click Sign in again."],
  ["The model says none.", "Gizmo has no model to call. In Settings, under Model, choose a provider: paste a Claude API key, or sign in with AWS for Bedrock. Test connection checks it. Capture, search and hooks work without a model."],
  ["Is it slowing my machine down?", "The background process uses about 20 MB and almost no CPU. The window uses more while it's open and gives it all back when you close it."],
  ["Something's wrong. What do I send?", "Click Open log folder in Settings, under This install, and attach gizmo.log, along with the version shown there. The log holds errors and file paths, not what you captured."],
  ["How do I uninstall?", "Remove all hooks on Context (or run gizmo hook remove all, plus gizmo hook remove agents --repo in any repo where you installed them there), turn off Start at sign-in in Settings, optionally delete your data there, quit from the tray, then delete gizmo.exe and the config and data folders Settings lists under This install."]
]

const days = (n: number) => (n === 0 ? "kept until you delete it" : `kept ${n} days`)

export const HelpPage = Html.component({
  name: "HelpPage",
  model: Schema.Struct({}),
  message: HelpPageMessage,
  events: HelpPageEvents,
  queries: { about: { query: GetAbout, args: () => ({}) } }
}).make({
  init: () => ({}),
  update: {
    ClickedSettings: ($) => $.emit(HelpPageEvents.RequestedSettings())
  },
  view: (h) => {
    const about = h.queries.about
    const a = AsyncResult.isSuccess(about) ? about.value : null
    return h.section.class("page help").children(
      h.header.class("page-head").children(
        h.h1("Help"),
        h.p.class("lede").children(
          "Gizmo keeps a private record of your working day on this computer and hands the useful parts to you and your coding agents when you need them."
        )
      ),
      h.section.class("block").children(
        h.div.class("block-head").children(h.h2("Getting started")),
        h.ol.class("steps").children(
          STEPS.map(([title, body], i) => h.li.key(String(i)).children(h.strong(title), " ", body))
        )
      ),

      h.section.class("block").children(
        h.div.class("block-head").children(h.h2("Pages")),
        h.table.class("events compact").children(
          h.tbody.children(
            PAGES.map(([name, key, what]) =>
              h.tr.key(name).children(
                h.td.class("main-cell").children(name),
                h.td.children(h.kbd(key)),
                h.td.class("muted").children(what)
              )
            )
          )
        ),
        h.p.class("small muted hintline").children(
          h.kbd("Ctrl"), "+", h.kbd("Alt"), "+", h.kbd("Space"), " opens Gizmo from anywhere. ",
          h.kbd("Ctrl"), "+", h.kbd("Alt"), "+", h.kbd("K"), " stashes what's on the clipboard. ",
          h.kbd("F1"), " opens this page."
        )
      ),

      h.section.class("block").children(
        h.div.class("block-head").children(h.h2("What's captured, what's shared")),
        a === null
          ? AsyncResult.isFailure(about) && ErrorNote(h, "Can't reach Gizmo. Is gizmo.exe running?")
          : h.ul.class("facts").children(
            h.li.children(h.strong("Captured, on this computer only: "), "the app and window title in front, how long you were there, what you copy",
              a.info.ocr ? ", and the text on screen (read on-device, screenshot never kept)." : ". Screen text is off."),
            h.li.children(h.strong("Shared with your team: "),
              a.info.team_share
                ? "when you push a branch, its thread handover (agent prompts, files touched, commits) goes to that repo's remote. Nothing else."
                : "nothing. Thread sharing is off."),
            h.li.children(h.strong("Sent to a model: "), `only what you send from Workbench or Ask (model: ${a.model}).`),
            h.li.children(h.strong("Kept: "), `captures are ${days(a.info.retention_days)}; pinned items stay.`),
            (!a.info.policy.allow_ocr || !a.info.policy.allow_team_share || a.info.policy.max_retention_days > 0) &&
              h.li.class("muted").children(`Some of this is set by your administrator in ${a.info.policy_file}.`)
          )
      ),

      h.section.class("block").children(
        h.div.class("block-head").children(h.h2("Questions")),
        h.div.class("faq").children(
          FAQ.map(([q, ans], i) => h.details.key(String(i)).children(h.summary.children(q), h.p.children(ans)))
        )
      ),

      h.section.class("block").children(
        h.div.class("block-head").children(h.h2("Settings")),
        h.p.children(
          "Choose the model, what's captured and for how long, hotkeys, and how this window looks in ",
          h.button.class("link").attr("type", "button").on("click", HelpPageMessage.ClickedSettings()).children("Settings"),
          " (",
          h.kbd("Ctrl"),
          "+",
          h.kbd(","),
          "). That's also where you'll find this install's details, the log folder, and Delete my data."
        )
      )
    )
  }
}).pipe(Component.provide([GetAbout.layer]))
