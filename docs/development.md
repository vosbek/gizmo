# Developing Gizmo

## Building from source

Needs rustup and Visual Studio Build Tools ("Desktop development with C++").

```powershell
cargo build --release                       # gizmo.exe: Claude API, Bedrock, local server
cargo build --release --features embedded   # also the built-in model (larger exe)
```

The UI bundle (`ui/dist/index.html`) is committed, so Node isn't needed to build the exe. Pushing
to GitHub runs the `build` workflow on `windows-latest`: tests, the verify script, both exes as
artifacts, and a memory-footprint table. A `v*` tag attaches the exes to a GitHub release.

`node scripts/verify.mjs` runs every check CI runs (formatting, clippy, tests, the UI bundle).

## Working on the UI

The UI is an [Effect UI](https://ui.effect.website) app: each page is a component with Schema-typed
Model and messages, I/O happens in Commands, and reads are cached Queries that refetch when a
Command invalidates them. Components from `@effect/ui-kit` (Tabs, Switch, Button) are headless; all
styling is `web/src/styles.css`. The Graph page is a list inspector over `GET /api/related`.

```powershell
cd web
pnpm install          # Effect UI is installed from pkg.pr.new snapshots pinned to one commit
pnpm dev              # http://localhost:5173, proxies /api to a running gizmo.exe
pnpm build            # type-check, then write ../ui/dist/index.html (commit it)
```

The built bundle is committed, so `cargo build` never needs Node. `@effect/ui` ships its own agent
guide at `web/node_modules/@effect/ui/AGENTS.md` once installed; `CLAUDE.md` points at it.

## Art

The UI's illustrations are generated with **Codex CLI's built-in `$imagegen`**. Every art slot (the
Today hero for morning, afternoon and evening; the Workbench and Context headers; empty states) has
a prompt in `web/src/art/prompts.json`, all sharing one style: ink line and gray wash on white
paper with a single Nationwide-blue accent, no text.

```powershell
npm i -g @openai/codex; codex login      # once
cd web
pnpm art                  # generate every slot that has no image yet (~1 min each)
pnpm art today-morning    # regenerate one slot
pnpm build                # bake the images into ui/dist/index.html, then cargo build
```

Images land in `web/src/art/generated/` and are inlined into the single HTML file the exe embeds.
Until a slot has an image, it draws generative art with Effect UI's Canvas instead: a drafted
gear train built from your real work, one gear per thread, sized by attention, on a faint
drafting grid. On Today, the train is yesterday's work, so it changes every day and needs no network.

## Tests

`cargo test` covers extraction, redaction, repo merging, window-title parsing, every graph relation and the one-time graph migration, grounded Q&A with a fake
model, commit capture, resume/focus stats on the demo days, tree-sitter parsing for all seven
languages, stack-frame and diff-hunk joins, hook payloads from all three agents, hook-config merging,
and an end-to-end context pack built from a real temporary git repo.
