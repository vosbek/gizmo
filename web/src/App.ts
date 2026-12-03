// Root: header with live status and the capture switch, a tab rail, and the
// five pages. Pages are kept alive so a half-written paste or a settled graph
// survives switching tabs. A page opened *with* something (a clip, a node, a
// question) is re-keyed so it starts fresh with that seed.
import { AboutTag, ApiError, UiSettings, postJson } from "#domain/Api"
import { ALWAYS_SHOWN, TABS } from "#domain/Tabs"
import { GetAbout, GetSettings, GetStatus } from "#queries/Gizmo"
import { Command, Component, Head, UiSchema } from "@effect/ui"
import { Switch, Tabs } from "@effect/ui-kit"
import { Html, HtmlSubscription } from "@effect/ui/html"
import { Effect, Schema } from "effect"
import { AsyncResult } from "effect/reactivity"
import { AskPage } from "./pages/AskPage.ts"
import { ContextPage } from "./pages/ContextPage.ts"
import { GraphPage } from "./pages/GraphPage.ts"
import { HelpPage } from "./pages/HelpPage.ts"
import { SearchPage } from "./pages/SearchPage.ts"
import { SettingsPage } from "./pages/SettingsPage.ts"
import { ThreadsPage } from "./pages/ThreadsPage.ts"
import { TodayPage } from "./pages/TodayPage.ts"
import { WorkbenchPage } from "./pages/WorkbenchPage.ts"


// The page survives a reload (the window reloads when Gizmo restarts): it's kept in the URL hash.
const initialTab = (): string => {
  const hash = typeof location === "undefined" ? "" : location.hash.replace(/^#/, "")
  return TABS.some((t) => t.value === hash) ? hash : "today"
}

const Seed = Schema.Struct({ n: Schema.Number, text: Schema.String })
// What the Graph page opens on: a node, a thread, or (both null) the most recent thread.
const SubjectSeed = Schema.Struct({
  n: Schema.Number,
  node: Schema.NullOr(Schema.Number),
  thread: Schema.NullOr(Schema.Number)
})

export const AppMessage = UiSchema.TaggedEnum({
  SelectedTab: { value: Schema.String },
  PressedShortcut: { tab: Schema.String },
  ToggledCapture: { checked: Schema.Boolean },
  CompletedSetPaused: {},
  FailedSetPaused: { reason: Schema.String },
  RequestedWorkbenchPage: { text: Schema.String },
  RequestedGraphPage: { node: Schema.NullOr(Schema.Number), thread: Schema.NullOr(Schema.Number) },
  RequestedAskPage: { question: Schema.String },
  RequestedSearchPage: { q: Schema.String },
  ClickedHelp: {},
  ClickedSettings: {},
  RequestedSettingsPage: {},
  PreviewedAppearanceSettings: { ui: UiSettings },
  ClickedDismissNotice: {},
  SucceededAckNotice: {}
})

const RememberTab = Command.make(
  "RememberTab",
  { args: { tab: Schema.String } },
  ({ tab }) => Effect.sync(() => history.replaceState(null, "", `#${tab}`))
)

export class AckNotice extends Command.Service<AckNotice>()("gizmo/AckNotice", {
  success: AppMessage,
  invalidates: () => [AboutTag]
}) {
  static readonly layer = this.toLayer(() =>
    postJson("/api/notice").pipe(
      Effect.match({ onSuccess: () => AppMessage.SucceededAckNotice(), onFailure: () => AppMessage.SucceededAckNotice() })
    )
  )
}

export class SetPaused extends Command.Service<SetPaused>()("gizmo/SetPaused", {
  args: { paused: Schema.Boolean },
  success: AppMessage,
  mode: "switch"
}) {
  static readonly layer = this.toLayer(({ paused }) =>
    postJson("/api/pause", { paused }).pipe(
      Effect.match({
        onSuccess: () => AppMessage.CompletedSetPaused(),
        onFailure: (e: ApiError) => AppMessage.FailedSetPaused({ reason: e.message })
      })
    )
  )
}

const AppModel = Schema.Struct({
  tab: Schema.String,
  noticeClosed: Schema.Boolean,
  // What the user last asked for, shown until the server confirms it.
  paused: Schema.NullOr(Schema.Boolean),
  work: Seed,
  ask: Seed,
  search: Seed,
  graph: SubjectSeed,
  // Appearance being tried on Settings, before it's saved.
  preview: Schema.NullOr(UiSettings)
})

const bump = <A extends { readonly n: number }>(seed: A, patch: Omit<A, "n">): A => ({ ...seed, ...patch, n: seed.n + 1 })

export const App = Html.component({
  name: "App",
  model: AppModel,
  message: AppMessage,
  queries: {
    status: { query: GetStatus, args: () => ({}) },
    about: { query: GetAbout, args: () => ({}) },
    settings: { query: GetSettings, args: () => ({}) }
  }
}).make({
  init: () => ({
    tab: initialTab(),
    paused: null,
    noticeClosed: false,
    work: { n: 0, text: "" },
    ask: { n: 0, text: "" },
    search: { n: 0, text: "" },
    graph: { n: 0, node: null, thread: null },
    preview: null
  }),
  update: {
    SelectedTab: ($, { value }) => $.evolve({ tab: value }).run(RememberTab.make({ tab: value }).pipe(Command.asNoop)),
    PressedShortcut: ($, { tab }) => $.evolve({ tab }).run(RememberTab.make({ tab }).pipe(Command.asNoop)),
    ClickedHelp: ($) => $.evolve({ tab: "help" }).run(RememberTab.make({ tab: "help" }).pipe(Command.asNoop)),
    ClickedSettings: ($) => $.evolve({ tab: "settings" }).run(RememberTab.make({ tab: "settings" }).pipe(Command.asNoop)),
    RequestedSettingsPage: ($) => $.evolve({ tab: "settings" }).run(RememberTab.make({ tab: "settings" }).pipe(Command.asNoop)),
    PreviewedAppearanceSettings: ($, { ui }) => $.evolve({ preview: ui }),
    ClickedDismissNotice: ($) => $.evolve({ noticeClosed: true }).run(AckNotice.make({})),
    SucceededAckNotice: ($) => $.model,
    ToggledCapture: ($, { checked }) => $.evolve({ paused: !checked }).run(SetPaused.make({ paused: !checked })),
    CompletedSetPaused: ($) => $.model,
    FailedSetPaused: ($) => $.evolve({ paused: null }),
    RequestedWorkbenchPage: ($, { text }) =>
      $.evolve({ tab: "work", work: bump($.model.work, { text }) }).run(RememberTab.make({ tab: "work" }).pipe(Command.asNoop)),
    RequestedGraphPage: ($, { node, thread }) =>
      $.evolve({ tab: "graph", graph: bump($.model.graph, { node, thread }) }).run(RememberTab.make({ tab: "graph" }).pipe(Command.asNoop)),
    RequestedAskPage: ($, { question }) =>
      $.evolve({ tab: "ask", ask: bump($.model.ask, { text: question }) }).run(RememberTab.make({ tab: "ask" }).pipe(Command.asNoop)),
    RequestedSearchPage: ($, { q }) =>
      $.evolve({ tab: "search", search: bump($.model.search, { text: q }) }).run(RememberTab.make({ tab: "search" }).pipe(Command.asNoop))
  },
  subscriptions: () => [
    // Alt+1…9 jumps between pages from anywhere, including inside a text box; F1 opens Help,
    // Ctrl+, opens Settings.
    HtmlSubscription.onDocument("keydown", ({ alt, ctrl, key }) => {
      if (key === "F1") return AppMessage.PressedShortcut({ tab: "help" })
      if (ctrl && !alt && key === ",") return AppMessage.PressedShortcut({ tab: "settings" })
      const tab = TABS.find((t) => t.key === key)
      return alt && tab !== undefined ? AppMessage.PressedShortcut({ tab: tab.value }) : undefined
    }, { preventDefault: true })
  ],
  head: ({ model }) => [Head.title(`Gizmo · ${TABS.find((t) => t.value === model.tab)?.label ?? ""}`)],
  view: (h, model) => {
    const status = h.queries.status
    const online = AsyncResult.isSuccess(status)
    const serverPaused = online ? status.value.paused : false
    const capturing = !(model.paused ?? serverPaused)
    const about = h.queries.about
    const settings = h.queries.settings
    const ui: UiSettings | null = model.preview ?? (AsyncResult.isSuccess(settings) ? settings.value.config.ui : null)
    const hidden = ui?.hidden_tabs ?? []
    // The current page stays in the rail even when hidden, so the selection has somewhere to be.
    const shownTabs = TABS.filter((t) => ALWAYS_SHOWN.includes(t.value) || !hidden.includes(t.value) || t.value === model.tab)
    // A hidden page leaves only the rail: its tab isn't drawn (Tabs needs every tab it's given drawn,
    // and a panel only for a tab it has), but its page stays alive in h.keepAlive with its state,
    // and Alt+number shows it again in the same instance.
    const inRail = new Set<string>(shownTabs.map((t) => t.value))
    const inTabs = (value: string) => inRail.has(value)
    const showNotice = AsyncResult.isSuccess(about) && !about.value.notice_ack && !about.value.info.demo && !model.noticeClosed
    return h.div
      .class(
        "shell",
        ui?.reduce_motion === "on" && "reduce-motion",
        (ui === null || ui.reduce_motion === "system") && "reduce-motion-system",
        ui?.high_contrast === true && "high-contrast",
        ui?.density === "compact" && "compact",
        ui?.underline_links === true && "underline-links"
      )
      .style({ "--text-scale": ui === null ? false : String(ui.text_scale / 100) })
      .children(
      h.header.class("topbar").children(
        h.div.class("brand").children(
          h.svg.attrs({ viewBox: "0 0 32 32", width: "22", height: "22", "aria-hidden": "true" }).children(
            // The Gizmo mark: an eight-tooth gear with an open hub.
            h.path.attrs({ "fill-rule": "evenodd", d: "M13.81 5.02 L14.24 1.10 L17.76 1.10 L18.19 5.02 L22.22 6.69 L25.29 4.22 L27.78 6.71 L25.31 9.78 L26.98 13.81 L30.90 14.24 L30.90 17.76 L26.98 18.19 L25.31 22.22 L27.78 25.29 L25.29 27.78 L22.22 25.31 L18.19 26.98 L17.76 30.90 L14.24 30.90 L13.81 26.98 L9.78 25.31 L6.71 27.78 L4.22 25.29 L6.69 22.22 L5.02 18.19 L1.10 17.76 L1.10 14.24 L5.02 13.81 L6.69 9.78 L4.22 6.71 L6.71 4.22 L9.78 6.69 Z M16 11.2 A4.8 4.8 0 1 0 16 20.8 A4.8 4.8 0 1 0 16 11.2 Z" })
          ),
          h.span.children("Gizmo")
        ),
        h.span.class("model mono").children(
          online ? status.value.model : AsyncResult.isFailure(status) ? "offline" : "…"
        ),
        h.span.class("spacer"),
        h.button.class("help-btn").attrs({ type: "button", title: "Settings (Ctrl+,)", "aria-label": "Settings" })
          .on("click", AppMessage.ClickedSettings())
          .children(
            h.svg.attrs({ viewBox: "0 0 24 24", width: "15", height: "15", "aria-hidden": "true" }).class("gear").children(
              h.circle.attrs({ cx: "12", cy: "12", r: "7.5", fill: "none", stroke: "currentColor", "stroke-width": "3.2", "stroke-dasharray": "2.95 2.95" }),
              h.circle.attrs({ cx: "12", cy: "12", r: "5.6", fill: "none", stroke: "currentColor", "stroke-width": "1.8" })
            )
          ),
        h.button.class("help-btn").attrs({ type: "button", title: "Help (F1)", "aria-label": "Help" })
          .on("click", AppMessage.ClickedHelp())
          .children("?"),
        Switch(h, {
          props: { checked: capturing },
          onToggle: ({ checked }) => AppMessage.ToggledCapture({ checked }),
          view: (parts) =>
            h.label.class("capture").children(
              h.span.class("capture-dot", capturing ? "on" : "off").attr("aria-hidden", "true"),
              capturing ? "Capturing" : "Paused",
              parts.root(h.button.class("switch")).children(parts.thumb(h.span.class("thumb")))
            )
        })
      ),
      Tabs(h, {
        key: "nav",
        props: { value: model.tab, tabs: shownTabs.map((t) => (t.value === "settings" ? { value: t.value, keepMounted: true } : { value: t.value })), orientation: "vertical" },
        onEmit: { Selected: ({ value }) => AppMessage.SelectedTab({ value }) },
        view: (tabs) =>
          tabs.root(h.div.class("body")).children(
            h.nav.class("rail").children(
              tabs.list(h.div.class("rail-list").attr("aria-label", "Pages")).children(
                shownTabs.map((t) =>
                  tabs.tab({ element: h.button.key(t.value).class("rail-tab"), value: t.value }).children(
                    h.span.children(t.label),
                    h.kbd.class("rail-key").children(`Alt ${t.key}`)
                  )
                )
              ),
              h.div.class("rail-foot small").children(
                h.p.children(h.kbd("Ctrl"), "+", h.kbd("Alt"), "+", h.kbd("Space"), h.br, "open from anywhere"),
                h.p.children(h.kbd("Ctrl"), "+", h.kbd("Alt"), "+", h.kbd("K"), h.br, "stash the clipboard")
              )
            ),
            h.main.class("main").children(
              showNotice && h.aside.class("notice").attr("role", "note").children(
                h.div.class("notice-text").children(
                  h.strong("Welcome to Gizmo. "),
                  "It keeps a private record of your working day on this computer: the window in front, what you copy",
                  about.value.info.ocr ? " and the text on screen" : "",
                  ". Everything is redacted before it's stored and ",
                  about.value.info.retention_days > 0 ? `deleted after ${about.value.info.retention_days} days` : "kept until you delete it",
                  ". A model is called only when you ask. ",
                  about.value.info.team_share
                    ? "When you push a branch, its thread (your agent prompts, files touched, commits) is shared with your team through the repo. "
                    : "",
                  "Pause any time with the switch above."
                ),
                h.div.class("toolbar").children(
                  h.button.class("btn primary").attr("type", "button").on("click", AppMessage.ClickedDismissNotice()).children("Got it"),
                  h.button.class("link").attr("type", "button").on("click", AppMessage.ClickedHelp()).children("Read more")
                )
              ),
              inTabs("today") && tabs.panel({ element: h.div, value: "today" })?.children(
                h.keepAlive((s) =>
                  TodayPage(s, {
                    key: "today",
                    onEmit: {
                      RequestedGraph: ({ id }) => AppMessage.RequestedGraphPage({ node: id, thread: null }),
                      RequestedWorkbench: ({ text }) => AppMessage.RequestedWorkbenchPage({ text })
                    }
                  })
                )
              ),
              inTabs("threads") && tabs.panel({ element: h.div, value: "threads" })?.children(
                h.keepAlive((s) =>
                  ThreadsPage(s, {
                    key: "threads",
                    onEmit: {
                      RequestedWorkbench: ({ text }) => AppMessage.RequestedWorkbenchPage({ text }),
                      RequestedGraph: ({ thread }) => AppMessage.RequestedGraphPage({ node: null, thread })
                    }
                  })
                )
              ),
              inTabs("work") && tabs.panel({ element: h.div, value: "work" })?.children(
                h.keepAlive(
                  ({ key, model }) => key === `work-${model.work.n}`,
                  (s) => WorkbenchPage(s, { key: `work-${model.work.n}`, props: { initialText: model.work.text } })
                )
              ),
              inTabs("ask") && tabs.panel({ element: h.div, value: "ask" })?.children(
                h.keepAlive(
                  ({ key, model }) => key === `ask-${model.ask.n}`,
                  (s) =>
                    AskPage(s, {
                      key: `ask-${model.ask.n}`,
                      props: { initialQuestion: model.ask.text },
                      onEmit: { RequestedOpenEvent: ({ id }) => AppMessage.RequestedSearchPage({ q: `#${id}` }) }
                    })
                )
              ),
              inTabs("context") && tabs.panel({ element: h.div, value: "context" })?.children(
                h.keepAlive((s) => ContextPage(s, { key: "context" }))
              ),
              inTabs("graph") && tabs.panel({ element: h.div, value: "graph" })?.children(
                h.keepAlive(
                  ({ key, model }) => key === `graph-${model.graph.n}`,
                  (s) =>
                    GraphPage(s, {
                      key: `graph-${model.graph.n}`,
                      props: { initialNode: model.graph.node, initialThread: model.graph.thread },
                      onEmit: {
                        RequestedAsk: ({ question }) => AppMessage.RequestedAskPage({ question }),
                        RequestedSearch: ({ q }) => AppMessage.RequestedSearchPage({ q })
                      }
                    })
                )
              ),
              inTabs("help") && tabs.panel({ element: h.div, value: "help" })?.children(
                h.keepAlive((s) =>
                  HelpPage(s, { key: "help", onEmit: { RequestedSettings: () => AppMessage.RequestedSettingsPage() } })
                )
              ),
              // Settings' panel is kept mounted (hidden) while another page is shown, so the page
              // gets a fresh `active` and stops checking the AWS sign-in.
              tabs.panel({ element: h.div, value: "settings" })?.children(
                h.keepAlive((s) =>
                  SettingsPage(s, {
                    key: "settings",
                    props: { active: model.tab === "settings" },
                    onEmit: { PreviewedAppearance: ({ ui }) => AppMessage.PreviewedAppearanceSettings({ ui }) }
                  })
                )
              ),
              inTabs("search") && tabs.panel({ element: h.div, value: "search" })?.children(
                h.keepAlive(
                  ({ key, model }) => key === `search-${model.search.n}`,
                  (s) =>
                    SearchPage(s, {
                      key: `search-${model.search.n}`,
                      props: { initialQuery: model.search.text },
                      onEmit: {
                        RequestedWorkbench: ({ text }) => AppMessage.RequestedWorkbenchPage({ text }),
                        RequestedGraph: ({ id }) => AppMessage.RequestedGraphPage({ node: id, thread: null })
                      }
                    })
                )
              )
            )
          )
      })
    )
  }
}).pipe(Component.provide([GetStatus.layer, GetAbout.layer, GetSettings.layer, SetPaused.layer, AckNotice.layer]))
