// Graph: the knowledge graph as a live force layout drawn with Effect UI's Canvas.
import { GraphData } from "#domain/Api"
import { clock, minutes } from "#domain/format"
import { SimEdge, SimNode, fit, hit, radius, seed, step, toWorld } from "#domain/layout"
import { GetGraph, GetNodeContext } from "#queries/Cairn"
import { ErrorNote } from "#components/Views"
import { ArtSlot } from "../art/Art.ts"
import { Component, UiSchema } from "@effect/ui"
import { Canvas, Html, HtmlSubscription } from "@effect/ui/html"
import { Schema } from "effect"
import { AsyncResult } from "effect/reactivity"

const W = 900
const H = 600

const INK = "#16181b"
const BLUE = "#1c57a5"
const BLUE_LIGHT = "#8fb3e0"
const GRAY = "#a3a9b2"
const RING_KINDS = new Set(["ticket", "pr", "issue", "error"])

const fillOf = (kind: string): string => {
  switch (kind) {
    case "app":
      return INK
    case "repo":
      return BLUE
    case "file":
      return BLUE_LIGHT
    case "ticket":
    case "pr":
    case "issue":
      return BLUE
    case "error":
      return INK
    default:
      return GRAY
  }
}

const LEGEND: ReadonlyArray<readonly [string, string]> = [
  ["repo", "Repo"],
  ["file", "File"],
  ["ticket", "Ticket / PR"],
  ["error", "Error"],
  ["topic", "Topic, page, thread"]
]

const RANGES: ReadonlyArray<readonly [number, string]> = [
  [8, "Last 8 hours"],
  [24, "Last 24 hours"],
  [168, "Last 7 days"],
  [720, "Last 30 days"]
]

export const GraphPageMessage = UiSchema.TaggedEnum({
  LoadedGraph: { data: GraphData },
  TickedFrame: { delta: Schema.Number },
  PressedCanvas: { x: Schema.Number, y: Schema.Number },
  MovedPointer: { x: Schema.Number, y: Schema.Number },
  ReleasedPointer: {},
  ChangedRange: { value: Schema.String },
  ClickedNeighbor: { id: Schema.Number },
  ClickedAskAbout: { label: Schema.String },
  ClickedReheat: {},
  ToggledApps: { show: Schema.Boolean }
})

export const GraphPageEvents = UiSchema.TaggedEnum({
  RequestedAsk: { question: Schema.String }
})

const GraphPageModel = Schema.Struct({
  hours: Schema.Number,
  nodes: Schema.Array(SimNode),
  edges: Schema.Array(SimEdge),
  alpha: Schema.Number,
  selected: Schema.NullOr(Schema.Number),
  dragging: Schema.NullOr(Schema.Number),
  showApps: Schema.Boolean
})
type GraphPageModel = typeof GraphPageModel.Type

const neighborsOf = (model: GraphPageModel, id: number | null): Set<number> => {
  const out = new Set<number>()
  if (id === null) return out
  for (const e of model.edges) {
    if (e.a === id) out.add(e.b)
    if (e.b === id) out.add(e.a)
  }
  return out
}

const sceneOf = (model: GraphPageModel): ReadonlyArray<Canvas.Shape> => {
  const f = fit(model.nodes, W, H)
  const near = neighborsOf(model, model.selected)
  const focus = model.selected !== null
  const byId = new Map(model.nodes.map((n) => [n.id, n]))
  const edges = model.edges.flatMap((e): ReadonlyArray<Canvas.Shape> => {
    const a = byId.get(e.a)
    const b = byId.get(e.b)
    if (a === undefined || b === undefined) return []
    const lit = !focus || e.a === model.selected || e.b === model.selected
    return [
      Canvas.Path({
        commands: [Canvas.PathCommand.MoveTo({ x: a.x, y: a.y }), Canvas.PathCommand.LineTo({ x: b.x, y: b.y })],
        stroke: lit ? "rgba(28,87,165,0.38)" : "rgba(22,24,27,0.06)",
        lineWidth: Math.min(4, 0.7 + Math.log1p(e.weight)) / f.scale
      })
    ]
  })
  const labelled = new Set(
    [...model.nodes].sort((a, b) => b.weight - a.weight).slice(0, 18).map((n) => n.id)
  )
  const nodes = model.nodes.flatMap((n): ReadonlyArray<Canvas.Shape> => {
    const dim = focus && n.id !== model.selected && !near.has(n.id)
    const r = radius(n)
    const ring = RING_KINDS.has(n.kind)
    const showLabel = focus ? n.id === model.selected || near.has(n.id) : labelled.has(n.id)
    const shapes: Array<Canvas.Shape> = [
      ring
        ? Canvas.Circle({ x: n.x, y: n.y, radius: r, fill: "#ffffff", stroke: fillOf(n.kind), lineWidth: 2.5 / f.scale })
        : Canvas.Circle({ x: n.x, y: n.y, radius: r, fill: fillOf(n.kind) })
    ]
    if (n.id === model.selected) {
      shapes.push(Canvas.Circle({ x: n.x, y: n.y, radius: r + 4 / f.scale, stroke: INK, lineWidth: 2 / f.scale }))
    }
    if (showLabel) {
      shapes.push(
        Canvas.Text({
          x: n.x + r + 4 / f.scale,
          y: n.y,
          content: n.label.length > 34 ? `${n.label.slice(0, 33)}…` : n.label,
          font: `${12 / f.scale}px "Segoe UI Variable Text", "Segoe UI", system-ui, sans-serif`,
          fill: INK,
          baseline: "middle"
        })
      )
    }
    return [Canvas.Group({ shapes, opacity: dim ? 0.18 : 1 })]
  })
  return [
    Canvas.Rect({ x: 0, y: 0, width: W, height: H, fill: "#ffffff" }),
    Canvas.Group({ translate: { x: f.tx, y: f.ty }, scale: { x: f.scale, y: f.scale }, shapes: [...edges, ...nodes] })
  ]
}

export const GraphPage = Html.component({
  name: "GraphPage",
  props: Schema.Struct({ initialSelected: Schema.NullOr(Schema.Number) }),
  model: GraphPageModel,
  message: GraphPageMessage,
  events: GraphPageEvents,
  queries: {
    graph: {
      query: GetGraph,
      args: ({ model }) => ({ hours: model.hours }),
      onChange: (result) =>
        AsyncResult.isSuccess(result) ? GraphPageMessage.LoadedGraph({ data: result.value }) : undefined
    },
    context: {
      query: GetNodeContext,
      args: ({ model }) => (model.selected === null ? undefined : { id: model.selected })
    }
  }
}).make({
  init: ($) => ({
    hours: 24,
    nodes: [],
    edges: [],
    alpha: 0,
    selected: $.props.initialSelected,
    dragging: null,
    showApps: false
  }),
  update: {
    LoadedGraph: ($, { data }) => {
      const { edges, nodes } = seed(data, $.model.nodes, $.model.showApps)
      // Settle new layouts off-screen for a few steps so the first frame isn't a cloud.
      let settled = nodes
      if ($.model.nodes.length === 0) for (let i = 0; i < 120; i++) settled = step(settled, edges, 1, null)
      return $.evolve({ nodes: settled, edges, alpha: $.model.nodes.length === 0 ? 0.3 : 0.8 })
    },
    TickedFrame: ($, { delta }) => {
      const cool = Math.min(delta, 50) / 1000
      return $.evolve({
        nodes: step($.model.nodes, $.model.edges, Math.max($.model.alpha, 0.05), $.model.dragging),
        alpha: $.model.dragging === null ? $.model.alpha * (1 - cool * 1.6) : Math.max($.model.alpha, 0.3)
      })
    },
    PressedCanvas: ($, { x, y }) => {
      const f = fit($.model.nodes, W, H)
      const node = hit($.model.nodes, toWorld(f, x, y), 6 / f.scale)
      return node === undefined
        ? $.evolve({ selected: null })
        : $.evolve({ selected: node.id, dragging: node.id })
    },
    MovedPointer: ($, { x, y }) => {
      if ($.model.dragging === null) return $.model
      const f = fit($.model.nodes, W, H)
      const p = toWorld(f, x, y)
      const id = $.model.dragging
      return $.evolve({
        nodes: (nodes) => nodes.map((n) => (n.id === id ? { ...n, x: p.x, y: p.y } : n)),
        alpha: Math.max($.model.alpha, 0.3)
      })
    },
    ReleasedPointer: ($) => $.evolve({ dragging: null }),
    ChangedRange: ($, { value }) => $.evolve({ hours: Number(value), selected: null }),
    ClickedNeighbor: ($, { id }) => $.evolve({ selected: id }),
    ClickedAskAbout: ($, { label }) =>
      $.emit(
        GraphPageEvents.RequestedAsk({
          question: `What have I been doing with ${label}? What's connected to it, and what's still open?`
        })
      ),
    ClickedReheat: ($) => $.evolve({ alpha: 1 }),
    ToggledApps: ($, { show }) => {
      const graph = $.queries.graph
      if (!AsyncResult.isSuccess(graph)) return $.evolve({ showApps: show })
      const { edges, nodes } = seed(graph.value, $.model.nodes, show)
      return $.evolve({ showApps: show, nodes, edges, alpha: 0.8 })
    }
  },
  subscriptions: ({ model }) => [
    (model.alpha > 0.02 || model.dragging !== null) &&
    HtmlSubscription.onAnimationFrame((delta) => GraphPageMessage.TickedFrame({ delta }))
  ],
  view: (h, model) => {
    const graph = h.queries.graph
    const context = h.queries.context
    const selected = model.nodes.find((n) => n.id === model.selected)
    return h.section.class("page wide").children(
      h.header.class("page-head row").children(
        h.div.children(
          h.h1("Knowledge graph"),
          h.p.class("lede").children(
            "Size is attention. Lines join things that showed up together, things you moved between, and clips you took while working in them."
          )
        ),
        h.div.class("toolbar").children(
          h.select
            .attr("aria-label", "Time range")
            .on("change", ({ value }) => GraphPageMessage.ChangedRange({ value }))
            .children(
              RANGES.map(([hours, label]) =>
                h.option.key(String(hours)).attrs({ value: String(hours) }).selected(model.hours === hours).children(label)
              )
            ),
          h.label.class("small muted check").children(
            h.input
              .attr("type", "checkbox")
              .checked(model.showApps)
              .on("change", ({ checked }) => GraphPageMessage.ToggledApps({ show: checked })),
            " Show apps"
          ),
          h.button.class("btn").attr("type", "button").on("click", GraphPageMessage.ClickedReheat()).children(
            "Re-layout"
          )
        )
      ),
      h.ul.class("legend").children(
        LEGEND.map(([kind, label]) =>
          h.li.key(kind).children(h.i.class("dot", `dot-${RING_KINDS.has(kind) ? "ring" : "fill"}`).style({
            "--dot": fillOf(kind)
          }), label)
        )
      ),
      AsyncResult.isFailure(graph) && ErrorNote(h, "Couldn't load the graph. Is cairn.exe running?"),
      h.div.class("graph").children(
        Canvas.view(h, {
          width: W,
          height: H,
          pixelRatio: "auto",
          shapes: sceneOf(model),
          onPointerDown: ({ x, y }) => GraphPageMessage.PressedCanvas({ x, y }),
          onPointerMove: ({ x, y }) => GraphPageMessage.MovedPointer({ x, y }),
          onPointerUp: () => GraphPageMessage.ReleasedPointer()
        }).class("graph-canvas", model.dragging !== null && "dragging").style({ width: "100%", height: "auto" }).attr(
          "aria-label",
          `Knowledge graph with ${model.nodes.length} nodes`
        ),
        h.aside.class("graph-side").children(
          selected === undefined
            ? h.div.children(
              model.nodes.length === 0 && ArtSlot(h, "graph-empty", { width: 260, height: 220 }),
              h.p.class("muted").children(
                model.nodes.length === 0
                  ? "Nothing in this range yet. Work for a bit and come back."
                  : "Click a node to see what it connects to. Drag to rearrange."
              )
            )
            : h.div.children(
              h.h2.class("node-title").children(selected.label),
              h.p.class("muted small").children(
                `${selected.kind} · ${minutes(selected.weight)} of attention`
              ),
              AsyncResult.isSuccess(context) &&
                h.div.children(
                  h.h3("Connected to"),
                  h.ul.class("plain").children(
                    context.value.neighbors.length === 0
                      ? h.li.class("muted").children("Nothing yet")
                      : context.value.neighbors.map((n) =>
                        h.li.key(String(n.id)).children(
                          h.button.class("link").attr("type", "button").on(
                            "click",
                            GraphPageMessage.ClickedNeighbor({ id: n.id })
                          ).children(n.label),
                          " ",
                          h.span.class("muted small").children(n.kind)
                        )
                      )
                  ),
                  h.h3("Recent mentions"),
                  h.ul.class("plain").children(
                    context.value.events.slice(0, 12).map((e) =>
                      h.li.key(String(e.id)).children(
                        h.span.class("mono muted small").children(clock(e.ts)),
                        " ",
                        e.title
                      )
                    )
                  )
                ),
              h.button.class("btn").attr("type", "button").on(
                "click",
                GraphPageMessage.ClickedAskAbout({ label: selected.label })
              ).children("Ask Cairn about this")
            )
        )
      )
    )
  }
}).pipe(Component.provide([GetGraph.layer, GetNodeContext.layer]))
