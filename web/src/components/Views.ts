// Stateless view functions shared by pages.
import type { Answer, GizmoEvent } from "#domain/Api"
import { KIND_LABEL, clip, clock, durationOf } from "#domain/format"
import { Html, Markdown, MarkdownParser } from "@effect/ui/html"

// Model output is Markdown. Parse it into Effect UI's Markdown document (no raw
// HTML is ever rendered); if it won't parse, show it as preformatted text.
export const Prose = <M>(h: Html.H<M>, text: string) => {
  try {
    return Markdown.view(h, MarkdownParser.parseMarkdown(text)).class("prose")
  } catch {
    return h.div.class("prose plain").children(text)
  }
}

export const AnswerView = <M>(
  h: Html.H<M>,
  answer: Answer,
  options: { readonly onCopy: M; readonly copied: boolean; readonly onCite?: (id: number) => M }
) =>
  h.article.class("answer").children(
    Prose(h, answer.text),
    h.footer.class("answer-foot").children(
      h.span.class("mono muted").children(answer.model),
      answer.sources.length > 0 &&
        h.span.class("muted").children(`grounded in ${answer.sources.length} capture${answer.sources.length === 1 ? "" : "s"}`),
      h.button.class("link").attr("type", "button").on("click", options.onCopy).children(
        options.copied ? "Copied" : "Copy"
      )
    ),
    answer.sources.length > 0 && options.onCite !== undefined &&
      h.details.class("sources").children(
        h.summary.children("Sources"),
        h.ul.children(
          answer.sources.slice(0, 20).map((e) =>
            h.li.key(String(e.id)).children(
              h.button.class("link mono").attr("type", "button").on("click", options.onCite!(e.id)).children(
                `#${e.id}`
              ),
              " ",
              h.span.class("muted").children(clock(e.ts)),
              " ",
              clip(e.title, 90)
            )
          )
        )
      )
  )

export const ErrorNote = <M>(h: Html.H<M>, message: string) =>
  h.p.class("error").attr("role", "alert").children(message)

export interface RowHandlers<M> {
  readonly onPin: (e: GizmoEvent) => M
  readonly onDelete: (e: GizmoEvent) => M
  readonly onOpen: (e: GizmoEvent) => M
}

export const EventTable = <M>(h: Html.H<M>, events: ReadonlyArray<GizmoEvent>, on: RowHandlers<M>) =>
  events.length === 0
    ? h.p.class("muted").children("Nothing captured here yet.")
    : h.table.class("events").children(
      h.tbody.children(
        events.map((e) =>
          h.tr.key(String(e.id)).class(e.pinned && "pinned", `kind-${e.kind}`).children(
            h.td.class("t mono").children(clock(e.ts)),
            h.td.class("k").children(KIND_LABEL[e.kind] ?? e.kind),
            h.td.class("a").children(e.app),
            h.td.class("main-cell").children(
              h.div.class("title").children(e.title),
              e.text !== "" && e.text !== e.title && h.div.class("snip mono").children(clip(e.text, 320))
            ),
            h.td.class("d mono").children(durationOf(e.duration_ms)),
            h.td.class("x").children(
              h.button.class("link").attr("type", "button").on("click", on.onPin(e)).children(
                e.pinned ? "Unpin" : "Pin"
              ),
              h.button.class("link").attr("type", "button").on("click", on.onOpen(e)).children("Open"),
              h.button.class("link danger").attr("type", "button").on("click", on.onDelete(e)).children("Delete")
            )
          )
        )
      )
    )
