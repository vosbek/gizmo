# Gizmo — notes for coding agents

Rust backend (`src/`) + Effect UI frontend (`web/`) embedded into one Windows exe.

## Rust
- `cargo test` must pass. `cargo clippy --features embedded` must be warning-free.
- Windows-only code is behind `cfg(windows)` (idle timer, console attach, Edge fallback, autostart).
  It can't be checked on Linux/macOS; the GitHub Actions `windows` job is the check.
- Two processes, one exe. The background process (tray, hotkeys, capture, API) must never load a web
  engine. The window is `gizmo window --url ...` (tao + wry/WebView2), a separate process that exits
  on close so its memory goes back to the OS. Keep it that way.
- The background runtime is capped at 2 workers and 4 blocking threads. CLI subcommands use a
  current-thread runtime. Don't raise these without a measured reason (CI prints a memory table).
- Never call a model on capture paths. Models are called only from explicit user actions.
- Screen OCR (`src/ocr.rs`) is on-device Windows OCR in a `gizmo ocr` child process, never in the
  background process. Redact OCR text before capping it; never store the screenshot.
- Everything stored passes through `Redactor` first.

## Context engine (src/code, src/agent.rs)
- `parse.rs` queries are per language; every language has a test in `parse::tests`. Add a test before adding a language.
- Pack ranking lives in `pack.rs::build`; `pack::tests` builds a real temp git repo. Keep every pack item's `reasons` non-empty.
- Relations live in `src/graph.rs` as named queries over fact tables (no stored edges). Add a relation there with a test in `graph::tests`; every `Related` row needs non-empty `evidence`.
- Hooks must never block an agent: `agent-hook` exits 0 and prints nothing on any failure.
- Claude Code and Codex read `hookSpecificOutput.additionalContext`; Copilot reads top-level `additionalContext`.

## UI (web/)
- Effect UI is experimental. Read `web/node_modules/@effect/ui/AGENTS.md` (installed with the
  package) before changing components. Follow its naming rules: messages are past-tense facts
  (`ClickedSave`, `SucceededSaveNote`), Commands are imperative (`SaveNote`).
- I/O lives in `Command.Service` / `Query.Service` classes in the file of the component that uses
  them (`web/src/queries/Gizmo.ts` for shared reads). Commands that change captures invalidate `EventsTag`.
- `pnpm build` writes `ui/dist/index.html`, which `src/server.rs` embeds with `include_str!`.
  Commit the rebuilt bundle with any UI change.
- Brand: Gizmo (formerly Cairn; `config::migrate_from_cairn` moves old data). The mark is an eight-tooth gear.
- Palette matches Matt's Nationwide documentation (QCon write-ups): paper #ffffff, wash #f3f5f8,
  ink #15191f, muted #5a6370, rule #d8dde4, blue #1c57a5, blue-deep #0d2f63, blue-tint #e8eff9.
  Fonts: Source Serif 4 (display), IBM Plex Sans (text), IBM Plex Mono (code), embedded from
  @fontsource. Light background always. No stat-card rows, no colored card edges, no emoji.
- Art: add a slot to `src/art/prompts.json`, use it with `ArtSlot(h, "<slot>")`, generate it with `pnpm art <slot>` (Codex CLI $imagegen). The Canvas fallback must keep working without the image.
