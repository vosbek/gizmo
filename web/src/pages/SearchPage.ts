// Search: full text over every capture, plus matching graph nodes.
import { ApiError, CairnEvent, EventsTag, deleteJson, postJson } from "#domain/Api"
import { GetEvent, SearchCaptures } from "#queries/Cairn"
import { ErrorNote, EventTable } from "#components/Views"
import { Command, Component, UiSchema } from "@effect/ui"
import { Html } from "@effect/ui/html"
import { Effect, Schema } from "effect"
import { AsyncResult } from "effect/reactivity"

export const SearchPageMessage = UiSchema.TaggedEnum({
  UpdatedQuery: { value: Schema.String },
  ClickedPin: { id: Schema.Number, pinned: Schema.Boolean },
  ClickedDelete: { id: Schema.Number },
  ClickedOpen: { text: Schema.String },
  ClickedNode: { id: Schema.Number }
})

export const SearchPageEvents = UiSchema.TaggedEnum({
  RequestedWorkbench: { text: Schema.String },
  RequestedGraph: { id: Schema.Number }
})

export class ChangeEvent extends Command.Service<ChangeEvent>()("cairn/ChangeEvent", {
  args: { id: Schema.Number, op: Schema.Literals(["pin", "unpin", "delete"]) },
  invalidates: () => [EventsTag]
}) {
  static readonly layer = this.toLayer(({ id, op }) =>
    (op === "delete" ? deleteJson(`/api/event/${id}`) : postJson(`/api/pin/${id}`, { pinned: op === "pin" })).pipe(
      Effect.catch((_: ApiError) => Effect.void)
    )
  )
}

const eventId = (q: string): number | undefined => {
  const m = /^#(\d+)$/.exec(q.trim())
  return m === null ? undefined : Number(m[1])
}

export const SearchPage = Html.component({
  name: "SearchPage",
  props: Schema.Struct({ initialQuery: Schema.String }),
  model: Schema.Struct({ q: Schema.String }),
  message: SearchPageMessage,
  events: SearchPageEvents,
  queries: {
    results: {
      query: SearchCaptures,
      debounce: "250 millis",
      args: ({ model }) =>
        model.q.trim().length < 2 || eventId(model.q) !== undefined ? undefined : { q: model.q.trim() }
    },
    single: {
      query: GetEvent,
      args: ({ model }) => {
        const id = eventId(model.q)
        return id === undefined ? undefined : { id }
      }
    }
  }
}).make({
  init: ($) => ({ q: $.props.initialQuery }),
  update: {
    UpdatedQuery: ($, { value }) => $.evolve({ q: value }),
    ClickedPin: ($, { id, pinned }) => $.run(ChangeEvent.make({ id, op: pinned ? "pin" : "unpin" })),
    ClickedDelete: ($, { id }) => $.run(ChangeEvent.make({ id, op: "delete" })),
    ClickedOpen: ($, { text }) => $.emit(SearchPageEvents.RequestedWorkbench({ text })),
    ClickedNode: ($, { id }) => $.emit(SearchPageEvents.RequestedGraph({ id }))
  },
  view: (h, model) => {
    const results = h.queries.results
    const single = h.queries.single
    const rows = {
      onPin: (e: CairnEvent) => SearchPageMessage.ClickedPin({ id: e.id, pinned: !e.pinned }),
      onDelete: (e: CairnEvent) => SearchPageMessage.ClickedDelete({ id: e.id }),
      onOpen: (e: CairnEvent) => SearchPageMessage.ClickedOpen({ text: e.text || e.title })
    }
    return h.section.class("page").children(
      h.header.class("page-head").children(
        h.h1("Search"),
        h.p.class("lede").children("Tickets, files, repos, errors, phrases. Type #123 to open one capture.")
      ),
      h.input
        .class("search-input")
        .attrs({ type: "search", "aria-label": "Search", placeholder: "DEVXP-1234, ClaimService.java, ORA-00942…", autocomplete: "off" })
        .value(model.q)
        .on("input", ({ value }) => SearchPageMessage.UpdatedQuery({ value })),
      AsyncResult.isSuccess(single) && single.value !== null && EventTable(h, [single.value], rows),
      AsyncResult.isFailure(results) && ErrorNote(h, "Search failed. Is cairn.exe running?"),
      AsyncResult.isSuccess(results) &&
        h.div.children(
          results.value.nodes.length > 0 &&
            h.div.class("chips").children(
              results.value.nodes.map((n) =>
                h.button.key(String(n.id)).class("chip").attr("type", "button").on(
                  "click",
                  SearchPageMessage.ClickedNode({ id: n.id })
                ).children(h.span.class("muted").children(`${n.kind} `), n.label)
              )
            ),
          h.p.class("muted small").children(
            `${results.value.events.length} captures${results.waiting ? " · updating" : ""}`
          ),
          EventTable(h, results.value.events, rows)
        )
    )
  }
}).pipe(Component.provide([SearchCaptures.layer, GetEvent.layer, ChangeEvent.layer]))
