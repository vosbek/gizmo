// Threads: workstreams Gizmo groups captures into, by branch, ticket or by hand.
import { ApiError, EventsTag, GizmoEvent, Handover, ThreadSummary, postJson } from "#domain/Api"
import { clip, clock, minutes } from "#domain/format"
import { GetThreadEvents, GetThreads, GetThreadTeam } from "#queries/Gizmo"
import { ErrorNote, EventTable } from "#components/Views"
import { ChangeEvent } from "../pages/SearchPage.ts"
import { Command, Component, UiSchema } from "@effect/ui"
import { Button } from "@effect/ui-kit"
import { Html } from "@effect/ui/html"
import { Effect, Schema } from "effect"
import { AsyncResult } from "effect/reactivity"

const Status = Schema.Literals(["active", "parked", "done"])

export const ThreadsBlockMessage = UiSchema.TaggedEnum({
  ClickedTimeline: { id: Schema.Number },
  ClickedRename: { id: Schema.Number, name: Schema.String },
  UpdatedRenameDraft: { value: Schema.String },
  SubmittedRename: {},
  ClickedCancelRename: {},
  ClickedStatus: { id: Schema.Number, status: Status },
  PickedMergeTarget: { id: Schema.Number, into: Schema.String },
  UpdatedNewName: { value: Schema.String },
  SubmittedNewThread: {},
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

export const ThreadsBlockEvents = UiSchema.TaggedEnum({
  RequestedWorkbench: { text: Schema.String }
})

export class UpdateThread extends Command.Service<UpdateThread>()("gizmo/UpdateThread", {
  args: { id: Schema.Number, name: Schema.NullOr(Schema.String), status: Schema.NullOr(Status) },
  success: ThreadsBlockMessage,
  mode: "queue",
  group: ["id"],
  invalidates: () => [EventsTag]
}) {
  static readonly layer = this.toLayer(({ id, name, status }) =>
    postJson(`/api/threads/${id}`, { ...(name === null ? {} : { name }), ...(status === null ? {} : { status }) }).pipe(
      Effect.match({
        onSuccess: () => ThreadsBlockMessage.SucceededUpdateThread(),
        onFailure: (e: ApiError) => ThreadsBlockMessage.FailedUpdateThread({ reason: e.message })
      })
    )
  )
}

export class MergeThread extends Command.Service<MergeThread>()("gizmo/MergeThread", {
  args: { id: Schema.Number, into: Schema.Number },
  success: ThreadsBlockMessage,
  invalidates: () => [EventsTag]
}) {
  static readonly layer = this.toLayer(({ id, into }) =>
    postJson(`/api/threads/${id}/merge`, { into }).pipe(
      Effect.match({
        onSuccess: () => ThreadsBlockMessage.SucceededMergeThread(),
        onFailure: (e: ApiError) => ThreadsBlockMessage.FailedMergeThread({ reason: e.message })
      })
    )
  )
}

export class CreateThread extends Command.Service<CreateThread>()("gizmo/CreateThread", {
  args: { name: Schema.String },
  success: ThreadsBlockMessage,
  invalidates: () => [EventsTag]
}) {
  static readonly layer = this.toLayer(({ name }) =>
    postJson("/api/threads", { name }).pipe(
      Effect.match({
        onSuccess: () => ThreadsBlockMessage.SucceededCreateThread(),
        onFailure: (e: ApiError) => ThreadsBlockMessage.FailedCreateThread({ reason: e.message })
      })
    )
  )
}

const ThreadRow = <M>(
  h: Html.H<M>,
  t: ThreadSummary,
  others: ReadonlyArray<ThreadSummary>,
  on: {
    readonly timeline: M
    readonly rename: M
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
          h.span.class("muted small").children(` · updated ${clock(t.updated)} · ${t.branch}`)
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

export const ThreadsBlock = Html.component({
  name: "ThreadsBlock",
  model: Schema.Struct({
    open: Schema.NullOr(Schema.Number),
    renaming: Schema.NullOr(Schema.Number),
    draft: Schema.String,
    newName: Schema.String,
    error: Schema.NullOr(Schema.String)
  }),
  message: ThreadsBlockMessage,
  events: ThreadsBlockEvents,
  queries: {
    threads: { query: GetThreads, args: () => ({}) },
    timeline: { query: GetThreadEvents, args: ({ model }) => (model.open === null ? undefined : { id: model.open }) },
    team: { query: GetThreadTeam, args: ({ model }) => (model.open === null ? undefined : { id: model.open }) }
  }
}).make({
  init: () => ({ open: null, renaming: null, draft: "", newName: "", error: null }),
  update: {
    ClickedTimeline: ($, { id }) => $.evolve({ open: $.model.open === id ? null : id }),
    ClickedRename: ($, { id, name }) => $.evolve({ renaming: id, draft: name }),
    UpdatedRenameDraft: ($, { value }) => $.evolve({ draft: value }),
    SubmittedRename: ($) => {
      const id = $.model.renaming
      const name = $.model.draft.trim()
      return id === null || name === ""
        ? $.evolve({ renaming: null })
        : $.evolve({ renaming: null, error: null }).run(UpdateThread.make({ id, name, status: null }))
    },
    ClickedCancelRename: ($) => $.evolve({ renaming: null }),
    ClickedStatus: ($, { id, status }) =>
      $.evolve({ error: null, open: $.model.open === id && status === "done" ? null : $.model.open })
        .run(UpdateThread.make({ id, name: null, status })),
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
    SucceededUpdateThread: ($) => $.model,
    FailedUpdateThread: ($, { reason }) => $.evolve({ error: reason }),
    SucceededMergeThread: ($) => $.model,
    FailedMergeThread: ($, { reason }) => $.evolve({ error: reason }),
    SucceededCreateThread: ($) => $.model,
    FailedCreateThread: ($, { reason }) => $.evolve({ error: reason }),
    ClickedPin: ($, { id, pinned }) => $.run(ChangeEvent.make({ id, op: pinned ? "pin" : "unpin" })),
    ClickedDelete: ($, { id }) => $.run(ChangeEvent.make({ id, op: "delete" })),
    ClickedOpen: ($, { text }) => $.emit(ThreadsBlockEvents.RequestedWorkbench({ text }))
  },
  view: (h, model) => {
    const { team, threads, timeline } = h.queries
    const shown = AsyncResult.isSuccess(threads) ? threads.value.filter((t) => t.status !== "done") : []
    const rows = {
      onPin: (e: GizmoEvent) => ThreadsBlockMessage.ClickedPin({ id: e.id, pinned: !e.pinned }),
      onDelete: (e: GizmoEvent) => ThreadsBlockMessage.ClickedDelete({ id: e.id }),
      onOpen: (e: GizmoEvent) => ThreadsBlockMessage.ClickedOpen({ text: e.text || e.title })
    }
    return h.section.class("block").children(
      h.div.class("block-head").children(
        h.h2("Threads"),
        h.form.class("thread-new").on("submit", ThreadsBlockMessage.SubmittedNewThread()).children(
          h.input
            .attrs({ type: "text", "aria-label": "New thread name", placeholder: "New thread", autocomplete: "off" })
            .value(model.newName)
            .on("input", ({ value }) => ThreadsBlockMessage.UpdatedNewName({ value })),
          Button(h, { props: { type: "submit" } }).class("btn").children("Add")
        )
      ),
      AsyncResult.isSuccess(threads) && shown.length === 0 &&
        h.p.class("muted small").children(
          "No threads yet. Gizmo starts one when you work on a branch or a ticket, or add one by hand."
        ),
      h.ul.class("threads").children(
        shown.map((t) =>
          h.li.key(String(t.id)).class("thread", t.status === "parked" && "parked").children(
            model.renaming === t.id
              ? h.form.class("thread-rename").on("submit", ThreadsBlockMessage.SubmittedRename()).children(
                h.input
                  .attrs({ type: "text", "aria-label": "Thread name", autocomplete: "off" })
                  .value(model.draft)
                  .on("input", ({ value }) => ThreadsBlockMessage.UpdatedRenameDraft({ value })),
                Button(h, { props: { type: "submit" } }).class("btn primary").children("Save"),
                h.button.class("link").attr("type", "button").on("click", ThreadsBlockMessage.ClickedCancelRename())
                  .children("Cancel")
              )
              : ThreadRow(
                h,
                t,
                shown.filter((o) => o.id !== t.id),
                {
                  timeline: ThreadsBlockMessage.ClickedTimeline({ id: t.id }),
                  rename: ThreadsBlockMessage.ClickedRename({ id: t.id, name: t.name }),
                  status: (status) => ThreadsBlockMessage.ClickedStatus({ id: t.id, status }),
                  merge: (into) => ThreadsBlockMessage.PickedMergeTarget({ id: t.id, into })
                },
                model.open === t.id
              ),
            model.open === t.id && AsyncResult.isSuccess(team) && TeamNotes(h, team.value.team),
            model.open === t.id && AsyncResult.isSuccess(timeline) &&
              h.div.class("thread-timeline").children(EventTable(h, timeline.value.events, rows))
          )
        )
      ),
      model.error !== null && ErrorNote(h, model.error)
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
