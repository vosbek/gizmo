// Today: where you left off, where today's attention is going, and the timeline.
import { Answer, ApiError, GizmoEvent, FocusStats, postJson } from "#domain/Api"
import { clip, clock, dayName, greeting, minutes } from "#domain/format"
import { GetFocus, GetResume, GetTimeline } from "#queries/Gizmo"
import { AnswerView, ErrorNote, EventTable } from "#components/Views"
import { ChangeEvent } from "../pages/SearchPage.ts"
import { Command, Component, UiSchema } from "@effect/ui"
import { Button } from "@effect/ui-kit"
import { ArtSlot, type Slot } from "../art/Art.ts"
import { ThreadsBlock } from "#components/ThreadsBlock"
import { Html } from "@effect/ui/html"
import { Effect, Schema } from "effect"
import { AsyncResult } from "effect/reactivity"

const Which = Schema.Literals(["brief", "digest"])

export const TodayPageMessage = UiSchema.TaggedEnum({
  ClickedBrief: {},
  ClickedDigest: {},
  SucceededWrite: { which: Which, answer: Answer },
  FailedWrite: { which: Which, reason: Schema.String },
  ClickedCopy: { which: Which },
  ClickedThread: { id: Schema.Number },
  ClickedPin: { id: Schema.Number, pinned: Schema.Boolean },
  ClickedDelete: { id: Schema.Number },
  ClickedOpen: { text: Schema.String },
  ToggledShortSpans: { show: Schema.Boolean },
  RequestedWorkbenchThreads: { text: Schema.String }
})

export const TodayPageEvents = UiSchema.TaggedEnum({
  RequestedGraph: { id: Schema.Number },
  RequestedWorkbench: { text: Schema.String }
})

export class WriteSummary extends Command.Service<WriteSummary>()("gizmo/WriteSummary", {
  args: { which: Which },
  success: TodayPageMessage,
  group: ["which"],
  mode: "switch"
}) {
  static readonly layer = this.toLayer(({ which }) =>
    postJson<Answer>(which === "brief" ? "/api/brief" : "/api/digest").pipe(
      Effect.match({
        onSuccess: (answer) => TodayPageMessage.SucceededWrite({ which, answer }),
        onFailure: (e: ApiError) => TodayPageMessage.FailedWrite({ which, reason: e.message })
      })
    )
  )
}

const CopyText = Command.make(
  "CopyText",
  { args: { text: Schema.String } },
  ({ text }) => Effect.tryPromise(() => navigator.clipboard.writeText(text)).pipe(Effect.ignore)
)

const DEV = new Set(["VS Code", "Visual Studio", "IntelliJ", "Terminal", "PowerShell", "cursor", "windsurf", "cmd", "wsl"])
const MEET = new Set(["Teams", "Outlook", "zoom", "webex", "Slack"])
const category = (app: string) => (DEV.has(app) ? "dev" : MEET.has(app) ? "meet" : "other")

const timeSlot = (): Slot => {
  const h = new Date().getHours()
  return h < 12 ? "today-morning" : h < 17 ? "today-afternoon" : "today-evening"
}

const hoursSinceMidnight = (): number => {
  const midnight = new Date()
  midnight.setHours(0, 0, 0, 0)
  return Math.max(1, Math.ceil((Date.now() - midnight.getTime()) / 3_600_000))
}

const focusSentence = (f: FocusStats): string => {
  if (f.active_minutes < 1) return "Nothing captured yet today."
  const parts = [
    `${minutes(f.active_minutes)} active`,
    `${f.switches} app switches (${Math.round(f.switches_per_hour)}/hr)`,
    f.meeting_minutes >= 1 ? `${minutes(f.meeting_minutes)} in Teams and Outlook` : null,
    f.longest_deep_minutes >= 1
      ? `longest deep-work run ${minutes(f.longest_deep_minutes)}${f.longest_deep_repo ? ` in ${f.longest_deep_repo}` : ""}`
      : null
  ]
  return parts.filter((p) => p !== null).join(" · ")
}

// The day as one ribbon: every focus span placed by time, shaded by kind of work.
const Ribbon = <M>(h: Html.H<M>, events: ReadonlyArray<GizmoEvent>) => {
  const spans = events.filter((e) => e.kind === "focus" && e.duration_ms >= 30_000)
  if (spans.length === 0) return null
  const first = Math.min(...spans.map((e) => e.ts))
  const start = new Date(first)
  start.setMinutes(0, 0, 0)
  const end = Math.max(Date.now(), start.getTime() + 4 * 3_600_000)
  const total = end - start.getTime()
  const hours: Array<number> = []
  for (let t = start.getTime(); t <= end; t += 3_600_000) hours.push(t)
  const pct = (t: number) => `${(((t - start.getTime()) / total) * 100).toFixed(3)}%`
  return h.figure.class("ribbon").children(
    h.div.class("ribbon-track").attr("role", "img").attr("aria-label", "Focus spans across today").children(
      spans.map((e) =>
        h.span
          .key(String(e.id))
          .class("seg", `seg-${category(e.app)}`)
          .attr("title", `${clock(e.ts)} ${e.app} — ${e.title} (${minutes(e.duration_ms / 60_000)})`)
          .style({ left: pct(e.ts), width: `max(2px, ${((e.duration_ms / total) * 100).toFixed(3)}%)` })
      )
    ),
    h.div.class("ribbon-hours").children(
      hours.map((t) =>
        h.span.key(String(t)).style({ left: pct(t) }).children(
          new Date(t).toLocaleTimeString([], { hour: "numeric" })
        )
      )
    ),
    h.figcaption.class("ribbon-key small").children(
      h.span.children(h.i.class("sw sw-dev"), "Building"),
      h.span.children(h.i.class("sw sw-meet"), "Meetings and chat"),
      h.span.children(h.i.class("sw sw-other"), "Everything else")
    )
  )
}

export const TodayPage = Html.component({
  name: "TodayPage",
  model: Schema.Struct({
    brief: Schema.NullOr(Answer),
    digest: Schema.NullOr(Answer),
    error: Schema.NullOr(Schema.String),
    copied: Schema.NullOr(Which),
    showShort: Schema.Boolean
  }),
  message: TodayPageMessage,
  events: TodayPageEvents,
  queries: {
    resume: { query: GetResume, args: () => ({}) },
    focus: { query: GetFocus, args: () => ({}) },
    timeline: { query: GetTimeline, args: () => ({ hours: hoursSinceMidnight() }) }
  }
}).make({
  init: () => ({ brief: null, digest: null, error: null, copied: null, showShort: false }),
  update: {
    ClickedBrief: ($) => $.evolve({ error: null }).run(WriteSummary.make({ which: "brief" })),
    ClickedDigest: ($) => $.evolve({ error: null }).run(WriteSummary.make({ which: "digest" })),
    SucceededWrite: ($, { answer, which }) =>
      which === "brief" ? $.evolve({ brief: answer }) : $.evolve({ digest: answer }),
    FailedWrite: ($, { reason }) => $.evolve({ error: reason }),
    ClickedCopy: ($, { which }) => {
      const answer = which === "brief" ? $.model.brief : $.model.digest
      return answer === null
        ? $.model
        : $.evolve({ copied: which }).run(CopyText.make({ text: answer.text }).pipe(Command.asNoop))
    },
    ClickedThread: ($, { id }) => $.emit(TodayPageEvents.RequestedGraph({ id })),
    ClickedPin: ($, { id, pinned }) => $.run(ChangeEvent.make({ id, op: pinned ? "pin" : "unpin" })),
    ClickedDelete: ($, { id }) => $.run(ChangeEvent.make({ id, op: "delete" })),
    ClickedOpen: ($, { text }) => $.emit(TodayPageEvents.RequestedWorkbench({ text })),
    ToggledShortSpans: ($, { show }) => $.evolve({ showShort: show }),
    RequestedWorkbenchThreads: ($, { text }) => $.emit(TodayPageEvents.RequestedWorkbench({ text }))
  },
  view: (h, model) => {
    const { focus, resume, timeline } = h.queries
    const rows = {
      onPin: (e: GizmoEvent) => TodayPageMessage.ClickedPin({ id: e.id, pinned: !e.pinned }),
      onDelete: (e: GizmoEvent) => TodayPageMessage.ClickedDelete({ id: e.id }),
      onOpen: (e: GizmoEvent) => TodayPageMessage.ClickedOpen({ text: e.text || e.title })
    }
    const briefing = h.isRunning(WriteSummary, { which: "brief" })
    const digesting = h.isRunning(WriteSummary, { which: "digest" })
    return h.section.class("page").children(
      h.header.class("page-head hero").children(
        h.div.class("hero-text").children(
          h.h1(greeting()),
          h.p.class("lede").children(
            AsyncResult.isSuccess(focus) ? focusSentence(focus.value) : "Reading today's captures…"
          )
        ),
        // Yesterday's threads as a gear train: the biggest gear is where most time went.
        ArtSlot(h, timeSlot(), {
          parts: AsyncResult.isSuccess(resume) && resume.value !== null
            ? resume.value.threads.map((n) => ({ label: n.label, weight: n.weight, kind: n.kind }))
            : [],
          seed: AsyncResult.isSuccess(resume) && resume.value !== null ? String(resume.value.day_start) : "today",
          labels: true,
          width: 480,
          height: 290,
          className: "hero-art"
        })
      ),
      AsyncResult.isFailure(timeline) && ErrorNote(h, "Can't reach Gizmo. Is gizmo.exe running in the tray?"),

      // ---- where you left off ----
      AsyncResult.isSuccess(resume) && resume.value !== null &&
        h.section.class("block").children(
          h.div.class("block-head").children(
            h.h2(`Where you left off · ${dayName(resume.value.day_start)}`),
            Button(h, { onPress: TodayPageMessage.ClickedBrief(), props: { disabled: briefing } })
              .class("btn primary")
              .children(briefing ? "Briefing…" : model.brief === null ? "Brief me" : "Brief me again")
          ),
          h.p.class("muted small").children(focusSentence(resume.value.focus)),
          h.div.class("chips").children(
            resume.value.threads.map((n) =>
              h.button.key(String(n.id)).class("chip").attr("type", "button").on(
                "click",
                TodayPageMessage.ClickedThread({ id: n.id })
              ).children(h.span.class("muted").children(`${n.kind} `), n.label)
            )
          ),
          resume.value.last_events.length > 0 &&
            h.ol.class("lastwords").children(
              resume.value.last_events.slice(-6).map((e) =>
                h.li.key(String(e.id)).children(
                  h.span.class("mono muted").children(clock(e.ts)),
                  " ",
                  h.span.class("muted").children(e.app || e.kind),
                  " ",
                  clip(e.title, 110)
                )
              )
            ),
          model.brief !== null &&
            AnswerView(h, model.brief, {
              onCopy: TodayPageMessage.ClickedCopy({ which: "brief" }),
              copied: model.copied === "brief"
            })
        ),

      ThreadsBlock(h, {
        onEmit: { RequestedWorkbench: ({ text }) => TodayPageMessage.RequestedWorkbenchThreads({ text }) }
      }),

      // ---- today ----
      h.section.class("block").children(
        h.div.class("block-head").children(
          h.h2("Today"),
          Button(h, { onPress: TodayPageMessage.ClickedDigest(), props: { disabled: digesting } })
            .class("btn")
            .children(digesting ? "Writing…" : "Write my standup")
        ),
        AsyncResult.isSuccess(timeline) && Ribbon(h, timeline.value.events),
        model.digest !== null &&
          AnswerView(h, model.digest, {
            onCopy: TodayPageMessage.ClickedCopy({ which: "digest" }),
            copied: model.copied === "digest"
          }),
        AsyncResult.isSuccess(timeline) && timeline.value.apps.length > 0 &&
          h.div.class("bars").children(
            (() => {
              const max = Math.max(1, ...timeline.value.apps.map((a) => a.minutes))
              return timeline.value.apps.map((a) =>
                h.div.key(a.app).class("bar-row").children(
                  h.span.class("bar-label").children(a.app),
                  h.span.class("bar-track").children(
                    h.span.class("bar", `seg-${category(a.app)}`).style({ width: `${(a.minutes / max) * 100}%` })
                  ),
                  h.span.class("bar-n mono").children(minutes(a.minutes))
                )
              )
            })()
          ),
        model.error !== null && ErrorNote(h, model.error)
      ),

      h.section.class("block").children(
        h.div.class("block-head").children(
          h.h2("Timeline"),
          h.label.class("small muted check").children(
            h.input
              .attr("type", "checkbox")
              .checked(model.showShort)
              .on("change", ({ checked }) => TodayPageMessage.ToggledShortSpans({ show: checked })),
            " Show windows under a minute"
          )
        ),
        AsyncResult.isSuccess(timeline) &&
          EventTable(
            h,
            timeline.value.events.filter((e) => model.showShort || e.kind !== "focus" || e.duration_ms >= 60_000),
            rows
          )
      )
    )
  }
}).pipe(Component.provide([GetResume.layer, GetFocus.layer, GetTimeline.layer, WriteSummary.layer, ChangeEvent.layer]))
