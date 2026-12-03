// <gizmo-transit>: the Graph page's transit map. The subject is the interchange in the middle;
// each family of relations is a line radiating from it (Code, Commit, Agent, Ticket,
// Conversation, Incident, Desk), with second-hop stops further out on the same line. A time bar
// under the map rebuilds the network in the order the work happened.
//
// The element draws and nothing else: the page fetches maps (GET /api/graph/map) and sets
// `.map`; a click on a station fires `picked` with that node's ref, and the page decides what
// becomes the subject. Maps are merged into one cache, so moving to a neighbour morphs the
// drawing instead of replacing it. Layout is deterministic: no simulation.

export interface MapRef {
  readonly kind: string
  readonly key: string
  readonly label: string
  readonly id: number | null
}
export interface MapNode {
  readonly id: string
  readonly kind: string
  readonly label: string
  readonly ref: MapRef
}
export interface MapEdge {
  readonly from: string
  readonly to: string
  readonly rel: string
  readonly heading: string
  readonly count: number
  readonly last: number
  readonly evidence: ReadonlyArray<string>
  readonly derived: boolean
}
export interface MapCapture {
  readonly id: number
  readonly ts: number
  readonly kind: string
  readonly app: string
  readonly title: string
}
export interface GraphMap {
  readonly start: string
  readonly nodes: ReadonlyArray<MapNode>
  readonly edges: ReadonlyArray<MapEdge>
  readonly captures: Readonly<Record<string, MapCapture>>
}

interface Pt {
  x: number
  y: number
}
interface Adj {
  readonly e: MapEdge
  readonly o: string
}
interface Placed {
  id: string
  node: MapNode
  fam: string
  depth: number
  reach: MapEdge
  score?: ReadonlyArray<number>
  probable?: boolean
  open?: number
}
interface Station {
  id: string
  node: MapNode
  fam: string
  hub?: boolean
  x: number
  y: number
  r: number
  lines: Set<string>
  open: number
  depth?: number
  probable?: boolean
  idx?: number
}
interface Leg {
  fam: string
  a: string
  b: string
  pts: Array<Pt>
  derived: boolean
  own: boolean
  key?: string
}
interface Line {
  fam: string
  slot: number
  ids: Array<string>
  more: number
}
interface Box {
  cx: number
  cy: number
  ux: number
  uy: number
  hw: number
  hh: number
}
interface Placement {
  px: number
  py: number
  rot: number
  anchor: string
  box: Box
  text: string
}
interface Terminus {
  fam: string
  x: number
  y: number
  dir: Pt
  more: number
  moreLabel?: Placement
}
interface Layout {
  sid: string
  stations: Map<string, Station>
  legs: Array<Leg>
  lines: Array<Line>
  lineMap: Map<string, Line>
  termini: Array<Terminus>
  hubLabel?: { x: number; y: number; title: string; sub: string }
  labels: Array<Placement & { id: string; cls: string; probable: boolean }>
}
interface StRec {
  g: SVGGElement
  pos: Pt
}
interface LegRec {
  g: SVGGElement
  paths: Array<SVGPathElement>
  leg: Leg
  rs: Array<Pt>
}

const NS = "http://www.w3.org/2000/svg"
const INK = "#15191f"
const MUTED = "#5a6370"

// Lines, in the order they sit around the hub, so related lines are neighbours.
const FAMS = [
  { key: "incident", n: 6, name: "Incident line", desc: "errors and stack frames", color: "#a4473a" },
  { key: "commit", n: 2, name: "Commit line", desc: "commits and files modified", color: "#0d2f63" },
  { key: "code", n: 1, name: "Code line", desc: "files and symbols", color: "#1c57a5" },
  { key: "agent", n: 3, name: "Agent line", desc: "agent sessions, files given and edited", color: "#7ea0d0" },
  { key: "ticket", n: 4, name: "Ticket line", desc: "tickets, pages, threads, notes", color: "#15191f" },
  { key: "conv", n: 5, name: "Conversation line", desc: "email, meetings, people", color: "#5a6370" },
  { key: "desk", n: 7, name: "Desk line", desc: "apps and repos", color: "#a9b3c0", cased: true, light: true }
] as const
type Fam = (typeof FAMS)[number] & { readonly order: number }
const FAM: Record<string, Fam> = Object.fromEntries(FAMS.map((f, i) => [f.key, { ...f, order: i }]))
const famInfo = (k: string): Fam => FAM[k] ?? FAM.desk!
const KIND_FAM: Record<string, string> = {
  file: "code",
  symbol: "code",
  session: "agent",
  prompt: "agent",
  pack: "agent",
  commit: "commit",
  error: "incident",
  ticket: "ticket",
  page: "ticket",
  thread: "ticket",
  note: "ticket",
  issue: "ticket",
  pr: "ticket",
  document: "ticket",
  conversation: "conv",
  meeting: "conv",
  person: "conv",
  app: "desk",
  repo: "desk",
  domain: "desk"
}
const MONO_KINDS = new Set(["file", "symbol", "commit", "error"])

// Map geometry, in viewBox units.
const W = 940
const H = 590
const HUB: Pt = { x: 470, y: 292 }
const R0 = 96
const STEP = 64
const MAXV_DIAG = 200
const MAXV_VERT = 260
const XMIN = 50
const XMAX = 890
const LINE_CAP = 6
const MAX_STATIONS = 38
const S2 = Math.SQRT1_2
const DIRS: ReadonlyArray<Pt> = [[1, 0], [S2, S2], [0, 1], [-S2, S2], [-1, 0], [-S2, -S2], [0, -1], [S2, -S2]].map((
  [x, y]
) => ({ x: x!, y: y! }))
const SLOT_WEIGHT = [0, .3, 1, .3, 0, .3, 1, .3]

const F_SANS = "12px \"IBM Plex Sans\""
const F_MONO = "11px \"IBM Plex Mono\""
const F_PROB = "italic 10px \"IBM Plex Sans\""
const F_HUB = "600 20px \"Source Serif 4\""
const F_HUBSUB = "10px \"IBM Plex Mono\""

// ---- small helpers ----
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
const htmlEl = (tag: string, attrs: Record<string, string> = {}, ...kids: Array<Kid>): HTMLElement => {
  const e = document.createElement(tag)
  for (const k in attrs) {
    if (k === "class") e.className = attrs[k]!
    else e.setAttribute(k, attrs[k]!)
  }
  const add = (k: Kid): void => {
    if (k === null || k === undefined || k === false) return
    if (Array.isArray(k)) (k as ReadonlyArray<Kid>).forEach(add)
    else e.append(k as Node | string)
  }
  kids.forEach(add)
  return e
}
const lerp = (a: number, b: number, t: number) => a + (b - a) * t
const ease = (t: number) => (t < .5 ? 4 * t * t * t : 1 - Math.pow(-2 * t + 2, 3) / 2)
const trunc = (s: string, n: number) => (s.length <= n ? s : s.slice(0, n - 1).trimEnd() + "…")
const DAY = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"]
const MON = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"]
const pad2 = (n: number) => String(n).padStart(2, "0")
const hm = (t: number) => {
  const d = new Date(t)
  return `${pad2(d.getHours())}:${pad2(d.getMinutes())}`
}
const day = (t: number) => DAY[new Date(t).getDay()]!
const dhm = (t: number) => `${day(t)} ${hm(t)}`
const fmtPt = (p: Pt) => `${p.x.toFixed(1)},${p.y.toFixed(1)}`
const polyD = (pts: ReadonlyArray<Pt>) => "M" + pts.map(fmtPt).join("L")

let measureCtx: CanvasRenderingContext2D | null = null
const textWidth = (text: string, font: string): number => {
  measureCtx ??= document.createElement("canvas").getContext("2d")
  if (measureCtx === null) return text.length * 7
  measureCtx.font = font
  return measureCtx.measureText(text).width
}

const lexGt = (a: ReadonlyArray<number>, b: ReadonlyArray<number>) => {
  for (let i = 0; i < a.length; i++) if (a[i] !== b[i]) return a[i]! > b[i]!
  return false
}
const betterEdge = (e: MapEdge, f: MapEdge) =>
  (!e.derived && f.derived) || (e.derived === f.derived && (e.count > f.count || (e.count === f.count && e.last > f.last)))

// ---- geometry ----
const cross = (o: Pt, a: Pt, b: Pt) => (a.x - o.x) * (b.y - o.y) - (a.y - o.y) * (b.x - o.x)
const segCross = (p: Pt, q: Pt, r: Pt, s: Pt) => {
  const d1 = cross(r, s, p), d2 = cross(r, s, q), d3 = cross(p, q, r), d4 = cross(p, q, s)
  return ((d1 > 1 && d2 < -1) || (d1 < -1 && d2 > 1)) && ((d3 > 1 && d4 < -1) || (d3 < -1 && d4 > 1))
}
const segOverlap = (p: Pt, q: Pt, r: Pt, s: Pt) => {
  const len = Math.hypot(q.x - p.x, q.y - p.y)
  if (len < 1) return false
  if (Math.abs(cross(p, q, r)) / len > 3 || Math.abs(cross(p, q, s)) / len > 3) return false
  const ux = (q.x - p.x) / len, uy = (q.y - p.y) / len
  const t1 = (r.x - p.x) * ux + (r.y - p.y) * uy, t2 = (s.x - p.x) * ux + (s.y - p.y) * uy
  return Math.max(t1, t2) > 2 && Math.min(t1, t2) < len - 2
}
const distToSeg = (c: Pt, p: Pt, q: Pt) => {
  const dx = q.x - p.x, dy = q.y - p.y, l2 = dx * dx + dy * dy
  const t = l2 ? Math.max(0, Math.min(1, ((c.x - p.x) * dx + (c.y - p.y) * dy) / l2)) : 0
  return Math.hypot(c.x - (p.x + t * dx), c.y - (p.y + t * dy))
}
const offsetPolyline = (pts: ReadonlyArray<Pt>, off: number): Array<Pt> => {
  const normals: Array<Pt> = []
  for (let i = 0; i < pts.length - 1; i++) {
    const dx = pts[i + 1]!.x - pts[i]!.x, dy = pts[i + 1]!.y - pts[i]!.y, l = Math.hypot(dx, dy) || 1
    normals.push({ x: -dy / l, y: dx / l })
  }
  return pts.map((p, i) => {
    const a = normals[i - 1] ?? normals[i]!, b = normals[i] ?? normals[i - 1]!
    let nx = a.x + b.x, ny = a.y + b.y
    const l = Math.hypot(nx, ny) || 1
    nx /= l
    ny /= l
    const s = off / Math.max(nx * a.x + ny * a.y, .5)
    return { x: p.x + nx * s, y: p.y + ny * s }
  })
}
const resample = (pts: ReadonlyArray<Pt>, n = 24): Array<Pt> => {
  const lens: Array<number> = []
  let total = 0
  for (let i = 0; i < pts.length - 1; i++) {
    const l = Math.hypot(pts[i + 1]!.x - pts[i]!.x, pts[i + 1]!.y - pts[i]!.y)
    lens.push(l)
    total += l
  }
  if (!total) return Array.from({ length: n }, () => ({ ...pts[0]! }))
  return Array.from({ length: n }, (_, k) => {
    let d = total * k / (n - 1), i = 0
    while (i < lens.length - 1 && d > lens[i]!) {
      d -= lens[i]!
      i++
    }
    const t = lens[i] ? Math.min(1, d / lens[i]!) : 0
    return { x: lerp(pts[i]!.x, pts[i + 1]!.x, t), y: lerp(pts[i]!.y, pts[i + 1]!.y, t) }
  })
}
const roundedD = (pts: ReadonlyArray<Pt>, r = 12) => {
  if (pts.length < 3) return polyD(pts)
  let d = "M" + fmtPt(pts[0]!)
  for (let i = 1; i < pts.length - 1; i++) {
    const a = pts[i - 1]!, b = pts[i]!, c = pts[i + 1]!
    const l1 = Math.hypot(b.x - a.x, b.y - a.y), l2 = Math.hypot(c.x - b.x, c.y - b.y)
    if (!l1 || !l2) continue
    const rr = Math.min(r, l1 / 2, l2 / 2)
    const p = { x: b.x - (b.x - a.x) / l1 * rr, y: b.y - (b.y - a.y) / l1 * rr }
    const q = { x: b.x + (c.x - b.x) / l2 * rr, y: b.y + (c.y - b.y) / l2 * rr }
    d += "L" + fmtPt(p) + "Q" + fmtPt(b) + " " + fmtPt(q)
  }
  return d + "L" + fmtPt(pts[pts.length - 1]!)
}

// Stop positions along one line leaving the hub in compass slot `di`. Diagonals bend to
// horizontal once they run out of vertical room.
const routeSpoke = (di: number, n: number): Array<Array<Pt>> => {
  let d = { ...DIRS[di]! }, pos = { ...HUB }
  const legs: Array<Array<Pt>> = []
  for (let i = 0; i < n; i++) {
    const step = i === 0 ? R0 : STEP
    const pts = [{ ...pos }]
    let next = { x: pos.x + d.x * step, y: pos.y + d.y * step }
    if (d.x && d.y && Math.abs(next.y - HUB.y) > MAXV_DIAG) {
      const half = step / 2, bend = { x: pos.x + d.x * half, y: pos.y + d.y * half }
      d = { x: Math.sign(d.x), y: 0 }
      pts.push(bend)
      next = { x: bend.x + d.x * half, y: bend.y }
    }
    if (!d.x && Math.abs(next.y - HUB.y) > MAXV_VERT) break
    if (next.x < XMIN || next.x > XMAX) break
    pts.push(next)
    legs.push(pts)
    pos = next
  }
  return legs
}
const CAPACITY = DIRS.map((_, i) => routeSpoke(i, 30).length)

const assignSlots = (counts: ReadonlyArray<number>): Array<number> => {
  const k = counts.length
  if (!k) return []
  const step = k <= 2 ? 4 : k <= 4 ? 2 : 1
  let best: { score: number; slots: Array<number> } | null = null
  for (let rot = 0; rot < 8; rot++) {
    const slots = counts.map((_, i) => (rot + i * step) % 8)
    let score = rot * 1e-3
    counts.forEach((c, i) => {
      score += Math.max(0, c - CAPACITY[slots[i]!]!) * 100 + c * SLOT_WEIGHT[slots[i]!]!
    })
    if (!best || score < best.score) best = { score, slots }
  }
  return best!.slots
}

// ---- label placement: candidate positions, oriented boxes, separating-axis test ----
const obb = (cx: number, cy: number, ux: number, uy: number, hw: number, hh: number): Box => ({ cx, cy, ux, uy, hw, hh })
const overlaps = (a: Box, b: Box) => {
  const dx = b.cx - a.cx, dy = b.cy - a.cy
  for (const [ax, ay] of [[a.ux, a.uy], [-a.uy, a.ux], [b.ux, b.uy], [-b.uy, b.ux]] as const) {
    const ra = a.hw * Math.abs(a.ux * ax + a.uy * ay) + a.hh * Math.abs(-a.uy * ax + a.ux * ay)
    const rb = b.hw * Math.abs(b.ux * ax + b.uy * ay) + b.hh * Math.abs(-b.uy * ax + b.ux * ay)
    if (Math.abs(dx * ax + dy * ay) > ra + rb) return false
  }
  return true
}
const inBounds = (o: Box) => {
  const ex = o.hw * Math.abs(o.ux) + o.hh * Math.abs(o.uy), ey = o.hw * Math.abs(o.uy) + o.hh * Math.abs(o.ux)
  return o.cx - ex > 2 && o.cx + ex < W - 2 && o.cy - ey > 2 && o.cy + ey < H - 2
}
const segObb = (p: Pt, q: Pt, hw: number) => {
  const l = Math.hypot(q.x - p.x, q.y - p.y) || 1
  return obb((p.x + q.x) / 2, (p.y + q.y) / 2, (q.x - p.x) / l, (q.y - p.y) / l, l / 2, hw)
}
interface Cand {
  readonly u: readonly [number, number]
  readonly a: "start" | "end" | "middle"
  readonly dy?: number
}
const CANDS: Record<string, Cand> = {
  R: { u: [1, 0], a: "start" },
  L: { u: [1, 0], a: "end" },
  UR: { u: [S2, -S2], a: "start" },
  DL: { u: [S2, -S2], a: "end" },
  DR: { u: [S2, S2], a: "start" },
  UL: { u: [S2, S2], a: "end" },
  A: { u: [1, 0], a: "middle", dy: -1 },
  B: { u: [1, 0], a: "middle", dy: 1 }
}
const candidateOrder = (d: Pt): Array<string> => {
  let first: Array<string>
  if (Math.abs(d.y) < .1) first = d.x > 0 ? ["UR", "DR", "A", "B"] : ["UL", "DL", "A", "B"]
  else if (Math.abs(d.x) < .1) first = ["R", "L", "UR", "DR"]
  else if (d.x * d.y > 0) first = d.x > 0 ? ["R", "UR", "L", "DL"] : ["L", "DL", "R", "UR"]
  else first = d.x > 0 ? ["R", "DR", "L", "UL"] : ["L", "UL", "R", "DR"]
  return [...first, ...Object.keys(CANDS).filter((k) => !first.includes(k))]
}
const candidateBox = (st: { x: number; y: number; r: number }, c: Cand, w: number, hgt: number, extra = 0) => {
  const gap = st.r + 5 + extra, [ux, uy] = c.u
  let px: number, py: number, cx: number, cy: number
  if (c.a === "start") {
    px = st.x + ux * gap
    py = st.y + uy * gap
    cx = px + ux * w / 2
    cy = py + uy * w / 2
  } else if (c.a === "end") {
    px = st.x - ux * gap
    py = st.y - uy * gap
    cx = px - ux * w / 2
    cy = py - uy * w / 2
  } else {
    px = st.x
    py = st.y + (c.dy ?? 0) * (st.r + 11)
    cx = px
    cy = py
  }
  return {
    px,
    py,
    rot: Math.round(Math.atan2(uy, ux) * 180 / Math.PI),
    anchor: c.a,
    box: obb(cx, cy, ux, uy, w / 2 + 2, hgt / 2 + 1)
  }
}
const stationText = (n: MapNode) => (n.kind === "error" ? n.label.split(":")[0]! : n.label)

export class GizmoTransit extends HTMLElement {
  private nodes = new Map<string, MapNode>()
  private adj = new Map<string, Array<Adj>>()
  private edgeKeys = new Set<string>()
  private caps: Record<string, MapCapture> = {}
  private cur: Layout | null = null
  private morphToken = 0
  private replayToken = 0
  private stEls = new Map<string, StRec>()
  private legEls = new Map<string, LegRec>()
  private pendingRemoval: Array<{ g: SVGGElement }> = []
  private segs: Array<{ t0: number; t1: number; x0: number; w: number; x1: number }> = []
  private tMin = 0
  private tMax = 0
  private time = Infinity
  private built = false
  private fontsReady: Promise<unknown> | null = null
  private svg!: SVGSVGElement
  private gLegs!: SVGGElement
  private gTerm!: SVGGElement
  private gStations!: SVGGElement
  private gLabels!: SVGGElement
  private scrub!: SVGSVGElement
  private scrubDyn: SVGGElement | null = null
  private board!: HTMLElement
  private legend!: HTMLElement
  private pendingMap: GraphMap | null = null

  /** The latest map for the subject; merged into what the element already holds. */
  set map(m: GraphMap | null) {
    if (m === null) return
    if (!this.isConnected || !this.built) {
      this.pendingMap = m
      return
    }
    void this.show(m)
  }

  connectedCallback() {
    if (!this.built) this.build()
    if (this.pendingMap !== null) {
      const m = this.pendingMap
      this.pendingMap = null
      void this.show(m)
    }
  }

  disconnectedCallback() {
    this.morphToken++
    this.replayToken++
  }

  private reduced() {
    return matchMedia("(prefers-reduced-motion: reduce)").matches || this.closest(".reduce-motion") !== null
  }

  private build() {
    this.built = true
    this.classList.add("transit")
    this.svg = svgEl("svg", {
      class: "transit-map",
      viewBox: `0 0 ${W} ${H}`,
      preserveAspectRatio: "xMidYMid meet",
      role: "group",
      "aria-label": "Transit map of related work"
    })
    const grid = svgEl("g", {}, this.svg)
    for (let x = 0; x <= W; x += 20) svgEl("line", { class: "grid", x1: x, y1: 0, x2: x, y2: H }, grid)
    for (let y = 0; y <= H; y += 20) svgEl("line", { class: "grid", x1: 0, y1: y, x2: W, y2: y }, grid)
    this.gLegs = svgEl("g", {}, this.svg)
    this.gTerm = svgEl("g", {}, this.svg)
    this.gStations = svgEl("g", {}, this.svg)
    this.gLabels = svgEl("g", {}, this.svg)

    const replay = htmlEl("button", {
      class: "btn transit-replay",
      type: "button",
      title: "Rebuild the network in the order the work happened"
    }, "Replay")
    replay.addEventListener("click", () => this.replay())
    this.scrub = svgEl("svg", {
      class: "transit-scrub",
      viewBox: `0 0 ${W} 84`,
      preserveAspectRatio: "xMidYMid meet",
      tabindex: 0,
      role: "slider",
      "aria-label": "Show the network as of"
    })
    this.bindScrub()
    this.board = htmlEl("section", { class: "transit-board", "aria-live": "polite" })
    this.legend = htmlEl("section", { class: "transit-legend" })
    this.replaceChildren(
      this.svg,
      htmlEl("div", { class: "transit-time" }, replay, this.scrub),
      htmlEl("div", { class: "transit-foot" }, this.board, this.legend)
    )
  }

  private async show(m: GraphMap) {
    for (const n of m.nodes) {
      this.nodes.set(n.id, n)
      if (!this.adj.has(n.id)) this.adj.set(n.id, [])
    }
    for (const e of m.edges) {
      const k = `${e.from}|${e.to}|${e.rel}`
      if (this.edgeKeys.has(k) || e.from === e.to || !this.nodes.has(e.from) || !this.nodes.has(e.to)) continue
      this.edgeKeys.add(k)
      this.adj.get(e.from)!.push({ e, o: e.to })
      this.adj.get(e.to)!.push({ e, o: e.from })
    }
    Object.assign(this.caps, m.captures)
    if (!this.nodes.has(m.start)) return
    // Labels are measured on a canvas, so wait for the web fonts once (but not forever).
    this.fontsReady ??= Promise.race([
      Promise.all([F_SANS, F_MONO, F_PROB, F_HUB, F_HUBSUB].map((f) => document.fonts.load(f))).catch(() => undefined),
      new Promise((r) => setTimeout(r, 2000))
    ])
    await this.fontsReady
    const times = [
      ...[...this.adj.values()].flat().map(({ e }) => e.last).filter((t) => t > 0),
      ...Object.values(this.caps).map((c) => c.ts)
    ]
    this.buildScale(times)
    this.drawScrubStatic()
    const next = this.layout(m.start)
    this.morph(next)
    this.cur = next
    this.renderLegend()
    this.showBoard(m.start)
    this.applyTime()
  }

  // ---- data ----
  private node(id: string) {
    return this.nodes.get(id)!
  }
  private famOf(id: string) {
    return KIND_FAM[this.node(id).kind] ?? "desk"
  }
  private edgeOpen(e: MapEdge) {
    const ts = e.evidence.filter((s) => s.startsWith("#")).map((s) => this.caps[s.slice(1)]?.ts).filter((t): t is number =>
      t !== undefined
    )
    return ts.length ? Math.min(...ts) : e.last
  }
  // Which line a relation belongs to; gates transfers between lines.
  private relFam(e: MapEdge) {
    const ks = [this.node(e.from).kind, this.node(e.to).kind]
    if (ks.includes("session") || ks.includes("prompt") || ["given", "edited", "asked_for"].includes(e.rel)) {
      return "agent"
    }
    // Where a change was decided runs on that place's own line: a note on Ticket, email on Conversation.
    if (e.rel === "decided_in") {
      const other = ks.find((k) => k !== "commit") ?? "note"
      return KIND_FAM[other] ?? "ticket"
    }
    if (e.rel === "worked_on") return "desk"
    if (ks.includes("commit") || e.rel === "modifies") return "commit"
    if (ks.includes("error") || e.rel === "points_at") return "incident"
    if (e.rel === "discussed_in" || e.rel === "with") return "conv"
    if (["defines", "calls", "cochanges", "touches"].includes(e.rel)) return "code"
    return "ticket"
  }

  // ---- layout: who is on the map, and on which line ----
  private collect(sid: string) {
    const placed = new Map<string, Placed>()
    for (const { e, o } of this.adj.get(sid) ?? []) {
      const r = placed.get(o)
      if (r) {
        if (betterEdge(e, r.reach)) r.reach = e
        continue
      }
      placed.set(o, { id: o, node: this.node(o), fam: this.famOf(o), depth: 1, reach: e })
    }
    // Depth 2: one more stop out, on its own kind's line, reached through the strongest relation.
    const second = new Map<string, Placed>()
    for (const p of placed.values()) {
      for (const { e, o } of this.adj.get(p.id) ?? []) {
        if (o === sid || placed.has(o)) continue
        const score = [p.fam === this.famOf(o) ? 1 : 0, p.fam === "desk" ? 0 : 1, e.derived ? 0 : 1, e.count, e.last]
        const c = second.get(o)
        if (!c || lexGt(score, c.score!)) {
          second.set(o, { id: o, node: this.node(o), fam: this.famOf(o), depth: 2, reach: e, score })
        }
      }
    }
    const byFam = new Map<string, Array<Placed>>()
    for (const r of [...placed.values(), ...second.values()]) {
      r.probable = r.reach.derived
      if (!byFam.has(r.fam)) byFam.set(r.fam, [])
      byFam.get(r.fam)!.push(r)
    }
    const more = new Map<string, number>()
    let total = 0
    for (const [k, list] of byFam) {
      list.sort((a, b) =>
        a.depth - b.depth || b.reach.count - a.reach.count || b.reach.last - a.reach.last ||
        a.node.label.localeCompare(b.node.label)
      )
      if (list.length > LINE_CAP) {
        more.set(k, list.length - LINE_CAP)
        list.length = LINE_CAP
      }
      total += list.length
    }
    while (total > MAX_STATIONS) {
      const [k, list] = [...byFam].sort((a, b) => b[1].length - a[1].length)[0]!
      list.pop()
      more.set(k, (more.get(k) ?? 0) + 1)
      total--
    }
    return { byFam, more }
  }

  // Octilinear dog-leg between two stops: whichever of the two crosses less of what's drawn.
  private dogleg(A: Pt, B: Pt, legs: ReadonlyArray<Leg>, stations: Map<string, Station>) {
    const dx = B.x - A.x, dy = B.y - A.y, ax = Math.abs(dx), ay = Math.abs(dy)
    const a = { x: A.x, y: A.y }, b = { x: B.x, y: B.y }
    const m = Math.min(ax, ay), sx = Math.sign(dx), sy = Math.sign(dy)
    const straight = ax < 1 || ay < 1 || Math.abs(ax - ay) < 1
    const options: Array<Array<Pt>> = straight ? [[a, b], [a, b]] : [
      [a, { x: A.x + sx * m, y: A.y + sy * m }, b],
      [a, { x: B.x - sx * m, y: B.y - sy * m }, b]
    ]
    const cost = (pts: ReadonlyArray<Pt>) => {
      let c = 0
      for (let i = 0; i < pts.length - 1; i++) {
        const p = pts[i]!, q = pts[i + 1]!
        for (const L of legs) {
          for (let j = 0; j < L.pts.length - 1; j++) {
            const r = L.pts[j]!, s = L.pts[j + 1]!
            if (segCross(p, q, r, s)) c += 1
            if (segOverlap(p, q, r, s)) c += 6
          }
        }
        for (const st of stations.values()) {
          if ((st.x === A.x && st.y === A.y) || (st.x === B.x && st.y === B.y)) continue
          if (distToSeg(st, p, q) < 10) c += 4
        }
      }
      return c
    }
    const c0 = cost(options[0]!), c1 = cost(options[1]!)
    return c0 <= c1 ? { pts: options[0]!, cost: c0 } : { pts: options[1]!, cost: c1 }
  }

  private layout(sid: string): Layout {
    const { byFam, more } = this.collect(sid)
    const fams = FAMS.filter((f) => byFam.get(f.key)?.length)
    const slots = assignSlots(fams.map((f) => byFam.get(f.key)!.length))
    fams.forEach((f, i) => {
      const list = byFam.get(f.key)!, cap = CAPACITY[slots[i]!]!
      if (list.length > cap) {
        more.set(f.key, (more.get(f.key) ?? 0) + list.length - cap)
        list.length = cap
      }
    })

    // When each stop "opened": its earliest evidence among relations drawn on this map.
    const inMap = new Set([sid])
    for (const list of byFam.values()) for (const r of list) inMap.add(r.id)
    for (const list of byFam.values()) {
      for (const r of list) {
        const opens = (this.adj.get(r.id) ?? []).filter(({ o }) => inMap.has(o)).map(({ e }) => this.edgeOpen(e))
        r.open = opens.length ? Math.min(...opens) : 0
      }
    }

    const stations = new Map<string, Station>([[sid, {
      id: sid,
      node: this.node(sid),
      hub: true,
      x: HUB.x,
      y: HUB.y,
      r: 16,
      lines: new Set(),
      open: -Infinity,
      fam: this.famOf(sid)
    }]])
    const legs: Array<Leg> = [], lines: Array<Line> = []
    fams.forEach((f, i) => {
      const list = byFam.get(f.key)!.sort((a, b) =>
        a.open! - b.open! || a.depth - b.depth || a.node.label.localeCompare(b.node.label)
      )
      const route = routeSpoke(slots[i]!, list.length)
      let prev = sid
      list.forEach((r, j) => {
        const pts = route[j]!, end = pts[pts.length - 1]!
        stations.set(r.id, {
          id: r.id,
          node: r.node,
          fam: r.fam,
          depth: r.depth,
          probable: r.probable ?? false,
          open: r.open!,
          x: end.x,
          y: end.y,
          r: 4.5,
          lines: new Set([f.key]),
          idx: j
        })
        legs.push({ fam: f.key, a: prev, b: r.id, pts, derived: r.probable ?? false, own: true })
        prev = r.id
      })
      lines.push({ fam: f.key, slot: slots[i]!, ids: list.map((r) => r.id), more: more.get(f.key) ?? 0 })
    })
    const lineMap = new Map(lines.map((l) => [l.fam, l]))

    // Transfers: a line reaches a stop that lives on a neighbouring line.
    for (const line of lines) {
      if (line.fam === "desk") continue
      const cand = new Map<string, { X: Station; src: string; e: MapEdge; j: number; ok?: boolean }>()
      line.ids.forEach((sIdx, j) => {
        for (const { e, o } of this.adj.get(sIdx) ?? []) {
          const X = stations.get(o)
          if (
            !X || X.hub || X.depth !== 1 || stations.get(sIdx)!.depth !== 1 || X.fam === line.fam || X.fam === "desk" ||
            this.relFam(e) !== line.fam
          ) continue
          const other = lineMap.get(X.fam)
          if (!other) continue
          const sd = Math.abs(other.slot - line.slot) % 8
          if (Math.min(sd, 8 - sd) > 2) continue
          const c = cand.get(o)
          if (!c || j > c.j || (j === c.j && betterEdge(e, c.e))) cand.set(o, { X, src: sIdx, e, j })
        }
      })
      const chosen = [...cand.values()].sort((a, b) => b.e.count - a.e.count || a.X.idx! - b.X.idx!).slice(0, 3)
      const groups = new Map<string, typeof chosen>()
      for (const c of chosen) {
        if (!groups.has(c.X.fam)) groups.set(c.X.fam, [])
        groups.get(c.X.fam)!.push(c)
      }
      for (const g of groups.values()) {
        g.sort((a, b) => a.X.idx! - b.X.idx!)
        g.forEach((c, k) => {
          const prevC = g[k - 1]
          c.ok = true
          c.X.lines.add(line.fam)
          if (prevC?.ok && c.X.idx! - prevC.X.idx! <= 2) {
            // Run alongside the other line between the two transfer stops.
            const P = lineMap.get(c.X.fam)!
            for (let m = prevC.X.idx! + 1; m <= c.X.idx!; m++) {
              const base = legs.find((L) => L.own && L.fam === P.fam && L.b === P.ids[m])
              if (base) {
                legs.push({
                  fam: line.fam,
                  a: P.ids[m - 1]!,
                  b: P.ids[m]!,
                  pts: base.pts.map((p) => ({ ...p })),
                  derived: c.e.derived,
                  own: false
                })
              }
            }
          } else {
            const route = this.dogleg(stations.get(c.src)!, c.X, legs, stations)
            if (route.cost >= 4) {
              c.ok = false
              c.X.lines.delete(line.fam)
              return
            }
            legs.push({ fam: line.fam, a: c.src, b: c.X.id, pts: route.pts, derived: c.e.derived, own: false })
          }
        })
      }
    }
    for (const st of stations.values()) if (!st.hub && st.lines.size > 1) st.r = 8

    // Parallel tracks where lines share a stretch.
    const shared = new Map<string, Array<Leg>>()
    for (const L of legs) {
      const k = L.a < L.b ? `${L.a}|${L.b}` : `${L.b}|${L.a}`
      if (!shared.has(k)) shared.set(k, [])
      shared.get(k)!.push(L)
    }
    for (const g of shared.values()) {
      if (g.length < 2) continue
      g.sort((a, b) => famInfo(a.fam).n - famInfo(b.fam).n)
      g.forEach((L, i) => {
        const off = (i - (g.length - 1) / 2) * 6
        L.pts = offsetPolyline(L.pts, L.a < L.b ? off : -off)
      })
    }
    for (const L of legs) L.key = `${L.fam}|${L.a}|${L.b}`
    legs.sort((a, b) =>
      (a.fam === "desk" ? -1 : 0) - (b.fam === "desk" ? -1 : 0) || famInfo(a.fam).order - famInfo(b.fam).order
    )

    // Termini: a line bullet just past the last stop.
    const termini: Array<Terminus> = lines.map((line) => {
      const last = legs.find((L) => L.own && L.fam === line.fam && L.b === line.ids[line.ids.length - 1])!
      const p = last.pts[last.pts.length - 1]!, q = last.pts[last.pts.length - 2]!
      const l = Math.hypot(p.x - q.x, p.y - q.y) || 1
      const dir = { x: (p.x - q.x) / l, y: (p.y - q.y) / l }
      return { fam: line.fam, x: p.x + dir.x * 30, y: p.y + dir.y * 30, dir, more: line.more }
    })

    const L: Layout = { sid, stations, legs, lines, lineMap, termini, labels: [] }
    this.placeLabels(L)
    return L
  }

  private placeLabels(L: Layout) {
    const obstacles: Array<Box> = [], tracks: Array<Box> = []
    for (const leg of L.legs) for (let i = 0; i < leg.pts.length - 1; i++) tracks.push(segObb(leg.pts[i]!, leg.pts[i + 1]!, 4))
    for (const st of L.stations.values()) obstacles.push(obb(st.x, st.y, 1, 0, st.r + 1.5, st.r + 1.5))
    for (const t of L.termini) obstacles.push(obb(t.x, t.y, 1, 0, 10, 10))
    const clearOfMarks = (box: Box) => inBounds(box) && !obstacles.some((o) => overlaps(o, box))
    const free = (box: Box) => clearOfMarks(box) && !tracks.some((o) => overlaps(o, box))

    // The subject's name first, in the emptiest sector around the interchange.
    const hubNode = this.node(L.sid)
    const title = trunc(hubNode.label, 30), sub = hubNode.kind
    const hw = Math.max(textWidth(title, F_HUB), textWidth(sub, F_HUBSUB)) + 6, hh = 40
    const used = L.lines.map((l) => Math.atan2(DIRS[l.slot]!.y, DIRS[l.slot]!.x))
    const angDist = (a: number) =>
      Math.min(
        Math.PI,
        ...used.map((u) => {
          const d = Math.abs(a - u) % (2 * Math.PI)
          return Math.min(d, 2 * Math.PI - d)
        })
      )
    const angles = Array.from({ length: 16 }, (_, i) => -Math.PI + i * Math.PI / 8).sort((a, b) => angDist(b) - angDist(a))
    let hubBox: Box | null = null
    outer: for (const a of angles) {
      for (const rad of [26, 46, 70, 96]) {
        const ox = Math.cos(a) * rad, oy = Math.sin(a) * rad
        const cx = HUB.x + ox + (Math.abs(Math.cos(a)) < .3 ? 0 : Math.sign(ox) * hw / 2)
        const cy = HUB.y + oy + (Math.abs(Math.sin(a)) < .3 ? 0 : Math.sign(oy) * hh / 2)
        const box = obb(cx, cy, 1, 0, hw / 2, hh / 2)
        if (free(box)) {
          hubBox = box
          break outer
        }
      }
    }
    hubBox ??= obb(HUB.x, HUB.y - 50, 1, 0, hw / 2, hh / 2)
    obstacles.push(hubBox)
    L.hubLabel = { x: hubBox.cx - hw / 2 + 3, y: hubBox.cy - hh / 2, title, sub }

    // Stations, round-robin by distance from the hub so every line names its first stops.
    const order: Array<Station> = []
    const maxLen = Math.max(0, ...L.lines.map((l) => l.ids.length))
    for (let j = 0; j < maxLen; j++) for (const line of L.lines) if (line.ids[j]) order.push(L.stations.get(line.ids[j]!)!)
    order.sort((a, b) => Number(b.lines.size > 1) - Number(a.lines.size > 1))
    for (const st of order) {
      const n = st.node, mono = MONO_KINDS.has(n.kind)
      const font = mono ? F_MONO : F_SANS
      const inLeg = L.legs.find((g) => g.own && g.b === st.id)
      if (!inLeg) continue
      const p = inLeg.pts[inLeg.pts.length - 1]!, q = inLeg.pts[inLeg.pts.length - 2]!
      const runDir = { x: Math.sign(Math.round(p.x - q.x)), y: Math.sign(Math.round(p.y - q.y)) }
      const probW = st.probable ? textWidth(" probable", F_PROB) : 0
      let placed: Placement | null = null
      for (const max of [30, 18]) {
        const text = trunc(stationText(n), max)
        const w = textWidth(text, font) + probW
        search: for (const extra of [0, 5, 11, 18, 26]) {
          for (const k of candidateOrder(runDir)) {
            const c = candidateBox(st, CANDS[k]!, w, 14, extra)
            if (free(c.box)) {
              placed = { ...c, text }
              break search
            }
          }
        }
        if (placed) break
      }
      if (!placed) {
        // Last resort: let the name cross a track (it has a paper halo), never another name or stop.
        const text = trunc(stationText(n), 18), w = textWidth(text, font) + probW
        search: for (const extra of [0, 6, 14]) {
          for (const k of candidateOrder(runDir)) {
            const c = candidateBox(st, CANDS[k]!, w, 14, extra)
            if (clearOfMarks(c.box)) {
              placed = { ...c, text }
              break search
            }
          }
        }
      }
      if (!placed) continue // the name still shows on hover, in the departure board
      obstacles.push(placed.box)
      L.labels.push({
        id: st.id,
        ...placed,
        cls: (mono ? "mono" : "") + (st.depth === 2 ? " d2" : ""),
        probable: st.probable ?? false
      })
    }
    for (const t of L.termini) {
      if (!t.more) continue
      const text = `+${t.more} more`, w = textWidth(text, F_MONO)
      const pseudo = { x: t.x, y: t.y, r: 9 }
      const dir = { x: Math.sign(Math.round(t.dir.x * 2)), y: Math.sign(Math.round(t.dir.y * 2)) }
      search: for (const extra of [0, 6]) {
        for (const k of candidateOrder(dir)) {
          const c = candidateBox(pseudo, CANDS[k]!, w, 12, extra)
          if (free(c.box)) {
            obstacles.push(c.box)
            t.moreLabel = { ...c, text }
            break search
          }
        }
      }
    }
  }

  // ---- rendering and the morph between subjects ----
  private styleStation(rec: StRec, st: Station) {
    const g = rec.g
    g.replaceChildren()
    g.classList.toggle("hub", !!st.hub)
    svgEl("circle", { class: "hit", r: st.hub ? 18 : 12 }, g)
    if (st.hub) {
      svgEl("circle", { class: "hub-o", r: 16 }, g)
      svgEl("circle", { class: "hub-i", r: 9 }, g)
    } else if (st.lines.size > 1) svgEl("circle", { class: "xchg", r: 8 }, g)
    else {
      svgEl("circle", {
        class: "stop" + (st.probable ? " prob" : ""),
        r: 4.5,
        stroke: st.fam === "desk" ? "#7d8896" : famInfo(st.fam).color
      }, g)
    }
    g.setAttribute("aria-label", `${st.node.label}, ${st.node.kind}${st.hub ? ", the subject" : ""}`)
  }

  private makeLegEl(leg: Leg): LegRec {
    const f = famInfo(leg.fam)
    const cased = "cased" in f && f.cased
    const g = svgEl("g", { class: "leg", "data-fam": leg.fam }, this.gLegs)
    const paths = [
      svgEl("path", {
        fill: "none",
        stroke: f.color,
        "stroke-width": cased ? 6 : 5,
        "stroke-linejoin": "round",
        "stroke-linecap": leg.derived ? "butt" : "round"
      }, g)
    ]
    if (cased) paths.push(svgEl("path", { fill: "none", stroke: "#fff", "stroke-width": 2, "stroke-linejoin": "round" }, g))
    if (leg.derived) {
      paths[0]!.setAttribute("stroke-dasharray", "7 5")
      paths[0]!.setAttribute("stroke-opacity", ".75")
    }
    return { g, paths, leg, rs: [] }
  }

  private morph(next: Layout) {
    const token = ++this.morphToken
    const dur = this.reduced() || !this.cur ? 0 : 720
    for (const r of this.pendingRemoval) r.g.remove()
    this.pendingRemoval = []
    this.gLabels.replaceChildren()
    this.gTerm.replaceChildren()
    this.svg.classList.add("morphing")

    const origin = this.stEls.has(next.sid) ? { ...this.stEls.get(next.sid)!.pos } : { ...HUB }
    const stMoves: Array<{ rec: StRec; fresh: boolean; from: Pt; to: Pt }> = []
    for (const st of next.stations.values()) {
      let rec = this.stEls.get(st.id), fresh = false
      if (!rec) {
        const g = svgEl("g", { class: "st", tabindex: 0, role: "button", "data-id": st.id }, this.gStations)
        rec = { g, pos: { ...origin } }
        this.bindStation(g, st.id)
        this.stEls.set(st.id, rec)
        fresh = true
      }
      this.styleStation(rec, st)
      rec.g.classList.remove("closed")
      stMoves.push({ rec, fresh, from: { ...rec.pos }, to: { x: st.x, y: st.y } })
    }
    for (const [id, rec] of this.stEls) {
      if (!next.stations.has(id)) {
        this.stEls.delete(id)
        this.pendingRemoval.push(rec)
      }
    }

    const startPos = (id: string) => stMoves.find((m) => m.rec === this.stEls.get(id))?.from ?? origin
    const legMoves: Array<{ rec: LegRec; fresh: boolean; from: Array<Pt>; to: Array<Pt> }> = []
    const nextKeys = new Set(next.legs.map((l) => l.key!))
    for (const [k, rec] of this.legEls) {
      if (!nextKeys.has(k)) {
        this.legEls.delete(k)
        this.pendingRemoval.push(rec)
      }
    }
    for (const leg of next.legs) {
      let rec = this.legEls.get(leg.key!), fresh = false
      if (rec && rec.leg.derived !== leg.derived) {
        rec.g.remove()
        this.legEls.delete(leg.key!)
        rec = undefined
      }
      if (!rec) {
        rec = this.makeLegEl(leg)
        rec.rs = resample([startPos(leg.a), startPos(leg.b)])
        this.legEls.set(leg.key!, rec)
        fresh = true
      }
      rec.leg = leg
      rec.g.classList.remove("closed")
      legMoves.push({ rec, fresh, from: rec.rs, to: resample(leg.pts) })
    }
    for (const leg of next.legs) this.gLegs.appendChild(this.legEls.get(leg.key!)!.g)
    this.gStations.appendChild(this.stEls.get(next.sid)!.g)

    const frame = (p: number) => {
      for (const m of stMoves) {
        const x = lerp(m.from.x, m.to.x, p), y = lerp(m.from.y, m.to.y, p)
        m.rec.pos = { x, y }
        m.rec.g.setAttribute("transform", `translate(${x.toFixed(1)},${y.toFixed(1)})`)
        if (m.fresh) m.rec.g.style.opacity = String(p)
      }
      for (const m of legMoves) {
        m.rec.rs = m.from.map((a, i) => ({ x: lerp(a.x, m.to[i]!.x, p), y: lerp(a.y, m.to[i]!.y, p) }))
        for (const path of m.rec.paths) path.setAttribute("d", polyD(m.rec.rs))
        if (m.fresh) m.rec.g.style.opacity = String(p)
      }
      for (const r of this.pendingRemoval) r.g.style.opacity = String(1 - p)
    }
    const done = () => {
      for (const r of this.pendingRemoval) r.g.remove()
      this.pendingRemoval = []
      for (const m of stMoves) m.rec.g.style.opacity = ""
      for (const m of legMoves) {
        m.rec.g.style.opacity = ""
        for (const path of m.rec.paths) path.setAttribute("d", roundedD(m.rec.leg.pts))
      }
      this.svg.classList.remove("morphing")
      this.drawLabels(next)
      this.applyTime()
    }
    if (!dur) {
      frame(1)
      done()
      return
    }
    const t0 = performance.now()
    const tick = (now: number) => {
      if (token !== this.morphToken) return
      const p = Math.min(1, (now - t0) / dur)
      frame(ease(p))
      if (p < 1) requestAnimationFrame(tick)
      else done()
    }
    requestAnimationFrame(tick)
  }

  private drawLabels(L: Layout) {
    this.gLabels.replaceChildren()
    this.gTerm.replaceChildren()
    const fade = this.reduced() ? "" : " fadein"
    for (const t of L.termini) {
      const f = famInfo(t.fam)
      const g = svgEl("g", { class: "term" + fade, "data-fam": t.fam }, this.gTerm)
      svgEl("circle", { cx: t.x, cy: t.y, r: 9, fill: f.color }, g)
      const tx = svgEl("text", {
        x: t.x,
        y: t.y + .5,
        "text-anchor": "middle",
        "dominant-baseline": "central",
        fill: "light" in f && f.light ? INK : "#fff"
      }, g)
      tx.textContent = String(f.n)
      if (t.moreLabel) {
        const m = t.moreLabel
        svgEl("text", {
          class: "more",
          transform: `translate(${m.px.toFixed(1)},${m.py.toFixed(1)}) rotate(${m.rot})`,
          "text-anchor": m.anchor,
          "dominant-baseline": "central"
        }, g).textContent = m.text
      }
    }
    for (const lb of L.labels) {
      const t = svgEl("text", {
        class: `lbl ${lb.cls}${fade}`,
        "data-id": lb.id,
        "text-anchor": lb.anchor,
        "dominant-baseline": "central",
        transform: `translate(${lb.px.toFixed(1)},${lb.py.toFixed(1)}) rotate(${lb.rot})`
      }, this.gLabels)
      t.textContent = lb.text
      if (lb.probable) svgEl("tspan", { class: "probt" }, t).textContent = " probable"
    }
    const hl = L.hubLabel!
    const g = svgEl("g", { class: "hublbl" + fade, transform: `translate(${hl.x.toFixed(1)},${hl.y.toFixed(1)})` }, this.gLabels)
    svgEl("text", { class: "hubt", x: 0, y: 19 }, g).textContent = hl.title
    svgEl("text", { class: "hubs", x: 0, y: 34 }, g).textContent = hl.sub
  }

  // ---- the time bar ----
  private readonly SC = { x0: 16, x1: 924, y: 50, gapW: 40 }

  private buildScale(raw: ReadonlyArray<number>) {
    const times = [...new Set(raw)].sort((a, b) => a - b)
    if (times.length === 0) times.push(Date.now())
    const segs: Array<{ t0: number; t1: number; x0: number; w: number; x1: number }> = []
    let s = { t0: times[0]!, t1: times[0]!, x0: 0, w: 0, x1: 0 }
    for (const t of times.slice(1)) {
      // Gaps of more than three hours (nights, weekends) fold to a fixed width.
      if (t - s.t1 > 3 * 3600e3) {
        segs.push(s)
        s = { t0: t, t1: t, x0: 0, w: 0, x1: 0 }
      } else s.t1 = t
    }
    segs.push(s)
    for (const sg of segs) {
      sg.t0 -= 20 * 60e3
      sg.t1 += 20 * 60e3
    }
    const SC = this.SC
    const avail = SC.x1 - SC.x0 - SC.gapW * (segs.length - 1)
    const total = segs.reduce((a, sg) => a + sg.t1 - sg.t0, 0)
    let x = SC.x0
    for (const sg of segs) {
      sg.x0 = x
      sg.w = avail * (sg.t1 - sg.t0) / total
      sg.x1 = x + sg.w
      x = sg.x1 + SC.gapW
    }
    this.segs = segs
    this.tMin = segs[0]!.t0
    this.tMax = segs[segs.length - 1]!.t1
  }
  private xOf(t: number) {
    const SEGS = this.segs
    for (let i = 0; i < SEGS.length; i++) {
      const s = SEGS[i]!
      if (t <= s.t1) {
        if (t >= s.t0) return s.x0 + (t - s.t0) / (s.t1 - s.t0) * s.w
        const p = SEGS[i - 1]
        return p ? p.x1 + (t - p.t1) / (s.t0 - p.t1) * this.SC.gapW : s.x0
      }
    }
    return this.SC.x1
  }
  private tOf(x: number) {
    const SEGS = this.segs
    for (let i = 0; i < SEGS.length; i++) {
      const s = SEGS[i]!
      if (x <= s.x1) {
        if (x >= s.x0) return s.t0 + (x - s.x0) / s.w * (s.t1 - s.t0)
        const p = SEGS[i - 1]
        return p ? p.t1 + (x - p.x1) / this.SC.gapW * (s.t0 - p.t1) : s.t0
      }
    }
    return this.tMax
  }

  private drawScrubStatic() {
    const SC = this.SC
    this.scrub.replaceChildren()
    const g = svgEl("g", {}, this.scrub)
    let lastDay = ""
    // Hour ticks every hour, or fewer when the span is long.
    const spanH = this.segs.reduce((a, s) => a + (s.t1 - s.t0), 0) / 3600e3
    const every = spanH > 40 ? 6 : spanH > 16 ? 2 : 1
    this.segs.forEach((s, i) => {
      svgEl("line", { class: "seg", x1: s.x0, y1: SC.y, x2: s.x1, y2: SC.y }, g)
      const d = new Date(s.t0), dayKey = d.toDateString()
      if (dayKey !== lastDay) {
        svgEl("text", { class: "day", x: s.x0, y: 80 }, g).textContent = `${DAY[d.getDay()]!.toUpperCase()} ${d.getDate()} ${
          MON[d.getMonth()]!.toUpperCase()
        }`
        lastDay = dayKey
      }
      const hour = new Date(s.t0)
      hour.setMinutes(0, 0, 0)
      for (let t = hour.getTime() + 3600e3; t < s.t1; t += 3600e3) {
        if (new Date(t).getHours() % every !== 0) continue
        const x = this.xOf(t)
        svgEl("line", { class: "hr", x1: x, y1: SC.y + 2, x2: x, y2: SC.y + 6 }, g)
        svgEl("text", { class: "hrt", x, y: 66, "text-anchor": "middle" }, g).textContent = pad2(new Date(t).getHours())
      }
      const nx = this.segs[i + 1]
      if (nx) {
        svgEl("line", { class: "gap", x1: s.x1 + 4, y1: SC.y, x2: nx.x0 - 4, y2: SC.y }, g)
        const mx = (s.x1 + nx.x0) / 2
        svgEl("line", { class: "brk", x1: mx - 5, y1: SC.y + 5, x2: mx - 1, y2: SC.y - 5 }, g)
        svgEl("line", { class: "brk", x1: mx + 1, y1: SC.y + 5, x2: mx + 5, y2: SC.y - 5 }, g)
      }
    })
    this.scrubDyn = svgEl("g", {}, this.scrub)
  }

  private drawScrubDynamic() {
    const cur = this.cur, dyn = this.scrubDyn
    if (!cur || !dyn) return
    const SC = this.SC
    dyn.replaceChildren()
    const ticks = svgEl("g", {}, dyn)
    for (const st of cur.stations.values()) {
      if (st.hub) continue
      const x = this.xOf(st.open)
      svgEl("line", {
        x1: x,
        y1: SC.y - 13,
        x2: x,
        y2: SC.y - 3,
        stroke: st.fam === "desk" ? "#8c97a5" : famInfo(st.fam).color,
        "stroke-width": 2
      }, ticks)
    }
    const tc = Math.min(this.time, this.tMax), x = this.xOf(tc)
    svgEl("line", { class: "fill", x1: SC.x0, y1: SC.y, x2: x, y2: SC.y }, dyn)
    const hd = svgEl("g", { class: "handle", transform: `translate(${x.toFixed(1)},0)` }, dyn)
    svgEl("line", { x1: 0, y1: 24, x2: 0, y2: SC.y + 6 }, hd)
    svgEl("circle", { cx: 0, cy: SC.y, r: 6 }, hd)

    // Caption: the latest stop opened at or before the handle.
    const opened = [...cur.stations.values()].filter((s) => !s.hub && s.open <= tc).sort((a, b) => b.open - a.open)
    const anchor = x < 170 ? "start" : x > 770 ? "end" : "middle"
    const cap = svgEl("text", {
      class: "cap",
      x: x + (anchor === "start" ? -4 : anchor === "end" ? 4 : 0),
      y: 15,
      "text-anchor": anchor
    }, dyn)
    const full = this.time >= this.tMax
    if (opened.length) {
      const s = opened[0]!
      svgEl("tspan", { class: "k" }, cap).textContent = full
        ? `full map · last opened ${dhm(s.open)} · `
        : `${dhm(tc)} · opened ${dhm(s.open)} · `
      svgEl("tspan", {}, cap).textContent = trunc(s.node.label, 34)
    } else {
      svgEl("tspan", { class: "k" }, cap).textContent = `${dhm(tc)} · no stations open yet`
    }
    this.scrub.setAttribute("aria-valuetext", full ? "Full map" : dhm(tc))
  }

  private setTime(t: number) {
    this.time = t >= this.tMax - 1 ? Infinity : Math.max(this.tMin, t)
    this.applyTime()
  }

  private applyTime() {
    const cur = this.cur
    if (!cur) return
    const isOpen = (id: string) => {
      const s = cur.stations.get(id)
      return !!s && (!!s.hub || s.open <= this.time)
    }
    for (const [id, r] of this.stEls) r.g.classList.toggle("closed", !isOpen(id))
    for (const r of this.legEls.values()) r.g.classList.toggle("closed", !(isOpen(r.leg.a) && isOpen(r.leg.b)))
    for (const t of this.gLabels.querySelectorAll<SVGElement>("[data-id]")) {
      t.classList.toggle("closed", !isOpen(t.dataset.id ?? ""))
    }
    for (const t of this.gTerm.querySelectorAll<SVGElement>("[data-fam]")) {
      const ids = cur.lineMap.get(t.dataset.fam ?? "")?.ids ?? []
      t.classList.toggle("closed", !isOpen(ids[ids.length - 1] ?? ""))
    }
    this.drawScrubDynamic()
  }

  private bindScrub() {
    const scrubX = (evt: PointerEvent) => {
      const m = this.scrub.getScreenCTM()
      if (!m) return this.SC.x0
      const pt = new DOMPoint(evt.clientX, evt.clientY).matrixTransform(m.inverse())
      return Math.max(this.SC.x0, Math.min(this.SC.x1, pt.x))
    }
    this.scrub.addEventListener("pointerdown", (e) => {
      this.replayToken++
      this.scrub.setPointerCapture(e.pointerId)
      this.setTime(this.tOf(scrubX(e)))
      const move = (ev: PointerEvent) => this.setTime(this.tOf(scrubX(ev)))
      const up = () => {
        this.scrub.removeEventListener("pointermove", move)
        this.scrub.removeEventListener("pointerup", up)
      }
      this.scrub.addEventListener("pointermove", move)
      this.scrub.addEventListener("pointerup", up)
    })
    this.scrub.addEventListener("keydown", (e) => {
      const cur = this.cur
      if (!cur) return
      const events = this.openTimes()
      const tc = Math.min(this.time, this.tMax)
      let nt: number | null = null
      if (e.key === "ArrowLeft") nt = [...events].reverse().find((t) => t < tc) ?? this.tMin
      else if (e.key === "ArrowRight") nt = events.find((t) => t > tc) ?? this.tMax
      else if (e.key === "Home") nt = this.tMin
      else if (e.key === "End") nt = this.tMax
      if (nt === null) return
      e.preventDefault()
      this.replayToken++
      this.setTime(nt)
    })
  }

  private openTimes() {
    const cur = this.cur
    if (!cur) return []
    return [...new Set([...cur.stations.values()].filter((s) => !s.hub).map((s) => s.open))].sort((a, b) => a - b)
  }

  private replay() {
    const token = ++this.replayToken
    if (this.reduced()) {
      // No continuous motion: step stop by stop.
      const events = this.openTimes()
      let i = 0
      this.setTime(this.tMin)
      const step = () => {
        if (token !== this.replayToken || i >= events.length) return
        this.setTime(events[i++]!)
        setTimeout(step, 700)
      }
      setTimeout(step, 700)
      return
    }
    const dur = 7000, t0 = performance.now()
    const tick = (now: number) => {
      if (token !== this.replayToken) return
      const p = Math.min(1, (now - t0) / dur)
      this.setTime(this.tOf(lerp(this.SC.x0, this.SC.x1, p)))
      if (p < 1) requestAnimationFrame(tick)
    }
    requestAnimationFrame(tick)
  }

  // ---- departure board and legend ----
  private bullet(fam: string) {
    const f = famInfo(fam)
    return htmlEl("span", {
      class: "bul" + ("light" in f && f.light ? " light" : ""),
      style: `--c:${f.color}`,
      title: f.name
    }, String(f.n))
  }

  private evidenceLine(ev: string) {
    if (ev.startsWith("#")) {
      const c = this.caps[ev.slice(1)]
      if (c) return htmlEl("div", { class: "ev" }, htmlEl("b", {}, ev), ` ${c.kind} · ${trunc(c.title, 52)} · ${dhm(c.ts)}`)
    }
    return htmlEl("div", { class: "ev" }, ev)
  }

  private showBoard(id: string) {
    const cur = this.cur
    if (!cur) return
    const n = this.node(id), st = cur.stations.get(id), isHub = id === cur.sid
    const lines = st && st.lines.size ? [...st.lines] : [this.famOf(id)]
    const edges = (this.adj.get(id) ?? []).slice().sort((a, b) => {
      const ah = a.o === cur.sid ? 1 : 0, bh = b.o === cur.sid ? 1 : 0
      return bh - ah || b.e.last - a.e.last
    })
    const MAX_ROWS = 8
    const meta: Array<string> = [n.kind]
    if (st && !st.hub && st.open > 0) meta.push(`opened ${dhm(st.open)}`)
    if (st && st.lines.size > 1) {
      meta.push(`interchange: ${[...st.lines].map((f) => famInfo(f).name.replace(" line", "")).join(", ")}`)
    }
    if (isHub) meta.push("the subject")

    this.board.replaceChildren(
      htmlEl(
        "div",
        { class: "bhead" },
        htmlEl("span", {}, isHub ? "DEPARTURES · HERE" : "DEPARTURES"),
        htmlEl("span", { class: "buls" }, (isHub ? cur.lines.map((l) => l.fam) : lines).map((f) => this.bullet(f)))
      ),
      htmlEl("div", { class: "bname" }, n.label),
      htmlEl("div", { class: "bmeta" }, meta.join(" · ")),
      htmlEl(
        "ol",
        { class: "rows" },
        edges.slice(0, MAX_ROWS).map(({ e, o }) => {
          const other = this.node(o), toHub = !isHub && o === cur.sid
          const row = htmlEl(
            "li",
            { class: "row" + (toHub ? " here" : "") + (isHub ? " nav" : "") },
            htmlEl("span", { class: "t" }, e.last > 0 ? [htmlEl("small", {}, day(e.last)), hm(e.last)] : "—"),
            htmlEl("span", {}, this.bullet(this.famOf(o))),
            htmlEl(
              "div",
              {},
              htmlEl(
                "div",
                { class: "rel" },
                e.heading,
                toHub && htmlEl("span", { class: "tag" }, "· interchange"),
                e.derived && htmlEl("span", { class: "prob" }, "· probable")
              ),
              htmlEl("div", { class: "dest" }, other.label),
              e.evidence.slice(0, 2).map((ev) => this.evidenceLine(ev)),
              e.evidence.length > 2 && htmlEl("div", { class: "ev" }, `+${e.evidence.length - 2} more evidence`)
            )
          )
          if (isHub) {
            row.tabIndex = 0
            row.title = `Change to ${other.label}`
            row.addEventListener("click", () => this.pick(o))
            row.addEventListener("keydown", (ev) => {
              if (ev.key === "Enter") this.pick(o)
            })
          }
          return row
        })
      ),
      edges.length > MAX_ROWS ? htmlEl("div", { class: "bfoot" }, `+${edges.length - MAX_ROWS} more departures`) : "",
      isHub ? htmlEl("div", { class: "bfoot" }, "Pick a departure, or a station on the map, to change there.") : ""
    )
  }

  private renderLegend() {
    const cur = this.cur
    if (!cur) return
    const present = cur.lines.map((l) => l.fam).sort((a, b) => famInfo(a).n - famInfo(b).n)
    const swatch = (fam: string) => {
      const f = famInfo(fam), cased = "cased" in f && f.cased
      const s = svgEl("svg", { width: 34, height: 10 })
      svgEl("line", { x1: 2, y1: 5, x2: 32, y2: 5, stroke: f.color, "stroke-width": cased ? 6 : 5, "stroke-linecap": "round" }, s)
      if (cased) svgEl("line", { x1: 2, y1: 5, x2: 32, y2: 5, stroke: "#fff", "stroke-width": 2 }, s)
      return s
    }
    const keySvg = (draw: (s: SVGSVGElement) => void) => {
      const s = svgEl("svg", { width: 26, height: 16 })
      draw(s)
      return s
    }
    const stations = cur.stations.size - 1
    this.legend.replaceChildren(
      htmlEl(
        "div",
        { class: "legend-head" },
        htmlEl("h3", {}, "Lines"),
        htmlEl("span", { class: "mono muted" }, `${stations} stations · ${cur.lines.length} lines`)
      ),
      htmlEl(
        "ul",
        {},
        present.map((fam) => {
          const li = htmlEl(
            "li",
            { class: "line" },
            this.bullet(fam),
            swatch(fam),
            htmlEl("span", { class: "nm" }, famInfo(fam).name),
            htmlEl("span", { class: "ds" }, famInfo(fam).desc)
          )
          li.addEventListener("mouseenter", () => this.focusLine(fam))
          li.addEventListener("mouseleave", () => this.focusLine(null))
          return li
        })
      ),
      htmlEl(
        "div",
        { class: "keys" },
        htmlEl("span", {}, keySvg((s) => {
          svgEl("line", { x1: 0, y1: 8, x2: 26, y2: 8, stroke: "#1c57a5", "stroke-width": 5 }, s)
          svgEl("circle", { cx: 13, cy: 8, r: 4.5, fill: "#fff", stroke: "#1c57a5", "stroke-width": 2.5 }, s)
        }), "Station"),
        htmlEl("span", {}, keySvg((s) => {
          svgEl("circle", { cx: 13, cy: 8, r: 6.5, fill: "#fff", stroke: INK, "stroke-width": 2.5 }, s)
        }), "Interchange, 2+ lines"),
        htmlEl("span", {}, keySvg((s) => {
          svgEl("line", { x1: 0, y1: 8, x2: 26, y2: 8, stroke: MUTED, "stroke-width": 5, "stroke-dasharray": "7 5" }, s)
        }), "Dashed: probable"),
        htmlEl("span", {}, keySvg((s) => {
          svgEl("circle", { cx: 13, cy: 8, r: 7, fill: "#0d2f63" }, s)
        }), "Terminus, +N more")
      )
    )
  }

  private focusLine(fam: string | null) {
    this.svg.classList.toggle("focusing", fam !== null)
    for (const r of this.legEls.values()) r.g.classList.toggle("on", r.leg.fam === fam)
    for (const t of this.gTerm.querySelectorAll<SVGElement>("[data-fam]")) t.classList.toggle("on", t.dataset.fam === fam)
  }

  // ---- picking ----
  private bindStation(g: SVGGElement, id: string) {
    const sid = () => this.cur?.sid ?? ""
    g.addEventListener("pointerenter", () => this.showBoard(id))
    g.addEventListener("pointerleave", () => this.showBoard(sid()))
    g.addEventListener("focus", () => this.showBoard(id))
    g.addEventListener("blur", () => this.showBoard(sid()))
    g.addEventListener("click", () => {
      if (id !== sid()) this.pick(id)
    })
    g.addEventListener("keydown", (e) => {
      if ((e.key === "Enter" || e.key === " ") && id !== sid()) {
        e.preventDefault()
        this.pick(id)
      }
    })
  }

  private pick(id: string) {
    const n = this.nodes.get(id)
    if (!n) return
    this.dispatchEvent(new CustomEvent("picked", { detail: n.ref, bubbles: true, composed: true }))
  }
}

if (typeof customElements !== "undefined" && !customElements.get("gizmo-transit")) {
  customElements.define("gizmo-transit", GizmoTransit)
}
