// Settings: the model (and signing in to it), capture, privacy, hotkeys, code, team,
// appearance and accessibility, this install, and deleting your data. Edits are kept as a
// draft (path -> value) until Save; appearance changes preview at once.
import {
  AboutTag,
  ApiError,
  EventsTag,
  FieldProblem,
  KeyState,
  ModelTag,
  Settings,
  SettingsTag,
  SsoStatus,
  UiSettings,
  fieldProblem,
  getJson,
  postJson,
  putJson
} from "#domain/Api"
import { ALWAYS_SHOWN, TABS } from "#domain/Tabs"
import { ErrorNote } from "#components/Views"
import { ArtSlot } from "../art/Art.ts"
import { GetAbout, GetSettings, GetSsoAccounts, GetStatus } from "#queries/Gizmo"
import { Command, Component, Query, Subscription, UiSchema, type View } from "@effect/ui"
import { Button } from "@effect/ui-kit"
import { Html } from "@effect/ui/html"
import { Cause, Effect, Redacted, Schema, Stream } from "effect"
import { AsyncResult } from "effect/reactivity"

// A draft value: text as typed (numbers and lists are converted on Save), a checkbox, or a list.
const FieldValue = Schema.Union([Schema.String, Schema.Boolean, Schema.Array(Schema.String)])
type FieldValue = typeof FieldValue.Type
type Changes = Readonly<Record<string, FieldValue>>

const TestResult = Schema.Struct({
  ok: Schema.Boolean,
  model: Schema.String,
  ms: Schema.Number,
  error: Schema.optionalKey(Schema.String)
})
type TestResult = typeof TestResult.Type

const SaveResult = Schema.Struct({
  restart_needed: Schema.Boolean,
  model: Schema.String,
  model_error: Schema.NullOr(Schema.String)
})

export const SettingsPageMessage = UiSchema.TaggedEnum({
  ChangedField: { path: Schema.String, value: FieldValue },
  ClickedSave: {},
  ClickedDiscard: {},
  SucceededSave: { restart_needed: Schema.Boolean, model: Schema.String, model_error: Schema.NullOr(Schema.String) },
  FailedSave: { field: Schema.String, message: Schema.String },
  UpdatedKey: { value: Schema.Redacted(Schema.String) },
  ClickedSaveKey: {},
  ClickedRemoveKey: {},
  SucceededSaveKey: { key: KeyState, removed: Schema.Boolean },
  FailedSaveKey: { message: Schema.String },
  ClickedTest: {},
  SucceededTest: { result: TestResult },
  FailedTest: { reason: Schema.String },
  ClickedSignIn: {},
  SucceededStartSso: { status: SsoStatus },
  FailedStartSso: { field: Schema.String, message: Schema.String },
  PolledSso: { status: SsoStatus },
  ClickedOpenSignInPage: {},
  ClickedCancelSignIn: {},
  SucceededCancelSso: { status: SsoStatus },
  ClickedSignOut: {},
  SucceededSignOutSso: { status: SsoStatus },
  FailedSso: { reason: Schema.String },
  PickedAccount: { id: Schema.String, roles: Schema.Array(Schema.String) },
  PickedRole: { role: Schema.String },
  ClickedRestart: {},
  ClickedSaveAndRestart: {},
  ClickedRestartWithoutSaving: {},
  ClickedCancelRestart: {},
  SucceededRestart: {},
  FailedRestart: { reason: Schema.String },
  ClickedAutostart: { on: Schema.Boolean },
  ClickedOpenLogs: {},
  UpdatedConfirm: { value: Schema.String },
  SubmittedDelete: {},
  SucceededChange: { note: Schema.String },
  FailedChange: { reason: Schema.String }
})
type SettingsPageMessage = typeof SettingsPageMessage.Type

export const SettingsPageEvents = UiSchema.TaggedEnum({
  // The appearance the page shows now, saved or not, for the window to apply.
  PreviewedAppearance: { ui: UiSettings }
})

// ------------------------------------------------------------------ commands

// Model calls, tokens and estimated cost (GET /api/llm/usage, src/llm/usage.rs).
const UsagePeriod = Schema.Struct({
  label: Schema.String,
  calls: Schema.Number,
  input: Schema.Number,
  output: Schema.Number,
  cost: Schema.Number,
  unpriced: Schema.Number
})
const LlmUsage = Schema.Struct({
  periods: Schema.Array(UsagePeriod),
  models: Schema.Array(Schema.Tuple([Schema.String, Schema.Number, Schema.Number, Schema.Boolean]))
})
type LlmUsage = typeof LlmUsage.Type

export class GetLlmUsage extends Query.Service<GetLlmUsage>()("gizmo/GetLlmUsage", {
  success: LlmUsage,
  error: ApiError,
  staleTime: "10 seconds",
  refetchInterval: "60 seconds",
  tags: [ModelTag]
}) {
  static readonly layer = this.toLayer(() => getJson<LlmUsage>("/api/llm/usage"))
}

const dollars = (n: number): string => (n === 0 ? "$0.00" : n < 0.01 ? "under $0.01" : `$${n.toFixed(2)}`)
const count = (n: number): string => n.toLocaleString("en-US")

export class SaveSettings extends Command.Service<SaveSettings>()("gizmo/SaveSettings", {
  args: { config: Schema.Unknown },
  success: SettingsPageMessage,
  mode: "switch",
  invalidates: () => [SettingsTag, AboutTag, ModelTag]
}) {
  static readonly layer = this.toLayer(({ config }) =>
    putJson<typeof SaveResult.Type>("/api/settings", { config }).pipe(
      Effect.match({
        onSuccess: (r) =>
          SettingsPageMessage.SucceededSave({
            restart_needed: r.restart_needed,
            model: r.model,
            model_error: r.model_error ?? null
          }),
        onFailure: (e: ApiError) => SettingsPageMessage.FailedSave(fieldProblem(e, "config"))
      })
    )
  )
}

export class SaveKey extends Command.Service<SaveKey>()("gizmo/SaveKey", {
  args: { key: Schema.Redacted(Schema.String) },
  success: SettingsPageMessage,
  mode: "switch",
  invalidates: () => [SettingsTag, ModelTag]
}) {
  static readonly layer = this.toLayer(({ key }) =>
    putJson<KeyState>("/api/llm/key", { key: Redacted.value(key) }).pipe(
      Effect.match({
        onSuccess: (state) =>
          SettingsPageMessage.SucceededSaveKey({ key: state, removed: Redacted.value(key).trim() === "" }),
        onFailure: (e: ApiError) => SettingsPageMessage.FailedSaveKey({ message: fieldProblem(e, "key").message })
      })
    )
  )
}

export class TestModel extends Command.Service<TestModel>()("gizmo/TestModel", {
  success: SettingsPageMessage,
  mode: "switch"
}) {
  static readonly layer = this.toLayer(() =>
    postJson<TestResult>("/api/llm/test").pipe(
      Effect.match({
        onSuccess: (result) => SettingsPageMessage.SucceededTest({ result }),
        onFailure: (e: ApiError) => SettingsPageMessage.FailedTest({ reason: e.message })
      })
    )
  )
}

type Pending = { readonly user_code: string; readonly verify_url: string; readonly expires_at: string }

export class StartSso extends Command.Service<StartSso>()("gizmo/StartSso", {
  args: { start_url: Schema.String, sso_region: Schema.String },
  success: SettingsPageMessage,
  mode: "switch"
}) {
  static readonly layer = this.toLayer(({ start_url, sso_region }) =>
    postJson<Pending>("/api/llm/sso/start", { start_url, sso_region }).pipe(
      Effect.match({
        onSuccess: (p) =>
          SettingsPageMessage.SucceededStartSso({
            status: { state: "pending", user_code: p.user_code, verify_url: p.verify_url, renews: false }
          }),
        onFailure: (e: ApiError) => SettingsPageMessage.FailedStartSso(fieldProblem(e, "llm.bedrock.sso_start_url"))
      })
    )
  )
}

export class CancelSso extends Command.Service<CancelSso>()("gizmo/CancelSso", {
  success: SettingsPageMessage,
  mode: "switch"
}) {
  static readonly layer = this.toLayer(() =>
    postJson<SsoStatus>("/api/llm/sso/cancel").pipe(
      Effect.match({
        onSuccess: (status) => SettingsPageMessage.SucceededCancelSso({ status }),
        onFailure: (e: ApiError) => SettingsPageMessage.FailedSso({ reason: e.message })
      })
    )
  )
}

export class SignOutSso extends Command.Service<SignOutSso>()("gizmo/SignOutSso", {
  success: SettingsPageMessage,
  mode: "switch",
  invalidates: () => [ModelTag]
}) {
  static readonly layer = this.toLayer(() =>
    postJson<SsoStatus>("/api/llm/sso/signout").pipe(
      Effect.match({
        onSuccess: (status) => SettingsPageMessage.SucceededSignOutSso({ status }),
        onFailure: (e: ApiError) => SettingsPageMessage.FailedSso({ reason: e.message })
      })
    )
  )
}

// The server opens the waiting sign-in's page in the default browser; nothing to report.
export class OpenSignInPage extends Command.Service<OpenSignInPage>()("gizmo/OpenSignInPage", {}) {
  static readonly layer = this.toLayer(() => postJson("/api/llm/sso/open").pipe(Effect.ignore))
}

// Whether a Gizmo answers at `origin`. no-cors: a new port is another origin, and all this needs
// to know is that something answered.
const answers = (origin: string) =>
  Effect.promise((signal) =>
    fetch(`${origin}/api/about`, { mode: "no-cors", cache: "no-store", signal }).then(() => true, () => false)
  )

// Asks Gizmo to restart, waits for this one to go and the new one to answer (its port may have
// changed), then loads the window from the new one on the same page.
export class RestartGizmo extends Command.Service<RestartGizmo>()("gizmo/RestartGizmo", {
  success: SettingsPageMessage,
  mode: "switch"
}) {
  static readonly layer = this.toLayer(() =>
    Effect.gen(function*() {
      const { url } = yield* postJson<{ url: string }>("/api/restart")
      // The old process quits shortly after answering; give it up to 8 s to go.
      for (let i = 0; i < 32; i++) {
        yield* Effect.sleep("250 millis")
        if (!(yield* answers(location.origin))) break
      }
      for (let i = 0; i < 120; i++) {
        if (yield* answers(url)) {
          location.assign(`${url}/${location.hash}`)
          return SettingsPageMessage.SucceededRestart()
        }
        yield* Effect.sleep("500 millis")
      }
      return SettingsPageMessage.FailedRestart({ reason: "Gizmo didn't come back. Start gizmo.exe again." })
    }).pipe(Effect.catch((e: ApiError) => Effect.succeed(SettingsPageMessage.FailedRestart({ reason: e.message }))))
  )
}

export class ChangeInstall extends Command.Service<ChangeInstall>()("gizmo/ChangeInstall", {
  args: {
    op: Schema.Literals(["autostart-on", "autostart-off", "open-logs", "delete-data"]),
    confirm: Schema.String
  },
  success: SettingsPageMessage,
  mode: "switch",
  invalidates: ({ op }) => (op === "delete-data" ? [EventsTag, AboutTag] : [AboutTag])
}) {
  static readonly layer = this.toLayer(({ op, confirm }) => {
    const call =
      op === "open-logs"
        ? postJson("/api/logs/open").pipe(Effect.as("Opened the log folder."))
        : op === "delete-data"
        ? postJson("/api/data/delete", { confirm }).pipe(Effect.as("Everything Gizmo captured is deleted."))
        : postJson("/api/autostart", { on: op === "autostart-on" }).pipe(
          Effect.as(op === "autostart-on" ? "Gizmo will start when you sign in." : "Gizmo won't start at sign-in.")
        )
    return call.pipe(
      Effect.match({
        onSuccess: (note) => SettingsPageMessage.SucceededChange({ note }),
        onFailure: (e: ApiError) => SettingsPageMessage.FailedChange({ reason: e.message })
      })
    )
  })
}

// AWS sign-in status, only while Settings is the page shown: every 2 s while a sign-in waits for
// approval, every 30 s while AWS can't be reached (one check can take ~10 s), every 5 minutes
// while signed in, otherwise once. Each start (such as coming back to Settings) checks at once.
const pollSso = (mode: string): Stream.Stream<SettingsPageMessage> => {
  const check = getJson<SsoStatus>("/api/llm/sso/status").pipe(
    Effect.map((status) => SettingsPageMessage.PolledSso({ status })),
    Effect.orElseSucceed(() => null)
  )
  const ticks = mode === "pending"
    ? Stream.tick("2 seconds")
    : mode === "unreachable"
    ? Stream.tick("30 seconds")
    : mode === "signed_in"
    ? Stream.tick("5 minutes")
    : Stream.make(undefined)
  return ticks.pipe(
    Stream.mapEffect(() => check),
    Stream.filter((m): m is NonNullable<typeof m> => m !== null)
  )
}

// ------------------------------------------------------------------ the draft

const NUMBERS = new Set([
  "port",
  "capture.poll_ms",
  "capture.idle_after_secs",
  "capture.clipboard_max_chars",
  "capture.ocr_max_chars",
  "capture.retention_days",
  "code.reindex_secs",
  "code.prompt_budget_tokens",
  "ui.text_scale"
])
const LISTS = new Set([
  "privacy.exclude_apps",
  "privacy.exclude_title_contains",
  "privacy.redact_patterns",
  "code.roots"
])

const at = (obj: unknown, path: string): unknown =>
  path.split(".").reduce<unknown>((o, k) => (o !== null && typeof o === "object" ? (o as Record<string, unknown>)[k] : undefined), obj)

const shown = (v: unknown): string =>
  Array.isArray(v) ? v.join("\n") : v === undefined || v === null ? "" : String(v)

// The draft value as the server wants it, or a problem with it.
const converted = (path: string, v: FieldValue): { value: unknown } | FieldProblem => {
  if (NUMBERS.has(path) && typeof v === "string") {
    const n = Number(v.trim())
    return v.trim() === "" || !Number.isInteger(n) || n < 0
      ? { field: path, message: "Enter a whole number." }
      : { value: n }
  }
  if (LISTS.has(path) && typeof v === "string") {
    return { value: v.split(/\r?\n/).map((l) => l.trim()).filter((l) => l !== "") }
  }
  return { value: v }
}

// The changed fields as one nested object, which the server merges over the saved config.
const patchOf = (changes: Changes): { config: Record<string, unknown> } | FieldProblem => {
  const config: Record<string, unknown> = {}
  for (const [path, v] of Object.entries(changes)) {
    const c = converted(path, v)
    if ("field" in c) return c
    const keys = path.split(".")
    let node = config
    for (const k of keys.slice(0, -1)) {
      node = (node[k] ??= {}) as Record<string, unknown>
    }
    node[keys[keys.length - 1]!] = c.value
  }
  return { config }
}

// The draft left once `sent` is saved: a field edited again while the save was on its way
// keeps its newer value.
const unsaved = (changes: Changes, sent: Changes): Changes =>
  Object.fromEntries(
    Object.entries(changes).filter(([path, v]) => !(path in sent) || JSON.stringify(sent[path]) !== JSON.stringify(v))
  )

// The appearance with the draft applied, for the preview.
const draftUi = (saved: UiSettings, changes: Changes): UiSettings => {
  const pick = <K extends keyof UiSettings>(k: K): UiSettings[K] => {
    const v = changes[`ui.${k}`]
    if (v === undefined) return saved[k]
    if (k === "text_scale") {
      const n = Number(v)
      return (Number.isFinite(n) ? n : saved.text_scale) as UiSettings[K]
    }
    return v as UiSettings[K]
  }
  return {
    text_scale: pick("text_scale"),
    reduce_motion: pick("reduce_motion"),
    high_contrast: pick("high_contrast"),
    density: pick("density"),
    underline_links: pick("underline_links"),
    hidden_tabs: pick("hidden_tabs")
  }
}

const failureText = (cause: Cause.Cause<ApiError>, fallback: string): string => {
  const e = Cause.squash(cause)
  return e instanceof ApiError ? e.message : fallback
}

// No inference profile chosen yet: empty, or the placeholder older versions wrote.
const chatModelUnset = (m: string) => m.trim() === "" || m.trim().endsWith("/REPLACE_ME")

const settingsOf = (r: AsyncResult.AsyncResult<Settings, ApiError>): Settings | null =>
  AsyncResult.isSuccess(r) ? r.value : null

const PROVIDER_LABEL: Readonly<Record<string, string>> = {
  anthropic: "Claude API",
  bedrock: "Amazon Bedrock",
  local: "Local server",
  embedded: "Built-in model",
  none: "None (capture only)"
}

const SOURCE_LABEL: Readonly<Record<string, string>> = {
  settings: "Settings (Windows Credential Manager)",
  config: "config.toml",
  environment: "the ANTHROPIC_API_KEY environment variable"
}

const when = (iso: string | undefined): string =>
  iso === undefined ? "" : new Date(iso).toLocaleString([], { weekday: "short", hour: "numeric", minute: "2-digit" })

// ------------------------------------------------------------------ the page

const SettingsPageModel = Schema.Struct({
  changes: Schema.Record(Schema.String, FieldValue),
  // The changes in the save on its way, so edits typed meanwhile survive its success.
  sending: Schema.Record(Schema.String, FieldValue),
  problem: Schema.NullOr(FieldProblem),
  saved: Schema.NullOr(SaveResult),
  keyDraft: Schema.Redacted(Schema.String),
  keyNote: Schema.NullOr(Schema.String),
  test: Schema.NullOr(TestResult),
  testError: Schema.NullOr(Schema.String),
  sso: Schema.NullOr(SsoStatus),
  ssoError: Schema.NullOr(Schema.String),
  restarting: Schema.Boolean,
  restartError: Schema.NullOr(Schema.String),
  // Restart was asked for with unsaved changes: the page asks what to do with them.
  confirmRestart: Schema.Boolean,
  restartAfterSave: Schema.Boolean,
  confirm: Schema.String,
  note: Schema.NullOr(Schema.String),
  error: Schema.NullOr(Schema.String)
})

const empty = Redacted.make("")

export const SettingsPage = Html.component({
  name: "SettingsPage",
  model: SettingsPageModel,
  // `active`: Settings is the page shown (it stays mounted, hidden, while another page is).
  props: Schema.Struct({ active: Schema.Boolean }),
  message: SettingsPageMessage,
  events: SettingsPageEvents,
  queries: {
    settings: { query: GetSettings, args: () => ({}) },
    about: { query: GetAbout, args: () => ({}) },
    status: { query: GetStatus, args: () => ({}) },
    usage: { query: GetLlmUsage, args: ({ props }) => (props.active ? {} : undefined) },
    accounts: {
      query: GetSsoAccounts,
      args: ({ model }) =>
        model.sso?.state === "signed_in" ? { session: model.sso.session_ends ?? "" } : undefined
    }
  }
}).make({
  init: () => ({
    changes: {},
    sending: {},
    problem: null,
    saved: null,
    keyDraft: empty,
    keyNote: null,
    test: null,
    testError: null,
    sso: null,
    ssoError: null,
    restarting: false,
    restartError: null,
    confirmRestart: false,
    restartAfterSave: false,
    confirm: "",
    note: null,
    error: null
  }),
  update: {
    ChangedField: ($, { path, value }) => {
      const changes = { ...$.model.changes, [path]: value }
      const s = settingsOf($.queries.settings)
      const step = $.evolve({ changes, problem: null, saved: null })
      return path.startsWith("ui.") && s !== null
        ? step.emit(SettingsPageEvents.PreviewedAppearance({ ui: draftUi(s.config.ui, changes) }))
        : step
    },
    ClickedSave: ($) => {
      const patch = patchOf($.model.changes)
      if ("field" in patch) return $.evolve({ problem: patch })
      return $.evolve({ sending: $.model.changes, problem: null, saved: null })
        .run(SaveSettings.make({ config: patch.config }))
    },
    ClickedDiscard: ($) => {
      const s = settingsOf($.queries.settings)
      const step = $.evolve({ changes: {}, problem: null, confirmRestart: false })
      return s === null ? step : step.emit(SettingsPageEvents.PreviewedAppearance({ ui: s.config.ui }))
    },
    SucceededSave: ($, saved) => {
      const changes = unsaved($.model.changes, $.model.sending)
      return $.model.restartAfterSave
        ? $.evolve({ changes, sending: {}, problem: null, saved, restartAfterSave: false, restarting: true, restartError: null })
          .run(RestartGizmo.make({}))
        : $.evolve({ changes, sending: {}, problem: null, saved, confirmRestart: false })
    },
    FailedSave: ($, problem) => $.evolve({ sending: {}, problem, restartAfterSave: false }),
    UpdatedKey: ($, { value }) => $.evolve({ keyDraft: value, keyNote: null }),
    ClickedSaveKey: ($) =>
      Redacted.value($.model.keyDraft).trim() === ""
        ? $.model
        : $.evolve({ keyNote: null }).run(SaveKey.make({ key: $.model.keyDraft })),
    ClickedRemoveKey: ($) => $.evolve({ keyNote: null }).run(SaveKey.make({ key: empty })),
    SucceededSaveKey: ($, { key, removed }) =>
      $.evolve({
        keyDraft: empty,
        keyNote: removed
          ? key.set ? `Removed. Gizmo now uses ${key.mask} from ${SOURCE_LABEL[key.source] ?? key.source}.` : "Removed."
          : `Saved. Gizmo uses ${key.mask}.`
      }),
    FailedSaveKey: ($, { message }) => $.evolve({ keyNote: message }),
    ClickedTest: ($) => {
      const s = settingsOf($.queries.settings)
      // Nothing to call yet: say what's missing without asking the server to try.
      return s !== null && s.config.llm.provider === "bedrock" && chatModelUnset(s.config.llm.bedrock.chat_model)
        ? $.evolve({ test: null, testError: "Set an inference profile first." })
        : $.evolve({ test: null, testError: null }).run(TestModel.make({}))
    },
    SucceededTest: ($, { result }) => $.evolve({ test: result }),
    FailedTest: ($, { reason }) => $.evolve({ testError: reason }),
    ClickedSignIn: ($) => {
      const s = settingsOf($.queries.settings)
      if (s === null) return $.model
      const draft = (p: string) => shown($.model.changes[p] ?? at(s.config, p))
      return $.evolve({ ssoError: null, problem: null }).run(
        StartSso.make({ start_url: draft("llm.bedrock.sso_start_url"), sso_region: draft("llm.bedrock.sso_region") })
      )
    },
    SucceededStartSso: ($, { status }) => $.evolve({ sso: status }),
    FailedStartSso: ($, problem) => $.evolve({ problem }),
    PolledSso: ($, { status }) => $.evolve({ sso: status }),
    ClickedOpenSignInPage: ($) => $.run(OpenSignInPage.make({})),
    ClickedCancelSignIn: ($) => $.run(CancelSso.make({})),
    SucceededCancelSso: ($, { status }) => $.evolve({ sso: status }),
    ClickedSignOut: ($) => $.evolve({ ssoError: null }).run(SignOutSso.make({})),
    SucceededSignOutSso: ($, { status }) => $.evolve({ sso: status }),
    FailedSso: ($, { reason }) => $.evolve({ ssoError: reason }),
    PickedAccount: ($, { id, roles }) =>
      $.evolve({
        changes: {
          ...$.model.changes,
          "llm.bedrock.sso_account_id": id,
          "llm.bedrock.sso_role_name": roles.length === 1 ? roles[0]! : ""
        },
        saved: null
      }),
    PickedRole: ($, { role }) =>
      $.evolve({ changes: { ...$.model.changes, "llm.bedrock.sso_role_name": role }, saved: null }),
    ClickedRestart: ($) =>
      Object.keys($.model.changes).length > 0
        ? $.evolve({ confirmRestart: true })
        : $.evolve({ restarting: true, restartError: null }).run(RestartGizmo.make({})),
    ClickedSaveAndRestart: ($) => {
      const patch = patchOf($.model.changes)
      if ("field" in patch) return $.evolve({ problem: patch, confirmRestart: false })
      return $.evolve({ sending: $.model.changes, confirmRestart: false, restartAfterSave: true, problem: null, saved: null })
        .run(SaveSettings.make({ config: patch.config }))
    },
    ClickedRestartWithoutSaving: ($) =>
      $.evolve({ confirmRestart: false, restarting: true, restartError: null }).run(RestartGizmo.make({})),
    ClickedCancelRestart: ($) => $.evolve({ confirmRestart: false }),
    SucceededRestart: ($) => $.model,
    FailedRestart: ($, { reason }) => $.evolve({ restarting: false, restartError: reason }),
    ClickedAutostart: ($, { on }) =>
      $.evolve({ note: null, error: null }).run(ChangeInstall.make({ op: on ? "autostart-on" : "autostart-off", confirm: "" })),
    ClickedOpenLogs: ($) => $.evolve({ note: null, error: null }).run(ChangeInstall.make({ op: "open-logs", confirm: "" })),
    UpdatedConfirm: ($, { value }) => $.evolve({ confirm: value }),
    SubmittedDelete: ($) =>
      $.model.confirm.trim().toLowerCase() !== "delete"
        ? $.model
        : $.evolve({ note: null, error: null }).run(ChangeInstall.make({ op: "delete-data", confirm: $.model.confirm })),
    SucceededChange: ($, { note }) => $.evolve({ note, error: null, confirm: "" }),
    FailedChange: ($, { reason }) => $.evolve({ error: reason })
  },
  subscriptions: ({ model, props, queries }) => {
    const s = settingsOf(queries.settings)
    const provider = s === null ? null : shown(model.changes["llm.provider"] ?? s.config.llm.provider)
    const state = model.sso?.state
    const mode = state === "pending" || state === "unreachable" || state === "signed_in" ? state : "once"
    return [props.active && provider === "bedrock" && Subscription.make("sso", mode, pollSso)]
  },
  view: (h, model) => {
    const s = settingsOf(h.queries.settings)
    if (s === null) {
      return h.section.class("page settings").children(
        h.header.class("page-head").children(h.h1("Settings")),
        AsyncResult.isFailure(h.queries.settings)
          ? ErrorNote(h, "Can't reach Gizmo. Is gizmo.exe running?")
          : h.p.class("muted").children("Loading…")
      )
    }
    const M = SettingsPageMessage
    const about = AsyncResult.isSuccess(h.queries.about) ? h.queries.about.value : null
    const status = AsyncResult.isSuccess(h.queries.status) ? h.queries.status.value : null
    const saving = h.isRunning(SaveSettings)
    const installing = h.isRunning(ChangeInstall)
    const value = (path: string): FieldValue | unknown => model.changes[path] ?? at(s.config, path)
    const locked = (path: string) => s.locked.includes(path) && path !== "capture.retention_days"
    const changed = Object.keys(model.changes).length > 0
    // Paths drawn below, so a problem with any other field shows by the Save button.
    const drawn = new Set<string>()
    const problemFor = (path: string) => {
      drawn.add(path)
      const p = model.problem
      return p !== null && (p.field === path || p.field.startsWith(`${path}[`)) ? p.message : null
    }
    const id = (path: string) => `set-${path.replace(/\./g, "-")}`

    // The control's id, validity and lock, which every field control carries.
    // The control's id, validity and lock note, hint and error, which screen readers read with it.
    const controlAttrs = (path: string, hint?: string) => {
      const problem = problemFor(path) !== null
      const described = [
        locked(path) && `${id(path)}-lock`,
        hint !== undefined && `${id(path)}-hint`,
        problem && `${id(path)}-error`
      ].filter((x): x is string => typeof x === "string")
      return {
        id: id(path),
        "aria-invalid": problem ? ("true" as const) : ("false" as const),
        ...(described.length > 0 ? { "aria-describedby": described.join(" ") } : {})
      }
    }
    const Notes = (path: string, hint?: string) => {
      const problem = problemFor(path)
      return [
        locked(path) && h.p.key("lock").attr("id", `${id(path)}-lock`).class("hint small muted").children("Set by your administrator"),
        hint !== undefined && h.p.key("hint").attr("id", `${id(path)}-hint`).class("hint small muted").children(hint),
        problem !== null &&
          h.p.key("error").attrs({ id: `${id(path)}-error`, role: "alert" }).class("field-error small").children(problem)
      ]
    }
    const Field = (path: string, label: string, control: View.Content<SettingsPageMessage>, hint?: string) =>
      h.div.key(path).class("field", problemFor(path) !== null && "invalid").children(
        h.label.attr("for", id(path)).children(label),
        control,
        Notes(path, hint)
      )
    // Locked fields show what Gizmo actually does; the rest show the draft.
    // Retention can be lowered under a policy cap, so it isn't locked; the saved value shows
    // capped, as Gizmo applies it, until the user changes it.
    // The inference profile placeholder older versions wrote shows as an empty field.
    const textOf = (path: string) =>
      path === "llm.bedrock.chat_model" && !(path in model.changes) && chatModelUnset(s.config.llm.bedrock.chat_model)
        ? ""
        : shown(
          locked(path) || (path === "capture.retention_days" && !(path in model.changes) && s.locked.includes(path))
            ? at(s.effective, path)
            : value(path)
        )
    const Text = (path: string, label: string, hint?: string, placeholder = "") =>
      Field(
        path,
        label,
        h.input
          .attrs({ type: "text", placeholder, spellcheck: "false", autocomplete: "off", ...controlAttrs(path, hint) })
          .disabled(locked(path))
          .value(textOf(path))
          .on("input", ({ value }) => M.ChangedField({ path, value })),
        hint
      )
    const Num = (path: string, label: string, hint?: string, max?: number) =>
      Field(
        path,
        label,
        h.input
          .attrs({ type: "number", min: "0", ...(max === undefined ? {} : { max: String(max) }), inputmode: "numeric", ...controlAttrs(path, hint) })
          .disabled(locked(path))
          .class("num")
          .value(textOf(path))
          .on("input", ({ value }) => M.ChangedField({ path, value })),
        hint
      )
    const List = (path: string, label: string, hint = "One per line.") =>
      Field(
        path,
        label,
        h.textarea
          .attrs({ rows: "3", spellcheck: "false", ...controlAttrs(path, hint) })
          .disabled(locked(path))
          .class("list-input")
          .value(textOf(path))
          .on("input", ({ value }) => M.ChangedField({ path, value })),
        hint
      )
    const Check = (path: string, label: string, hint?: string) => {
      const on = Boolean(locked(path) ? at(s.effective, path) : value(path))
      return h.div.key(path).class("field check-field").children(
        h.label.class("check").children(
          h.input
            .attrs({ type: "checkbox", ...controlAttrs(path, hint) })
            .checked(on)
            .disabled(locked(path))
            .on("change", ({ checked }) => M.ChangedField({ path, value: checked })),
          label
        ),
        Notes(path, hint)
      )
    }
    const Choose = (path: string, label: string, options: ReadonlyArray<readonly [string, string]>) => {
      const current = textOf(path)
      return Field(
        path,
        label,
        h.select.attrs(controlAttrs(path)).disabled(locked(path)).on("change", ({ value }) => M.ChangedField({ path, value })).children(
          options.map(([v, text]) => h.option.key(v).attrs({ value: v }).selected(v === current).children(text))
        )
      )
    }
    const needsRestart = (section: string) =>
      s.restart.some((p) => p === section || p === `${section}.*`)
    const Section = (key: string, title: string) =>
      h.section.key(key).class("block settings-block").attr("aria-labelledby", `h-${key}`).children(
        h.div.class("block-head").children(
          h.h2.attr("id", `h-${key}`).children(title),
          needsRestart(key) && h.span.class("restart-tag small").children("Applies after restart")
        )
      )

    // ---- Model
    const provider = shown(value("llm.provider"))
    const providerProblem = problemFor("llm.provider")
    const key = s.key
    const sso = model.sso
    const accounts = h.queries.accounts
    const accountId = shown(value("llm.bedrock.sso_account_id"))
    const roleName = shown(value("llm.bedrock.sso_role_name"))
    const accountList = AsyncResult.isSuccess(accounts) ? accounts.value.accounts : []
    const account = accountList.find((a) => a.id === accountId)
    const llmChanged = Object.keys(model.changes).some((p) => p.startsWith("llm."))
    const startUrl = shown(value("llm.bedrock.sso_start_url"))
    const signingIn = h.isRunning(StartSso)

    const SignIn = () =>
      h.div.key("signin").class("signin").children(
        h.h3("Sign in with AWS"),
        h.p.class("small muted").children(
          "Use your company's AWS access portal (IAM Identity Center). Gizmo keeps a profile named gizmo in your .aws folder."
        ),
        Text("llm.bedrock.sso_start_url", "AWS access portal URL", undefined, "https://my-company.awsapps.com/start"),
        Text("llm.bedrock.sso_region", "Access portal region", "Where your access portal lives, like us-east-1.", "us-east-1"),
        sso === null
          ? h.p.class("small muted").children("Checking your AWS sign-in…")
          : sso.state === "pending"
          ? h.div.class("sso-pending").attr("role", "status").children(
            h.p.children(
              "Approve the sign-in in your browser. Check that it shows this code: ",
              h.strong.class("mono user-code").children(sso.user_code ?? "")
            ),
            h.div.class("toolbar").children(
              h.button.class("btn").attr("type", "button").on("click", M.ClickedOpenSignInPage()).children("Open the sign-in page again"),
              h.button.class("link").attr("type", "button").on("click", M.ClickedCancelSignIn()).children("Cancel")
            )
          )
          : sso.state === "signed_in" || sso.state === "unreachable"
          ? h.div.class("sso-signed-in").children(
            AsyncResult.isFailure(accounts)
              ? ErrorNote(h, failureText(accounts.cause, "Can't list your AWS accounts."))
              : !AsyncResult.isSuccess(accounts)
              ? h.p.class("small muted").children(sso.state === "signed_in" ? "Loading your accounts…" : "")
              : h.div.class("pickers").children(
                h.div.class("field").children(
                  h.label.attr("for", "set-sso-account").children("Account"),
                  h.select
                    .attr("id", "set-sso-account")
                    .on("change", ({ value }) =>
                      M.PickedAccount({ id: value, roles: accountList.find((a) => a.id === value)?.roles ?? [] })
                    )
                    .children(
                      h.option.key("").attrs({ value: "" }).selected(account === undefined).children("Choose an account"),
                      accountList.map((a) =>
                        h.option.key(a.id).attrs({ value: a.id }).selected(a.id === accountId).children(`${a.name} (${a.id})`)
                      )
                    ),
                  problemFor("llm.bedrock.sso_account_id") !== null &&
                    h.p.class("field-error small").attr("role", "alert").children(model.problem?.message ?? "")
                ),
                h.div.class("field").children(
                  h.label.attr("for", "set-sso-role").children("Role"),
                  h.select
                    .attr("id", "set-sso-role")
                    .disabled(account === undefined)
                    .on("change", ({ value }) => M.PickedRole({ role: value }))
                    .children(
                      h.option.key("").attrs({ value: "" }).selected(!(account?.roles ?? []).includes(roleName)).children("Choose a role"),
                      (account?.roles ?? []).map((r) => h.option.key(r).attrs({ value: r }).selected(r === roleName).children(r))
                    ),
                  problemFor("llm.bedrock.sso_role_name") !== null &&
                    h.p.class("field-error small").attr("role", "alert").children(model.problem?.message ?? "")
                )
              ),
            ("llm.bedrock.sso_account_id" in model.changes || "llm.bedrock.sso_role_name" in model.changes) &&
              h.p.class("small").children("Save to use this account and role."),
            sso.state === "unreachable"
              ? h.p.class("small").attr("role", "status").children(sso.error ?? "Couldn't reach AWS — check your connection.")
              : h.p.class("small signed-in").attr("role", "status").children(
                "Signed in to AWS",
                sso.session_ends !== undefined ? `. This session ends ${when(sso.session_ends)}` : "",
                sso.renews ? " and renews by itself." : ".",
                " ",
                h.button.class("link").attr("type", "button").on("click", M.ClickedSignOut()).children("Sign out")
              )
          )
          : h.div.class("toolbar").children(
            sso.state === "expired" && h.p.class("small").attr("role", "status").children("Your AWS sign-in has ended."),
            Button(h, { onPress: M.ClickedSignIn(), props: { disabled: signingIn || startUrl.trim() === "" } })
              .class("btn")
              .children(signingIn ? "Starting…" : sso.state === "expired" ? "Sign in again" : "Sign in with AWS")
          ),
        sso !== null && sso.state === "signed_out" && sso.error !== undefined &&
          h.p.class("small").attr("role", "status").children(sso.error),
        model.ssoError !== null && ErrorNote(h, model.ssoError)
      )

    const ModelSection = Section("llm", "Model").children(
      h.p.class("small muted").children(
        "A model is called only when you ask: from Workbench, Ask, or Test connection below. In use now: ",
        h.span.class("mono").children(model.saved?.model ?? status?.model ?? "…"),
        "."
      ),
      h.fieldset.class("field radios").children(
        h.legend.children("Provider"),
        s.providers.map((p) =>
          h.label.key(p).class("check").children(
            h.input
              .attrs({ type: "radio", name: "provider", value: p })
              .checked(provider === p)
              .on("change", () => M.ChangedField({ path: "llm.provider", value: p })),
            PROVIDER_LABEL[p] ?? p
          )
        ),
        providerProblem !== null && h.p.class("field-error small").attr("role", "alert").children(providerProblem)
      ),
      provider === "anthropic" && h.div.key("anthropic").class("provider").children(
        Text("llm.anthropic.model", "Model", "A Claude model ID, like claude-sonnet-5-5."),
        h.div.class("field").children(
          h.label.attr("for", "set-key").children("API key"),
          h.div.class("key-row").children(
            h.input
              .attrs({
                type: "password",
                id: "set-key",
                "aria-describedby": "set-key-hint",
                autocomplete: "off",
                spellcheck: "false",
                placeholder: key.set ? key.mask : "sk-ant-…"
              })
              .value(Redacted.value(model.keyDraft))
              .on("input", ({ value }) => M.UpdatedKey({ value: Redacted.make(value) })),
            Button(h, {
              onPress: M.ClickedSaveKey(),
              props: { disabled: h.isRunning(SaveKey) || Redacted.value(model.keyDraft).trim() === "" }
            }).class("btn").children("Save key"),
            key.source === "settings" &&
              Button(h, { onPress: M.ClickedRemoveKey(), props: { disabled: h.isRunning(SaveKey) } })
                .class("btn")
                .children("Remove")
          ),
          h.p.attr("id", "set-key-hint").class("hint small muted").children(
            key.set
              ? key.source === "config"
                ? `Using ${key.mask} from the api_key line in ${about?.info.config_file ?? "config.toml"}. ` +
                  "Save the key here, then delete that line: config.toml isn't a safe place for it."
                : `Using ${key.mask} from ${SOURCE_LABEL[key.source] ?? key.source}.`
              : "No key yet. It's kept in Windows Credential Manager, never in config.toml."
          ),
          model.keyNote !== null && h.p.class("small").attr("role", "status").children(model.keyNote)
        )
      ),
      provider === "bedrock" && h.div.key("bedrock").class("provider").children(
        Text("llm.bedrock.region", "Bedrock region", undefined, "us-east-1"),
        Text(
          "llm.bedrock.chat_model",
          "Inference profile ARN",
          textOf("llm.bedrock.chat_model") === "" && !("llm.bedrock.chat_model" in model.changes)
            ? "Not set yet. An application inference profile ARN, or a model ID."
            : "An application inference profile ARN, or a model ID.",
          "Your application inference profile ARN"
        ),
        Text("llm.bedrock.embed_model", "Embeddings profile", "Optional. Used for embeddings, like Titan Text Embeddings V2."),
        startUrl.trim() === "" &&
          Text("llm.bedrock.aws_profile", "AWS profile", "Optional. A profile from your .aws folder; empty uses the default chain."),
        SignIn()
      ),
      provider === "local" && h.div.key("local").class("provider").children(
        Text("llm.local.base_url", "Server URL", "Any OpenAI-compatible server: llama-server, Ollama, LM Studio.", "http://127.0.0.1:8080"),
        Text("llm.local.model", "Model")
      ),
      provider === "embedded" && h.div.key("embedded").class("provider").children(
        Text("llm.embedded.gguf_path", "GGUF file"),
        Text("llm.embedded.tokenizer_path", "tokenizer.json")
      ),
      h.div.class("toolbar test-row").children(
        Button(h, { onPress: M.ClickedTest(), props: { disabled: h.isRunning(TestModel) || llmChanged } })
          .class("btn")
          .attr("aria-describedby", llmChanged ? "test-hint" : undefined)
          .children(h.isRunning(TestModel) ? "Testing…" : "Test connection"),
        llmChanged && h.span.attr("id", "test-hint").class("small muted").children("Save to test these changes.")
      ),
      model.test !== null && h.p.class("small test-result").attr("role", "status").children(
        model.test.ok
          ? `Connected: ${model.test.model} answered in ${model.test.ms} ms.`
          : `${model.test.model} didn't answer: ${model.test.error ?? "unknown error"}`
      ),
      model.testError !== null && ErrorNote(h, model.testError),
      model.saved?.model_error != null && ErrorNote(h, `The model can't start: ${model.saved.model_error}`),
      Usage()
    )

    // ---- Model usage and cost
    function Usage() {
      const usage = h.queries.usage
      if (!AsyncResult.isSuccess(usage)) {
        return AsyncResult.isFailure(usage) ? ErrorNote(h, "Couldn't read model usage.") : null
      }
      const { periods, models } = usage.value
      const all = periods[periods.length - 1]
      const plural = (n: number, one: string, many: string) => (n === 1 ? one : many)
      return h.div.key("usage").class("usage").children(
        h.h3("Usage and cost"),
        all === undefined || all.calls === 0
          ? h.p.class("small muted").children("No model calls yet. Gizmo calls the model only when you click an action.")
          : h.table.class("events compact usage-table").children(
            h.thead.children(
              h.tr.children(
                h.th.attr("scope", "col").children("Period"),
                h.th.attr("scope", "col").class("num").children("Calls"),
                h.th.attr("scope", "col").class("num").children("Tokens in"),
                h.th.attr("scope", "col").class("num").children("Tokens out"),
                h.th.attr("scope", "col").class("num").children("Estimated cost")
              )
            ),
            h.tbody.children(
              periods.map((p) =>
                h.tr.key(p.label).children(
                  h.th.attr("scope", "row").children(p.label),
                  h.td.class("num mono").children(count(p.calls)),
                  h.td.class("num mono").children(count(p.input)),
                  h.td.class("num mono").children(count(p.output)),
                  h.td.class("num mono").children(dollars(p.cost) + (p.unpriced > 0 ? " *" : ""))
                )
              )
            )
          ),
        models.length > 0 && h.p.class("small muted").children(
          "Last 30 days by model: " +
            models.map(([m, calls, cost, priced]) => `${m} (${count(calls)} ${plural(calls, "call", "calls")}, ${priced ? dollars(cost) : "no price"})`).join("; ") +
            "."
        ),
        h.p.class("small muted").children(
          "Estimated at Claude API list prices from the tokens each call reported; your bill can differ (Bedrock rates, discounts, tax). Models on this computer cost nothing."
        ),
        all !== undefined && all.unpriced > 0 && h.p.class("small").children(
          `* ${count(all.unpriced)} ${plural(all.unpriced, "call", "calls")} used a model Gizmo has no price for, such as a Bedrock inference profile ARN, and ${plural(all.unpriced, "isn't", "aren't")} in the cost. Set price_input_per_mtok and price_output_per_mtok under [llm] in config.toml to count them.`
        )
      )
    }

    // ---- Capture, privacy, hotkeys, code, team
    const maxDays = s.policy.max_retention_days
    const CaptureSection = Section("capture", "Capture").children(
      Check("capture.enabled", "Capture the window in front"),
      Check("capture.clipboard", "Capture what you copy"),
      Check("capture.ocr", "Read the text on screen (on-device OCR; the screenshot is never kept)"),
      Num(
        "capture.retention_days",
        "Keep captures for (days)",
        maxDays > 0
          ? `Your administrator allows at most ${maxDays} days.`
          : "0 keeps them until you delete them. Pinned items always stay.",
        maxDays > 0 ? maxDays : undefined
      ),
      h.details.class("more").children(
        h.summary.children("More"),
        Num("capture.poll_ms", "Check the window every (ms)"),
        Num("capture.idle_after_secs", "Idle after (seconds without input)"),
        Num("capture.clipboard_max_chars", "Ignore copied text longer than (characters)"),
        Num("capture.ocr_max_chars", "Keep at most this much screen text per window (characters)")
      )
    )
    const PrivacySection = Section("privacy", "Privacy").children(
      List("privacy.exclude_apps", "Never capture these apps", "Process names, like KeePass.exe. One per line."),
      List("privacy.exclude_title_contains", "Never capture windows whose title contains"),
      List("privacy.redact_patterns", "Also redact text matching", "Regular expressions. One per line.")
    )
    const HotkeySection = Section("hotkeys", "Hotkeys").children(
      Text("hotkeys.open", "Open Gizmo", "Like ctrl+alt+Space. Empty turns it off."),
      Text("hotkeys.stash_clipboard", "Stash the clipboard", "Like ctrl+alt+KeyK. Empty turns it off.")
    )
    const CodeSection = Section("code", "Code").children(
      Check("code.enabled", "Index code for your agents"),
      List("code.roots", "Also index these folders", "Any folder inside a git repo. One per line."),
      h.details.class("more").children(
        h.summary.children("More"),
        Num("code.reindex_secs", "Re-index every (seconds)"),
        Num("code.prompt_budget_tokens", "Context per agent prompt (tokens)")
      )
    )
    const TeamSection = Section("team", "Team").children(
      Check("team.share", "Share a branch's thread with your team when you push it", "Agent prompts, files touched and commits go to the repo's own remote. Nothing else.")
    )

    // ---- Appearance
    const ui = draftUi(s.config.ui, model.changes)
    const scale = ui.text_scale
    const hidden = ui.hidden_tabs
    const AppearanceSection = Section("ui", "Appearance and accessibility").children(
      h.div.class("field").children(
        h.label.attr("for", "set-ui-text_scale").children(`Text size: ${scale}%`),
        h.input
          .attrs({ type: "range", id: "set-ui-text_scale", min: "90", max: "150", step: "10", "aria-valuetext": `${scale} percent` })
          .class("range")
          .value(String(scale))
          .on("input", ({ value }) => M.ChangedField({ path: "ui.text_scale", value })),
        problemFor("ui.text_scale") !== null && h.p.class("field-error small").attr("role", "alert").children(model.problem?.message ?? "")
      ),
      Choose("ui.reduce_motion", "Reduce motion", [["system", "Follow Windows"], ["on", "On"], ["off", "Off"]]),
      Check("ui.high_contrast", "Stronger contrast"),
      Choose("ui.density", "Density", [["comfortable", "Comfortable"], ["compact", "Compact"]]),
      Check("ui.underline_links", "Underline links"),
      h.fieldset.class("field tabs-shown").children(
        h.legend.children("Pages in the rail"),
        TABS.map((t) => {
          const always = ALWAYS_SHOWN.includes(t.value)
          return h.label.key(t.value).class("check").children(
            h.input
              .attrs({ type: "checkbox" })
              .checked(always || !hidden.includes(t.value))
              .disabled(always)
              .on("change", ({ checked }) =>
                M.ChangedField({
                  path: "ui.hidden_tabs",
                  value: checked ? hidden.filter((x) => x !== t.value) : [...hidden.filter((x) => x !== t.value), t.value]
                })
              ),
            t.label
          )
        }),
        h.p.class("hint small muted").children("Settings and Help are always shown. Alt and a number still opens a hidden page."),
        problemFor("ui.hidden_tabs") !== null && h.p.class("field-error small").attr("role", "alert").children(model.problem?.message ?? "")
      ),
      h.p.class("small muted").children("Changes show at once; Save keeps them.")
    )

    // ---- This install, Delete my data
    const armed = model.confirm.trim().toLowerCase() === "delete"
    const InstallSection = h.section.key("install").class("block settings-block").attr("aria-labelledby", "h-install").children(
      h.div.class("block-head").children(
        h.h2.attr("id", "h-install").children("This install"),
        about !== null &&
          h.span.class("mono muted").children(
            `Gizmo ${about.info.version}${about.info.commit ? ` · ${about.info.commit}` : ""}${about.info.demo ? " · demo" : ""}`
          )
      ),
      about !== null && h.div.children(
        h.div.class("toolbar").children(
          Button(h, { onPress: M.ClickedAutostart({ on: !about.autostart }), props: { disabled: installing } })
            .class("btn")
            .children(about.autostart ? "Don't start at sign-in" : "Start at sign-in"),
          Button(h, { onPress: M.ClickedOpenLogs(), props: { disabled: installing } })
            .class("btn")
            .children("Open log folder")
        ),
        h.p.class("small muted").children(
          about.autostart ? "Gizmo starts when you sign in to Windows." : "Gizmo doesn't start on its own; run gizmo.exe to start it."
        ),
        h.table.class("events compact paths").children(
          h.tbody.children(
            ([["Settings", about.info.config_file], ["Data", about.info.db_file], ["Logs", about.info.log_dir]] as const).map(
              ([k, v]) => h.tr.key(k).children(h.td.class("muted").children(k), h.td.class("mono").children(v))
            )
          )
        )
      ),
      Num("port", "Port for this window", "Applies after restart. Gizmo only listens on this computer.")
    )
    const DeleteSection = h.section.key("delete").class("block settings-block").attr("aria-labelledby", "h-delete").children(
      h.div.class("block-head").children(h.h2.attr("id", "h-delete").children("Delete my data")),
      h.p.class("small muted").children(
        "Deletes every capture, the graph, threads and agent logs from this computer. It can't be undone. Your settings, hooks and code index stay. Handovers already pushed to a repo stay in that repo."
      ),
      h.form.class("ask").on("submit", M.SubmittedDelete()).children(
        h.input
          .attrs({ type: "text", "aria-label": "Type delete to confirm", placeholder: "Type delete to confirm", autocomplete: "off" })
          .value(model.confirm)
          .on("input", ({ value }) => M.UpdatedConfirm({ value })),
        Button(h, { props: { type: "submit", disabled: !armed || installing } }).class("btn").children("Delete everything")
      ),
      model.note !== null && h.p.class("small").attr("role", "status").children(model.note),
      model.error !== null && ErrorNote(h, model.error)
    )

    const sections = [
      ModelSection,
      CaptureSection,
      PrivacySection,
      HotkeySection,
      CodeSection,
      TeamSection,
      AppearanceSection,
      InstallSection,
      DeleteSection
    ]
    const p = model.problem
    const stray = p !== null && !drawn.has(p.field) && ![...drawn].some((d) => p.field.startsWith(`${d}[`)) ? p.message : null
    const restartNeeded = s.restart_needed || model.saved?.restart_needed === true

    return h.section.class("page settings").children(
      h.header.class("page-head hero").children(
        h.div.class("hero-text").children(
          h.h1("Settings"),
          h.p.class("lede").children(
            "What Gizmo captures, the model it asks, and how this window looks. Saved to ",
            h.span.class("mono").children(about?.info.config_file ?? "config.toml"),
            "."
          )
        ),
        ArtSlot(h, "settings", { width: 300, height: 200, className: "hero-art settings-art" })
      ),
      restartNeeded && h.aside.class("restart-bar").attr("role", "status").children(
        model.confirmRestart
          ? [
            h.span.key("ask").children("You have unsaved changes."),
            Button(h, { onPress: M.ClickedSaveAndRestart(), props: { disabled: saving } })
              .key("save")
              .class("btn primary")
              .children("Save and restart"),
            Button(h, { onPress: M.ClickedRestartWithoutSaving() }).key("discard").class("btn").children("Restart without saving"),
            h.button.key("cancel").class("link").attr("type", "button").on("click", M.ClickedCancelRestart()).children("Cancel")
          ]
          : [
            h.span.key("say").children("Some saved changes apply after Gizmo restarts."),
            Button(h, { onPress: M.ClickedRestart(), props: { disabled: model.restarting || saving } })
              .key("restart")
              .class("btn primary")
              .children(model.restarting ? "Restarting…" : "Restart Gizmo")
          ],
        model.restartError !== null && h.span.class("small").children(model.restartError)
      ),
      sections,
      h.div.class("save-bar", changed && "dirty").children(
        h.span.class("small", !changed && "muted").attr("role", "status").children(
          saving ? "Saving…" : changed ? "You have unsaved changes." : model.saved !== null ? "Saved." : "No changes."
        ),
        stray !== null && h.span.class("field-error small").attr("role", "alert").children(stray),
        h.span.class("spacer"),
        Button(h, { onPress: M.ClickedDiscard(), props: { disabled: !changed || saving } }).class("btn").children("Discard"),
        Button(h, { onPress: M.ClickedSave(), props: { disabled: !changed || saving } }).class("btn primary").children("Save")
      )
    )
  }
}).pipe(
  Component.provide([
    GetSettings.layer,
    GetAbout.layer,
    GetStatus.layer,
    GetLlmUsage.layer,
    GetSsoAccounts.layer,
    SaveSettings.layer,
    SaveKey.layer,
    TestModel.layer,
    StartSso.layer,
    CancelSso.layer,
    SignOutSso.layer,
    OpenSignInPage.layer,
    RestartGizmo.layer,
    ChangeInstall.layer
  ])
)
