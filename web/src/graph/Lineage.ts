// <gizmo-lineage>: the Graph page's lineage view. The subject sits in the middle of five columns
// read left to right: Why (tickets, pages, notes, errors) → Work (sessions, conversations,
// people, apps) → Subject → Code (repos, files, symbols) → Outcome (commits, follow-on threads).
// Cards are joined to the subject by curves with a label pill; hovering a card lights its
// relations, the drawer lists every relation and the evidence that proves it.
//
// The element draws and nothing else: the page fetches maps (GET /api/graph/map) and sets
// `.map`; a click on a card fires `picked` with that node's ref, and the page decides what
// becomes the subject. Maps are merged into one cache, and cards are keyed by node id, so a
// neighbour that becomes the subject slides into the middle instead of being redrawn.

import type { GraphMap, MapCapture, MapEdge, MapNode } from "./Transit.ts"

type Col = "why" | "work" | "subject" | "code" | "out"
type SideCol = Exclude<Col, "subject">

interface RelRef {
  readonly edge: MapEdge
  readonly label: string
}
interface Nb {
  readonly id: string
  readonly node: MapNode
  readonly rels: Array<RelRef>
  readonly ev: Set<string>
  count: number
  derived: boolean
  nameBased: boolean
  labels: Array<string>
  col: SideCol
  /** The Code or Why card a second-hop node is reached through; null for the subject's own neighbours. */
  via: string | null
}
interface View {
  readonly sid: string
  readonly nb: Map<string, Nb>
  readonly cols: Record<SideCol, Array<Nb>>
  readonly nestedIn: Map<string, string>
  readonly counts: Map<string, number>
}
interface Item {
  readonly key: string
  readonly col: Col
  readonly w: number
  readonly h: number
  readonly r: Nb | null
  readonly subject: boolean
  readonly more: number
  x: number
  y: number
  lane: number
}
interface Bounds {
  x: number
  y: number
  w: number
  h: number
}
interface Layout {
  readonly items: Array<Item>
  readonly byKey: Map<string, Item>
  readonly cols: Record<Col, Array<Item>>
  readonly headY: number
  readonly bounds: Bounds
}
interface Pt {
  x: number
  y: number
}
interface Ev {
  readonly key: string
  readonly app: string
  readonly title: string
  readonly when: string
  readonly ts: number
}
interface Proof extends Ev {
  readonly proves: Set<string>
}
interface Group {
  readonly node: MapNode
  readonly edge: MapEdge
}

// ---- geometry ----
const CW = 176
const CH = 92
const SW = 212
const SH = 160
const GX = 56
const GY = 14
const DISC = 26
const SYM_ROW = 24
const MORE_H = 44
const CAP = 6
const LANE = 6
const DRAWER_W = 330
const MIN_K = 0.3
const MAX_K = 2
const FIT_MIN_K = 0.78
const FIT_PAD = 24
const STAGE_MIN = 360
const STAGE_MAX = 620

const COLS: ReadonlyArray<Col> = ["why", "work", "subject", "code", "out"]
const SIDE_COLS: ReadonlyArray<SideCol> = ["why", "work", "code", "out"]
const X: Record<Col, number> = (() => {
  const subject = -SW / 2
  const work = subject - GX - CW
  const why = work - GX - CW
  const code = SW / 2 + GX
  const out = code + CW + GX
  return { why, work, subject, code, out }
})()

const COL_META: Record<Col, { readonly title: string; readonly sub: string }> = {
  why: { title: "Why", sub: "Tickets, pages, notes, errors" },
  work: { title: "Work", sub: "Sessions, conversations, people" },
  subject: { title: "Subject", sub: "What you are looking at" },
  code: { title: "Code", sub: "Files and the symbols in them" },
  out: { title: "Outcome", sub: "Commits, PRs, follow-on threads" }
}
const COL_OF: Record<string, SideCol> = {
  thread: "why",
  ticket: "why",
  page: "why",
  note: "why",
  error: "why",
  issue: "why",
  document: "why",
  session: "work",
  prompt: "work",
  pack: "work",
  conversation: "work",
  meeting: "work",
  person: "work",
  app: "work",
  domain: "work",
  repo: "code",
  file: "code",
  symbol: "code",
  commit: "out",
  pr: "out"
}
const ORDER: Record<SideCol, ReadonlyArray<string>> = {
  why: ["thread", "ticket", "issue", "page", "document", "note", "error"],
  work: ["prompt", "session", "pack", "conversation", "meeting", "person", "app", "domain"],
  code: ["repo", "file", "symbol"],
  out: ["pr", "commit", "thread"]
}
const KIND_ORDER = [
  "thread",
  "ticket",
  "issue",
  "page",
  "document",
  "note",
  "error",
  "prompt",
  "session",
  "pack",
  "conversation",
  "meeting",
  "person",
  "app",
  "domain",
  "repo",
  "file",
  "symbol",
  "pr",
  "commit"
]
const KIND: Record<string, readonly [string, string]> = {
  thread: ["Thread", "Threads"],
  ticket: ["Ticket", "Tickets"],
  issue: ["Issue", "Issues"],
  page: ["Page", "Pages"],
  document: ["Document", "Documents"],
  note: ["Note", "Notes"],
  error: ["Error", "Errors"],
  prompt: ["Prompt", "Prompts"],
  session: ["Agent session", "Sessions"],
  pack: ["Context pack", "Packs"],
  conversation: ["Conversation", "Conversations"],
  meeting: ["Meeting", "Meetings"],
  person: ["Person", "People"],
  app: ["App", "Apps"],
  domain: ["Site", "Sites"],
  repo: ["Repository", "Repos"],
  file: ["File", "Files"],
  symbol: ["Symbol", "Symbols"],
  pr: ["Pull request", "PRs"],
  commit: ["Commit", "Commits"]
}
const kindName = (k: string): string => KIND[k]?.[0] ?? (k ? k[0]!.toUpperCase() + k.slice(1) : "Item")
const kindPlural = (k: string): string => KIND[k]?.[1] ?? kindName(k)

// Edge headings read from `from`'s side; these are how they read from `to`'s side
// (mirrors `Rel::heading(false)` in src/graph.rs). Rels missing here read the same both ways.
const TO_SIDE: Record<string, string> = {
  mentions: "Mentioned in",
  part_of: "Includes",
  anchors: "Anchored by",
  discussed_in: "Discussed here",
  with: "In conversations",
  defines: "Defined in",
  calls: "Called by",
  modifies: "Modified by",
  follows: "Followed by",
  implements: "Implemented by",
  asked_for: "Asked for in",
  decided_in: "Led to"
}

// Why links: what a change was for, asked by, or decided in. Drawn heavier than the rest.
const WHY = new Set(["implements", "asked_for", "decided_in"])

// ---- icons (static SVG path strings) ----
const ICON: Record<string, string> = {
  file: "<path d=\"M4 1.5h5.5l3 3v10H4z\"/><path d=\"M9.5 1.5v3h3\"/>",
  page: "<rect x=\"3\" y=\"1.5\" width=\"10\" height=\"13\" rx=\"1\"/><path d=\"M5.5 5h5M5.5 7.5h5M5.5 10h3\"/>",
  document: "<path d=\"M3.5 1.5h6l3 3v10h-9z\"/><path d=\"M9.5 1.5v3h3M5.5 8h5M5.5 10.5h5\"/>",
  ticket:
    "<path d=\"M1.5 4.5h13v2a1.5 1.5 0 0 0 0 3v2h-13v-2a1.5 1.5 0 0 0 0-3z\"/><path d=\"M10 5v6\" stroke-dasharray=\"1.2 1.6\"/>",
  issue: "<circle cx=\"8\" cy=\"8\" r=\"6\"/><circle cx=\"8\" cy=\"8\" r=\"1.2\"/>",
  pr:
    "<circle cx=\"4\" cy=\"3.5\" r=\"1.6\"/><circle cx=\"4\" cy=\"12.5\" r=\"1.6\"/><circle cx=\"12\" cy=\"12.5\" r=\"1.6\"/><path d=\"M4 5.1v5.8M12 10.9V6.5a2 2 0 0 0-2-2H7.5M9 3l-1.5 1.5L9 6\"/>",
  commit: "<circle cx=\"8\" cy=\"8\" r=\"2.6\"/><path d=\"M1 8h4.4M10.6 8H15\"/>",
  person: "<circle cx=\"8\" cy=\"5.2\" r=\"2.7\"/><path d=\"M2.5 14.5c.6-3 2.8-4.6 5.5-4.6s4.9 1.6 5.5 4.6\"/>",
  conversation: "<path d=\"M2 3h12v8H7.2L4 13.6V11H2z\"/>",
  meeting:
    "<rect x=\"1.5\" y=\"3\" width=\"13\" height=\"11\" rx=\"1.5\"/><path d=\"M1.5 6.5h13M5 1.5v3M11 1.5v3\"/>",
  session:
    "<rect x=\"1.5\" y=\"2.5\" width=\"13\" height=\"11\" rx=\"1.5\"/><path d=\"m4.5 6.3 2 1.8-2 1.8M8 10.3h3.5\"/>",
  pack: "<path d=\"M2 4.5 8 1.5l6 3v7l-6 3-6-3z\"/><path d=\"M2 4.5 8 7.5l6-3M8 7.5v7\"/>",
  error: "<path d=\"M8 2.2 14.8 13.8H1.2z\"/><path d=\"M8 6.5v3.4M8 11.7v.1\"/>",
  note: "<path d=\"M2.5 2.5h11v7l-4 4h-7z\"/><path d=\"M13.5 9.5h-4v4M5 5.5h6M5 7.5h3.5\"/>",
  symbol:
    "<path d=\"M6 2.5c-1.5 0-2 .6-2 1.8v1.6c0 .9-.5 1.6-1.5 2.1 1 .5 1.5 1.2 1.5 2.1v1.6c0 1.2.5 1.8 2 1.8M10 2.5c1.5 0 2 .6 2 1.8v1.6c0 .9.5 1.6 1.5 2.1-1 .5-1.5 1.2-1.5 2.1v1.6c0 1.2-.5 1.8-2 1.8\"/>",
  thread:
    "<circle cx=\"3.5\" cy=\"3.8\" r=\"1.6\"/><circle cx=\"12.5\" cy=\"8\" r=\"1.6\"/><circle cx=\"3.5\" cy=\"12.2\" r=\"1.6\"/><path d=\"M5.1 4.2c3.6.5 5.6 1.7 5.9 3.3M5.1 11.8c3.6-.5 5.6-1.7 5.9-3.3\"/>",
  repo: "<path d=\"M3.5 2.5h9v10H5a1.5 1.5 0 0 0 0 3h7.5\"/><path d=\"M3.5 2.5v11.5M6 5.5h4\"/>",
  app:
    "<rect x=\"1.5\" y=\"2.5\" width=\"13\" height=\"11\" rx=\"1.5\"/><path d=\"M1.5 5.5h13M3.6 4h.01M5.1 4h.01\"/>",
  domain:
    "<circle cx=\"8\" cy=\"8\" r=\"6.2\"/><path d=\"M1.8 8h12.4M8 1.8c1.8 1.7 2.6 3.8 2.6 6.2S9.8 12.5 8 14.2C6.2 12.5 5.4 10.4 5.4 8S6.2 3.5 8 1.8z\"/>"
}
const EV_ICON = "<path d=\"m2 5.2 2 2L8 3\"/>"
const CHEV = "<path d=\"m3.5 2 3 3-3 3\"/>"
const COPY_ICON =
  "<rect x=\"5\" y=\"5\" width=\"9\" height=\"9\" rx=\"1.5\"/><path d=\"M11 5V3.5A1.5 1.5 0 0 0 9.5 2h-6A1.5 1.5 0 0 0 2 3.5v6A1.5 1.5 0 0 0 3.5 11H5\"/>"
const FIT_ICON = "<path d=\"M2 6V2h4M10 2h4v4M14 10v4h-4M6 14H2v-4\"/>"
const CLOSE_ICON = "<path d=\"m3 3 8 8M11 3l-8 8\"/>"

// ---- small helpers ----
const NS = "http://www.w3.org/2000/svg"
const svgEl = <K extends keyof SVGElementTagNameMap>(
  tag: K,
  attrs: Record<string, string | number> = {},
  parent?: Element
): SVGElementTagNameMap[K] => {
  const e = document.createElementNS(NS, tag)
  for (const k in attrs) e.setAttribute(k, String(attrs[k]))
  if (parent) parent.appendChild(e)
  return e
}
type Kid = Node | string | null | false | undefined | ReadonlyArray<Kid>
function appendKids(e: Element, k: Kid): void {
  if (k === null || k === undefined || k === false) return
  if (Array.isArray(k)) (k as ReadonlyArray<Kid>).forEach((x) => appendKids(e, x))
  else e.append(k as Node | string)
}
const htmlEl = (tag: string, attrs: Record<string, string> = {}, ...kids: Array<Kid>): HTMLElement => {
  const e = document.createElement(tag)
  for (const k in attrs) {
    if (k === "class") e.className = attrs[k]!
    else e.setAttribute(k, attrs[k]!)
  }
  appendKids(e, kids)
  return e
}
/** Replaces `e`'s children, skipping empty kids. */
const fill = (e: Element, ...kids: Array<Kid>): void => {
  e.replaceChildren()
  appendKids(e, kids)
}
const button = (attrs: Record<string, string>, ...kids: Array<Kid>): HTMLButtonElement =>
  htmlEl("button", { type: "button", ...attrs }, ...kids) as HTMLButtonElement
/** An inline icon; `paths` is one of the static strings above. */
const glyph = (paths: string, cls: string, box = 16, width = 1.3): SVGSVGElement => {
  const s = svgEl("svg", {
    class: cls,
    viewBox: `0 0 ${box} ${box}`,
    fill: "none",
    stroke: "currentColor",
    "stroke-width": width,
    "stroke-linecap": "round",
    "stroke-linejoin": "round",
    "aria-hidden": "true"
  })
  s.innerHTML = paths
  return s
}
const icon = (kind: string): SVGSVGElement => glyph(ICON[kind] ?? ICON.note!, "lg-ic")
const clip = (s: string, n: number) => (s.length > n ? s.slice(0, n - 1).trimEnd() + "…" : s)
const DAY = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"]
const pad2 = (n: number) => String(n).padStart(2, "0")
const dhm = (t: number) => {
  const d = new Date(t)
  return `${DAY[d.getDay()]} ${pad2(d.getHours())}:${pad2(d.getMinutes())}`
}
const bez = (a: Pt, b: Pt) => {
  const dx = (b.x - a.x) / 2
  return `C${a.x + dx} ${a.y} ${b.x - dx} ${b.y} ${b.x} ${b.y}`
}
const mid = (a: Pt, b: Pt): Pt => ({ x: (a.x + b.x) / 2, y: (a.y + b.y) / 2 })
const plural = (n: number, one: string, many = one + "s") => `${n} ${n === 1 ? one : many}`

export class GizmoLineage extends HTMLElement {
  private nodes = new Map<string, MapNode>()
  private adj = new Map<string, Array<MapEdge>>()
  private edges: Array<MapEdge> = []
  private edgeKeys = new Set<string>()
  private caps: Record<string, MapCapture> = {}
  private fileOf = new Map<string, string>()

  private subject: string | null = null
  private prevSubject: string | null = null
  private hiddenKinds = new Set<string>()
  private toggledFiles = new Set<string>()
  private expandedCols = new Set<SideCol>()
  private drawerOpen = false
  private hover: string | null = null
  private view: View | null = null
  private lay: Layout | null = null
  private cam = { x: 0, y: 0, k: 1 }
  private cardEls = new Map<string, HTMLElement>()
  private drag: { x: number; y: number; cx: number; cy: number } | null = null
  private mm: { s: number; ox: number; oy: number } | null = null
  private mmDrag = false

  private revealTimer = 0
  private hoverTimer = 0
  private toastTimer = 0
  private resizeTimer = 0
  private resize: ResizeObserver | null = null
  private lastSize = ""

  private built = false
  private pendingMap: GraphMap | null = null
  private bar!: HTMLElement
  private chips!: HTMLElement
  private stage!: HTMLElement
  private canvas!: HTMLElement
  private world!: HTMLElement
  private edgesSvg!: SVGSVGElement
  private portsSvg!: SVGSVGElement
  private pillsEl!: HTMLElement
  private colsEl!: HTMLElement
  private cardsEl!: HTMLElement
  private hovercard!: HTMLElement
  private zlabel!: HTMLElement
  private minimap!: SVGSVGElement
  private drawer!: HTMLElement
  private toastEl!: HTMLElement
  private live!: HTMLElement
  private emptyEl!: HTMLElement

  /** The latest map for the subject; merged into what the element already holds. */
  set map(m: GraphMap | null) {
    if (m === null) return
    if (!this.isConnected || !this.built) {
      this.pendingMap = m
      return
    }
    this.show(m)
  }

  connectedCallback() {
    if (!this.built) this.build()
    this.resize ??= new ResizeObserver(() => this.onResize())
    this.resize.observe(this.canvas)
    if (this.pendingMap !== null) {
      const m = this.pendingMap
      this.pendingMap = null
      this.show(m)
    }
  }

  disconnectedCallback() {
    this.resize?.disconnect()
    clearTimeout(this.revealTimer)
    clearTimeout(this.hoverTimer)
    clearTimeout(this.toastTimer)
    clearTimeout(this.resizeTimer)
    this.drag = null
    this.mmDrag = false
  }

  private reduced() {
    return matchMedia("(prefers-reduced-motion: reduce)").matches || this.closest(".reduce-motion") !== null
  }

  // ---- DOM, built once ----
  private build() {
    this.built = true
    this.classList.add("lineage-view")

    this.chips = htmlEl("div", { class: "lg-chips", role: "group", "aria-label": "Filter by kind" })
    const fit = button({ class: "lg-btn", title: "Fit everything in view" }, glyph(FIT_ICON, "", 16, 1.4), "Fit")
    fit.addEventListener("click", () => this.fitView(true))
    this.bar = htmlEl(
      "div",
      { class: "lg-bar" },
      htmlEl(
        "p",
        { class: "lg-hint" },
        "Click a card to make it the subject."
      ),
      this.chips,
      fit
    )
    // filled in below, once the zoom buttons exist
    this.chips.addEventListener("click", (e) => {
      const b = (e.target as Element).closest<HTMLElement>(".lg-chip")
      const k = b?.dataset.kind
      if (!k) return
      if (this.hiddenKinds.has(k)) this.hiddenKinds.delete(k)
      else this.hiddenKinds.add(k)
      this.render(true)
      this.renderChips()
      this.chips.querySelector<HTMLElement>(`[data-kind="${CSS.escape(k)}"]`)?.focus()
    })

    this.edgesSvg = svgEl("svg", { class: "lg-layer lg-edges", "aria-hidden": "true" })
    this.colsEl = htmlEl("div", { class: "lg-layer lg-cols", "aria-hidden": "true" })
    this.pillsEl = htmlEl("div", { class: "lg-layer lg-pills", "aria-hidden": "true" })
    this.cardsEl = htmlEl("div", { class: "lg-cards" })
    this.portsSvg = svgEl("svg", { class: "lg-layer lg-ports", "aria-hidden": "true" })
    this.world = htmlEl(
      "div",
      { class: "lg-world" },
      this.edgesSvg,
      this.colsEl,
      this.pillsEl,
      this.cardsEl,
      this.portsSvg
    )
    this.canvas = htmlEl("div", { class: "lg-canvas", tabindex: "0", "aria-label": "Lineage canvas" }, this.world)
    this.emptyEl = htmlEl("div", { class: "lg-loading" }, "Loading the graph")
    this.canvas.append(this.emptyEl)

    this.hovercard = htmlEl("div", { class: "lg-hovercard", role: "tooltip" })
    const zout = button(
      { "aria-label": "Zoom out" },
      glyph("<path d=\"M2 6h8\"/>", "", 12, 1.5)
    )
    const zin = button(
      { "aria-label": "Zoom in" },
      glyph("<path d=\"M2 6h8M6 2v8\"/>", "", 12, 1.5)
    )
    this.zlabel = htmlEl("span", {}, "100%")
    zout.addEventListener("click", () => this.zoomAt(1 / 1.2, this.viewW() / 2, this.canvas.clientHeight / 2, true))
    zin.addEventListener("click", () => this.zoomAt(1.2, this.viewW() / 2, this.canvas.clientHeight / 2, true))
    const zoomctl = htmlEl("div", { class: "lg-zoom" }, zout, this.zlabel, zin)
    this.bar.insertBefore(zoomctl, fit)
    this.minimap = svgEl("svg", {
      class: "lg-minimap",
      role: "img",
      "aria-label": "Minimap. Click to move the view."
    })
    this.drawer = htmlEl("aside", { class: "lg-drawer", "aria-label": "Inspector" })
    this.drawer.inert = true
    this.toastEl = htmlEl("div", { class: "lg-toast", role: "status", "aria-live": "polite" })
    this.live = htmlEl("div", { class: "lg-sr", "aria-live": "polite" })
    this.stage = htmlEl(
      "div",
      { class: "lg-stage" },
      this.canvas,
      this.hovercard,
      this.minimap,
      this.drawer,
      this.toastEl,
      this.live
    )
    this.replaceChildren(this.bar, this.stage)

    this.stage.addEventListener("transitionend", (e) => {
      if (e.target === this.stage) this.renderMinimap()
    })
    this.bindCanvas()
    this.bindMinimap()
    this.cardsEl.addEventListener("click", (e) => this.onCardClick(e))
    this.drawer.addEventListener("click", (e) => this.onDrawerClick(e))
    this.addEventListener("keydown", (e) => this.onKey(e))
  }

  // ---- data ----
  private show(m: GraphMap) {
    for (const n of m.nodes) {
      this.nodes.set(n.id, n)
      if (!this.adj.has(n.id)) this.adj.set(n.id, [])
    }
    for (const e of m.edges) {
      const k = `${e.from}|${e.to}|${e.rel}`
      if (this.edgeKeys.has(k) || e.from === e.to || !this.nodes.has(e.from) || !this.nodes.has(e.to)) continue
      this.edgeKeys.add(k)
      this.edges.push(e)
      this.adj.get(e.from)!.push(e)
      this.adj.get(e.to)!.push(e)
    }
    Object.assign(this.caps, m.captures)
    this.indexSymbols()
    if (!this.nodes.has(m.start)) return
    this.emptyEl.remove()

    const prev = this.subject
    if (prev === m.start) {
      // Same subject, more data: redraw in place.
      this.render(true)
      this.renderChips()
      this.renderDrawer()
      return
    }
    this.prevSubject = prev
    this.subject = m.start
    this.toggledFiles.clear()
    this.expandedCols.clear()
    this.hover = null
    this.hideHovercard()
    this.render(prev !== null)
    this.renderChips()
    this.renderDrawer()
    this.fitView(prev !== null)
    if (prev !== null && this.contains(document.activeElement)) {
      this.cardEls.get(m.start)?.querySelector<HTMLElement>(".lg-main")?.focus({ preventScroll: true })
    }
    this.live.textContent = `${this.titleOf(this.node(m.start))} is now the subject`
  }

  /** Which file card each known symbol nests under: its `defines` edge, else its key's file name. */
  private indexSymbols() {
    this.fileOf.clear()
    const fileByKey = new Map<string, string>()
    for (const n of this.nodes.values()) if (n.kind === "file") fileByKey.set(n.ref.key.toLowerCase(), n.id)
    for (const n of this.nodes.values()) {
      if (n.kind !== "symbol") continue
      const def = (this.adj.get(n.id) ?? []).find((e) =>
        e.rel === "defines" && e.to === n.id && this.nodes.get(e.from)?.kind === "file"
      )
      if (def) {
        this.fileOf.set(n.id, def.from)
        continue
      }
      const path = n.ref.key.split("#")[0] ?? ""
      const base = (path.split("/").pop() ?? "").toLowerCase()
      const f = base ? fileByKey.get(base) : undefined
      if (f) this.fileOf.set(n.id, f)
    }
  }

  private node(id: string) {
    return this.nodes.get(id)!
  }

  private relLabel(e: MapEdge, viewer: string) {
    return viewer === e.from ? e.heading : (TO_SIDE[e.rel] ?? e.heading)
  }

  private capOf(ev: string): MapCapture | null {
    const m = /^#(\d+)$/.exec(ev)
    return m ? this.caps[m[1]!] ?? null : null
  }

  private resolveEv(ev: string): Ev {
    const c = this.capOf(ev)
    if (c) return { key: ev, app: c.app || kindName(c.kind), title: c.title || ev, when: dhm(c.ts), ts: c.ts }
    let m: RegExpExecArray | null
    const other = (app: string, title: string): Ev => ({ key: ev, app, title, when: "", ts: Infinity })
    if ((m = /^commit (\w+)$/.exec(ev))) return other("git", `Commit ${m[1]}`)
    if ((m = /^pack #?(\d+)$/.exec(ev))) return other("Context pack", `Pack #${m[1]} given to an agent`)
    if ((m = /^session (\w+)$/.exec(ev))) return other("Agent", `Agent session ${m[1]}`)
    if (ev === "code index") return other("Code index", "Found in the code index")
    if ((m = /^git log ×(\d+)$/.exec(ev))) return other("git", `Changed together in ${plural(Number(m[1]), "commit")}`)
    return other("Gizmo", ev)
  }

  private nodeCaptures(id: string): Array<MapCapture> {
    const caps = new Map<number, MapCapture>()
    for (const e of this.adj.get(id) ?? []) {
      for (const ev of e.evidence) {
        const c = this.capOf(ev)
        if (c) caps.set(c.id, c)
      }
    }
    return [...caps.values()].sort((a, b) => a.ts - b.ts)
  }

  private symbolsOf(fileId: string): Array<MapNode> {
    const out: Array<MapNode> = []
    for (const [sym, f] of this.fileOf) if (f === fileId) out.push(this.node(sym))
    return out.sort((a, b) => a.label.localeCompare(b.label))
  }

  private titleOf(n: MapNode) {
    if (n.kind === "commit") return n.label.replace(/^\w+\s+/, "") || n.label
    return n.label || n.ref.label || n.ref.key
  }

  private shortLabel(n: MapNode) {
    if (n.kind === "commit") return n.label.split(/\s+/)[0] ?? n.label
    return clip(this.titleOf(n), 30)
  }

  /** One mono line of facts, all derived from edges and captures. */
  private meta(n: MapNode): string {
    const es = this.adj.get(n.id) ?? []
    const caps = this.nodeCaptures(n.id)
    const last = caps[caps.length - 1]
    const parts: Array<string> = []
    if (n.kind === "commit") {
      const sha = n.label.split(/\s+/)[0]
      if (sha) parts.push(sha)
    }
    const edited = es.filter((e) => e.rel === "edited").reduce((s, e) => s + Math.max(1, e.count), 0)
    if (edited > 0) parts.push(`edited ${edited}x`)
    if (n.kind === "app") {
      const seen = es.reduce((s, e) => s + Math.max(1, e.count), 0)
      if (seen > 0) parts.push(plural(seen, "capture"))
    }
    if (last) {
      parts.push(n.kind === "commit" || n.kind === "app" ? dhm(last.ts) : `${last.app || kindName(last.kind)} · ${dhm(last.ts)}`)
    } else {
      const lastTs = es.reduce((m, e) => Math.max(m, e.last), 0)
      if (lastTs > 0) parts.push(dhm(lastTs))
    }
    if (!parts.length) {
      const ev = new Set(es.flatMap((e) => e.evidence)).size
      parts.push(ev ? plural(ev, "piece") + " of evidence" : kindName(n.kind))
    }
    return parts.join(" · ")
  }

  // ---- view model: the subject's neighbourhood in five columns ----
  private neighbourhood(sid: string): Map<string, Nb> {
    const m = new Map<string, Nb>()
    for (const e of this.adj.get(sid) ?? []) {
      const nid = e.from === sid ? e.to : e.from
      const node = this.nodes.get(nid)
      if (nid === sid || !node) continue
      let r = m.get(nid)
      if (!r) {
        r = { id: nid, node, rels: [], ev: new Set(), count: 0, derived: false, nameBased: false, labels: [], col: "work", via: null }
        m.set(nid, r)
      }
      r.rels.push({ edge: e, label: this.relLabel(e, sid) })
      e.evidence.forEach((x) => r.ev.add(x))
      r.count += Math.max(1, e.count)
    }
    for (const r of m.values()) {
      r.derived = r.rels.every((x) => x.edge.derived)
      r.nameBased = r.derived && r.rels.every((x) => x.edge.rel === "calls")
      r.labels = [...new Set(r.rels.map((x) => x.label))]
      r.col = this.colOf(r)
    }
    return m
  }

  private colOf(r: Nb): SideCol {
    const n = r.node
    if (n.kind === "thread") return r.rels.some((x) => x.edge.rel === "follows" && x.edge.from === n.id) ? "out" : "why"
    return COL_OF[n.kind] ?? "work"
  }

  private buildView(sid: string): View {
    const nb = this.neighbourhood(sid)
    const all = [...nb.values(), ...this.secondHop(sid, nb)]
    const counts = new Map<string, number>()
    for (const r of all) counts.set(r.node.kind, (counts.get(r.node.kind) ?? 0) + 1)

    // Symbols whose file card is on screen nest inside that card instead of getting their own.
    const shownFiles = new Set(this.hiddenKinds.has("file") ? [] : all.filter((r) => r.node.kind === "file").map((r) => r.id))
    const nestedIn = new Map<string, string>()
    for (const r of all) {
      const f = r.node.kind === "symbol" ? this.fileOf.get(r.id) : undefined
      if (f && shownFiles.has(f)) nestedIn.set(r.id, f)
    }
    const cols: Record<SideCol, Array<Nb>> = { why: [], work: [], code: [], out: [] }
    for (const r of all) {
      if (this.hiddenKinds.has(r.node.kind) || nestedIn.has(r.id)) continue
      cols[r.col].push(r)
    }
    for (const c of SIDE_COLS) {
      const rank = (k: string) => {
        const i = ORDER[c].indexOf(k)
        return i < 0 ? ORDER[c].length : i
      }
      cols[c].sort((a, b) =>
        Number(a.via !== null) - Number(b.via !== null) || rank(a.node.kind) - rank(b.node.kind) ||
        b.count - a.count || a.node.label.localeCompare(b.node.label)
      )
    }
    return { sid, nb, cols, nestedIn, counts }
  }

  /**
   * Nodes one hop past a shown card: commits that modify a Code card go to Outcome, threads
   * that follow or are part of a Why card go to Outcome. Why links reach back too: the prompt
   * that asked for a Code card goes to Work, and the notes, documents and conversations an
   * Outcome commit was decided in go to their own column. (Symbols fold under their file.)
   */
  private secondHop(sid: string, nb: Map<string, Nb>): Array<Nb> {
    const out = new Map<string, Nb>()
    for (const r of nb.values()) {
      if (this.hiddenKinds.has(r.node.kind)) continue
      const fromCode = r.col === "code", fromWhy = r.col === "why", fromOut = r.col === "out"
      if (!fromCode && !fromWhy && !fromOut) continue
      for (const e of this.adj.get(r.id) ?? []) {
        const oid = e.from === r.id ? e.to : e.from
        if (oid === sid || nb.has(oid)) continue
        const node = this.nodes.get(oid)
        if (!node) continue
        const col: SideCol | null = fromCode && e.rel === "modifies" && node.kind === "commit"
          ? "out"
          : fromWhy && (e.rel === "follows" || e.rel === "part_of") && node.kind === "thread"
          ? "out"
          : fromCode && e.rel === "asked_for"
          ? "work"
          : fromOut && e.rel === "decided_in"
          ? (COL_OF[node.kind] ?? "why")
          : null
        if (col === null) continue
        let h = out.get(oid)
        if (!h) {
          h = { id: oid, node, rels: [], ev: new Set(), count: 0, derived: false, nameBased: false, labels: [], col, via: r.id }
          out.set(oid, h)
        }
        if (h.via !== r.id) continue
        h.rels.push({ edge: e, label: this.relLabel(e, r.id) })
        e.evidence.forEach((x) => h.ev.add(x))
        h.count += Math.max(1, e.count)
      }
    }
    for (const h of out.values()) {
      h.derived = h.rels.every((x) => x.edge.derived)
      h.nameBased = h.derived && h.rels.every((x) => x.edge.rel === "calls")
      h.labels = [...new Set(h.rels.map((x) => x.label))]
    }
    return [...out.values()]
  }

  private isExpanded(fid: string, view: View) {
    const auto = [...view.nestedIn.values()].includes(fid)
    return auto !== this.toggledFiles.has(fid)
  }

  private cardHeight(r: Nb, view: View) {
    if (r.node.kind !== "file") return CH
    const syms = this.symbolsOf(r.id)
    if (!syms.length) return CH
    return CH + DISC + (this.isExpanded(r.id, view) ? syms.length * SYM_ROW : 0)
  }

  // ---- layout: deterministic columns; Work and Code leave a corridor for far lanes ----
  private stack(col: SideCol, list: Array<Nb>, corridor: number, view: View): Array<Item> {
    let shown = list
    let more = 0
    if (list.length > CAP && !this.expandedCols.has(col)) {
      shown = list.slice(0, CAP)
      more = list.length - CAP
    }
    const items: Array<Item> = shown.map((r) => ({
      key: r.id,
      r,
      col,
      w: CW,
      h: this.cardHeight(r, view),
      subject: false,
      more: 0,
      x: X[col],
      y: 0,
      lane: 0
    }))
    if (more) items.push({ key: "more:" + col, r: null, col, w: CW, h: MORE_H, subject: false, more, x: X[col], y: 0, lane: 0 })

    if (corridor > 0 && items.length) {
      const split = Math.ceil(items.length / 2)
      const top = items.slice(0, split), bottom = items.slice(split)
      let y = -corridor / 2
      for (let i = top.length - 1; i >= 0; i--) {
        y -= top[i]!.h
        top[i]!.y = y
        y -= GY
      }
      y = corridor / 2
      for (const it of bottom) {
        it.y = y
        y += it.h + GY
      }
    } else {
      const total = items.reduce((s, it) => s + it.h, 0) + GY * Math.max(0, items.length - 1)
      let y = -total / 2
      for (const it of items) {
        it.y = y
        y += it.h + GY
      }
    }
    return items
  }

  private layout(view: View): Layout {
    const corr = (n: number) => (n ? Math.max(40, n * LANE + 28) : 0)
    const subj: Item = {
      key: view.sid,
      subject: true,
      col: "subject",
      r: null,
      more: 0,
      x: -SW / 2,
      y: -SH / 2,
      w: SW,
      h: SH,
      lane: 0
    }
    const why = this.stack("why", view.cols.why, 0, view)
    const out = this.stack("out", view.cols.out, 0, view)
    const direct = (list: Array<Item>) => list.filter((i) => i.r !== null && i.r.via === null).length
    const work = this.stack("work", view.cols.work, corr(direct(why)), view)
    const code = this.stack("code", view.cols.code, corr(direct(out)), view)
    const cols: Record<Col, Array<Item>> = { why, work, subject: [subj], code, out }
    const items: Array<Item> = []
    const byKey = new Map<string, Item>()
    for (const c of COLS) {
      for (const it of cols[c]) {
        items.push(it)
        byKey.set(it.key, it)
      }
    }
    const minY = Math.min(...items.map((i) => i.y), -40)
    const maxY = Math.max(...items.map((i) => i.y + i.h), 40)
    const headY = minY - 56
    const x0 = X.why - 16, x1 = X.out + CW + 16
    return { items, byKey, cols, headY, bounds: { x: x0, y: headY - 8, w: x1 - x0, h: maxY + 16 - (headY - 8) } }
  }

  private port(it: Item, side: "l" | "r"): Pt {
    const x = side === "r" ? it.x + it.w : it.x
    if (it.subject) return { x, y: 0 }
    return { x, y: it.y + Math.min(it.h, CH) / 2 }
  }

  // ---- rendering ----
  private render(animate: boolean) {
    const sid = this.subject
    if (sid === null) return
    const active = document.activeElement
    const focusedKey = active instanceof Element && this.cardsEl.contains(active)
      ? active.closest<HTMLElement>(".lg-card")?.dataset.key
      : undefined
    const view = this.buildView(sid)
    const L = this.layout(view)
    this.view = view
    this.lay = L
    const reduced = this.reduced()
    this.classList.toggle("lg-reduced", reduced)
    const anim = animate && !reduced

    const seen = new Set<string>()
    for (const it of L.items) {
      seen.add(it.key)
      let el = this.cardEls.get(it.key)
      const fresh = !el
      if (!el) {
        el = htmlEl("div", {})
        el.dataset.key = it.key
        this.bindCard(el)
        this.cardEls.set(it.key, el)
        this.cardsEl.appendChild(el)
        el.style.transition = "none"
      }
      el.className = "lg-card" + (it.subject ? " subject" : "") + (it.more ? " more-card" : "")
      el.style.pointerEvents = ""
      el.replaceChildren(...this.cardBody(it, view))
      el.style.transform = `translate(${it.x}px,${it.y}px)`
      el.style.width = it.w + "px"
      el.style.height = it.h + "px"
      if (fresh) {
        if (anim) el.classList.add("entering")
        void el.offsetWidth
        el.style.transition = ""
        if (anim) {
          const born = el
          requestAnimationFrame(() => born.classList.remove("entering"))
        }
      }
    }
    for (const [k, el] of this.cardEls) {
      if (seen.has(k)) continue
      this.cardEls.delete(k)
      if (anim) {
        el.classList.add("leaving")
        el.style.pointerEvents = "none"
        setTimeout(() => el.remove(), 320)
      } else el.remove()
    }

    this.renderEdges(view, L)
    this.renderHeaders(view, L)
    this.revealLayers(anim)
    this.setHover(this.hover && L.byKey.has(this.hover) ? this.hover : null)
    this.renderMinimap()
    if (focusedKey) {
      const el = this.cardEls.get(focusedKey)
      if (el && !el.contains(document.activeElement)) el.querySelector<HTMLElement>(".lg-main")?.focus({ preventScroll: true })
    }
  }

  private kindLine(n: MapNode, ...extra: Array<Kid>) {
    return htmlEl("span", { class: "lg-k" }, icon(n.kind), htmlEl("span", {}, kindName(n.kind)), ...extra)
  }

  private cardBody(it: Item, view: View): Array<Node> {
    if (it.more) {
      const col = it.col
      const b = button(
        { class: "lg-main", "data-more": col, "aria-label": `Show ${it.more} more in ${COL_META[col].title}` },
        htmlEl("span", { class: "lg-more-t" }, `+${it.more} more`),
        htmlEl("span", { class: "lg-more-s" }, "show all")
      )
      return [b]
    }
    if (it.subject) {
      const n = this.node(it.key)
      const caps = this.nodeCaptures(n.id).length
      const meta = this.meta(n)
      return [
        button(
          {
            class: "lg-main",
            "aria-label":
              `${this.titleOf(n)}, ${kindName(n.kind)}. Current subject with ${view.nb.size} related items. Press Enter to open the inspector.`
          },
          this.kindLine(n, htmlEl("span", { class: "lg-tag" }, "SUBJECT")),
          htmlEl("span", { class: "lg-t" }, this.titleOf(n)),
          meta && htmlEl("span", { class: "lg-m" }, meta),
          htmlEl(
            "span",
            { class: "lg-foot" },
            htmlEl("span", {}, `${view.nb.size} related · ${plural(caps, "capture")}`),
            htmlEl("span", { class: "lg-insp" }, this.drawerOpen ? "Close" : "Inspect")
          )
        )
      ]
    }
    const r = it.r!
    const n = r.node
    const meta = this.meta(n)
    const aria = `${this.titleOf(n)}, ${kindName(n.kind)}. ${r.labels.join(", ")}${r.derived ? ", probable" : ""}. ${
      plural(r.ev.size, "piece")
    } of evidence. Press Enter to make it the subject.`
    const out: Array<Node> = [
      button(
        { class: "lg-main", "aria-label": aria },
        this.kindLine(
          n,
          htmlEl(
            "span",
            { class: "lg-ev", title: `${plural(r.ev.size, "piece")} of evidence` },
            glyph(EV_ICON, "", 10, 1.1),
            String(r.ev.size)
          )
        ),
        htmlEl("span", { class: "lg-t" }, this.titleOf(n)),
        meta && htmlEl("span", { class: "lg-m" }, meta)
      )
    ]
    if (n.kind === "file") {
      const syms = this.symbolsOf(n.id)
      if (syms.length) {
        const open = this.isExpanded(it.key, view)
        const count = plural(syms.length, "symbol")
        out.push(
          button(
            { class: "lg-disc", "aria-expanded": String(open), "aria-label": `${count} in ${n.label}` },
            glyph(CHEV, "", 10, 1.4),
            htmlEl("span", {}, count)
          )
        )
        if (open) {
          for (const s of syms) {
            const nested = view.nb.get(s.id)
            const tag = nested && view.nestedIn.has(s.id) ? htmlEl("span", { class: "lg-rt" }, nested.labels[0] ?? "") : null
            out.push(
              button(
                { class: "lg-sym", "data-id": s.id, "aria-label": `Symbol ${s.label}. Make it the subject` },
                htmlEl("span", { class: "lg-sym-n" }, s.label),
                tag
              )
            )
          }
        }
      }
    }
    return out
  }

  private pill(labels: ReadonlyArray<string>, derived: boolean, nameBased: boolean, at: Pt, extra: string) {
    const h = (labels[0] ?? "") + (labels.length > 1 ? ` +${labels.length - 1}` : "")
    const p = htmlEl(
      "div",
      { class: "lg-pill" + (derived ? " der" : "") + extra },
      htmlEl("span", { class: "lg-h" }, h),
      derived && htmlEl("span", { class: "lg-pr" }, nameBased ? "name-based" : "probable")
    )
    p.style.left = at.x + "px"
    p.style.top = at.y + "px"
    return p
  }

  private renderEdges(view: View, L: Layout) {
    const paths: Array<SVGPathElement> = []
    const nbPaths: Array<SVGPathElement> = []
    const ports: Array<SVGCircleElement> = []
    const pills: Array<HTMLElement> = []
    const SL: Pt = { x: -SW / 2, y: 0 }, SR: Pt = { x: SW / 2, y: 0 }
    const real = (c: Col) => L.cols[c].filter((i) => i.r !== null && i.r.via === null)
    const setLanes = (list: Array<Item>) => {
      list.forEach((it, i) => {
        it.lane = (i - (list.length - 1) / 2) * LANE
      })
    }
    setLanes(real("why"))
    setLanes(real("out"))

    const add = (it: Item, d: string, at: Pt, P: Pt) => {
      const r = it.r!
      const why = r.rels.some((x) => WHY.has(x.edge.rel))
      const path = svgEl("path", { class: "se" + (r.derived ? " der" : "") + (why ? " why" : ""), d })
      path.dataset.k = it.key
      paths.push(path)
      const pill = this.pill(r.labels, r.derived, r.nameBased, at, "")
      pill.dataset.k = it.key
      pills.push(pill)
      const c = svgEl("circle", { cx: P.x, cy: P.y, r: 3.5 })
      c.dataset.k = it.key
      ports.push(c)
    }
    for (const it of real("why")) {
      const P = this.port(it, "r"), c0 = { x: X.work - 16, y: it.lane }, c1 = { x: X.work + CW + 16, y: it.lane }
      add(it, `M${P.x} ${P.y}${bez(P, c0)}L${c1.x} ${c1.y}${bez(c1, SL)}`, mid(P, c0), P)
    }
    for (const it of real("work")) {
      const P = this.port(it, "r")
      add(it, `M${P.x} ${P.y}${bez(P, SL)}`, mid(P, SL), P)
    }
    for (const it of real("code")) {
      const P = this.port(it, "l")
      add(it, `M${SR.x} ${SR.y}${bez(SR, P)}`, mid(SR, P), P)
    }
    for (const it of real("out")) {
      const P = this.port(it, "l"), c1 = { x: X.code - 16, y: it.lane }, c0 = { x: X.code + CW + 16, y: it.lane }
      add(it, `M${SR.x} ${SR.y}${bez(SR, c1)}L${c0.x} ${c0.y}${bez(c0, P)}`, mid(c0, P), P)
    }
    if (real("why").length || real("work").length) ports.push(svgEl("circle", { cx: SL.x, cy: 0, r: 4 }))
    if (real("code").length || real("out").length) ports.push(svgEl("circle", { cx: SR.x, cy: 0, r: 4 }))

    // Neighbour edges: between two visible non-subject cards. Faint until hover.
    const keyOf = (id: string): string | null => {
      if (L.byKey.has(id)) return id
      const f = view.nestedIn.get(id)
      return f && L.byKey.has(f) ? f : null
    }
    const done = new Set<string>()
    // Second-hop edges: from the card that reaches the node, quiet, with their pill.
    for (const it of L.items) {
      const r = it.r
      if (!r || r.via === null) continue
      const viaKey = L.byKey.has(r.via) ? r.via : `more:${view.nb.get(r.via)?.col ?? ""}`
      const V = L.byKey.get(viaKey)
      for (const x of r.rels) done.add([r.via, it.key].sort().join("|") + "|" + x.edge.rel)
      if (!V) continue
      // Left to right in column order, whichever end is the reaching card.
      const back = COLS.indexOf(it.col) < COLS.indexOf(V.col)
      const P = back ? this.port(it, "r") : this.port(V, "r"), Q = back ? this.port(V, "l") : this.port(it, "l")
      const why = r.rels.some((x) => WHY.has(x.edge.rel))
      const path = svgEl("path", {
        class: "hop" + (r.derived ? " der" : "") + (why ? " why" : ""),
        d: `M${P.x} ${P.y}${bez(P, Q)}`
      })
      path.dataset.a = viaKey
      path.dataset.b = it.key
      nbPaths.push(path)
      const pill = this.pill(r.labels, r.derived, r.nameBased, mid(P, Q), " hop")
      pill.dataset.a = viaKey
      pill.dataset.b = it.key
      pills.push(pill)
      const c = svgEl("circle", { cx: Q.x, cy: Q.y, r: 3 })
      c.dataset.a = viaKey
      c.dataset.b = it.key
      ports.push(c)
    }
    for (const e of this.edges) {
      if (e.from === view.sid || e.to === view.sid) continue
      const a = keyOf(e.from), b = keyOf(e.to)
      if (!a || !b || a === b) continue
      const pk = [a, b].sort().join("|") + "|" + e.rel
      if (done.has(pk)) continue
      done.add(pk)
      const A = L.byKey.get(a)!, B = L.byKey.get(b)!
      let d: string
      let at: Pt
      if (A.col === B.col) {
        const right = A.col === "code" || A.col === "out"
        const side = right ? "r" : "l", o = right ? 54 : -54
        const P = this.port(A, side), Q = this.port(B, side)
        d = `M${P.x} ${P.y}C${P.x + o} ${P.y} ${Q.x + o} ${Q.y} ${Q.x} ${Q.y}`
        at = { x: P.x + o * 0.75, y: (P.y + Q.y) / 2 }
      } else {
        const [U, V] = COLS.indexOf(A.col) < COLS.indexOf(B.col) ? [A, B] : [B, A]
        const P = this.port(U, "r"), Q = this.port(V, "l")
        d = `M${P.x} ${P.y}${bez(P, Q)}`
        at = mid(P, Q)
      }
      const path = svgEl("path", { class: "nb" + (e.derived ? " der" : "") + (WHY.has(e.rel) ? " why" : ""), d })
      path.dataset.a = a
      path.dataset.b = b
      nbPaths.push(path)
      const pill = this.pill([e.heading], e.derived, e.rel === "calls", at, " nb")
      pill.dataset.a = a
      pill.dataset.b = b
      pills.push(pill)
    }
    this.edgesSvg.replaceChildren(...nbPaths, ...paths)
    this.portsSvg.replaceChildren(...ports)
    this.pillsEl.replaceChildren(...pills)
  }

  private renderHeaders(view: View, L: Layout) {
    const out: Array<HTMLElement> = []
    for (const c of COLS) {
      const x = c === "subject" ? -SW / 2 : X[c], w = c === "subject" ? SW : CW
      const head = htmlEl(
        "div",
        { class: "lg-colhead" },
        htmlEl("span", { class: "lg-ct" }, COL_META[c].title),
        c !== "subject" && htmlEl("span", { class: "lg-cn" }, String(view.cols[c].length)),
        htmlEl("div", { class: "lg-cs" }, COL_META[c].sub)
      )
      head.style.transform = `translate(${x}px,${L.headY}px)`
      head.style.width = w + "px"
      out.push(head)
      if (c !== "subject" && !L.cols[c].length) {
        const empty = htmlEl("div", { class: "lg-empty" }, "Nothing linked")
        empty.style.transform = `translate(${x}px,-24px)`
        empty.style.width = w + "px"
        out.push(empty)
      }
    }
    this.colsEl.replaceChildren(...out)
  }

  private revealLayers(anim: boolean) {
    const layers: Array<Element> = [this.edgesSvg, this.portsSvg, this.pillsEl, this.colsEl]
    clearTimeout(this.revealTimer)
    if (!anim) {
      layers.forEach((l) => l.classList.remove("hidden"))
      return
    }
    layers.forEach((l) => l.classList.add("hidden"))
    this.revealTimer = window.setTimeout(() => layers.forEach((l) => l.classList.remove("hidden")), 440)
  }

  private renderChips() {
    const counts = this.view?.counts ?? new Map<string, number>()
    const known = [...new Set([...KIND_ORDER, ...counts.keys(), ...this.hiddenKinds])]
    const kinds = known.filter((k) => counts.has(k) || this.hiddenKinds.has(k))
    this.chips.replaceChildren(
      ...(kinds.length ? [htmlEl("span", { class: "lg-lbl" }, "Show")] : []),
      ...kinds.map((k) => {
        const shown = !this.hiddenKinds.has(k)
        return button(
          {
            class: "lg-chip",
            "data-kind": k,
            "aria-pressed": String(shown),
            title: `${shown ? "Hide" : "Show"} ${kindPlural(k).toLowerCase()}`
          },
          icon(k),
          htmlEl("span", { class: "lg-cl" }, kindPlural(k)),
          htmlEl("span", { class: "lg-n" }, String(counts.get(k) ?? 0))
        )
      })
    )
  }

  // ---- highlight ----
  private setHover(key: string | null) {
    this.hover = key
    this.world.querySelectorAll(".hl,.lit").forEach((x) => x.classList.remove("hl", "lit"))
    const on = !!key && key !== this.subject && !!this.lay?.byKey.get(key)?.r
    this.world.classList.toggle("focusing", on)
    if (!on || !key) return
    const lit = new Set<string>([key])
    if (this.subject) lit.add(this.subject)
    this.world.querySelectorAll(`[data-k="${CSS.escape(key)}"]`).forEach((x) => x.classList.add("hl"))
    this.world.querySelectorAll<HTMLElement | SVGElement>("[data-a]").forEach((x) => {
      const a = x.dataset.a, b = x.dataset.b
      if (a === key || b === key) {
        x.classList.add("hl")
        if (a) lit.add(a)
        if (b) lit.add(b)
      }
    })
    lit.forEach((k) => this.cardEls.get(k)?.classList.add("lit"))
  }

  // ---- hover card: relation and evidence summary ----
  private scheduleHovercard(key: string) {
    this.hideHovercard()
    if (key === this.subject) return
    this.hoverTimer = window.setTimeout(() => this.showHovercard(key), 320)
  }

  private hideHovercard() {
    clearTimeout(this.hoverTimer)
    this.hovercard.classList.remove("on")
  }

  private showHovercard(key: string) {
    const it = this.lay?.byKey.get(key), el = this.cardEls.get(key)
    if (!it || !it.r || !el || this.subject === null) return
    const r = it.r, n = r.node, subj = this.node(r.via ?? this.subject)
    const evs = [...r.ev].map((x) => this.resolveEv(x)).sort((a, b) => a.ts - b.ts)
    fill(
      this.hovercard,
      this.kindLine(n),
      htmlEl("div", { class: "lg-ht" }, this.titleOf(n)),
      htmlEl(
        "div",
        { class: "lg-hr" },
        `${this.shortLabel(subj)} · ${r.labels.join(", ")}`,
        r.derived && htmlEl("em", {}, r.nameBased ? "name-based" : "probable")
      ),
      evs.length > 0 && htmlEl(
        "ul",
        {},
        evs.slice(0, 3).map((e) =>
          htmlEl(
            "li",
            {},
            htmlEl("span", { class: "lg-a" }, e.app),
            htmlEl("span", { class: "lg-x" }, e.title),
            htmlEl("span", { class: "lg-w" }, e.when)
          )
        ),
        evs.length > 3 && htmlEl("li", {}, htmlEl("span", { class: "lg-w" }, `+${evs.length - 3} more in the inspector`))
      )
    )
    const cr = this.stage.getBoundingClientRect(), rr = el.getBoundingClientRect()
    const availW = cr.width - (this.drawerOpen ? DRAWER_W : 0)
    let left = rr.right - cr.left + 12
    if (left + 290 > availW) left = rr.left - cr.left - 292
    const top = Math.max(8, Math.min(rr.top - cr.top, cr.height - this.hovercard.offsetHeight - 8))
    this.hovercard.style.left = Math.max(8, left) + "px"
    this.hovercard.style.top = top + "px"
    this.hovercard.classList.add("on")
  }

  // ---- camera ----
  private applyCam(animate: boolean) {
    const a = animate && !this.reduced()
    this.world.classList.toggle("camanim", a)
    this.canvas.classList.toggle("camanim", a)
    const { x, y, k } = this.cam
    this.world.style.transform = `translate(${x}px,${y}px) scale(${k})`
    const g = 22 * k
    this.canvas.style.backgroundSize = `${g}px ${g}px`
    this.canvas.style.backgroundPosition = `${x}px ${y}px`
    this.zlabel.textContent = Math.round(k * 100) + "%"
    this.renderMinimap()
  }

  private viewW() {
    return Math.max(120, this.canvas.clientWidth - (this.drawerOpen ? DRAWER_W : 0))
  }

  /**
   * Fits the width (never below 85%, centring on the subject when the columns are wider than
   * that), top-aligns, and sizes the stage to the content: 360–620px tall.
   */
  private fitView(animate: boolean) {
    const L = this.lay
    if (!L) return
    const b = L.bounds, W = this.viewW(), pad = FIT_PAD
    if (this.canvas.clientWidth <= 0) return
    const wFit = (W - pad * 2) / b.w, hFit = (STAGE_MAX - pad * 2) / b.h
    const k = Math.max(FIT_MIN_K, Math.min(wFit, hFit, 1.15))
    const H = Math.round(Math.max(STAGE_MIN, Math.min(STAGE_MAX, b.h * k + pad * 2)))
    this.stage.style.height = H + "px"
    this.cam.k = k
    this.cam.x = b.w * k <= W - pad * 2 ? W / 2 - (b.x + b.w / 2) * k : W / 2
    this.cam.y = pad - b.y * k
    this.applyCam(animate)
  }

  private zoomAt(f: number, sx: number, sy: number, animate: boolean) {
    const c = this.cam
    const k = Math.max(MIN_K, Math.min(MAX_K, c.k * f))
    const wx = (sx - c.x) / c.k, wy = (sy - c.y) / c.k
    c.k = k
    c.x = sx - wx * k
    c.y = sy - wy * k
    this.applyCam(animate)
  }

  private ensureVisible(key: string) {
    const it = this.lay?.byKey.get(key)
    if (!it) return
    const c = this.cam, W = this.viewW(), H = this.canvas.clientHeight, m = 24
    const x0 = it.x * c.k + c.x, y0 = it.y * c.k + c.y, x1 = x0 + it.w * c.k, y1 = y0 + it.h * c.k
    let dx = 0, dy = 0
    if (x0 < m) dx = m - x0
    else if (x1 > W - m) dx = W - m - x1
    if (y0 < m) dy = m - y0
    else if (y1 > H - m) dy = H - m - y1
    if (dx || dy) {
      c.x += dx
      c.y += dy
      this.applyCam(true)
    }
  }

  private onResize() {
    // Only width matters: fitView sets the height itself.
    const size = String(this.canvas.clientWidth)
    if (size === this.lastSize) return
    this.lastSize = size
    clearTimeout(this.resizeTimer)
    this.resizeTimer = window.setTimeout(() => this.fitView(false), 120)
  }

  private bindCanvas() {
    const cv = this.canvas
    cv.addEventListener("pointerdown", (e) => {
      if (e.button !== 0 || (e.target as Element).closest(".lg-card")) return
      this.drag = { x: e.clientX, y: e.clientY, cx: this.cam.x, cy: this.cam.y }
      cv.setPointerCapture(e.pointerId)
      cv.classList.add("panning")
      this.hideHovercard()
    })
    cv.addEventListener("pointermove", (e) => {
      const d = this.drag
      if (!d) return
      this.cam.x = d.cx + e.clientX - d.x
      this.cam.y = d.cy + e.clientY - d.y
      this.applyCam(false)
    })
    const endDrag = () => {
      this.drag = null
      cv.classList.remove("panning")
    }
    cv.addEventListener("pointerup", endDrag)
    cv.addEventListener("pointercancel", endDrag)
    // Plain scrolling belongs to the page; Ctrl+scroll (and trackpad pinch) zooms the canvas.
    cv.addEventListener("wheel", (e) => {
      if (!e.ctrlKey && !e.metaKey) return
      e.preventDefault()
      this.hideHovercard()
      const r = cv.getBoundingClientRect()
      this.zoomAt(Math.exp(-e.deltaY * 0.0015), e.clientX - r.left, e.clientY - r.top, false)
    }, { passive: false })
    cv.addEventListener("scroll", () => {
      cv.scrollTop = 0
      cv.scrollLeft = 0
    })
  }

  // ---- minimap ----
  private renderMinimap() {
    const L = this.lay
    if (!L) return
    const b = L.bounds, MW = 176, MH = 108, pad = 8
    const s = Math.min((MW - pad * 2) / b.w, (MH - pad * 2) / b.h)
    const ox = (MW - b.w * s) / 2 - b.x * s, oy = (MH - b.h * s) / 2 - b.y * s
    this.mm = { s, ox, oy }
    const rects: Array<SVGRectElement> = L.items.map((it) =>
      svgEl("rect", {
        class: it.subject ? "s" : "c",
        x: (it.x * s + ox).toFixed(1),
        y: (it.y * s + oy).toFixed(1),
        width: (it.w * s).toFixed(1),
        height: Math.max(2, it.h * s).toFixed(1),
        rx: 1
      })
    )
    const c = this.cam
    const vx = -c.x / c.k, vy = -c.y / c.k, vw = this.viewW() / c.k, vh = this.canvas.clientHeight / c.k
    rects.push(svgEl("rect", {
      class: "v",
      x: (vx * s + ox).toFixed(1),
      y: (vy * s + oy).toFixed(1),
      width: (vw * s).toFixed(1),
      height: (vh * s).toFixed(1),
      rx: 2
    }))
    this.minimap.replaceChildren(...rects)
    const seen = Math.min(1, vw / b.w) * Math.min(1, vh / b.h)
    this.minimap.classList.toggle("off", seen > 0.8)
  }

  private bindMinimap() {
    const mmTo = (e: PointerEvent) => {
      const mm = this.mm
      if (!mm) return
      const r = this.minimap.getBoundingClientRect()
      const wx = (e.clientX - r.left - mm.ox) / mm.s, wy = (e.clientY - r.top - mm.oy) / mm.s
      this.cam.x = this.viewW() / 2 - wx * this.cam.k
      this.cam.y = this.canvas.clientHeight / 2 - wy * this.cam.k
      this.applyCam(false)
    }
    this.minimap.addEventListener("pointerdown", (e) => {
      this.mmDrag = true
      this.minimap.setPointerCapture(e.pointerId)
      mmTo(e)
    })
    this.minimap.addEventListener("pointermove", (e) => {
      if (this.mmDrag) mmTo(e)
    })
    const end = () => {
      this.mmDrag = false
    }
    this.minimap.addEventListener("pointerup", end)
    this.minimap.addEventListener("pointercancel", end)
  }

  // ---- interaction ----
  private bindCard(el: HTMLElement) {
    const key = () => el.dataset.key ?? ""
    el.addEventListener("mouseenter", () => {
      this.setHover(key())
      this.scheduleHovercard(key())
    })
    el.addEventListener("mouseleave", () => {
      this.setHover(null)
      this.hideHovercard()
    })
    el.addEventListener("focusin", () => {
      this.setHover(key())
      this.ensureVisible(key())
    })
    el.addEventListener("focusout", (e) => {
      if (!(e.relatedTarget instanceof Node) || !el.contains(e.relatedTarget)) this.setHover(null)
    })
  }

  private onCardClick(e: MouseEvent) {
    const t = e.target as Element
    const card = t.closest<HTMLElement>(".lg-card")
    if (!card || card.classList.contains("leaving")) return
    const key = card.dataset.key ?? ""
    if (t.closest(".lg-disc")) {
      if (this.toggledFiles.has(key)) this.toggledFiles.delete(key)
      else this.toggledFiles.add(key)
      this.render(true)
      return
    }
    const sym = t.closest<HTMLElement>(".lg-sym")
    if (sym) {
      if (sym.dataset.id) this.pick(sym.dataset.id)
      return
    }
    const main = t.closest<HTMLElement>(".lg-main")
    if (!main) return
    const more = main.dataset.more
    if (more) {
      this.expandedCols.add(more as SideCol)
      this.render(true)
      this.fitView(true)
      return
    }
    if (key === this.subject) this.setDrawer(!this.drawerOpen)
    else this.pick(key)
  }

  private pick(id: string) {
    this.hideHovercard()
    const n = this.nodes.get(id)
    if (!n) return
    this.dispatchEvent(new CustomEvent("picked", { detail: n.ref, bubbles: true, composed: true }))
  }

  private onKey(e: KeyboardEvent) {
    if (e.altKey || e.ctrlKey || e.metaKey) return
    if (e.key === "Escape" && this.drawerOpen) {
      e.preventDefault()
      this.setDrawer(false)
      return
    }
    if (!e.key.startsWith("Arrow")) return
    const ae = document.activeElement
    if (!(ae instanceof Element) || (!this.cardsEl.contains(ae) && ae !== this.canvas)) return
    e.preventDefault()
    this.moveFocus(e.key)
  }

  private moveFocus(keyName: string) {
    const L = this.lay
    if (!L || this.subject === null) return
    const cols = COLS.map((c) => L.cols[c]).filter((c) => c.length)
    const ae = document.activeElement
    const cur = ae instanceof Element ? ae.closest<HTMLElement>(".lg-card")?.dataset.key : undefined
    const target = (it: Item | undefined) =>
      it && this.cardEls.get(it.key)?.querySelector<HTMLElement>(".lg-main")?.focus({ preventScroll: true })
    const curIt = cur ? L.byKey.get(cur) : undefined
    if (!curIt) {
      target(L.byKey.get(this.subject))
      return
    }
    const ci = cols.findIndex((c) => c.includes(curIt))
    const col = cols[ci]
    if (!col) return
    const ri = col.indexOf(curIt)
    if (keyName === "ArrowUp" && ri > 0) target(col[ri - 1])
    else if (keyName === "ArrowDown" && ri < col.length - 1) target(col[ri + 1])
    else if (keyName === "ArrowLeft" || keyName === "ArrowRight") {
      const next = cols[ci + (keyName === "ArrowLeft" ? -1 : 1)]
      if (!next) return
      const cy = curIt.y + Math.min(curIt.h, CH) / 2
      const dist = (it: Item) => Math.abs(it.y + Math.min(it.h, CH) / 2 - cy)
      target(next.reduce((a, b) => (dist(b) < dist(a) ? b : a)))
    }
  }

  // ---- inspector drawer ----
  private setDrawer(open: boolean) {
    this.drawerOpen = open
    this.drawer.classList.toggle("open", open)
    this.drawer.inert = !open
    this.stage.classList.toggle("drawer-open", open)
    this.hideHovercard()
    this.renderMinimap()
    const insp = this.subject ? this.cardEls.get(this.subject)?.querySelector(".lg-insp") : null
    if (insp) insp.textContent = open ? "Close" : "Inspect"
    if (!open && this.drawer.contains(document.activeElement) && this.subject) {
      this.cardEls.get(this.subject)?.querySelector<HTMLElement>(".lg-main")?.focus({ preventScroll: true })
    }
  }

  private relationGroups(sid: string): Map<string, Array<Group>> {
    const groups = new Map<string, Array<Group>>()
    for (const r of this.neighbourhood(sid).values()) {
      for (const rel of r.rels) {
        let g = groups.get(rel.label)
        if (!g) {
          g = []
          groups.set(rel.label, g)
        }
        if (!g.some((x) => x.node.id === r.id)) g.push({ node: r.node, edge: rel.edge })
      }
    }
    return groups
  }

  private proofs(sid: string): Array<Proof> {
    const map = new Map<string, Proof>()
    for (const e of this.adj.get(sid) ?? []) {
      const lbl = this.relLabel(e, sid)
      for (const ev of e.evidence) {
        let p = map.get(ev)
        if (!p) {
          p = { ...this.resolveEv(ev), proves: new Set() }
          map.set(ev, p)
        }
        p.proves.add(lbl)
      }
    }
    return [...map.values()].sort((a, b) => a.ts - b.ts || a.title.localeCompare(b.title))
  }

  private renderDrawer() {
    const sid = this.subject
    if (sid === null) return
    const n = this.node(sid)
    const groups = this.relationGroups(sid), pr = this.proofs(sid)
    const prev = this.prevSubject
    let from: HTMLElement | null = null
    if (prev && this.nodes.has(prev)) {
      const e = (this.adj.get(sid) ?? []).find((x) => x.from === prev || x.to === prev)
      if (e) {
        from = htmlEl(
          "p",
          { class: "lg-from" },
          "Reached from ",
          htmlEl("b", {}, this.shortLabel(this.node(prev))),
          ` via ${this.relLabel(e, prev)}${e.derived ? " (probable)" : ""}`
        )
      }
    }
    const total = [...groups.values()].reduce((s, g) => s + g.length, 0)
    const meta = this.meta(n)
    const close = button({ class: "lg-x", "aria-label": "Close inspector" }, glyph(CLOSE_ICON, "", 14, 1.5))
    const copy = button({ class: "lg-ghost", "data-copy": "1" }, glyph(COPY_ICON, ""), "Copy as context for an agent")
    fill(
      this.drawer,
      htmlEl("div", { class: "lg-dh" }, this.kindLine(n), close),
      htmlEl("h2", {}, this.titleOf(n)),
      meta && htmlEl("div", { class: "lg-dm" }, meta),
      from,
      copy,
      htmlEl(
        "section",
        { "aria-label": "Relations" },
        htmlEl("h3", {}, "Relations ", htmlEl("span", {}, String(total))),
        total === 0 && htmlEl("p", { class: "lg-none" }, "Nothing linked yet."),
        [...groups.entries()].map(([label, list]) =>
          htmlEl(
            "div",
            { class: "lg-grp" },
            htmlEl("div", { class: "lg-grp-h" }, label),
            list.map(({ node, edge }) =>
              button(
                { class: "lg-rel", "data-id": node.id, "aria-label": `${label} ${node.label}. Make it the subject` },
                icon(node.kind),
                htmlEl("span", { class: "lg-lb" }, this.titleOf(node)),
                edge.derived && htmlEl("span", { class: "lg-pb" }, edge.rel === "calls" ? "name-based" : "probable"),
                htmlEl("span", { class: "lg-ct" }, `×${Math.max(1, edge.count)}`)
              )
            )
          )
        )
      ),
      htmlEl(
        "section",
        { "aria-label": "Proved by" },
        htmlEl("h3", {}, "Proved by ", htmlEl("span", {}, String(pr.length))),
        htmlEl(
          "ul",
          { class: "lg-proof" },
          pr.map((p) =>
            htmlEl(
              "li",
              {},
              htmlEl("div", { class: "lg-pa" }, htmlEl("span", {}, p.app), p.when && htmlEl("time", {}, p.when)),
              htmlEl("div", { class: "lg-pt" }, p.title),
              htmlEl("div", { class: "lg-pf" }, `proves ${[...p.proves].join(", ")}`)
            )
          )
        )
      )
    )
  }

  private onDrawerClick(e: MouseEvent) {
    const t = e.target as Element
    if (t.closest(".lg-x")) {
      this.setDrawer(false)
      return
    }
    if (t.closest("[data-copy]")) {
      this.copyContext()
      return
    }
    const rel = t.closest<HTMLElement>(".lg-rel")
    if (rel?.dataset.id) this.pick(rel.dataset.id)
  }

  /** A short markdown summary of the subject, its relations and their evidence. */
  private contextMarkdown(): string {
    const sid = this.subject
    if (sid === null) return ""
    const n = this.node(sid)
    const lines = [`# ${this.titleOf(n)} (${kindName(n.kind).toLowerCase()})`, "", "Context from Gizmo."]
    const meta = this.meta(n)
    if (meta) lines.push("", meta)
    const groups = this.relationGroups(sid)
    if (groups.size) {
      lines.push("", "## Relations")
      for (const [label, list] of groups) {
        const items = list.map(({ node, edge }) =>
          `${this.titleOf(node)} [${kindName(node.kind).toLowerCase()}]${
            edge.derived ? (edge.rel === "calls" ? " (name-based)" : " (probable)") : ""
          }`
        )
        lines.push(`- **${label}:** ${items.join("; ")}`)
      }
    }
    const pr = this.proofs(sid)
    if (pr.length) {
      lines.push("", "## Evidence")
      for (const p of pr.slice(0, 20)) {
        lines.push(`- ${p.app}: ${p.title}${p.when ? ` (${p.when})` : ""} — proves ${[...p.proves].join(", ")}`)
      }
      if (pr.length > 20) lines.push(`- …and ${pr.length - 20} more`)
    }
    return lines.join("\n") + "\n"
  }

  private copyContext() {
    const text = this.contextMarkdown()
    if (!text) return
    const clip = navigator.clipboard
    if (!clip) {
      this.toast("Clipboard is not available")
      return
    }
    clip.writeText(text).then(
      () => this.toast("Copied as context for an agent"),
      () => this.toast("Could not copy to the clipboard")
    )
  }

  private toast(msg: string) {
    this.toastEl.textContent = msg
    this.toastEl.classList.add("on")
    clearTimeout(this.toastTimer)
    this.toastTimer = window.setTimeout(() => this.toastEl.classList.remove("on"), 1600)
  }
}

if (typeof customElements !== "undefined" && !customElements.get("gizmo-lineage")) {
  customElements.define("gizmo-lineage", GizmoLineage)
}
