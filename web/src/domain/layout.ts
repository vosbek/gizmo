// A small force-directed layout, kept pure so it can live in a component's
// Model and advance one step per animation frame.
import { Schema } from "effect"
import type { GraphData } from "./Api.ts"

export const SimNode = Schema.Struct({
  id: Schema.Number,
  kind: Schema.String,
  label: Schema.String,
  weight: Schema.Number,
  x: Schema.Number,
  y: Schema.Number,
  vx: Schema.Number,
  vy: Schema.Number
})
export type SimNode = typeof SimNode.Type

export const SimEdge = Schema.Struct({
  a: Schema.Number,
  b: Schema.Number,
  rel: Schema.String,
  weight: Schema.Number
})
export type SimEdge = typeof SimEdge.Type

export const radius = (n: { readonly weight: number }): number =>
  4 + Math.min(10, Math.sqrt(Math.max(0, n.weight)) * 1.5)

// Seeds positions, keeping the place of nodes that were already on screen.
export const seed = (data: GraphData, previous: ReadonlyArray<SimNode>, showApps: boolean): {
  nodes: ReadonlyArray<SimNode>
  edges: ReadonlyArray<SimEdge>
} => {
  const before = new Map(previous.map((n) => [n.id, n]))
  const nodes = data.nodes.filter((n) => showApps || n.kind !== "app").map((n, i): SimNode => {
    const old = before.get(n.id)
    const angle = i * 2.399963 // golden angle spreads new nodes evenly
    const r = 40 + 14 * Math.sqrt(i)
    return {
      id: n.id,
      kind: n.kind,
      label: n.label,
      weight: n.weight,
      x: old?.x ?? Math.cos(angle) * r,
      y: old?.y ?? Math.sin(angle) * r,
      vx: 0,
      vy: 0
    }
  })
  const ids = new Set(nodes.map((n) => n.id))
  const edges = data.edges
    .filter((e) => ids.has(e.src) && ids.has(e.dst))
    .map((e): SimEdge => ({ a: e.src, b: e.dst, rel: e.rel, weight: e.weight }))
  return { nodes, edges }
}

// One integration step. `alpha` cools from 1 toward 0 so the layout settles.
export const step = (
  nodes: ReadonlyArray<SimNode>,
  edges: ReadonlyArray<SimEdge>,
  alpha: number,
  pinned: number | null
): ReadonlyArray<SimNode> => {
  const n = nodes.length
  const vx = new Float64Array(n)
  const vy = new Float64Array(n)
  const index = new Map(nodes.map((node, i) => [node.id, i]))
  for (let i = 0; i < n; i++) {
    for (let j = i + 1; j < n; j++) {
      let dx = nodes[i]!.x - nodes[j]!.x
      let dy = nodes[i]!.y - nodes[j]!.y
      const d2 = dx * dx + dy * dy + 0.01
      const d = Math.sqrt(d2)
      const f = 4200 / d2
      dx /= d
      dy /= d
      vx[i]! += dx * f
      vy[i]! += dy * f
      vx[j]! -= dx * f
      vy[j]! -= dy * f
    }
  }
  for (const e of edges) {
    const i = index.get(e.a)
    const j = index.get(e.b)
    if (i === undefined || j === undefined) continue
    const dx = nodes[j]!.x - nodes[i]!.x
    const dy = nodes[j]!.y - nodes[i]!.y
    const d = Math.sqrt(dx * dx + dy * dy) + 0.01
    const f = (d - 110) * 0.01 * Math.min(3, 1 + Math.log1p(e.weight))
    vx[i]! += (dx / d) * f
    vy[i]! += (dy / d) * f
    vx[j]! -= (dx / d) * f
    vy[j]! -= (dy / d) * f
  }
  return nodes.map((node, i) => {
    if (node.id === pinned) return { ...node, vx: 0, vy: 0 }
    const nvx = (node.vx + vx[i]! - node.x * 0.006) * 0.5
    const nvy = (node.vy + vy[i]! - node.y * 0.006) * 0.5
    const cap = 24 * alpha + 0.5
    return {
      ...node,
      vx: nvx,
      vy: nvy,
      x: node.x + Math.max(-cap, Math.min(cap, nvx * alpha)),
      y: node.y + Math.max(-cap, Math.min(cap, nvy * alpha))
    }
  })
}

// Fit the layout into the canvas: one uniform scale and a translation.
export interface Fit {
  readonly scale: number
  readonly tx: number
  readonly ty: number
}

export const fit = (nodes: ReadonlyArray<SimNode>, width: number, height: number): Fit => {
  if (nodes.length === 0) return { scale: 1, tx: width / 2, ty: height / 2 }
  let minX = Infinity, minY = Infinity, maxX = -Infinity, maxY = -Infinity
  for (const n of nodes) {
    const r = radius(n) + 4
    minX = Math.min(minX, n.x - r)
    maxX = Math.max(maxX, n.x + r + 90) // room for labels on the right
    minY = Math.min(minY, n.y - r)
    maxY = Math.max(maxY, n.y + r)
  }
  const pad = 24
  const scale = Math.min(1.6, (width - pad * 2) / (maxX - minX), (height - pad * 2) / (maxY - minY))
  return {
    scale,
    tx: pad + (width - pad * 2 - (maxX - minX) * scale) / 2 - minX * scale,
    ty: pad + (height - pad * 2 - (maxY - minY) * scale) / 2 - minY * scale
  }
}

export const toWorld = (f: Fit, x: number, y: number) => ({ x: (x - f.tx) / f.scale, y: (y - f.ty) / f.scale })

export const hit = (nodes: ReadonlyArray<SimNode>, p: { x: number; y: number }, slack: number): SimNode | undefined => {
  let best: SimNode | undefined
  let bestD = Infinity
  for (const n of nodes) {
    const d = Math.hypot(n.x - p.x, n.y - p.y)
    if (d <= radius(n) + slack && d < bestD) {
      best = n
      bestD = d
    }
  }
  return best
}
