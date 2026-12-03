// Help: how to use Gizmo, what it captures and shares, a FAQ, and this install's
// details (version, where files live, start at login, the log, deleting your data).
import { AboutTag, ApiError, EventsTag, postJson } from "#domain/Api"
import { ErrorNote } from "#components/Views"
import { GetAbout } from "#queries/Gizmo"
import { Command, Component, UiSchema } from "@effect/ui"
import { Button } from "@effect/ui-kit"
import { Html } from "@effect/ui/html"
import { Effect, Schema } from "effect"
import { AsyncResult } from "effect/reactivity"

export const HelpPageMessage = UiSchema.TaggedEnum({
  ClickedAutostart: { on: Schema.Boolean },
  ClickedOpenLogs: {},
  UpdatedConfirm: { value: Schema.String },
  SubmittedDelete: {},
  SucceededChange: { note: Schema.String },
  FailedChange: { reason: Schema.String }
})

export class ChangeInstall extends Command.Service<ChangeInstall>()("gizmo/ChangeInstall", {
  args: {
    op: Schema.Literals(["autostart-on", "autostart-off", "open-logs", "delete-data"]),
    confirm: Schema.String
  },
  success: HelpPageMessage,
  mode: "switch",
  invalidates: ({ op }) => (op === "delete-data" ? [EventsTag, AboutTag] : [AboutTag])
}) {
  static readonly layer = this.toLayer(({ op, confirm }) => {
    const call =
      op === "open-logs"
        ? postJson("/api/logs/open").pipe(Effect.as("Opened the log folder."))
        : op === "delete-data"
        ? postJson("/api/data/delete", { confirm }).pipe(Effect.as("Everything Gizmo captured is deleted."))
        : postJson("/api/autostart", { on: op === "autostart-on" }).pipe(
          Effect.as(op === "autostart-on" ? "Gizmo will start when you sign in." : "Gizmo won't start at sign-in.")
        )
    return call.pipe(
      Effect.match({
        onSuccess: (note) => HelpPageMessage.SucceededChange({ note }),
        onFailure: (e: ApiError) => HelpPageMessage.FailedChange({ reason: e.message })
      })
    )
  })
}

const STEPS: ReadonlyArray<readonly [string, string]> = [
  ["Leave it running.", "Gizmo lives in the tray. It notes the window in front, what you copy and, when it's on, the text on screen, then forgets the rest. Pause it any time with the switch at the top right."],
  ["Connect your coding agents.", "On Context, click Install hooks everywhere. Claude Code, Codex and Copilot then get the code and history that matter for each prompt, and every repo you work in gets commit and push hooks."],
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
  ["Graph", "Alt 6", "Pick a thread, ticket, file, document or person and see what it is related to, with the captures that prove it."],
  ["Search", "Alt 7", "Full-text search over everything captured."]
]

const FAQ: ReadonlyArray<readonly [string, string]> = [
  ["Does anything leave my machine?", "Captures stay on this computer, in a local database. A model is called only when you click an action in Workbench or Ask, and only with what that action needs. The one thing shared is a branch's thread handover (your agent prompts, files touched, commits), pushed to the repo's own git remote when you push. Window titles, screen text, clipboard and browsing are never shared."],
  ["What does it redact?", "Everything is redacted before it's stored: card numbers, US social security numbers, cloud keys, tokens and password-style key=value pairs, plus any patterns you add under [privacy] redact_patterns in config.toml. Password managers, private browsing windows and windows with 'password' in the title are never captured at all."],
  ["How does the graph work?", "Gizmo reads window titles, on-screen text, what you copy, your commits and what your agents do, and picks out tickets, files, repos, documents, designs, conversations, meetings and people. It doesn't connect to Teams, Outlook, Figma or Jira; it only sees your screen. The Graph page shows one subject at a time and what it is related to (worked on, discussed in, part of a thread, changed by a commit and so on). Every line lists the captures behind it, and clicking one opens it in Search. Lines marked probable or name-based are inferred."],
  ["How do I stop it capturing for a while?", "Flip the switch at the top right to Paused, or use Pause in the tray menu. Nothing is recorded until you turn it back on."],
  ["How long is my data kept?", "Unpinned captures older than the retention period (90 days unless you or your administrator changed it) are deleted every few hours. Pinned items stay. You can delete everything below."],
  ["How do I turn off screen text (OCR)?", "Set ocr = false under [capture] in config.toml and restart Gizmo. OCR runs on-device with Windows OCR, in a short-lived process, and the screenshot is never stored."],
  ["How do I stop sharing threads with my team?", "Set share = false under [team] in config.toml and restart Gizmo. Teammates' handovers stay readable. To take Gizmo out of a repo entirely, use Remove all hooks on Context."],
  ["My agent isn't getting context.", "Check Context: the Hooks line should say your agent is connected and the repo should be in the index. Gizmo must be running; if it isn't, hooks do nothing and your agent works as usual."],
  ["The model says none.", "Gizmo didn't find model credentials. Set ANTHROPIC_API_KEY in your user environment (or configure Bedrock in config.toml) and restart Gizmo. Capture, search and hooks work without a model."],
  ["Is it slowing my machine down?", "The background process uses about 20 MB and almost no CPU. The window uses more while it's open and gives it all back when you close it."],
  ["Something's wrong. What do I send?", "Click Open log folder below and attach gizmo.log, along with the version shown here. The log holds errors and file paths, not what you captured."],
  ["How do I uninstall?", "Remove all hooks on Context, turn off Start at sign-in below, optionally delete your data, quit from the tray, then delete gizmo.exe and the config and data folders listed below."]
]

const days = (n: number) => (n === 0 ? "kept until you delete it" : `kept ${n} days`)

export const HelpPage = Html.component({
  name: "HelpPage",
  model: Schema.Struct({
    confirm: Schema.String,
    note: Schema.NullOr(Schema.String),
    error: Schema.NullOr(Schema.String)
  }),
  message: HelpPageMessage,
  queries: { about: { query: GetAbout, args: () => ({}) } }
}).make({
  init: () => ({ confirm: "", note: null, error: null }),
  update: {
    ClickedAutostart: ($, { on }) =>
      $.evolve({ note: null, error: null }).run(ChangeInstall.make({ op: on ? "autostart-on" : "autostart-off", confirm: "" })),
    ClickedOpenLogs: ($) => $.evolve({ note: null, error: null }).run(ChangeInstall.make({ op: "open-logs", confirm: "" })),
    UpdatedConfirm: ($, { value }) => $.evolve({ confirm: value }),
    SubmittedDelete: ($) =>
      $.model.confirm.trim().toLowerCase() !== "delete"
        ? $.model
        : $.evolve({ note: null, error: null }).run(ChangeInstall.make({ op: "delete-data", confirm: $.model.confirm })),
    SucceededChange: ($, { note }) => $.evolve({ note, error: null, confirm: "" }),
    FailedChange: ($, { reason }) => $.evolve({ error: reason })
  },
  view: (h, model) => {
    const about = h.queries.about
    const busy = h.isRunning(ChangeInstall)
    const a = AsyncResult.isSuccess(about) ? about.value : null
    const armed = model.confirm.trim().toLowerCase() === "delete"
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
        h.div.class("block-head").children(
          h.h2("This install"),
          a !== null && h.span.class("mono muted").children(`Gizmo ${a.info.version}${a.info.commit ? ` · ${a.info.commit}` : ""}${a.info.demo ? " · demo" : ""}`)
        ),
        a !== null && h.div.children(
          h.div.class("toolbar").children(
            Button(h, { onPress: HelpPageMessage.ClickedAutostart({ on: !a.autostart }), props: { disabled: busy } })
              .class("btn")
              .children(a.autostart ? "Don't start at sign-in" : "Start at sign-in"),
            Button(h, { onPress: HelpPageMessage.ClickedOpenLogs(), props: { disabled: busy } })
              .class("btn")
              .children("Open log folder")
          ),
          h.p.class("small muted").children(a.autostart ? "Gizmo starts when you sign in to Windows." : "Gizmo doesn't start on its own; run gizmo.exe to start it."),
          h.table.class("events compact paths").children(
            h.tbody.children(
              ([["Settings", a.info.config_file], ["Data", a.info.db_file], ["Logs", a.info.log_dir]] as const).map(([k, v]) =>
                h.tr.key(k).children(h.td.class("muted").children(k), h.td.class("mono").children(v))
              )
            )
          )
        )
      ),

      h.section.class("block").children(
        h.div.class("block-head").children(h.h2("Delete my data")),
        h.p.class("small muted").children(
          "Deletes every capture, the graph, threads and agent logs from this computer. It can't be undone. Your settings, hooks and code index stay. Handovers already pushed to a repo stay in that repo."
        ),
        h.form.class("ask").on("submit", HelpPageMessage.SubmittedDelete()).children(
          h.input
            .attrs({ type: "text", "aria-label": "Type delete to confirm", placeholder: "Type delete to confirm", autocomplete: "off" })
            .value(model.confirm)
            .on("input", ({ value }) => HelpPageMessage.UpdatedConfirm({ value })),
          Button(h, { props: { type: "submit", disabled: !armed || busy } }).class("btn").children("Delete everything")
        )
      ),

      model.note !== null && h.p.class("small").attr("role", "status").children(model.note),
      model.error !== null && ErrorNote(h, model.error)
    )
  }
}).pipe(Component.provide([GetAbout.layer, ChangeInstall.layer]))
