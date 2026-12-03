// Threads: the workstreams Gizmo files captures into (a branch, a ticket, or one you name),
// grouped by the workstream you tag them into, with what teammates' agents did on each.
import { ApiError, EventsTag, GizmoEvent, Handover, ThreadSummary, postJson } from "#domain/Api"
import { clip, clock, minutes } from "#domain/format"
import { GetThreadEvents, GetThreads, GetThreadTeam } from "#queries/Gizmo"
import { ErrorNote, EventTable } from "#components/Views"
import { ArtSlot } from "../art/Art.ts"
import { ChangeEvent } from "./SearchPage.ts"
import { Command, Component, UiSchema } from "@effect/ui"
import { Button } from "@effect/ui-kit"
import { Html } from "@effect/ui/html"
import { Effect, Schema } from "effect"
import { AsyncResult } from "effect/reactivity"

const Status = Schema.Literals(["active", "parked", "done"])
const Change = Schema.Struct({
  name: Schema.optional(Schema.String),
  status: Schema.optional(Status),
  workstream: Schema.optional(Schema.String)
})

export const ThreadsPageMessage = UiSchema.TaggedEnum({
  ClickedTimeline: { id: Schema.Number },
  ClickedRelations: { id: Schema.Number },
  ClickedRename: { id: Schema.Number, name: Schema.String },
  UpdatedRenameDraft: { value: Schema.String },
  SubmittedRename: {},
  ClickedCancelRename: {},
  ClickedWorkstream: { id: Schema.Number, workstream: Schema.String },
  UpdatedWorkstreamDraft: { value: Schema.String },
  SubmittedWorkstream: {},
  ClickedWorkstreamChoice: { id: Schema.Number, workstream: Schema.String },
  ClickedCancelWorkstream: {},
  ClickedStatus: { id: Schema.Number, status: Status },
  PickedMergeTarget: { id: Schema.Number, into: Schema.String },
  UpdatedNewName: { value: Schema.String },
  SubmittedNewThread: {},
  ToggledParked: { show: Schema.Boolean },
  SucceededUpdateThread: {},
  FailedUpdateThread: { reason: Schema.String },
  SucceededMergeThread: {},
  FailedMergeThread: { reason: Schema.String },
  SucceededCreateThread: {},
  FailedCreateThread: { reason: Schema.String },
  ClickedPin: { id: Schema.Number, pinned: Schema.Boolean },
  ClickedDelete: { id: Schema.Number },
  ClickedOpen: { text: Schema.String }
})

export const ThreadsPageEvents = UiSchema.TaggedEnum({
  RequestedWorkbench: { text: Schema.String },
  RequestedGraph: { thread: Schema.Number }
})

export class UpdateThread extends Command.Service<UpdateThread>()("gizmo/UpdateThread", {
  args: { id: Schema.Number, change: Change },
  success: ThreadsPageMessage,
  mode: "queue",
  group: ["id"],
  invalidates: () => [EventsTag]
}) {
  static readonly layer = this.toLayer(({ change, id }) =>
    postJson(`/api/threads/${id}`, change).pipe(
      Effect.match({
        onSuccess: () => ThreadsPageMessage.SucceededUpdateThread(),
        onFailure: (e: ApiError) => ThreadsPageMessage.FailedUpdateThread({ reason: e.message })
      })
    )
  )
}

export class MergeThread extends Command.Service<MergeThread>()("gizmo/MergeThread", {
  args: { id: Schema.Number, into: Schema.Number },
  success: ThreadsPageMessage,
  invalidates: () => [EventsTag]
}) {
  static readonly layer = this.toLayer(({ id, into }) =>
    postJson(`/api/threads/${id}/merge`, { into }).pipe(
      Effect.match({
        onSuccess: () => ThreadsPageMessage.SucceededMergeThread(),
        onFailure: (e: ApiError) => ThreadsPageMessage.FailedMergeThread({ reason: e.message })
      })
    )
  )
}

export class CreateThread extends Command.Service<CreateThread>()("gizmo/CreateThread", {
  args: { name: Schema.String },
  success: ThreadsPageMessage,
  invalidates: () => [EventsTag]
}) {
  static readonly layer = this.toLayer(({ name }) =>
    postJson("/api/threads", { name }).pipe(
      Effect.match({
        onSuccess: () => ThreadsPageMessage.SucceededCreateThread(),
        onFailure: (e: ApiError) => ThreadsPageMessage.FailedCreateThread({ reason: e.message })
      })
    )
  )
}

interface Group {
  readonly name: string
  readonly threads: ReadonlyArray<ThreadSummary>
}

// Named workstreams first, most recently active first; untagged threads last.
const groupByWorkstream = (threads: ReadonlyArray<ThreadSummary>): ReadonlyArray<Group> => {
  const by = new Map<string, Array<ThreadSummary>>()
  for (const t of threads) by.set(t.workstream, [...(by.get(t.workstream) ?? []), t])
  const named = [...by.entries()]
    .filter(([name]) => name !== "")
    .sort((a, b) => Math.max(...b[1].map((t) => t.last_active)) - Math.max(...a[1].map((t) => t.last_active)))
    .map(([name, threads]) => ({ name, threads }))
  const loose = by.get("") ?? []
  return loose.length > 0 ? [...named, { name: "", threads: loose }] : named
}

const ThreadRow = <M>(
  h: Html.H<M>,
  t: ThreadSummary,
  others: ReadonlyArray<ThreadSummary>,
  on: {
    readonly timeline: M
    readonly relations: M
    readonly rename: M
    readonly workstream: M
    readonly status: (s: typeof Status.Type) => M
    readonly merge: (into: string) => M
  },
  open: boolean
) =>
  h.div.class("thread-main").children(
    h.div.class("thread-name").children(
      h.strong.children(t.name),
      t.anchors.length > 0 && h.span.class("muted small mono").children(` ${t.anchors.slice(0, 3).join(" · ")}`)
    ),
    h.div.class("small muted").children(
      t.minutes >= 1 ? `${minutes(t.minutes)} today · ` : "",
      `${t.events} capture${t.events === 1 ? "" : "s"} · last ${clock(t.last_active)}`,
      t.last_title !== "" ? ` · ${clip(t.last_title, 90)}` : ""
    ),
    h.div.class("thread-actions").children(
      h.button.class("link").attr("type", "button").attr("aria-expanded", open ? "true" : "false").on("click", on.timeline)
        .children(open ? "Hide timeline" : "Timeline"),
      h.button.class("link").attr("type", "button").on("click", on.relations).children("Relations"),
      h.button.class("link").attr("type", "button").on("click", on.workstream).children(
        t.workstream === "" ? "Add to workstream" : "Move workstream"
      ),
      h.button.class("link").attr("type", "button").on("click", on.rename).children("Rename"),
      t.status === "active"
        ? h.button.class("link").attr("type", "button").on("click", on.status("parked")).children("Park")
        : h.button.class("link").attr("type", "button").on("click", on.status("active")).children("Resume"),
      h.button.class("link danger").attr("type", "button").on("click", on.status("done")).children("Done"),
      others.length > 0 &&
        h.select
          .attr("aria-label", `Merge ${t.name} into another thread`)
          .on("change", ({ value }) => on.merge(value))
          .children(
            h.option.key("none").attrs({ value: "" }).selected(true).children("Merge into…"),
            others.map((o) => h.option.key(String(o.id)).attrs({ value: String(o.id) }).children(clip(o.name, 40)))
          )
    )
  )

// What teammates' agents did on this thread's branch, from their pushed handovers.
const TeamNotes = <M>(h: Html.H<M>, team: ReadonlyArray<Handover>) =>
  team.length > 0 &&
  h.div.class("thread-team").children(
    h.h3.class("small").children("From the team"),
    team.map((t) =>
      h.div.key(`${t.author}@${t.branch}`).class("team-note").children(
        h.div.children(
          h.strong.children(t.author),
          h.span.class("muted small").children(
            ` · updated ${clock(t.updated)} · ${t.branch}${t.workstream ? ` · in ${t.workstream}` : ""}`
          )
        ),
        t.commits.length > 0 &&
          h.div.class("small").children(`Commits: ${t.commits.slice(-3).map((c) => c.text).join("; ")}`),
        t.edits.length > 0 &&
          h.div.class("small mono muted").children(t.edits.slice(0, 6).map((f) => f.path).join(", ")),
        h.ul.class("lastwords").children(
          t.prompts.slice(-3).map((p) =>
            h.li.key(String(p.ts)).children(h.span.class("muted").children(`${p.by}: `), clip(p.text, 160))
          )
        )
      )
    )
  )

export const ThreadsPage = Html.component({
  name: "ThreadsPage",
  model: Schema.Struct({
    open: Schema.NullOr(Schema.Number),
    renaming: Schema.NullOr(Schema.Number),
    draft: Schema.String,
    tagging: Schema.NullOr(Schema.Number),
    workstreamDraft: Schema.String,
    newName: Schema.String,
    showParked: Schema.Boolean,
    error: Schema.NullOr(Schema.String)
  }),
  message: ThreadsPageMessage,
  events: ThreadsPageEvents,
  queries: {
    threads: { query: GetThreads, args: () => ({}) },
    timeline: { query: GetThreadEvents, args: ({ model }) => (model.open === null ? undefined : { id: model.open }) },
    team: { query: GetThreadTeam, args: ({ model }) => (model.open === null ? undefined : { id: model.open }) }
  }
}).make({
  init: () => ({
    open: null,
    renaming: null,
    draft: "",
    tagging: null,
    workstreamDraft: "",
    newName: "",
    showParked: false,
    error: null
  }),
  update: {
    ClickedTimeline: ($, { id }) => $.evolve({ open: $.model.open === id ? null : id }),
    ClickedRelations: ($, { id }) => $.emit(ThreadsPageEvents.RequestedGraph({ thread: id })),
    ClickedRename: ($, { id, name }) => $.evolve({ renaming: id, draft: name, tagging: null }),
    UpdatedRenameDraft: ($, { value }) => $.evolve({ draft: value }),
    SubmittedRename: ($) => {
      const id = $.model.renaming
      const name = $.model.draft.trim()
      return id === null || name === ""
        ? $.evolve({ renaming: null })
        : $.evolve({ renaming: null, error: null }).run(UpdateThread.make({ id, change: { name } }))
    },
    ClickedCancelRename: ($) => $.evolve({ renaming: null }),
    ClickedWorkstream: ($, { id, workstream }) =>
      $.evolve({ tagging: id, workstreamDraft: workstream, renaming: null }),
    UpdatedWorkstreamDraft: ($, { value }) => $.evolve({ workstreamDraft: value }),
    SubmittedWorkstream: ($) => {
      const id = $.model.tagging
      return id === null
        ? $.model
        : $.evolve({ tagging: null, error: null })
          .run(UpdateThread.make({ id, change: { workstream: $.model.workstreamDraft.trim() } }))
    },
    ClickedWorkstreamChoice: ($, { id, workstream }) =>
      $.evolve({ tagging: null, error: null }).run(UpdateThread.make({ id, change: { workstream } })),
    ClickedCancelWorkstream: ($) => $.evolve({ tagging: null }),
    ClickedStatus: ($, { id, status }) =>
      $.evolve({ error: null, open: $.model.open === id && status === "done" ? null : $.model.open })
        .run(UpdateThread.make({ id, change: { status } })),
    PickedMergeTarget: ($, { id, into }) =>
      into === ""
        ? $.model
        : $.evolve({ error: null, open: $.model.open === id ? null : $.model.open })
          .run(MergeThread.make({ id, into: Number(into) })),
    UpdatedNewName: ($, { value }) => $.evolve({ newName: value }),
    SubmittedNewThread: ($) => {
      const name = $.model.newName.trim()
      return name === "" ? $.model : $.evolve({ newName: "", error: null }).run(CreateThread.make({ name }))
    },
    ToggledParked: ($, { show }) => $.evolve({ showParked: show }),
    SucceededUpdateThread: ($) => $.model,
    FailedUpdateThread: ($, { reason }) => $.evolve({ error: reason }),
    SucceededMergeThread: ($) => $.model,
    FailedMergeThread: ($, { reason }) => $.evolve({ error: reason }),
    SucceededCreateThread: ($) => $.model,
    FailedCreateThread: ($, { reason }) => $.evolve({ error: reason }),
    ClickedPin: ($, { id, pinned }) => $.run(ChangeEvent.make({ id, op: pinned ? "pin" : "unpin" })),
    ClickedDelete: ($, { id }) => $.run(ChangeEvent.make({ id, op: "delete" })),
    ClickedOpen: ($, { text }) => $.emit(ThreadsPageEvents.RequestedWorkbench({ text }))
  },
  view: (h, model) => {
    const { team, threads, timeline } = h.queries
    const all = AsyncResult.isSuccess(threads) ? threads.value.filter((t) => t.status !== "done") : []
    const shown = all.filter((t) => model.showParked || t.status === "active")
    const parked = all.length - all.filter((t) => t.status === "active").length
    const workstreams = [...new Set(all.map((t) => t.workstream).filter((w) => w !== ""))].sort()
    const rows = {
      onPin: (e: GizmoEvent) => ThreadsPageMessage.ClickedPin({ id: e.id, pinned: !e.pinned }),
      onDelete: (e: GizmoEvent) => ThreadsPageMessage.ClickedDelete({ id: e.id }),
      onOpen: (e: GizmoEvent) => ThreadsPageMessage.ClickedOpen({ text: e.text || e.title })
    }

    const WorkstreamForm = (t: ThreadSummary) =>
      h.div.class("thread-tag").children(
        workstreams.length > 0 &&
          h.div.class("chips").children(
            workstreams.filter((w) => w !== t.workstream).map((w) =>
              h.button.key(w).class("chip").attr("type", "button")
                .on("click", ThreadsPageMessage.ClickedWorkstreamChoice({ id: t.id, workstream: w }))
                .children(w)
            ),
            t.workstream !== "" &&
              h.button.key("none").class("chip").attr("type", "button")
                .on("click", ThreadsPageMessage.ClickedWorkstreamChoice({ id: t.id, workstream: "" }))
                .children("No workstream")
          ),
        h.form.class("thread-rename").on("submit", ThreadsPageMessage.SubmittedWorkstream()).children(
          h.input
            .attrs({ type: "text", "aria-label": "Workstream", placeholder: "New workstream", autocomplete: "off" })
            .value(model.workstreamDraft)
            .on("input", ({ value }) => ThreadsPageMessage.UpdatedWorkstreamDraft({ value })),
          Button(h, { props: { type: "submit" } }).class("btn primary").children("Save"),
          h.button.class("link").attr("type", "button").on("click", ThreadsPageMessage.ClickedCancelWorkstream())
            .children("Cancel")
        )
      )

    const Thread = (t: ThreadSummary) =>
      h.li.key(String(t.id)).class("thread", t.status === "parked" && "parked").children(
        model.renaming === t.id
          ? h.form.class("thread-rename").on("submit", ThreadsPageMessage.SubmittedRename()).children(
            h.input
              .attrs({ type: "text", "aria-label": "Thread name", autocomplete: "off" })
              .value(model.draft)
              .on("input", ({ value }) => ThreadsPageMessage.UpdatedRenameDraft({ value })),
            Button(h, { props: { type: "submit" } }).class("btn primary").children("Save"),
            h.button.class("link").attr("type", "button").on("click", ThreadsPageMessage.ClickedCancelRename())
              .children("Cancel")
          )
          : ThreadRow(
            h,
            t,
            all.filter((o) => o.id !== t.id),
            {
              timeline: ThreadsPageMessage.ClickedTimeline({ id: t.id }),
              relations: ThreadsPageMessage.ClickedRelations({ id: t.id }),
              rename: ThreadsPageMessage.ClickedRename({ id: t.id, name: t.name }),
              workstream: ThreadsPageMessage.ClickedWorkstream({ id: t.id, workstream: t.workstream }),
              status: (status) => ThreadsPageMessage.ClickedStatus({ id: t.id, status }),
              merge: (into) => ThreadsPageMessage.PickedMergeTarget({ id: t.id, into })
            },
            model.open === t.id
          ),
        model.tagging === t.id && WorkstreamForm(t),
        model.open === t.id && AsyncResult.isSuccess(team) && TeamNotes(h, team.value.team),
        model.open === t.id && AsyncResult.isSuccess(timeline) &&
          h.div.class("thread-timeline").children(EventTable(h, timeline.value.events, rows))
      )

    const groups = groupByWorkstream(shown)
    return h.section.class("page").children(
      h.header.class("page-head").children(
        h.h1("Threads"),
        h.p.class("lede").children(
          "Gizmo files your work by branch and ticket. Tag threads into workstreams to group them; teammates on the same branch show up here after a git fetch."
        )
      ),
      h.div.class("toolbar").children(
        h.form.class("thread-new").on("submit", ThreadsPageMessage.SubmittedNewThread()).children(
          h.input
            .attrs({ type: "text", "aria-label": "New thread name", placeholder: "New thread", autocomplete: "off" })
            .value(model.newName)
            .on("input", ({ value }) => ThreadsPageMessage.UpdatedNewName({ value })),
          Button(h, { props: { type: "submit" } }).class("btn").children("Add")
        ),
        parked > 0 &&
          h.label.class("small muted check").children(
            h.input
              .attr("type", "checkbox")
              .checked(model.showParked)
              .on("change", ({ checked }) => ThreadsPageMessage.ToggledParked({ show: checked })),
            ` Show ${parked} parked`
          )
      ),
      model.error !== null && ErrorNote(h, model.error),
      AsyncResult.isFailure(threads) && ErrorNote(h, "Can't reach Gizmo. Is gizmo.exe running in the tray?"),
      AsyncResult.isSuccess(threads) && shown.length === 0 &&
        h.div.class("empty").children(
          ArtSlot(h, "threads-empty", { width: 300, height: 300, className: "empty-art" }),
          h.p.class("muted").children(
            "No threads yet. Gizmo starts one when you or an agent work on a branch or a ticket, or add one by hand."
          )
        ),
      groups.map((g) => {
        const today = g.threads.reduce((n, t) => n + t.minutes, 0)
        return h.section.key(g.name === "" ? "~loose" : `ws:${g.name}`).class("block").children(
          h.div.class("block-head").children(
            h.h2(g.name === "" ? (groups.length > 1 ? "Not in a workstream" : "All threads") : g.name),
            h.span.class("small muted").children(
              `${g.threads.length} thread${g.threads.length === 1 ? "" : "s"}${today >= 1 ? ` · ${minutes(today)} today` : ""}`
            )
          ),
          h.ul.class("threads").children(g.threads.map(Thread))
        )
      })
    )
  }
}).pipe(
  Component.provide([
    GetThreads.layer,
    GetThreadEvents.layer,
    GetThreadTeam.layer,
    UpdateThread.layer,
    MergeThread.layer,
    CreateThread.layer,
    ChangeEvent.layer
  ])
)
