// The pages in the rail, their Alt shortcuts, and which can be hidden from Settings.
export const TABS = [
  { value: "today", label: "Today", key: "1" },
  { value: "threads", label: "Threads", key: "2" },
  { value: "work", label: "Workbench", key: "3" },
  { value: "ask", label: "Ask", key: "4" },
  { value: "context", label: "Context", key: "5" },
  { value: "graph", label: "Graph", key: "6" },
  { value: "search", label: "Search", key: "7" },
  { value: "help", label: "Help", key: "8" },
  { value: "settings", label: "Settings", key: "9" }
] as const

// Settings and Help are always in the rail, so there's always a way back.
export const ALWAYS_SHOWN: ReadonlyArray<string> = ["settings", "help"]
