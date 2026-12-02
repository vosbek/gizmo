// Workbench: paste anything, save it to the graph, or run an action on it.
import { ActionName, Answer, ApiError, EventsTag, postJson } from "#domain/Api"
import { ACTIONS, clip, clock, suggestAction } from "#domain/format"
import { GetTimeline } from "#queries/Cairn"
import { AnswerView, ErrorNote } from "#components/Views"
import { Command, Component, UiSchema } from "@effect/ui"
import { Button } from "@effect/ui-kit"
import { ArtSlot } from "../art/Art.ts"
import { Html } from "@effect/ui/html"
import { Effect, Schema } from "effect"
import { AsyncResult } from "effect/reactivity"

const Entity = Schema.Struct({ kind: Schema.String, label: Schema.String })

export const WorkbenchPageMessage = UiSchema.TaggedEnum({
  UpdatedInput: { value: Schema.String },
  PressedInputKey: {},
  ClickedAction: { action: ActionName },
  ClickedSave: { pinned: Schema.Boolean },
  ClickedUseClip: { text: Schema.String },
  ClickedEnrich: {},
  ClickedCopy: {},
  ClickedClear: {},
  SucceededRunAction: { answer: Answer },
  FailedRunAction: { reason: Schema.String },
  SucceededSaveNote: { id: Schema.Number },
  FailedSaveNote: { reason: Schema.String },
  SucceededEnrich: { entities: Schema.Array(Entity) },
  FailedEnrich: { reason: Schema.String }
})

export class RunAction extends Command.Service<RunAction>()("cairn/RunAction", {
  args: { action: ActionName, text: Schema.String },
  success: WorkbenchPageMessage,
  mode: "switch",
  invalidates: () => [EventsTag]
}) {
  static readonly layer = this.toLayer(({ action, text }) =>
    postJson<Answer>("/api/act", { action, text }).pipe(
      Effect.match({
        onSuccess: (answer) => WorkbenchPageMessage.SucceededRunAction({ answer }),
        onFailure: (e: ApiError) => WorkbenchPageMessage.FailedRunAction({ reason: e.message })
      })
    )
  )
}

export class SaveNote extends Command.Service<SaveNote>()("cairn/SaveNote", {
  args: { text: Schema.String, pinned: Schema.Boolean },
  success: WorkbenchPageMessage,
  mode: "queue",
  invalidates: () => [EventsTag]
}) {
  static readonly layer = this.toLayer(({ pinned, text }) =>
    postJson<{ id: number }>("/api/note", { text, pinned }).pipe(
      Effect.match({
        onSuccess: ({ id }) => WorkbenchPageMessage.SucceededSaveNote({ id }),
        onFailure: (e: ApiError) => WorkbenchPageMessage.FailedSaveNote({ reason: e.message })
      })
    )
  )
}

export class EnrichNote extends Command.Service<EnrichNote>()("cairn/EnrichNote", {
  args: { id: Schema.Number },
  success: WorkbenchPageMessage,
  invalidates: () => [EventsTag]
}) {
  static readonly layer = this.toLayer(({ id }) =>
    postJson<{ entities: ReadonlyArray<{ kind: string; label: string }> }>(`/api/enrich/${id}`).pipe(
      Effect.match({
        onSuccess: ({ entities }) => WorkbenchPageMessage.SucceededEnrich({ entities }),
        onFailure: (e: ApiError) => WorkbenchPageMessage.FailedEnrich({ reason: e.message })
      })
    )
  )
}

const CopyText = Command.make(
  "CopyText",
  { args: { text: Schema.String } },
  ({ text }) => Effect.tryPromise(() => navigator.clipboard.writeText(text)).pipe(Effect.ignore)
)

const WorkbenchPageModel = Schema.Struct({
  input: Schema.String,
  lastAction: Schema.NullOr(ActionName),
  answer: Schema.NullOr(Answer),
  error: Schema.NullOr(Schema.String),
  savedId: Schema.NullOr(Schema.Number),
  entities: Schema.NullOr(Schema.Array(Entity)),
  copied: Schema.Boolean
})

const WorkbenchPageDef = Html.component({
  name: "WorkbenchPage",
  props: Schema.Struct({ initialText: Schema.String }),
  model: WorkbenchPageModel,
  message: WorkbenchPageMessage,
  queries: {
    recent: { query: GetTimeline, args: () => ({ hours: 2 }) }
  }
})

const runAction = WorkbenchPageDef.update(
  "ClickedAction",
  ($, { action }) =>
    $.model.input.trim() === ""
      ? $.model
      : $.evolve({ lastAction: action, error: null, savedId: null, entities: null, copied: false }).run(
        RunAction.make({ action, text: $.model.input })
      )
)

export const WorkbenchPage = WorkbenchPageDef.make({
  init: ($) => ({
    input: $.props.initialText,
    lastAction: null,
    answer: null,
    error: null,
    savedId: null,
    entities: null,
    copied: false
  }),
  update: {
    UpdatedInput: ($, { value }) => $.evolve({ input: value, savedId: null }),
    PressedInputKey: ($) => {
      const action = suggestAction($.model.input)
      return action === null
        ? $.model.input.trim() === ""
          ? $.model
          : $.evolve({ error: null }).run(SaveNote.make({ text: $.model.input, pinned: false }))
        : $.combine(($) => runAction($, WorkbenchPageMessage.ClickedAction({ action })))
    },
    ClickedAction: runAction,
    ClickedSave: ($, { pinned }) =>
      $.model.input.trim() === ""
        ? $.model
        : $.evolve({ error: null }).run(SaveNote.make({ text: $.model.input, pinned })),
    ClickedUseClip: ($, { text }) => $.evolve({ input: text, savedId: null }),
    ClickedEnrich: ($) => ($.model.savedId === null ? $.model : $.run(EnrichNote.make({ id: $.model.savedId }))),
    ClickedCopy: ($) =>
      $.model.answer === null
        ? $.model
        : $.evolve({ copied: true }).run(CopyText.make({ text: $.model.answer.text }).pipe(Command.asNoop)),
    ClickedClear: ($) => $.evolve({ input: "", answer: null, error: null, savedId: null, entities: null }),
    SucceededRunAction: ($, { answer }) => $.evolve({ answer }),
    FailedRunAction: ($, { reason }) => $.evolve({ error: reason }),
    SucceededSaveNote: ($, { id }) => $.evolve({ savedId: id, entities: null }),
    FailedSaveNote: ($, { reason }) => $.evolve({ error: reason }),
    SucceededEnrich: ($, { entities }) => $.evolve({ entities }),
    FailedEnrich: ($, { reason }) => $.evolve({ error: reason })
  },
  view: (h, model) => {
    const suggested = suggestAction(model.input)
    const running = h.isRunning(RunAction)
    const recent = h.queries.recent
    const clipEvent = AsyncResult.isSuccess(recent)
      ? recent.value.events.find((e) => e.kind === "clipboard" && e.text !== model.input)
      : undefined
    const actionLabel = ACTIONS.find((a) => a.name === model.lastAction)?.label ?? "Result"
    return h.section.class("page").children(
      h.header.class("page-head hero").children(
        h.div.class("hero-text").children(
          h.h1("Workbench"),
          h.p.class("lede").children(
            "Paste code, a stack trace, a diff or meeting notes. Save it into your graph, or hand it to Cairn with what you've had open for the last half hour as context."
          )
        ),
        ArtSlot(h, "workbench", { width: 340, height: 190, className: "hero-art" })
      ),
      clipEvent !== undefined &&
        h.div.class("clip-offer").children(
          h.span.class("muted small").children(`Last clip, ${clock(clipEvent.ts)} from ${clipEvent.app || "?"}`),
          h.code.class("clip-text").children(clip(clipEvent.text.replace(/\s+/g, " "), 110)),
          h.button.class("link").attr("type", "button").on(
            "click",
            WorkbenchPageMessage.ClickedUseClip({ text: clipEvent.text })
          ).children("Use it")
        ),
      h.textarea
        .class("workbench-input")
        .attrs({ "aria-label": "Input", placeholder: "Paste anything…", spellcheck: "false" })
        .value(model.input)
        .on("input", ({ value }) => WorkbenchPageMessage.UpdatedInput({ value }))
        .on("keydown", ({ ctrl, key, meta }) =>
          (ctrl || meta) && key === "Enter" ? WorkbenchPageMessage.PressedInputKey() : undefined, {
          preventDefault: true
        }),
      h.div.class("hintline small muted").children(
        suggested === null
          ? "Ctrl+Enter saves it as a note."
          : `Looks like ${suggested === "fix" ? "an error" : suggested === "commit_message" ? "a diff" : suggested === "review" ? "code" : "a long read"}. Ctrl+Enter runs ${ACTIONS.find((a) => a.name === suggested)?.label}.`
      ),
      h.div.class("actions").children(
        h.div.class("group").children(
          Button(h, { onPress: WorkbenchPageMessage.ClickedSave({ pinned: false }), props: { disabled: model.input === "" } })
            .class("btn primary")
            .children(h.isRunning(SaveNote) ? "Saving…" : "Save note"),
          Button(h, { onPress: WorkbenchPageMessage.ClickedSave({ pinned: true }), props: { disabled: model.input === "" } })
            .class("btn")
            .children("Save & pin")
        ),
        h.div.class("group").children(
          ACTIONS.map((a) =>
            Button(h, {
              onPress: WorkbenchPageMessage.ClickedAction({ action: a.name }),
              props: { disabled: model.input === "" || running }
            })
              .key(a.name)
              .class("btn", suggested === a.name && "suggested")
              .attr("title", a.hint)
              .children(a.label)
          )
        ),
        model.input !== "" &&
          h.button.class("link").attr("type", "button").on("click", WorkbenchPageMessage.ClickedClear()).children("Clear")
      ),
      h.div.attr("role", "status").class("status small").children(
        running ? `${actionLabel}: working…` : "",
        model.savedId !== null &&
          h.span.children(
            `Saved as #${model.savedId}. `,
            model.entities === null
              ? h.button.class("link").attr("type", "button").on("click", WorkbenchPageMessage.ClickedEnrich()).children(
                h.isRunning(EnrichNote) ? "Extracting…" : "Extract topics and people with AI"
              )
              : h.span.class("muted").children(
                model.entities.length === 0
                  ? "No new entities."
                  : `Added ${model.entities.map((e) => `${e.kind}: ${e.label}`).join(" · ")}`
              )
          )
      ),
      model.error !== null && ErrorNote(h, model.error),
      model.answer !== null && !running &&
        h.div.children(
          h.h2.class("section-title").children(actionLabel),
          AnswerView(h, model.answer, { onCopy: WorkbenchPageMessage.ClickedCopy(), copied: model.copied })
        )
    )
  }
}).pipe(Component.provide([RunAction.layer, SaveNote.layer, EnrichNote.layer, GetTimeline.layer]))
