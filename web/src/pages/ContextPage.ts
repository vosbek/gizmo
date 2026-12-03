// Context: the code index, what coding agents received, and whether it helped.
import { ApiError, EventsTag, deleteJson, getJson, postJson } from "#domain/Api"
import { clip, clock } from "#domain/format"
import { ErrorNote, Prose } from "#components/Views"
import { ArtSlot } from "../art/Art.ts"
import { Command, Component, Query, UiSchema } from "@effect/ui"
import { Button } from "@effect/ui-kit"
import { Html } from "@effect/ui/html"
import { Effect, Schema } from "effect"
import { AsyncResult } from "effect/reactivity"

const Repo = Schema.Struct({
  id: Schema.Number,
  root: Schema.String,
  name: Schema.String,
  last_indexed: Schema.Number,
  files: Schema.Number,
  symbols: Schema.Number,
  status: Schema.String
})
type Repo = typeof Repo.Type

const AgentRow = Schema.Struct({
  agent: Schema.String,
  sessions: Schema.Number,
  edits: Schema.Number,
  edits_in_pack: Schema.Number
})
const Stats = Schema.Struct({
  sessions: Schema.Number,
  prompts: Schema.Number,
  packs: Schema.Number,
  avg_pack_tokens: Schema.Number,
  edits: Schema.Number,
  edits_in_pack: Schema.Number,
  hit_rate: Schema.NullOr(Schema.Number),
  by_agent: Schema.Array(AgentRow)
})
type Stats = typeof Stats.Type

const PackRow = Schema.Struct({
  id: Schema.Number,
  ts: Schema.Number,
  agent: Schema.String,
  task: Schema.String,
  tokens: Schema.Number,
  files: Schema.Array(Schema.String),
  repo: Schema.String
})

const PackItem = Schema.Struct({
  kind: Schema.String,
  title: Schema.String,
  path: Schema.NullOr(Schema.String),
  reasons: Schema.Array(Schema.String),
  score: Schema.Number
})
const Pack = Schema.Struct({
  id: Schema.Number,
  repo: Schema.NullOr(Schema.String),
  task: Schema.String,
  markdown: Schema.String,
  items: Schema.Array(PackItem),
  tokens: Schema.Number
})
type Pack = typeof Pack.Type

const CodeTag = Query.Tag("code")
const SetupTag = Query.Tag("setup")

const Setup = Schema.Struct({
  auto: Schema.Boolean,
  agents: Schema.Array(Schema.Struct({
    name: Schema.String,
    path: Schema.String,
    present: Schema.Boolean,
    installed: Schema.Boolean
  })),
  repos: Schema.Array(Schema.Struct({
    name: Schema.String,
    root: Schema.String,
    commit: Schema.Boolean,
    push: Schema.Boolean,
    fetch: Schema.Boolean
  }))
})
type Setup = typeof Setup.Type

export class GetSetup extends Query.Service<GetSetup>()("gizmo/GetSetup", {
  success: Setup,
  error: ApiError,
  staleTime: "30 seconds",
  tags: [SetupTag, CodeTag]
}) {
  static readonly layer = this.toLayer(() => getJson<Setup>("/api/setup"))
}

export class GetRepos extends Query.Service<GetRepos>()("gizmo/GetRepos", {
  success: Schema.Array(Repo),
  error: ApiError,
  staleTime: "3 seconds",
  refetchInterval: "5 seconds",
  tags: [CodeTag]
}) {
  static readonly layer = this.toLayer(() => getJson<ReadonlyArray<Repo>>("/api/code/repos"))
}

export class GetAgentStats extends Query.Service<GetAgentStats>()("gizmo/GetAgentStats", {
  success: Stats,
  error: ApiError,
  staleTime: "10 seconds",
  refetchInterval: "30 seconds",
  tags: [EventsTag]
}) {
  static readonly layer = this.toLayer(() => getJson<Stats>("/api/agent/stats?hours=168"))
}

export class GetRecentPacks extends Query.Service<GetRecentPacks>()("gizmo/GetRecentPacks", {
  success: Schema.Array(PackRow),
  error: ApiError,
  staleTime: "10 seconds",
  refetchInterval: "30 seconds",
  tags: [EventsTag]
}) {
  static readonly layer = this.toLayer(() => getJson<ReadonlyArray<typeof PackRow.Type>>("/api/context/recent"))
}

export const ContextPageMessage = UiSchema.TaggedEnum({
  UpdatedTask: { value: Schema.String },
  SubmittedTask: {},
  SucceededBuildPack: { pack: Pack },
  FailedBuildPack: { reason: Schema.String },
  UpdatedRepoPath: { value: Schema.String },
  SubmittedRepoPath: {},
  SucceededAddRepo: {},
  FailedAddRepo: { reason: Schema.String },
  ClickedRemoveRepo: { id: Schema.Number },
  ClickedReindex: {},
  ClickedCopyPack: {},
  ClickedInstallHooks: {},
  ClickedRemoveHooks: {},
  SucceededChangeHooks: {},
  FailedChangeHooks: { reason: Schema.String }
})

export class ChangeHooks extends Command.Service<ChangeHooks>()("gizmo/ChangeHooks", {
  args: { op: Schema.Literals(["install", "remove"]) },
  success: ContextPageMessage,
  mode: "switch",
  invalidates: () => [SetupTag]
}) {
  static readonly layer = this.toLayer(({ op }) =>
    postJson(`/api/setup/${op}`).pipe(
      Effect.match({
        onSuccess: () => ContextPageMessage.SucceededChangeHooks(),
        onFailure: (e: ApiError) => ContextPageMessage.FailedChangeHooks({ reason: e.message })
      })
    )
  )
}

// One line per agent and a count of repos, in words.
const hooksSummary = (s: Setup): string => {
  const agents = s.agents
    .filter((a) => a.present)
    .map((a) => `${a.name} ${a.installed ? "connected" : "not connected"}`)
  const hooked = s.repos.filter((r) => r.commit && r.push).length
  const repos = s.repos.length === 0 ? "no repos yet" : `git hooks in ${hooked} of ${s.repos.length} repos`
  return [...(agents.length > 0 ? agents : ["no coding agents found"]), repos].join(" · ")
}

export class BuildPack extends Command.Service<BuildPack>()("gizmo/BuildPack", {
  args: { task: Schema.String },
  success: ContextPageMessage,
  mode: "switch",
  invalidates: () => [EventsTag]
}) {
  static readonly layer = this.toLayer(({ task }) =>
    postJson<Pack>("/api/context", { task, budget_tokens: 4000 }).pipe(
      Effect.match({
        onSuccess: (pack) => ContextPageMessage.SucceededBuildPack({ pack }),
        onFailure: (e: ApiError) => ContextPageMessage.FailedBuildPack({ reason: e.message })
      })
    )
  )
}

export class AddRepo extends Command.Service<AddRepo>()("gizmo/AddRepo", {
  args: { path: Schema.String },
  success: ContextPageMessage,
  invalidates: () => [CodeTag]
}) {
  static readonly layer = this.toLayer(({ path }) =>
    postJson("/api/code/repos", { path }).pipe(
      Effect.match({
        onSuccess: () => ContextPageMessage.SucceededAddRepo(),
        onFailure: (e: ApiError) => ContextPageMessage.FailedAddRepo({ reason: e.message })
      })
    )
  )
}

export class ChangeRepos extends Command.Service<ChangeRepos>()("gizmo/ChangeRepos", {
  args: { op: Schema.Literals(["remove", "reindex"]), id: Schema.Number },
  invalidates: () => [CodeTag]
}) {
  static readonly layer = this.toLayer(({ id, op }) =>
    (op === "remove" ? deleteJson(`/api/code/repos/${id}`) : postJson("/api/code/reindex")).pipe(
      Effect.catch((_: ApiError) => Effect.void)
    )
  )
}

const CopyText = Command.make(
  "CopyText",
  { args: { text: Schema.String } },
  ({ text }) => Effect.tryPromise(() => navigator.clipboard.writeText(text)).pipe(Effect.ignore)
)

const pct = (n: number) => `${Math.round(n * 100)}%`

const AGENT_NAMES: Record<string, string> = { claude: "Claude Code", copilot: "Copilot", codex: "Codex CLI", ui: "Gizmo UI" }

const evidence = (s: Stats): string => {
  if (s.sessions === 0 && s.packs === 0) {
    return "No agent sessions yet. Install the hooks below, then use Claude Code, Copilot or Codex in an indexed repo."
  }
  const parts = [
    `In the last 7 days Gizmo served ${s.packs} context pack${s.packs === 1 ? "" : "s"} (about ${Math.round(s.avg_pack_tokens)} tokens each) across ${s.sessions} agent session${s.sessions === 1 ? "" : "s"}.`
  ]
  if (s.edits > 0 && s.hit_rate !== null) {
    parts.push(
      `Agents edited ${s.edits} file${s.edits === 1 ? "" : "s"}; ${s.edits_in_pack} of them (${pct(s.hit_rate)}) were already in a pack Gizmo had served that session.`
    )
  }
  return parts.join(" ")
}

const statusText = (r: Repo): string =>
  r.status === "ready"
    ? `${r.files.toLocaleString()} files · ${r.symbols.toLocaleString()} symbols · indexed ${r.last_indexed > 0 ? clock(r.last_indexed) : "—"}`
    : r.status === "missing"
    ? "folder not found"
    : `${r.status}…`

export const ContextPage = Html.component({
  name: "ContextPage",
  model: Schema.Struct({
    task: Schema.String,
    pack: Schema.NullOr(Pack),
    error: Schema.NullOr(Schema.String),
    repoPath: Schema.String,
    copied: Schema.Boolean
  }),
  message: ContextPageMessage,
  queries: {
    repos: { query: GetRepos, args: () => ({}) },
    stats: { query: GetAgentStats, args: () => ({}) },
    packs: { query: GetRecentPacks, args: () => ({}) },
    setup: { query: GetSetup, args: () => ({}) }
  }
}).make({
  init: () => ({ task: "", pack: null, error: null, repoPath: "", copied: false }),
  update: {
    UpdatedTask: ($, { value }) => $.evolve({ task: value }),
    SubmittedTask: ($) =>
      $.model.task.trim() === "" ? $.model : $.evolve({ error: null, copied: false }).run(BuildPack.make({ task: $.model.task.trim() })),
    SucceededBuildPack: ($, { pack }) => $.evolve({ pack }),
    FailedBuildPack: ($, { reason }) => $.evolve({ error: reason }),
    UpdatedRepoPath: ($, { value }) => $.evolve({ repoPath: value }),
    SubmittedRepoPath: ($) =>
      $.model.repoPath.trim() === "" ? $.model : $.evolve({ error: null }).run(AddRepo.make({ path: $.model.repoPath.trim() })),
    SucceededAddRepo: ($) => $.evolve({ repoPath: "" }),
    FailedAddRepo: ($, { reason }) => $.evolve({ error: reason }),
    ClickedRemoveRepo: ($, { id }) => $.run(ChangeRepos.make({ op: "remove", id })),
    ClickedReindex: ($) => $.run(ChangeRepos.make({ op: "reindex", id: 0 })),
    ClickedCopyPack: ($) =>
      $.model.pack === null
        ? $.model
        : $.evolve({ copied: true }).run(CopyText.make({ text: $.model.pack.markdown }).pipe(Command.asNoop)),
    ClickedInstallHooks: ($) => $.evolve({ error: null }).run(ChangeHooks.make({ op: "install" })),
    ClickedRemoveHooks: ($) => $.evolve({ error: null }).run(ChangeHooks.make({ op: "remove" })),
    SucceededChangeHooks: ($) => $.model,
    FailedChangeHooks: ($, { reason }) => $.evolve({ error: reason })
  },
  view: (h, model) => {
    const { packs, repos, setup, stats } = h.queries
    const changingHooks = h.isRunning(ChangeHooks)
    const building = h.isRunning(BuildPack)
    return h.section.class("page").children(
      h.header.class("page-head hero").children(
        h.div.class("hero-text").children(
          h.h1("Context engine"),
          h.p.class("lede").children(
            "Gizmo joins what you've been doing to the code you've been doing it in. When Claude Code, Copilot or Codex starts a task, it gets the methods, errors, decisions and commits that matter, each with the reason it was picked."
          )
        ),
        ArtSlot(h, "context-engine", { width: 420, height: 260, className: "hero-art" })
      ),

      // ---- hooks: one click on, one click off ----
      h.section.class("block").children(
        h.div.class("block-head").children(
          h.h2("Hooks"),
          h.div.class("toolbar").children(
            Button(h, { onPress: ContextPageMessage.ClickedInstallHooks(), props: { disabled: changingHooks } })
              .class("btn primary")
              .children(
                changingHooks
                  ? "Working…"
                  : AsyncResult.isSuccess(setup) && setup.value.auto ? "Reinstall hooks" : "Install hooks everywhere"
              ),
            AsyncResult.isSuccess(setup) && setup.value.auto && !changingHooks &&
              h.button.class("link danger").attr("type", "button")
                .on("click", ContextPageMessage.ClickedRemoveHooks())
                .children("Remove all hooks")
          )
        ),
        h.p.class("muted small").children(
          "For your user: Claude Code, Codex and Copilot (whichever you have) get context hooks, and every repo Gizmo knows, now or later, gets commit and push hooks that share its threads with the team. Removing takes out only Gizmo's entries."
        ),
        AsyncResult.isSuccess(setup) && h.p.class("small").children(hooksSummary(setup.value))
      ),

      // ---- evidence ----
      h.section.class("block").children(
        h.div.class("block-head").children(h.h2("Is it helping?")),
        AsyncResult.isSuccess(stats)
          ? h.div.children(
            h.p.class("evidence").children(evidence(stats.value)),
            stats.value.by_agent.length > 0 &&
              h.table.class("events compact").children(
                h.tbody.children(
                  stats.value.by_agent.map((a) =>
                    h.tr.key(a.agent).children(
                      h.td.class("main-cell").children(AGENT_NAMES[a.agent] ?? a.agent),
                      h.td.class("mono muted").children(`${a.sessions} sessions`),
                      h.td.class("mono muted").children(`${a.edits} edits`),
                      h.td.class("mono").children(a.edits > 0 ? `${pct(a.edits_in_pack / a.edits)} in pack` : "—")
                    )
                  )
                )
              )
          )
          : AsyncResult.isFailure(stats) && ErrorNote(h, "Can't reach Gizmo. Is gizmo.exe running?")
      ),

      // ---- try a pack ----
      h.section.class("block").children(
        h.div.class("block-head").children(h.h2("Build a pack")),
        h.p.class("muted small").children(
          "What an agent would receive for a task. Agents get this automatically through the hooks, or on demand through the gizmo_context MCP tool."
        ),
        h.form.class("ask").on("submit", ContextPageMessage.SubmittedTask()).children(
          h.input
            .attrs({ type: "text", "aria-label": "Task", placeholder: "fix CLM-490 double posts after the retry change", autocomplete: "off" })
            .value(model.task)
            .on("input", ({ value }) => ContextPageMessage.UpdatedTask({ value })),
          Button(h, { props: { type: "submit", disabled: building } }).class("btn primary").children(
            building ? "Packing…" : "Build"
          )
        ),
        model.error !== null && ErrorNote(h, model.error),
        model.pack !== null && !building &&
          h.article.class("answer").children(
            h.div.class("pack-summary").children(
              h.span.class("mono muted").children(`${model.pack.repo ?? "no repo"} · ~${model.pack.tokens} tokens · ${model.pack.items.length} items`),
              h.button.class("link").attr("type", "button").on("click", ContextPageMessage.ClickedCopyPack()).children(
                model.copied ? "Copied" : "Copy pack"
              )
            ),
            Prose(h, model.pack.markdown)
          )
      ),

      // ---- repos ----
      h.section.class("block").children(
        h.div.class("block-head").children(
          h.h2("Indexed repos"),
          h.button.class("link").attr("type", "button").on("click", ContextPageMessage.ClickedReindex()).children("Re-index now")
        ),
        h.p.class("muted small").children(
          "Repos are added automatically when an agent starts in one or a commit hook fires. Java, C#, TypeScript, JavaScript, Python, Go and Rust; .gitignore is respected."
        ),
        AsyncResult.isSuccess(repos) &&
          (repos.value.length === 0
            ? h.p.class("muted").children("No repos yet.")
            : h.table.class("events").children(
              h.tbody.children(
                repos.value.map((r) =>
                  h.tr.key(String(r.id)).children(
                    h.td.class("main-cell").children(h.div.class("title").children(r.name), h.div.class("snip mono").children(r.root)),
                    h.td.class("muted small").children(statusText(r)),
                    h.td.class("x").children(
                      h.button.class("link danger").attr("type", "button").on(
                        "click",
                        ContextPageMessage.ClickedRemoveRepo({ id: r.id })
                      ).children("Remove")
                    )
                  )
                )
              )
            )),
        h.form.class("ask").on("submit", ContextPageMessage.SubmittedRepoPath()).children(
          h.input
            .attrs({ type: "text", "aria-label": "Repo path", placeholder: "C:\\src\\claims-intake-api", autocomplete: "off" })
            .value(model.repoPath)
            .on("input", ({ value }) => ContextPageMessage.UpdatedRepoPath({ value })),
          Button(h, { props: { type: "submit" } }).class("btn").children("Add repo")
        )
      ),

      // ---- recent packs ----
      AsyncResult.isSuccess(packs) && packs.value.length > 0 &&
        h.section.class("block").children(
          h.div.class("block-head").children(h.h2("Recent packs")),
          h.table.class("events").children(
            h.tbody.children(
              packs.value.map((p) =>
                h.tr.key(String(p.id)).children(
                  h.td.class("t mono").children(clock(p.ts)),
                  h.td.class("a").children(AGENT_NAMES[p.agent] ?? (p.agent || "—")),
                  h.td.class("main-cell").children(
                    h.div.class("title").children(clip(p.task, 120)),
                    p.files.length > 0 &&
                      h.div.class("snip mono").children(p.files.slice(0, 6).map((f) => f.split("/").pop()).join(" · "))
                  ),
                  h.td.class("d mono").children(`${p.tokens}t`)
                )
              )
            )
          )
        ),

      // ---- setup ----
      h.section.class("block").children(
        h.div.class("block-head").children(h.h2("Connect your agents")),
        h.pre.class("setup").children(
          [
            "gizmo.exe hook install agents           # this user: hooks in every repo",
            "gizmo.exe hook install agents --repo    # or only the repo you're in",
            "gizmo.exe hook remove agents [--repo]   # take them out again",
            "gizmo.exe hook install git              # capture commits in this repo",
            "claude mcp add gizmo -- \"C:\\path\\to\\gizmo.exe\" mcp   # on-demand tools"
          ].join("\n")
        ),
        h.p.class("muted small").children(
          "Works with any agent that runs hooks: Claude Code, Copilot and Codex all call the same handler and get the same pack. Use claude, codex or copilot in place of agents for just one. Hooks add a pack on each prompt (capped by prompt_budget_tokens under [code] in config.toml) and a short primer at session start. If Gizmo isn't running they do nothing."
        )
      )
    )
  }
}).pipe(
  Component.provide([
    GetSetup.layer,
    ChangeHooks.layer,
    GetRepos.layer,
    GetAgentStats.layer,
    GetRecentPacks.layer,
    BuildPack.layer,
    AddRepo.layer,
    ChangeRepos.layer
  ])
)
