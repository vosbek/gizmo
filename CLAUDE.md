# Cairn — notes for coding agents

Rust backend (`src/`) + Effect UI frontend (`web/`) embedded into one Windows exe.

## Rust
- `cargo test` must pass. `cargo clippy --features embedded` must be warning-free.
- Windows-only code is behind `cfg(windows)` (idle timer, Win32 message loop, Edge launch, autostart).
  It can't be checked on Linux/macOS; the GitHub Actions `windows` job is the check.
- Never call a model on capture paths. Models are called only from explicit user actions.
- Everything stored passes through `Redactor` first.

## UI (web/)
- Effect UI is experimental. Read `web/node_modules/@effect/ui/AGENTS.md` (installed with the
  package) before changing components. Follow its naming rules: messages are past-tense facts
  (`ClickedSave`, `SucceededSaveNote`), Commands are imperative (`SaveNote`).
- I/O lives in `Command.Service` / `Query.Service` classes in the file of the component that uses
  them (`web/src/queries/Cairn.ts` for shared reads). Commands that change captures invalidate `EventsTag`.
- `pnpm build` writes `ui/dist/index.html`, which `src/server.rs` embeds with `include_str!`.
  Commit the rebuilt bundle with any UI change.
- Colors: white, blue (#1c57a5), grays, black. Light background always. No stat-card rows.
