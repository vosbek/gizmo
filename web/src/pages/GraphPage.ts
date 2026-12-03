// Graph: a list inspector over typed relations. Pick a subject (a thread, ticket, file, document,
// person, commit) and read what it is related to, by relation, with the captures that prove it.
import { GraphMap, NodeRef, Related, SubjectArgs } from "#domain/Api"
import { KIND_LABEL, clip, clock, minutes, shortDate } from "#domain/format"
import { GetGraphMap, GetRelated, GetThreadEvents, GetThreads, SearchCaptures } from "#queries/Gizmo"
import { ErrorNote } from "#components/Views"
import { ArtSlot } from "../art/Art.ts"
import { Component, UiSchema } from "@effect/ui"
import { Html } from "@effect/ui/html"
import { Schema } from "effect"
import { AsyncResult } from "effect/reactivity"

// Sections in a fixed order; inside one, rows are grouped under the relation's own heading.
const SECTIONS: ReadonlyArray<readonly [string, ReadonlyArray<string>]> = [
  ["Why", ["implements", "asked_for", "decided_in"]],
  ["Work", ["part_of", "anchors", "touches", "edited", "given"]],
  ["Discussed in / With", ["discussed_in", "with"]],
  ["Worked on", ["worked_on"]],
  ["Commits", ["modifies"]],
  ["Errors", ["points_at"]],
  ["Code", ["defines", "calls", "cochanges"]],
  ["Mentions", ["mentions", "copied_from"]]
]

// The transit map, drawn by <gizmo-transit> (src/graph/Transit.ts, registered in main.ts).
const TransitMap = Html.customElement({
  tag: "gizmo-transit",
  properties: { map: GraphMap },
  events: { picked: NodeRef }
})

// The same map as five columns: why, work, the subject, code, outcome (src/graph/Lineage.ts).
const LineageMap = Html.customElement({
  tag: "gizmo-lineage",
  properties: { map: GraphMap },
  events: { picked: NodeRef }
})

const GraphView = Schema.Literals(["map", "lineage", "list"])

const TRAIL = 5
const NO_SUBJECT: SubjectArgs = { node: null, thread: null, commit: null, name: null }

const Crumb = Schema.Struct({ subject: SubjectArgs, label: Schema.String })

export const GraphPageMessage = UiSchema.TaggedEnum({
  ChangedFind: { value: Schema.String },
  SubmittedFind: {},
  ClickedMatch: { node: Schema.Number },
  ClickedRelated: {
    node: Schema.NullOr(Schema.Number),
    thread: Schema.NullOr(Schema.Number),
    commit: Schema.NullOr(Schema.String)
  },
  ClickedEvidence: { event: Schema.Number },
  ClickedBack: {},
  ClickedCrumb: { index: Schema.Number },
  ClickedAskAbout: { label: Schema.String },
  ClickedView: { view: GraphView },
  PickedStation: { node: NodeRef }
})

export const GraphPageEvents = UiSchema.TaggedEnum({
  RequestedAsk: { question: Schema.String },
  RequestedSearch: { q: Schema.String }
})

const GraphPageModel = Schema.Struct({
  // null: nothing picked yet, so the most recently active thread is shown.
  subject: Schema.NullOr(SubjectArgs),
  trail: Schema.Array(Crumb),
  find: Schema.String,
  view: GraphView
})
type GraphPageModel = typeof GraphPageModel.Type

// What a row's node opens: another subject, or nothing (an app, a pack, a session).
const targetOf = (n: NodeRef): SubjectArgs | null => {
  if (n.kind === "thread" && n.id !== null) return { ...NO_SUBJECT, thread: n.id }
  if (n.kind === "commit") return { ...NO_SUBJECT, commit: n.key }
  if (n.kind === "capture" || n.kind === "app" || n.kind === "pack" || n.kind === "session") return null
  return n.id === null ? null : { ...NO_SUBJECT, node: n.id }
}

const eventOf = (evidence: string): number | null => {
  const m = /^#(\d+)$/.exec(evidence)
  return m === null ? null : Number(m[1])
}

// Name-based call matches and links a model made are inferred, and say so.
const derivedLabel = (r: Related): string => (r.rel === "calls" ? "name-based" : "probable")

export const GraphPage = Html.component({
  name: "GraphPage",
  props: Schema.Struct({ initialNode: Schema.NullOr(Schema.Number), initialThread: Schema.NullOr(Schema.Number) }),
  model: GraphPageModel,
  message: GraphPageMessage,
  events: GraphPageEvents,
  queries: {
    threads: { query: GetThreads, args: () => ({}) },
    related: {
      query: GetRelated,
      args: ({ model, queries }) => {
        if (model.subject !== null) return model.subject
        const threads = queries.threads
        const recent = AsyncResult.isSuccess(threads) ? threads.value[0] : undefined
        return recent === undefined ? undefined : { ...NO_SUBJECT, thread: recent.id }
      }
    },
    map: {
      query: GetGraphMap,
      args: ({ model, queries }) => {
        if (model.view === "list") return undefined
        if (model.subject !== null) return model.subject
        const threads = queries.threads
        const recent = AsyncResult.isSuccess(threads) ? threads.value[0] : undefined
        return recent === undefined ? undefined : { ...NO_SUBJECT, thread: recent.id }
      }
    },
    lineage: {
      query: GetThreadEvents,
      args: ({ queries }) => {
        const related = queries.related
        const subject = AsyncResult.isSuccess(related) ? related.value.subject : undefined
        return subject !== undefined && subject.kind === "thread" && subject.id !== null ? { id: subject.id } : undefined
      }
    },
    matches: {
      query: SearchCaptures,
      debounce: "250 millis",
      args: ({ model }) => (model.find.trim().length < 2 ? undefined : { q: model.find.trim() })
    }
  }
}).make({
  init: ($) => ({
    subject: $.props.initialNode !== null
      ? { ...NO_SUBJECT, node: $.props.initialNode }
      : $.props.initialThread !== null
      ? { ...NO_SUBJECT, thread: $.props.initialThread }
      : null,
    trail: [],
    find: "",
    view: "map"
  }),
  update: {
    ChangedFind: ($, { value }) => $.evolve({ find: value }),
    SubmittedFind: ($) => {
      const name = $.model.find.trim()
      return name === "" ? $.model : $.evolve({ subject: { ...NO_SUBJECT, name }, trail: leaving($), find: "" })
    },
    ClickedMatch: ($, { node }) => $.evolve({ subject: { ...NO_SUBJECT, node }, trail: leaving($), find: "" }),
    ClickedRelated: ($, { commit, node, thread }) =>
      $.evolve({ subject: { ...NO_SUBJECT, node, thread, commit }, trail: leaving($) }),
    ClickedEvidence: ($, { event }) => $.emit(GraphPageEvents.RequestedSearch({ q: `#${event}` })),
    ClickedBack: ($) => {
      const last = $.model.trail[$.model.trail.length - 1]
      return last === undefined ? $.model : $.evolve({ subject: last.subject, trail: $.model.trail.slice(0, -1) })
    },
    ClickedCrumb: ($, { index }) => {
      const crumb = $.model.trail[index]
      return crumb === undefined ? $.model : $.evolve({ subject: crumb.subject, trail: $.model.trail.slice(0, index) })
    },
    ClickedView: ($, { view }) => $.evolve({ view }),
    PickedStation: ($, { node }) => {
      const target = targetOf(node)
      if (target !== null) return $.evolve({ subject: target, trail: leaving($) })
      // Captures, prompts and notes open as the capture they are.
      const capture = ["capture", "prompt", "note"].includes(node.kind) ? eventOf(node.key) : null
      return capture === null ? $.model : $.emit(GraphPageEvents.RequestedSearch({ q: `#${capture}` }))
    },
    ClickedAskAbout: ($, { label }) =>
      $.emit(
        GraphPageEvents.RequestedAsk({
          question: `What have I been doing with ${label}? What's related to it, and what's still open?`
        })
      )
  },
  view: (h, model) => {
    const related = h.queries.related
    const map = h.queries.map
    const lineage = h.queries.lineage
    const matches = h.queries.matches
    const threads = h.queries.threads
    const empty = model.subject === null && AsyncResult.isSuccess(threads) && threads.value.length === 0

    const Evidence = (r: Related) =>
      h.span.class("rel-evidence").children(
        r.evidence.map((e) => {
          const event = eventOf(e)
          return event === null
            ? h.span.key(e).class("mono muted").children(e)
            : h.button.key(e).class("link mono").attr("type", "button").attr("title", "Open this capture in Search")
              .on("click", GraphPageMessage.ClickedEvidence({ event })).children(e)
        })
      )

    const Row = (r: Related, index: number) => {
      const target = targetOf(r.node)
      const capture = r.node.kind === "capture" ? eventOf(r.node.key) : null
      return h.li.key(`${r.rel}:${r.outgoing}:${r.node.kind}:${r.node.key}:${index}`).class("rel-row").children(
        h.span.class("rel-node").children(
          target !== null
            ? h.button.class("link").attr("type", "button").on(
              "click",
              GraphPageMessage.ClickedRelated({ node: target.node, thread: target.thread, commit: target.commit })
            ).children(clip(r.node.label, 110))
            : capture !== null
            ? h.button.class("link").attr("type", "button").on("click", GraphPageMessage.ClickedEvidence({ event: capture }))
              .children(clip(r.node.label, 110))
            : h.span.children(clip(r.node.label, 110)),
          r.node.kind !== "capture" && r.node.kind !== "app" && h.span.class("muted small").children(` ${r.node.kind}`),
          r.derived && h.span.class("muted small rel-derived").children(` ${derivedLabel(r)}`)
        ),
        h.span.class("rel-count mono muted").children(
          r.minutes !== undefined ? `${minutes(r.minutes)} · ${r.count}×` : `${r.count}×`
        ),
        h.span.class("rel-date mono muted").children(r.last > 0 ? shortDate(r.last) : ""),
        Evidence(r)
      )
    }

    const Section = (title: string, rels: ReadonlyArray<string>, rows: ReadonlyArray<Related>) => {
      const mine = rows.filter((r) => rels.includes(r.rel))
      if (mine.length === 0) return false
      const headings = [...new Set(mine.map((r) => r.heading))]
      return h.section.key(title).class("block rel-section").children(
        h.div.class("block-head").children(h.h2(title), h.span.class("small muted").children(String(mine.length))),
        headings.map((heading) =>
          h.div.key(heading).class("rel-group").children(
            h.h3.class("rel-heading").children(heading),
            h.ul.class("rel-rows").children(mine.filter((r) => r.heading === heading).map(Row))
          )
        )
      )
    }

    return h.section.class("page").children(
      h.header.class("page-head").children(
        h.h1("Graph"),
        h.p.class("lede").children(
          "Pick a thread, ticket, file, document or person and see what it is related to. Every line names the capture, commit or index that proves it."
        )
      ),
      h.form.class("rel-find").on("submit", GraphPageMessage.SubmittedFind()).children(
        h.input
          .class("search-input")
          .attrs({ type: "search", "aria-label": "Find a subject", placeholder: "CLAIM-482, ocr.rs, Q3 pricing.docx, a name, a commit SHA…", autocomplete: "off" })
          .value(model.find)
          .on("input", ({ value }) => GraphPageMessage.ChangedFind({ value }))
      ),
      AsyncResult.isSuccess(matches) && model.find.trim().length >= 2 &&
        h.div.class("chips").children(
          matches.value.nodes.length === 0
            ? h.span.class("muted small").children("No subject has that name. Press Enter to look anyway.")
            : matches.value.nodes.map((n) =>
              h.button.key(String(n.id)).class("chip").attr("type", "button").on(
                "click",
                GraphPageMessage.ClickedMatch({ node: n.id })
              ).children(h.span.class("muted").children(`${n.kind} `), clip(n.label, 60))
            )
        ),
      model.trail.length > 0 &&
        h.nav.class("rel-trail small").attr("aria-label", "Subjects you came from").children(
          h.button.class("link").attr("type", "button").on("click", GraphPageMessage.ClickedBack()).children("Back"),
          model.trail.map((c, index) =>
            h.span.key(String(index)).children(
              h.span.class("muted").children(" · "),
              h.button.class("link").attr("type", "button").on("click", GraphPageMessage.ClickedCrumb({ index }))
                .children(clip(c.label, 40))
            )
          )
        ),
      empty &&
        h.div.children(
          ArtSlot(h, "graph-empty", { width: 260, height: 220 }),
          h.p.class("muted").children("Nothing to show yet. Work for a bit, or find a subject by name above.")
        ),
      AsyncResult.isFailure(related) &&
        ErrorNote(
          h,
          model.subject?.name != null ? `Nothing matches "${model.subject.name}".` : "Couldn't load this subject. Is gizmo.exe running?"
        ),
      AsyncResult.isSuccess(related) && !AsyncResult.isFailure(related) &&
        h.div.class("inspector", related.waiting && "waiting").children(
          h.header.class("rel-subject").children(
            h.h2.class("node-title").children(related.value.subject.label),
            h.p.class("muted small mono").children(`${related.value.subject.kind} · ${related.value.subject.key}`),
            related.value.alternatives.length > 0 &&
              h.p.class("small").children(
                h.span.class("muted").children("Also matches: "),
                related.value.alternatives.map((a, index) => {
                  const target = targetOf(a)
                  return h.span.key(`${a.kind}:${a.key}`).children(
                    index > 0 && ", ",
                    target === null
                      ? clip(a.label, 50)
                      : h.button.class("link").attr("type", "button").on(
                        "click",
                        GraphPageMessage.ClickedRelated({ node: target.node, thread: target.thread, commit: target.commit })
                      ).children(clip(a.label, 50)),
                    h.span.class("muted").children(` ${a.kind}`)
                  )
                })
              ),
            h.button.class("btn").attr("type", "button").on(
              "click",
              GraphPageMessage.ClickedAskAbout({ label: related.value.subject.label })
            ).children("Ask Gizmo about this")
          ),
          h.div.class("graph-modes").attr("role", "group").attr("aria-label", "How to show it").children(
            (["map", "lineage", "list"] as const).map((v) =>
              h.button.key(v).attr("type", "button").attr("aria-pressed", model.view === v ? "true" : "false")
                .on("click", GraphPageMessage.ClickedView({ view: v }))
                .children(v === "map" ? "Map" : v === "lineage" ? "Lineage" : "List")
            )
          ),
          related.value.related.length === 0 &&
            h.p.class("muted").children("No relations recorded for this yet."),
          model.view !== "list" && related.value.related.length > 0 && AsyncResult.isFailure(map) &&
            ErrorNote(h, "Couldn't draw the map. The list has everything."),
          model.view === "map" && related.value.related.length > 0 && AsyncResult.isSuccess(map) &&
            TransitMap(h)
              .map(map.value)
              .on("picked", (node) => GraphPageMessage.PickedStation({ node })),
          model.view === "lineage" && related.value.related.length > 0 && AsyncResult.isSuccess(map) &&
            LineageMap(h)
              .map(map.value)
              .on("picked", (node) => GraphPageMessage.PickedStation({ node })),
          model.view === "list" && SECTIONS.map(([title, rels]) => Section(title, rels, related.value.related)),
          model.view === "list" && related.value.subject.kind === "thread" && AsyncResult.isSuccess(lineage) && lineage.value.events.length > 0 &&
            h.section.class("block rel-section").children(
              h.div.class("block-head").children(
                h.h2("History"),
                h.span.class("small muted").children(`${lineage.value.events.length} captures, oldest first`)
              ),
              h.ol.class("lineage").children(
                [...lineage.value.events].reverse().map((e, index, all) => {
                  const day = shortDate(e.ts)
                  const first = index === 0 || shortDate(all[index - 1]!.ts) !== day
                  return h.li.key(String(e.id)).class("lineage-row", first && "first").children(
                    h.span.class("lineage-day mono muted").children(first ? day : ""),
                    h.span.class("lineage-time mono muted").children(clock(e.ts)),
                    h.span.class("lineage-kind muted small").children(KIND_LABEL[e.kind] ?? e.kind),
                    h.span.class("lineage-title").children(clip(e.title, 140)),
                    h.button.class("link mono").attr("type", "button").attr("title", "Open this capture in Search")
                      .on("click", GraphPageMessage.ClickedEvidence({ event: e.id })).children(`#${e.id}`)
                  )
                })
              )
            )
        )
    )
  }
}).pipe(Component.provide([GetRelated.layer, GetGraphMap.layer, GetThreads.layer, GetThreadEvents.layer, SearchCaptures.layer]))

// The trail after leaving the subject on screen: it joins the last few you came from.
function leaving($: {
  readonly model: GraphPageModel
  readonly queries: { readonly related: AsyncResult.AsyncResult<{ readonly subject: NodeRef }, unknown> }
}): GraphPageModel["trail"] {
  const related = $.queries.related
  if (!AsyncResult.isSuccess(related)) return $.model.trail
  const shown = related.value.subject
  const subject: SubjectArgs = $.model.subject ?? (
    shown.kind === "thread" && shown.id !== null ? { ...NO_SUBJECT, thread: shown.id } : NO_SUBJECT
  )
  return [...$.model.trail, { subject, label: shown.label }].slice(-TRAIL)
}
