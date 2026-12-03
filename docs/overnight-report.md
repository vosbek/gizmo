# Overnight report: work graph, release 1

Matt, this is what happened while you were asleep. Branch `claude-ocr-hardening`, nothing pushed.

## Summary

- All 8 plan tasks are done and committed. A fresh reviewer read the whole branch; its three
  important findings are fixed.
- `node scripts/verify.mjs`: **PASS** (101 tests, clippy clean with `--features embedded`).
- The release build is at `dist\gizmo.exe` (40.2 MB, not committed, not signed). It started on an
  empty data folder, answered the API checks, opened the native window, and showed the new Graph
  page.
- The upgrade was run on a copy of your live database. It converted once, kept all 3 threads and
  all 151 capture-to-thread links, and did nothing on the second start.
- Your running Gizmo and its database were not touched. The build has **not** been installed over
  it; that is the one plan step I left for you.

## What was built

| Task | Commit | What |
|---|---|---|
| 1 | `dfa0534` | Capture no longer writes pairwise edges; the `edges` table is dropped. `/api/top` replaces `/api/graph`. |
| 2 | `71cb8cc` | `commits` table keyed by full SHA, filled from existing commit captures. |
| 3 | `23d4b6b` | Window titles now yield `conversation`, `meeting`, `document`, `design`, `person`. `app` and `domain` nodes are gone. One-time migration. |
| 4 | `d5fe96d` | `src/graph.rs`: the closed list of relations, and the core ones (worked on, mentions, part of, anchors, discussed in, with, copied from), each with evidence. |
| 5 | `b79da7f` | Code relations: defines, calls, changes with, modifies, touches, edited, given, points at. |
| 6 | `41960ea` | `gizmo_related` MCP tool over `GET /api/related` (replaces `gizmo_entity`). |
| 7 | `301f5c8` | Graph page is a list inspector: find box, trail, relations by section with evidence, thread history. The force layout is deleted. |
| 8 | `3f252f7`, `abae68f` | README, Help, CLAUDE.md; `GIZMO_HOME`; Morning install. |
| Review fixes | `acae6e3` | See "Review" below. |

The last commit (this report, README fix, new `docs/graph.png`) follows `acae6e3`.

## Verify

```
verify: PASS → target\verify\report.md
Tests: 101 passed, 0 failed. Coverage: 71.9% of lines, 68.0% of functions.
Clippy (warnings denied, with embedded): pass. Rules 5/5. UI typecheck: pass. Bundle current: 785 KB.
Advisory: 24 Rust files changed, 7 have no tests in the file (main.rs, server.rs, gitcap.rs, demo.rs, autostart.rs, llm/bedrock.rs, llm/local.rs).
```

`src/graph.rs` is 96.6% covered, `src/extract.rs` 95.7%.

## Fresh-machine run

`dist\gizmo.exe --demo` with `GIZMO_HOME` set to an empty temp folder, port 7921 (your Gizmo holds
7878, so a one-line `config.toml` set the port; a truly fresh machine needs no config).

| Check | Result |
|---|---|
| Starts | answering HTTP 0.9 s after launch; 35.6 MB while serving the demo |
| `/api/about` | version 0.1.0, commit `acae6e3`, demo true |
| `/api/related?name=CLM-482` | subject `ticket CLM-482`; 6 rows (mentions ×3, part of, anchors, worked on); no row without evidence |
| `/api/top?hours=24&limit=10` | 10 nodes |
| `gizmo.exe window --url …/#graph` | window opened with title "Gizmo", closed cleanly with exit 0 |
| Graph page in a browser (Playwright) | inspector rendered on the CLM-482 thread, 0 console errors; screenshot at `target\verify\graph-inspector.png` (also now `docs\graph.png`) |

Clicking a row, the trail, and the find box were checked in a browser on the debug build during
Task 7. I did not click inside the native window itself; it serves the same page.

## Migration on a copy of your data

A read-only SQLite backup of `%LOCALAPPDATA%\gizmo\data\gizmo.db` went to a temp folder, and
`dist\gizmo.exe` was started on it (capture on, OCR, indexing, sharing and hotkeys off).

| | Before | After |
|---|---|---|
| File size | 4,313,088 bytes | 4,313,088 bytes |
| events | 912 | 913 (one new capture during the run) |
| nodes | 538 | 520 |
| edges | 8,476 | table gone |
| event_nodes (links) | 1,888 | 1,104 |
| threads | 3 | 3 |
| thread_members | 149 | 149 |
| event_threads | 151 | 151 |
| commits | no table | 37 |
| node kinds | symbol 299, file 166, page 47, app 9, domain 8, repo 6, branch 2, ticket 1 | symbol 299, file 166, page 46, repo 6, branch 2, ticket 1 |

- Log, first start: `work graph migration: removed 17 app/domain nodes, renamed 0 conversations,
  re-read 63 window titles, removed 28 stale nodes`. It took about 70 ms. Second start: no
  migration line.
- The links that went are the ones to `app` and `domain` nodes (every focus capture had one).
- The file doesn't shrink: SQLite keeps the freed pages (about 0.8 MB) and reuses them.
- `/api/related?name=gizmo` on the migrated copy: subject `repo gizmo`, 21 rows, all with
  evidence, 19 ms.
- Your data has no Teams or Outlook captures, so the conversation, meeting and person parsers
  were only checked by unit tests, not against real titles.

All temp folders, including the copy of your database, are deleted. Only your two `gizmo.exe`
processes (from `AppData\Local\Programs\Gizmo`) are running.

## Review

One fresh reviewer (Opus) read `a283b15..abae68f`. No critical findings. Fixed, each with a test
that failed first:

1. A symbol's callees could fill the row limit and hide its callers. The limit is now per direction.
2. The migration deleted conversation links for titles the new parser can't read. It now keeps
   them and removes only navigation views (Calendar, Inbox). Classic Outlook's
   "Subject - Message (HTML)" windows are read again.
3. "Inbox - Matt Smith - Outlook" became a conversation. It no longer does.
4. README: a broken path in the `claude mcp add` line, and a diagram that still listed `edges`.

## Deviations from the plan

- **Task 8 step 3 (install the release build and restart Gizmo) was not done**, because you said
  not to disturb the running Gizmo. The copy test above stands in for it.
- `GIZMO_HOME` was added in Task 7 rather than Task 8, to test the UI on a separate instance.
- No worktree; work was done directly on the branch, as instructed.
- The Graph page has three more messages than planned (`ClickedMatch`, `ClickedCrumb`,
  `ClickedAskAbout`) and accepts a typed name.
- Only the Threads page links with `thread=<id>` (a new **Relations** link). Today and Search chips
  are nodes, so they link with `node=<id>`.
- Extra tests beyond the plan (old `edges` table, more title shapes, commit rows deleted with their
  capture, lookup, evidence on every code row).

## Calls I made

Each is "what, and what it costs if wrong".

1. `commit_by_prefix` matches short to full SHAs both ways; a SHA must be 7 to 40 hex characters. A non-hex "sha" gets no commits row.
2. The migration re-reads every stored focus and clipboard title, not only `page` nodes; new nodes inherit thread membership. (Narrowed after review: unread titles keep their links.)
3. The node conversion runs once per database, gated by `PRAGMA user_version = 1`.
4. Old links to topic, person, system and decision nodes are marked as model-made, so old Enrich people are never a relation's endpoint.
5. An Outlook conversation's key is the full subject; a browser page key is no longer cut at " and ". Some old nodes are re-keyed.
6. A `person` comes only from a Teams 1:1 chat or "Meeting with <name>". Outlook titles give none. Fewer person nodes.
7. "Copied from" means the clipboard capture falls inside the focus span that started last before it (or within 5 s of its end). A stale long span could claim a copy.
8. "Worked on" rows are grouped by app and carry minutes. Apps are not clickable.
9. Captures, commits, packs and sessions appear as row ends without a node id (`#id` or SHA).
10. Mentions is one row per capture; model-made links appear only there, marked probable. A thread's "Includes" leaves out what its other sections list.
11. A name resolves to a commit only if the SHA is in `commits`; files resolve by file name until phase 2.
12. `threads::assign` reads only capture-made links.
13. New index on `event_nodes(node_id, event_id)`.
14. File relations match the code index by file name, so two files with one name share rows until phase 2.
15. "Touches" evidence reads "committed ×n", "edited ×n" and so on, then capture ids.
16. "Modified by" also lists old commit captures that have no commits row.
17. "Points at" reads the 20 newest captures naming the error.
18. `/api/related`: unknown subject gives 404, no valid relation name gives 400. Logic lives in `graph::lookup`.
19. Rows carry a `heading` ("Called by", "Part of") used by both the UI and MCP.
20. `gizmo_related` accepts `cwd` but ignores it until phase 2.
21. Thread History shows the newest 200 captures, oldest first, with no paging.
22. A partial name matches a symbol by its own name, not its repo or path (on your data, `gizmo` had listed six unrelated symbols).
23. The row limit is per direction, so a two-way relation can return up to twice the limit.
24. An Outlook subject whose first part is a folder word ("Sent - report") yields no conversation.
25. The reviewer's "declined to judge" items (unescaped LIKE in `find_nodes`, Enrich output not redacted, titles reaching local agents over MCP) predate this branch and were left alone.

## Not done, not verified

- Not installed over your running Gizmo (above).
- Teams, Outlook, Word and Figma title parsers: unit-tested only. No such captures exist on this machine.
- `/api/graph` and `/api/node/{id}` are gone. Anything outside this repo that called them will get 404.
- The demo has no commit rows (its commits lack the `<sha> on <branch>` header), so "Commits" in the demo shows captures, not SHAs.
- `dist\gizmo.exe` reports commit `acae6e3`; the commit after it changes only docs.
- Windows CI was not run (nothing was pushed).
- Deferred minor findings from the review:
  - `/api/related` returns 400 for every lookup error, including database errors.
  - MCP "calls" lines read "code index (name-based) (name-based)".
  - Teams bot chats ("Chat | Workflows") produce a person node.
  - "Touches" misses agent edits stored with an absolute Windows path.
  - History says "N captures, oldest first" even when cut to the newest 200.
  - A second launch during the very first upgraded start can exit with "database busy"; it works on the next start.
  - Running Enrich bumps a node's "last seen", which can change which same-named node is picked first.

## Morning install

1. Quit Gizmo from the tray.
2. Optional backup: copy `%LOCALAPPDATA%\gizmo\data\gizmo.db` somewhere.
3. Copy `C:\devl\workspace\gizmo\dist\gizmo.exe` over
   `%LOCALAPPDATA%\Programs\Gizmo\gizmo.exe`.
   SHA-256: `bae421da3845285596aa9a0d0d6c34345caa6a00cf06b68233b0cb53ebf89a48`.
4. Start it: `gizmo.exe --open`. The exe is not code-signed yet, so on a machine that downloaded
   it SmartScreen will warn: **More info → Run anyway**.
5. Check `%LOCALAPPDATA%\gizmo\data\logs\gizmo.log` for one `work graph migration:` line, then
   open Graph (Alt 6).
6. If you use the MCP server in Claude Code, the tool is now `gizmo_related`; restart the agent so
   it re-reads the tool list.

To try it first without touching your data: set `GIZMO_HOME` to an empty folder, put
`port = 7921` in a `config.toml` there, and run `dist\gizmo.exe --demo --open`.

On a new machine, follow "Morning install" in the README; it needs only the exe.
