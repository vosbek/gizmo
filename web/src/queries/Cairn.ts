// Every read the UI makes. Each is cached per args and refetched when a
// Command invalidates EventsTag.
import {
  ApiError,
  CairnEvent,
  EventsTag,
  FocusStats,
  GraphData,
  NodeContext,
  Resume,
  SearchResults,
  Status,
  Timeline,
  getJson
} from "#domain/Api"
import { Query } from "@effect/ui"
import { Schema } from "effect"

export class GetStatus extends Query.Service<GetStatus>()("cairn/GetStatus", {
  success: Status,
  error: ApiError,
  staleTime: "5 seconds",
  refetchInterval: "15 seconds"
}) {
  static readonly layer = this.toLayer(() => getJson<Status>("/api/status"))
}

export class GetTimeline extends Query.Service<GetTimeline>()("cairn/GetTimeline", {
  args: { hours: Schema.Number },
  success: Timeline,
  error: ApiError,
  staleTime: "10 seconds",
  refetchInterval: "60 seconds",
  tags: [EventsTag]
}) {
  static readonly layer = this.toLayer(({ hours }) =>
    getJson<Timeline>(`/api/timeline?hours=${hours}&limit=600`)
  )
}

export class GetFocus extends Query.Service<GetFocus>()("cairn/GetFocus", {
  success: FocusStats,
  error: ApiError,
  staleTime: "30 seconds",
  refetchInterval: "60 seconds",
  tags: [EventsTag]
}) {
  static readonly layer = this.toLayer(() => getJson<FocusStats>("/api/focus"))
}

export class GetResume extends Query.Service<GetResume>()("cairn/GetResume", {
  success: Schema.NullOr(Resume),
  error: ApiError,
  staleTime: "5 minutes",
  tags: [EventsTag]
}) {
  static readonly layer = this.toLayer(() => getJson<Resume | null>("/api/resume"))
}

export class GetGraph extends Query.Service<GetGraph>()("cairn/GetGraph", {
  args: { hours: Schema.Number },
  success: GraphData,
  error: ApiError,
  staleTime: "30 seconds",
  tags: [EventsTag]
}) {
  static readonly layer = this.toLayer(({ hours }) =>
    getJson<GraphData>(`/api/graph?hours=${hours}&limit=90`)
  )
}

export class GetNodeContext extends Query.Service<GetNodeContext>()("cairn/GetNodeContext", {
  args: { id: Schema.Number },
  success: NodeContext,
  error: ApiError,
  staleTime: "30 seconds",
  tags: [EventsTag]
}) {
  static readonly layer = this.toLayer(({ id }) => getJson<NodeContext>(`/api/node/${id}`))
}

export class SearchCaptures extends Query.Service<SearchCaptures>()("cairn/SearchCaptures", {
  args: { q: Schema.String },
  success: SearchResults,
  error: ApiError,
  staleTime: "10 seconds",
  tags: [EventsTag]
}) {
  static readonly layer = this.toLayer(({ q }) =>
    getJson<SearchResults>(`/api/search?q=${encodeURIComponent(q)}`)
  )
}

export class GetEvent extends Query.Service<GetEvent>()("cairn/GetEvent", {
  args: { id: Schema.Number },
  success: Schema.NullOr(CairnEvent),
  error: ApiError,
  staleTime: "30 seconds",
  tags: [EventsTag]
}) {
  static readonly layer = this.toLayer(({ id }) => getJson<CairnEvent | null>(`/api/event/${id}`))
}
