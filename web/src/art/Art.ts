// Art for the UI, two ways:
//   1. Images generated with Codex CLI ($imagegen) into src/art/generated/<slot>.png
//      (see prompts.json and `pnpm art`). When a slot's image exists, it's used.
//   2. Until then, every slot draws generative art with Effect UI's Canvas: a cairn of
//      ink-and-wash stones built from your actual work. One stone per thread, sized by
//      attention, stacked heaviest first, over faint topographic contours.
import { Canvas, type Html } from "@effect/ui/html"
import prompts from "./prompts.json"

const generated = import.meta.glob("./generated/*.{png,jpg,jpeg,webp}", {
  eager: true,
  query: "?url",
  import: "default"
}) as Record<string, string>

export type Slot = keyof typeof prompts.slots

export const artUrl = (slot: Slot): string | undefined => {
  const hit = Object.keys(generated).find((k) => k.includes(`/${slot}.`))
  return hit === undefined ? undefined : generated[hit]
}

export interface Stone {
  readonly label: string
  readonly weight: number
  readonly kind: string
}

// ---- deterministic randomness, so the same day always draws the same cairn ----
const hash = (s: string): number => {
  let h = 2166136261
  for (let i = 0; i < s.length; i++) h = Math.imul(h ^ s.charCodeAt(i), 16777619)
  return h >>> 0
}
const rng = (seed: number) => {
  let a = seed || 1
  return () => {
    a |= 0
    a = (a + 0x6d2b79f5) | 0
    let t = Math.imul(a ^ (a >>> 15), 1 | a)
    t = (t + Math.imul(t ^ (t >>> 7), 61 | t)) ^ t
    return ((t ^ (t >>> 14)) >>> 0) / 4294967296
  }
}

const INK = "#16181b"
const BLUE = "#1c57a5"
const BLUE_SOFT = "#c9daf1"
const GRAY = "#d8dce1"
const GRAY_DEEP = "#aeb4bc"

const fillFor = (kind: string, r: () => number): string => {
  switch (kind) {
    case "repo":
      return BLUE
    case "file":
    case "symbol":
      return BLUE_SOFT
    case "ticket":
    case "pr":
    case "issue":
      return "#ffffff"
    case "error":
      return GRAY_DEEP
    default:
      return r() > 0.5 ? GRAY : "#eceef1"
  }
}

// A closed, slightly irregular blob: eight points around an ellipse joined by curves.
const blob = (cx: number, cy: number, rx: number, ry: number, r: () => number): Array<Canvas.PathCommand> => {
  const n = 8
  const pts = Array.from({ length: n }, (_, i) => {
    const a = (i / n) * Math.PI * 2
    const j = 1 + (r() - 0.5) * 0.16
    const flat = a > 0 && a < Math.PI ? 0.88 : 1 // stones sit flatter on the bottom
    return { x: cx + Math.cos(a) * rx * j, y: cy + Math.sin(a) * ry * j * flat }
  })
  const mid = (p: { x: number; y: number }, q: { x: number; y: number }) => ({ x: (p.x + q.x) / 2, y: (p.y + q.y) / 2 })
  const start = mid(pts[n - 1]!, pts[0]!)
  const cmds: Array<Canvas.PathCommand> = [Canvas.PathCommand.MoveTo(start)]
  for (let i = 0; i < n; i++) {
    const p = pts[i]!
    const m = mid(p, pts[(i + 1) % n]!)
    cmds.push(Canvas.PathCommand.QuadTo({ cpx: p.x, cpy: p.y, x: m.x, y: m.y }))
  }
  cmds.push(Canvas.PathCommand.Close())
  return cmds
}

// Wobbly closed contour around a center, like a topographic map line.
const contour = (cx: number, cy: number, radius: number, maxRx: number, r: () => number): Array<Canvas.PathCommand> => {
  const n = 28
  const phase = r() * Math.PI * 2
  const cmds: Array<Canvas.PathCommand> = []
  for (let i = 0; i <= n; i++) {
    const a = (i / n) * Math.PI * 2
    const wob = 1 + 0.07 * Math.sin(a * 3 + phase) + 0.04 * Math.sin(a * 5 - phase)
    const p = { x: cx + Math.cos(a) * Math.min(radius * 1.6, maxRx) * wob, y: cy + Math.sin(a) * radius * 0.8 * wob }
    cmds.push(i === 0 ? Canvas.PathCommand.MoveTo(p) : Canvas.PathCommand.LineTo(p))
  }
  return cmds
}

export const cairnScene = (
  stones: ReadonlyArray<Stone>,
  seedText: string,
  width: number,
  height: number,
  options: { readonly labels: boolean } = { labels: true }
): ReadonlyArray<Canvas.Shape> => {
  const r = rng(hash(seedText))
  const shapes: Array<Canvas.Shape> = [Canvas.Rect({ x: 0, y: 0, width, height, fill: "#ffffff" })]

  // Topographic lines centered somewhere behind the cairn.
  const cx = width * (options.labels ? 0.36 : 0.5)
  const groundY = height * 0.86
  for (let i = 1; i <= 7; i++) {
    shapes.push(
      Canvas.Path({
        commands: contour(cx + (r() - 0.5) * 30, groundY - height * 0.3, i * height * 0.075, Math.min(cx, width - cx) * 0.92, r),
        stroke: "rgba(28, 87, 165, 0.10)",
        lineWidth: 1
      })
    )
  }

  // Ground: a single ink line with a little life in it.
  const ground: Array<Canvas.PathCommand> = [Canvas.PathCommand.MoveTo({ x: width * 0.06, y: groundY })]
  for (let x = width * 0.06; x <= width * 0.94; x += width / 14) {
    ground.push(Canvas.PathCommand.LineTo({ x, y: groundY + (r() - 0.5) * 2.5 }))
  }
  shapes.push(Canvas.Path({ commands: ground, stroke: INK, lineWidth: 1.2, lineCap: "round" }))

  const list = [...stones].sort((a, b) => b.weight - a.weight).slice(0, 6)
  const items = list.length > 0 ? list : [{ label: "", weight: 3, kind: "topic" }, { label: "", weight: 2, kind: "repo" }, {
    label: "",
    weight: 1,
    kind: "file"
  }]
  const maxW = Math.max(...items.map((s) => s.weight), 1)
  const room = groundY - height * 0.1
  const sizes = items.map((s) => 0.45 + 0.55 * Math.sqrt(s.weight / maxW))
  const totalH = sizes.reduce((a, b) => a + b, 0)
  const unit = Math.min(room / (totalH * 1.75), width * (options.labels ? 0.075 : 0.11))

  let y = groundY
  items.forEach((s, i) => {
    const rx = unit * sizes[i]! * (options.labels ? 2.3 : 1.75)
    const ry = unit * sizes[i]! * 0.82
    const scx = cx + (r() - 0.5) * unit * 0.5
    const scy = y - ry * 0.92
    // Wash shadow, then the stone, then a few hatch strokes for texture.
    shapes.push(Canvas.Path({ commands: blob(scx + ry * 0.18, scy + ry * 0.2, rx, ry, r), fill: "rgba(22,24,27,0.07)" }))
    shapes.push(
      Canvas.Path({ commands: blob(scx, scy, rx, ry, r), fill: fillFor(s.kind, r), stroke: INK, lineWidth: 1.4, lineJoin: "round" })
    )
    for (let k = 0; k < 3; k++) {
      const hx = scx + rx * (0.15 + 0.18 * k)
      shapes.push(
        Canvas.Path({
          commands: [
            Canvas.PathCommand.MoveTo({ x: hx, y: scy + ry * 0.15 }),
            Canvas.PathCommand.LineTo({ x: hx + ry * 0.25, y: scy + ry * 0.55 })
          ],
          stroke: s.kind === "repo" ? "rgba(255,255,255,0.45)" : "rgba(22,24,27,0.18)",
          lineWidth: 1
        })
      )
    }
    if (options.labels && s.label !== "") {
      const lx = width * 0.64
      shapes.push(
        Canvas.Path({
          commands: [
            Canvas.PathCommand.MoveTo({ x: scx + rx + 4, y: scy }),
            Canvas.PathCommand.LineTo({ x: lx - 8, y: scy })
          ],
          stroke: "rgba(22,24,27,0.35)",
          lineWidth: 0.8
        })
      )
      shapes.push(
        Canvas.Text({
          x: lx,
          y: scy,
          content: s.label.length > 30 ? `${s.label.slice(0, 29)}…` : s.label,
          font: `13px "Segoe UI Variable Text", "Segoe UI", system-ui, sans-serif`,
          fill: INK,
          baseline: "middle"
        })
      )
    }
    y = scy - ry * 0.78
  })
  return shapes
}

// A slot shows the Codex-generated image if there is one, else the generative cairn.
export const ArtSlot = <M>(
  h: Html.H<M>,
  slot: Slot,
  options: {
    readonly stones?: ReadonlyArray<Stone>
    readonly seed?: string
    readonly width?: number
    readonly height?: number
    readonly labels?: boolean
    readonly className?: string
  } = {}
) => {
  const url = artUrl(slot)
  const width = options.width ?? 560
  const height = options.height ?? 300
  const alt = prompts.slots[slot].alt
  if (url !== undefined) {
    return h.img.class("art", options.className ?? "").attrs({ src: url, alt, width: String(width), height: String(height) })
  }
  return Canvas.view(h, {
    width,
    height,
    pixelRatio: "auto",
    shapes: cairnScene(options.stones ?? [], options.seed ?? slot, width, height, { labels: options.labels ?? false })
  })
    .class("art", "art-generative", options.className ?? "")
    .attr("role", "img")
    .attr("aria-label", alt)
}
