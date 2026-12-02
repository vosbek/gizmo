# Cairn UI

Built with [Effect UI](https://ui.effect.website) (`@effect/ui`, `@effect/ui-kit`), pinned to
commit `9a74c82` of Effect-TS/ui through pkg.pr.new snapshots.

```
pnpm install
pnpm dev     # http://localhost:5173 against a running cairn.exe (proxies /api)
pnpm build   # type-check and write ../ui/dist/index.html, which cairn.exe embeds
```

- `src/App.ts`: shell, tab rail (ui-kit `Tabs`), capture switch (ui-kit `Switch`), page seeding
- `src/pages/*`: one component per page; each owns its Commands
- `src/queries/Cairn.ts`: every read, cached and invalidated by `EventsTag`
- `src/domain/layout.ts`: the pure force layout the Graph page steps each frame
- `src/styles.css`: all styling (ui-kit components are headless)

To move to a newer Effect UI, change the SHA in `package.json` for both packages and rebuild.
