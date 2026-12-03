// Every read the UI makes. Each is cached per args and refetched when a
// Command invalidates EventsTag.
import {
  About,
  AboutTag,
  ApiError,
  GizmoEvent,
  EventsTag,
  FocusStats,
  GraphMap,
  Handover,
  ModelTag,
  RelatedResponse,
  Resume,
  SearchResults,
  Settings,
  SettingsTag,
  SsoAccount,
  Status,
  SubjectArgs,
  ThreadSummary,
  Timeline,
  getJson
} from "#domain/Api"
import { Query } from "@effect/ui"
import { Schema } from "effect"

export class GetStatus extends Query.Service<GetStatus>()("gizmo/GetStatus", {
  success: Status,
  error: ApiError,
  staleTime: "5 seconds",
  refetchInterval: "15 seconds",
  tags: [ModelTag]
}) {
  static readonly layer = this.toLayer(() => getJson<Status>("/api/status"))
}

export class GetTimeline extends Query.Service<GetTimeline>()("gizmo/GetTimeline", {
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

export class GetFocus extends Query.Service<GetFocus>()("gizmo/GetFocus", {
  success: FocusStats,
  error: ApiError,
  staleTime: "30 seconds",
  refetchInterval: "60 seconds",
  tags: [EventsTag]
}) {
  static readonly layer = this.toLayer(() => getJson<FocusStats>("/api/focus"))
}

export class GetResume extends Query.Service<GetResume>()("gizmo/GetResume", {
  success: Schema.NullOr(Resume),
  error: ApiError,
  staleTime: "5 minutes",
  tags: [EventsTag]
}) {
  static readonly layer = this.toLayer(() => getJson<Resume | null>("/api/resume"))
}

export class GetRelated extends Query.Service<GetRelated>()("gizmo/GetRelated", {
  args: SubjectArgs.fields,
  success: RelatedResponse,
  error: ApiError,
  staleTime: "30 seconds",
  tags: [EventsTag]
}) {
  static readonly layer = this.toLayer(({ commit, name, node, thread }) =>
    getJson<RelatedResponse>(
      `/api/related?${
        node !== null
          ? `node=${node}`
          : thread !== null
          ? `thread=${thread}`
          : commit !== null
          ? `commit=${encodeURIComponent(commit)}`
          : `name=${encodeURIComponent(name ?? "")}`
      }&limit=25`
    )
  )
}

const subjectQuery = ({ commit, name, node, thread }: SubjectArgs): string =>
  node !== null
    ? `node=${node}`
    : thread !== null
    ? `thread=${thread}`
    : commit !== null
    ? `commit=${encodeURIComponent(commit)}`
    : `name=${encodeURIComponent(name ?? "")}`

export class GetGraphMap extends Query.Service<GetGraphMap>()("gizmo/GetGraphMap", {
  args: SubjectArgs.fields,
  success: GraphMap,
  error: ApiError,
  staleTime: "30 seconds",
  tags: [EventsTag]
}) {
  static readonly layer = this.toLayer((subject) => getJson<GraphMap>(`/api/graph/map?${subjectQuery(subject)}`))
}

export class SearchCaptures extends Query.Service<SearchCaptures>()("gizmo/SearchCaptures", {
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

export class GetEvent extends Query.Service<GetEvent>()("gizmo/GetEvent", {
  args: { id: Schema.Number },
  success: Schema.NullOr(GizmoEvent),
  error: ApiError,
  staleTime: "30 seconds",
  tags: [EventsTag]
}) {
  static readonly layer = this.toLayer(({ id }) => getJson<GizmoEvent | null>(`/api/event/${id}`))
}

export class GetThreads extends Query.Service<GetThreads>()("gizmo/GetThreads", {
  success: Schema.Array(ThreadSummary),
  error: ApiError,
  staleTime: "30 seconds",
  refetchInterval: "60 seconds",
  tags: [EventsTag]
}) {
  static readonly layer = this.toLayer(() => getJson<ReadonlyArray<ThreadSummary>>("/api/threads"))
}

export class GetThreadEvents extends Query.Service<GetThreadEvents>()("gizmo/GetThreadEvents", {
  args: { id: Schema.Number },
  success: Schema.Struct({ events: Schema.Array(GizmoEvent) }),
  error: ApiError,
  staleTime: "30 seconds",
  tags: [EventsTag]
}) {
  static readonly layer = this.toLayer(({ id }) =>
    getJson<{ events: ReadonlyArray<GizmoEvent> }>(`/api/threads/${id}`)
  )
}

export class GetThreadTeam extends Query.Service<GetThreadTeam>()("gizmo/GetThreadTeam", {
  args: { id: Schema.Number },
  success: Schema.Struct({ team: Schema.Array(Handover) }),
  error: ApiError,
  staleTime: "2 minutes"
}) {
  static readonly layer = this.toLayer(({ id }) =>
    getJson<{ team: ReadonlyArray<Handover> }>(`/api/threads/${id}/team`)
  )
}

export class GetAbout extends Query.Service<GetAbout>()("gizmo/GetAbout", {
  success: About,
  error: ApiError,
  staleTime: "30 seconds",
  tags: [AboutTag, ModelTag]
}) {
  static readonly layer = this.toLayer(() => getJson<About>("/api/about"))
}

export class GetSettings extends Query.Service<GetSettings>()("gizmo/GetSettings", {
  success: Settings,
  error: ApiError,
  staleTime: "30 seconds",
  tags: [SettingsTag]
}) {
  static readonly layer = this.toLayer(() => getJson<Settings>("/api/settings"))
}

// The accounts and roles a signed-in AWS user can pick. `session` changes with each sign-in.
export class GetSsoAccounts extends Query.Service<GetSsoAccounts>()("gizmo/GetSsoAccounts", {
  args: { session: Schema.String },
  success: Schema.Struct({ accounts: Schema.Array(SsoAccount) }),
  error: ApiError,
  staleTime: "5 minutes"
}) {
  static readonly layer = this.toLayer(() =>
    getJson<{ accounts: ReadonlyArray<SsoAccount> }>("/api/llm/sso/accounts")
  )
}
