// Small pure helpers shared by views.
import type { ActionName } from "./Api.ts"

export const clock = (ms: number): string =>
  new Date(ms).toLocaleTimeString([], { hour: "numeric", minute: "2-digit" })

export const dayName = (ms: number): string =>
  new Date(ms).toLocaleDateString([], { weekday: "long", month: "short", day: "numeric" })

export const shortDate = (ms: number): string =>
  new Date(ms).toLocaleDateString([], { weekday: "short", month: "short", day: "numeric" })

export const minutes = (m: number): string => {
  if (m < 1) return "<1m"
  const h = Math.floor(m / 60)
  const rest = Math.round(m % 60)
  return h === 0 ? `${rest}m` : rest === 0 ? `${h}h` : `${h}h ${rest}m`
}

export const durationOf = (ms: number): string => (ms >= 60_000 ? minutes(ms / 60_000) : "")

export const clip = (s: string, n: number): string => (s.length <= n ? s : `${s.slice(0, n - 1)}…`)

export const greeting = (now: Date = new Date()): string => {
  const h = now.getHours()
  return h < 12 ? "Good morning" : h < 17 ? "Good afternoon" : "Good evening"
}

// Same heuristic as the Rust side: what's on the clipboard decides the
// action Gizmo suggests first.
export const suggestAction = (text: string): ActionName | null => {
  const t = text.trim()
  if (t === "") return null
  if (/(Exception|Error)\b/.test(t) && /(\n\s+at |Traceback|panicked)/.test(t)) return "fix"
  if (/^diff --git|^@@ /m.test(t)) return "commit_message"
  const codey = ["{", "}", ";", "fn ", "def ", "class ", "import ", "public ", "=>", "SELECT "].filter(
    (k) => t.includes(k)
  ).length
  if (codey >= 2 && t.includes("\n")) return "review"
  if (t.length > 400) return "summarize"
  return null
}

export const ACTIONS: ReadonlyArray<{ readonly name: ActionName; readonly label: string; readonly hint: string }> = [
  { name: "explain", label: "Explain", hint: "What it does and what's surprising" },
  { name: "review", label: "Review", hint: "Severity-ordered review with diffs" },
  { name: "tests", label: "Write tests", hint: "Idiomatic unit tests, edge cases first" },
  { name: "fix", label: "Diagnose", hint: "Root cause of an error or stack trace" },
  { name: "refactor", label: "Refactor", hint: "Same behavior, clearer code" },
  { name: "summarize", label: "Summarize", hint: "Five bullets and action items" },
  { name: "commit_message", label: "Commit message", hint: "Conventional Commits from a diff" },
  { name: "story", label: "Jira story", hint: "Story, acceptance criteria, open questions" }
]

export const KIND_LABEL: Record<string, string> = {
  focus: "Window",
  clipboard: "Clip",
  note: "Note",
  ai: "Gizmo",
  commit: "Commit"
}
