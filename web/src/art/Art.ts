// Art for the UI, two ways:
//   1. Images generated with Codex CLI ($imagegen) into src/art/generated/<slot>.webp (900px; full-size PNG if Pillow is missing)
//      (see prompts.json and `pnpm art`). When a slot's image exists, it's used.
//   2. Until then, every slot draws generative art with Effect UI's Canvas: a drafted
//      mechanism built from your actual work. One gear per thread, sized by attention,
//      meshed in a train from the biggest down, on a faint drafting grid.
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

export interface Part {
  readonly label: string
  readonly weight: number
  readonly kind: string
}

// ---- deterministic randomness, so the same day always draws the same mechanism ----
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

// Nationwide palette, same tokens as styles.css.
const INK = "#15191f"
const MUTED = "#5a6370"
const BLUE = "#1c57a5"
const BLUE_DEEP = "#0d2f63"
const BLUE_TINT = "#e8eff9"
const RULE = "#d8dde4"
const WASH = "#f3f5f8"

const fillFor = (kind: string): string => {
  switch (kind) {
    case "repo":
      return BLUE
    case "file":
    case "symbol":
      return BLUE_TINT
    case "error":
      return RULE
    case "ticket":
    case "pr":
    case "issue":
      return "#ffffff"
    default:
      return WASH
  }
}

// A spur gear outline: trapezoid teeth around a root circle, all straight segments.
const gear = (cx: number, cy: number, radius: number, teeth: number, phase: number): Array<Canvas.PathCommand> => {
  const depth = Math.min(radius * 0.16, 9)
  const root = radius - depth
  const step = (Math.PI * 2) / teeth
  const at = (a: number, rr: number) => ({ x: cx + Math.cos(a) * rr, y: cy + Math.sin(a) * rr })
  const cmds: Array<Canvas.PathCommand> = []
  for (let i = 0; i < teeth; i++) {
    const a = phase + i * step
    const pts = [at(a, root), at(a + step * 0.12, radius), at(a + step * 0.38, radius), at(a + step * 0.5, root)]
    pts.forEach((p, k) => cmds.push(i === 0 && k === 0 ? Canvas.PathCommand.MoveTo(p) : Canvas.PathCommand.LineTo(p)))
  }
  cmds.push(Canvas.PathCommand.Close())
  return cmds
}

const line = (x1: number, y1: number, x2: number, y2: number, stroke: string, lineWidth = 1): Canvas.Shape =>
  Canvas.Path({
    commands: [Canvas.PathCommand.MoveTo({ x: x1, y: y1 }), Canvas.PathCommand.LineTo({ x: x2, y: y2 })],
    stroke,
    lineWidth
  })

export const gizmoScene = (
  parts: ReadonlyArray<Part>,
  seedText: string,
  width: number,
  height: number,
  options: { readonly labels: boolean } = { labels: true }
): ReadonlyArray<Canvas.Shape> => {
  const r = rng(hash(seedText))
  const shapes: Array<Canvas.Shape> = [Canvas.Rect({ x: 0, y: 0, width, height, fill: "#ffffff" })]

  // Drafting grid.
  const cell = 24
  for (let x = cell; x < width; x += cell) shapes.push(line(x, 0, x, height, "rgba(28,87,165,0.06)"))
  for (let y = cell; y < height; y += cell) shapes.push(line(0, y, width, y, "rgba(28,87,165,0.06)"))

  const list = [...parts].sort((a, b) => b.weight - a.weight).slice(0, 6)
  const items = list.length > 0 ? list : [
    { label: "", weight: 3, kind: "repo" },
    { label: "", weight: 2, kind: "topic" },
    { label: "", weight: 1, kind: "file" }
  ]
  const maxW = Math.max(...items.map((p) => p.weight), 1)

  // Lay the gear train out in unit space: each gear meshes with the one before it,
  // turning a little further round each time so the train curls instead of overlapping.
  const radii = items.map((p) => 0.4 + 0.6 * Math.sqrt(p.weight / maxW))
  const centers: Array<{ x: number; y: number }> = [{ x: 0, y: 0 }]
  let heading = -0.6 + r() * 0.4
  for (let i = 1; i < items.length; i++) {
    const prev = centers[i - 1]!
    const d = (radii[i - 1]! + radii[i]!) * 0.95
    heading += 0.7 + r() * 0.5
    // Swing further round until the new gear clears every gear but the one it meshes with.
    let spot = prev
    for (let k = 0; k < 24; k++) {
      const a = heading + k * 0.26
      spot = { x: prev.x + Math.cos(a) * d, y: prev.y + Math.sin(a) * d }
      const clear = centers.slice(0, -1).every((c, j) => Math.hypot(c.x - spot.x, c.y - spot.y) > (radii[j]! + radii[i]!) * 1.04)
      if (clear) {
        heading = a
        break
      }
    }
    centers.push(spot)
  }
  const minX = Math.min(...centers.map((c, i) => c.x - radii[i]!))
  const maxX = Math.max(...centers.map((c, i) => c.x + radii[i]!))
  const minY = Math.min(...centers.map((c, i) => c.y - radii[i]!))
  const maxY = Math.max(...centers.map((c, i) => c.y + radii[i]!))
  const boxW = width * (options.labels ? 0.56 : 0.9)
  const boxH = height * 0.84
  const scale = Math.min(boxW / (maxX - minX), boxH / (maxY - minY))
  const offX = (options.labels ? width * 0.04 : (width - (maxX - minX) * scale) / 2) - minX * scale
  const offY = (height - (maxY - minY) * scale) / 2 - minY * scale
  const pitch = 13

  const placed = items.map((p, i) => ({
    part: p,
    x: offX + centers[i]!.x * scale,
    y: offY + centers[i]!.y * scale,
    radius: radii[i]! * scale
  }))

  // Construction lines through the main gear's center.
  const main = placed[0]!
  shapes.push(line(main.x, 6, main.x, height - 6, "rgba(13,47,99,0.16)"))
  shapes.push(line(Math.max(6, main.x - main.radius * 1.4), main.y, main.x + main.radius * 1.4, main.y, "rgba(13,47,99,0.16)"))

  placed.forEach((g, i) => {
    const teeth = Math.max(8, Math.round((Math.PI * 2 * g.radius) / pitch))
    const phase = r() * Math.PI
    const filled = fillFor(g.part.kind)
    shapes.push(Canvas.Path({ commands: gear(g.x + 3, g.y + 4, g.radius, teeth, phase), fill: "rgba(21,25,31,0.06)" }))
    shapes.push(
      Canvas.Path({ commands: gear(g.x, g.y, g.radius, teeth, phase), fill: filled, stroke: INK, lineWidth: 1.3, lineJoin: "round" })
    )
    const onBlue = filled === BLUE
    shapes.push(Canvas.Circle({ x: g.x, y: g.y, radius: g.radius * 0.62, stroke: onBlue ? "rgba(255,255,255,0.45)" : "rgba(21,25,31,0.22)", lineWidth: 1 }))
    shapes.push(Canvas.Circle({ x: g.x, y: g.y, radius: Math.max(3, g.radius * 0.2), fill: "#ffffff", stroke: INK, lineWidth: 1.2 }))
    shapes.push(Canvas.Circle({ x: g.x, y: g.y, radius: Math.max(1.2, g.radius * 0.05), fill: i === 0 ? BLUE_DEEP : INK }))
  })

  if (options.labels) {
    // Leader lines out to a label column, spaced so labels never collide.
    const lx = width * 0.66
    const rows = placed
      .map((g) => ({ g, y: g.y }))
      .filter((row) => row.g.part.label !== "")
      .sort((a, b) => a.y - b.y)
    const gap = 22
    for (let i = 1; i < rows.length; i++) rows[i]!.y = Math.max(rows[i]!.y, rows[i - 1]!.y + gap)
    const overflow = rows.length > 0 ? rows[rows.length - 1]!.y - (height - 14) : 0
    if (overflow > 0) rows.forEach((row) => (row.y -= overflow))
    rows.forEach(({ g, y }, i) => {
      shapes.push(
        Canvas.Path({
          commands: [
            Canvas.PathCommand.MoveTo({ x: g.x + g.radius + 4, y: g.y }),
            Canvas.PathCommand.LineTo({ x: lx - 22, y }),
            Canvas.PathCommand.LineTo({ x: lx - 8, y })
          ],
          stroke: "rgba(21,25,31,0.35)",
          lineWidth: 0.8
        })
      )
      shapes.push(
        Canvas.Text({
          x: lx,
          y,
          content: g.part.label.length > 30 ? `${g.part.label.slice(0, 29)}…` : g.part.label,
          font: `${i === 0 ? 600 : 400} 13px "IBM Plex Sans", "Segoe UI", system-ui, sans-serif`,
          fill: i === 0 ? BLUE_DEEP : INK,
          baseline: "middle"
        })
      )
    })
    shapes.push(
      Canvas.Text({
        x: lx,
        y: 14,
        content: "FIG. 1",
        font: `500 10px "IBM Plex Mono", Consolas, monospace`,
        fill: MUTED,
        baseline: "middle"
      })
    )
  }
  return shapes
}

// A slot shows the Codex-generated image if there is one, else the generative mechanism.
export const ArtSlot = <M>(
  h: Html.H<M>,
  slot: Slot,
  options: {
    readonly parts?: ReadonlyArray<Part>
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
    shapes: gizmoScene(options.parts ?? [], options.seed ?? slot, width, height, { labels: options.labels ?? false })
  })
    .class("art", "art-generative", options.className ?? "")
    .attr("role", "img")
    .attr("aria-label", alt)
}
