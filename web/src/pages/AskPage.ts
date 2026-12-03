// Ask: grounded Q&A over everything Gizmo captured.
import { Answer, ApiError, postJson } from "#domain/Api"
import { AnswerView, ErrorNote } from "#components/Views"
import { Command, Component, UiSchema } from "@effect/ui"
import { Button } from "@effect/ui-kit"
import { ArtSlot } from "../art/Art.ts"
import { Html } from "@effect/ui/html"
import { Effect, Schema } from "effect"

export const AskPageMessage = UiSchema.TaggedEnum({
  UpdatedQuestion: { value: Schema.String },
  SubmittedQuestion: {},
  PickedSuggestion: { question: Schema.String },
  SucceededAsk: { answer: Answer },
  FailedAsk: { reason: Schema.String },
  ClickedCopy: {},
  ClickedSource: { id: Schema.Number }
})

export const AskPageEvents = UiSchema.TaggedEnum({
  RequestedOpenEvent: { id: Schema.Number }
})

export class AskGizmo extends Command.Service<AskGizmo>()("gizmo/AskGizmo", {
  args: { question: Schema.String },
  success: AskPageMessage,
  mode: "switch"
}) {
  static readonly layer = this.toLayer(({ question }) =>
    postJson<Answer>("/api/ask", { question }).pipe(
      Effect.match({
        onSuccess: (answer) => AskPageMessage.SucceededAsk({ answer }),
        onFailure: (error: ApiError) => AskPageMessage.FailedAsk({ reason: error.message })
      })
    )
  )
}

const CopyText = Command.make(
  "CopyText",
  { args: { text: Schema.String } },
  ({ text }) => Effect.tryPromise(() => navigator.clipboard.writeText(text)).pipe(Effect.ignore)
)

const SUGGESTIONS = [
  "What was I doing right before lunch?",
  "Which errors did I hit this week, and did I fix them?",
  "What did I decide about this sprint's scope?",
  "Which tickets did I touch today?"
]

export const AskPage = Html.component({
  name: "AskPage",
  props: Schema.Struct({ initialQuestion: Schema.String }),
  model: Schema.Struct({
    question: Schema.String,
    answer: Schema.NullOr(Answer),
    error: Schema.NullOr(Schema.String),
    copied: Schema.Boolean
  }),
  message: AskPageMessage,
  events: AskPageEvents
}).make({
  // Opened with a question (from the graph's "Ask Gizmo about this"): ask it right away.
  init: ($) => {
    const start = $.set({ question: $.props.initialQuestion, answer: null, error: null, copied: false })
    return $.props.initialQuestion === "" ? start : start.run(AskGizmo.make({ question: $.props.initialQuestion }))
  },
  update: {
    UpdatedQuestion: ($, { value }) => $.evolve({ question: value }),
    SubmittedQuestion: ($) =>
      $.model.question.trim() === ""
        ? $.model
        : $.evolve({ error: null, copied: false }).run(AskGizmo.make({ question: $.model.question.trim() })),
    PickedSuggestion: ($, { question }) =>
      $.evolve({ question, error: null, copied: false }).run(AskGizmo.make({ question })),
    SucceededAsk: ($, { answer }) => $.evolve({ answer }),
    FailedAsk: ($, { reason }) => $.evolve({ error: reason }),
    ClickedCopy: ($) =>
      $.model.answer === null ? $.model : $.evolve({ copied: true }).run(CopyText.make({ text: $.model.answer.text }).pipe(Command.asNoop)),
    ClickedSource: ($, { id }) => $.emit(AskPageEvents.RequestedOpenEvent({ id }))
  },
  view: (h, model) => {
    const asking = h.isRunning(AskGizmo)
    return h.section.class("page").children(
      h.header.class("page-head").children(
        h.h1("Ask your history"),
        h.p.class("lede").children(
          "Answers come from what this machine captured: windows, clips, notes, commits and earlier answers. Gizmo cites what it used."
        )
      ),
      h.form.class("ask").on("submit", AskPageMessage.SubmittedQuestion()).children(
        h.input
          .attrs({ type: "text", "aria-label": "Question", placeholder: "What was the ORA error in billing-batch yesterday?", autocomplete: "off" })
          .value(model.question)
          .on("input", ({ value }) => AskPageMessage.UpdatedQuestion({ value })),
        Button(h, { props: { type: "submit", disabled: asking } }).class("btn primary").children(
          asking ? "Thinking…" : "Ask"
        )
      ),
      model.answer === null && !asking && ArtSlot(h, "ask-empty", { width: 360, height: 220, className: "empty-art" }),
      model.answer === null && !asking &&
        h.div.class("chips").children(
          SUGGESTIONS.map((q) =>
            h.button.key(q).class("chip").attr("type", "button").on(
              "click",
              AskPageMessage.PickedSuggestion({ question: q })
            ).children(q)
          )
        ),
      model.error !== null && ErrorNote(h, model.error),
      model.answer !== null &&
        AnswerView(h, model.answer, {
          onCopy: AskPageMessage.ClickedCopy(),
          copied: model.copied,
          onCite: (id) => AskPageMessage.ClickedSource({ id })
        })
    )
  }
}).pipe(Component.provide(AskGizmo.layer))
