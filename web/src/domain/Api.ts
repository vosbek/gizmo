// Shapes of the Gizmo JSON API (src/server.rs) and a tiny fetch layer.
import { Query } from "@effect/ui"
import { Effect, Schema } from "effect"

export const GizmoEvent = Schema.Struct({
  id: Schema.Number,
  ts: Schema.Number,
  kind: Schema.String,
  app: Schema.String,
  title: Schema.String,
  text: Schema.String,
  duration_ms: Schema.Number,
  pinned: Schema.Boolean
})
export type GizmoEvent = typeof GizmoEvent.Type

export const GraphNode = Schema.Struct({
  id: Schema.Number,
  kind: Schema.String,
  key: Schema.String,
  label: Schema.String,
  weight: Schema.Number,
  last_seen: Schema.Number
})
export type GraphNode = typeof GraphNode.Type

export const AppTime = Schema.Struct({ app: Schema.String, minutes: Schema.Number })
export type AppTime = typeof AppTime.Type

export const Timeline = Schema.Struct({
  events: Schema.Array(GizmoEvent),
  apps: Schema.Array(AppTime)
})
export type Timeline = typeof Timeline.Type

export const FocusStats = Schema.Struct({
  active_minutes: Schema.Number,
  switches: Schema.Number,
  switches_per_hour: Schema.Number,
  longest_deep_minutes: Schema.Number,
  longest_deep_repo: Schema.NullOr(Schema.String),
  longest_deep_start: Schema.NullOr(Schema.Number),
  meeting_minutes: Schema.Number
})
export type FocusStats = typeof FocusStats.Type

// A workstream: captures grouped by branch, ticket or by hand.
export const ThreadSummary = Schema.Struct({
  id: Schema.Number,
  name: Schema.String,
  status: Schema.String,
  auto: Schema.Boolean,
  last_active: Schema.Number,
  workstream: Schema.String,
  minutes: Schema.Number,
  minutes_total: Schema.Number,
  events: Schema.Number,
  anchors: Schema.Array(Schema.String),
  last_title: Schema.String
})
export type ThreadSummary = typeof ThreadSummary.Type

// A teammate's handover for a branch, fetched through git (refs/gizmo/threads).
const HandoverNote = Schema.Struct({ ts: Schema.Number, by: Schema.String, text: Schema.String })
export const Handover = Schema.Struct({
  repo: Schema.String,
  branch: Schema.String,
  author: Schema.String,
  updated: Schema.Number,
  thread: Schema.String,
  workstream: Schema.optionalKey(Schema.String),
  prompts: Schema.Array(HandoverNote),
  edits: Schema.Array(Schema.Struct({ path: Schema.String, count: Schema.Number })),
  commits: Schema.Array(HandoverNote)
})
export type Handover = typeof Handover.Type

export const Resume = Schema.Struct({
  day_start: Schema.Number,
  day_end: Schema.Number,
  threads: Schema.Array(GraphNode),
  last_events: Schema.Array(GizmoEvent),
  pinned: Schema.Array(GizmoEvent),
  focus: FocusStats
})
export type Resume = typeof Resume.Type

export const Answer = Schema.Struct({
  text: Schema.String,
  sources: Schema.Array(GizmoEvent),
  model: Schema.String
})
export type Answer = typeof Answer.Type

export const Status = Schema.Struct({ model: Schema.String, paused: Schema.Boolean })
export type Status = typeof Status.Type

export const SearchResults = Schema.Struct({
  events: Schema.Array(GizmoEvent),
  nodes: Schema.Array(GraphNode)
})
export type SearchResults = typeof SearchResults.Type

// One end of a relation (GET /api/related). `id` is a node id, or the thread id for kind
// "thread"; captures, commits, packs, sessions and apps are named by `key` alone.
export const NodeRef = Schema.Struct({
  kind: Schema.String,
  key: Schema.String,
  label: Schema.String,
  id: Schema.NullOr(Schema.Number)
})
export type NodeRef = typeof NodeRef.Type

export const Related = Schema.Struct({
  rel: Schema.String,
  heading: Schema.String,
  outgoing: Schema.Boolean,
  node: NodeRef,
  count: Schema.Number,
  last: Schema.Number,
  evidence: Schema.Array(Schema.String),
  derived: Schema.Boolean,
  minutes: Schema.optionalKey(Schema.Number)
})
export type Related = typeof Related.Type

export const RelatedResponse = Schema.Struct({
  subject: NodeRef,
  alternatives: Schema.Array(NodeRef),
  related: Schema.Array(Related)
})
export type RelatedResponse = typeof RelatedResponse.Type

// Which subject to ask about: exactly one field is set.
export const SubjectArgs = Schema.Struct({
  node: Schema.NullOr(Schema.Number),
  thread: Schema.NullOr(Schema.Number),
  commit: Schema.NullOr(Schema.String),
  name: Schema.NullOr(Schema.String)
})
export type SubjectArgs = typeof SubjectArgs.Type

export const ActionName = Schema.Literals([
  "explain",
  "review",
  "tests",
  "fix",
  "refactor",
  "summarize",
  "commit_message",
  "story"
])
export type ActionName = typeof ActionName.Type

export class ApiError extends Schema.TaggedError<ApiError>()("ApiError", {
  message: Schema.String
}) {}

// Every query that reads captured events carries this tag, so a pin, delete,
// note or commit refetches the views that show them.
export const EventsTag = Query.Tag("events")

const request = (method: string, path: string, body?: unknown) =>
  Effect.tryPromise({
    try: async (signal) => {
      const init: RequestInit = { method, signal }
      if (body !== undefined) {
        init.headers = { "Content-Type": "application/json" }
        init.body = JSON.stringify(body)
      }
      const response = await fetch(path, init)
      const text = await response.text()
      if (!response.ok) throw new Error(text || `${response.status} ${response.statusText}`)
      return text === "" ? null : JSON.parse(text)
    },
    catch: (cause) =>
      new ApiError({ message: cause instanceof Error ? cause.message : String(cause) })
  })

// The server is ours and typed in Rust; the Schemas above document the shapes
// and type the UI, so responses are trusted rather than decoded.
export const getJson = <A>(path: string): Effect.Effect<A, ApiError> =>
  request("GET", path) as Effect.Effect<A, ApiError>

export const postJson = <A>(path: string, body: unknown = {}): Effect.Effect<A, ApiError> =>
  request("POST", path, body) as Effect.Effect<A, ApiError>

export const deleteJson = (path: string): Effect.Effect<unknown, ApiError> => request("DELETE", path)

// What Help shows about this install (GET /api/about).
export const About = Schema.Struct({
  info: Schema.Struct({
    version: Schema.String,
    commit: Schema.String,
    config_file: Schema.String,
    db_file: Schema.String,
    log_dir: Schema.String,
    policy_file: Schema.String,
    policy: Schema.Struct({
      allow_ocr: Schema.Boolean,
      allow_team_share: Schema.Boolean,
      max_retention_days: Schema.Number
    }),
    ocr: Schema.Boolean,
    team_share: Schema.Boolean,
    retention_days: Schema.Number,
    demo: Schema.Boolean
  }),
  autostart: Schema.Boolean,
  notice_ack: Schema.Boolean,
  model: Schema.String
})
export type About = typeof About.Type
export const AboutTag = Query.Tag("about")
