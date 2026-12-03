---
name: verify
description: Run Gizmo's checks and write a testing and verification report for the current change. Use before saying work is done, before a commit or PR, or when asked to verify, test or check a change.
---

# Verify a Gizmo change

Evidence, not judgement: every claim in the report points at a command result, a test name or something you observed. A check you didn't run is reported as not run.

## 1. Run the checks

```
node scripts/verify.mjs            # full: fmt, clippy (embedded), tests with coverage, CLAUDE.md rules, UI, bundle
node scripts/verify.mjs --quick    # inner loop: no embedded build, no coverage
```

It writes `target/verify/report.md` and `report.json` and exits 1 if a required check fails. Coverage needs `cargo-llvm-cov` (`cargo install cargo-llvm-cov`); without it, tests still run.

If anything fails, fix the cause and run it again. Don't explain a failure away, don't loosen a check, and don't mark a test `#[ignore]` to get to PASS. If a check itself is wrong, say so and ask.

## 2. Check what the script can't

Read the diff against `main` (`git diff main...`, plus untracked files) and, for each change, confirm against CLAUDE.md:

- Anything newly stored goes through `Redactor` first.
- Nothing new calls a model on a capture path, or outside an explicit user action.
- Windows-only code is behind `cfg(windows)`.
- Hooks still exit 0 and print nothing on failure.
- New pack items have non-empty `reasons`; a new parser language has a test in `parse::tests`.
- UI: message names follow Effect UI rules (`ClickedX`, `SucceededX`), I/O lives in Command/Query services, and the rebuilt `ui/dist` is committed.
- New behaviour has a test that would fail without it. Changed files listed with no tests or low coverage in the report need either a test or a stated reason.

For a UI change, open the page (Playwright on http://127.0.0.1:7878, or the running window) and look at it. Say which page and what you saw.

## 3. Write the report

Write `target/verify/verification.md`:

```
# Verification: <PASS | FAIL | PASS with gaps>
<branch> at <commit>, against main

## What changed
One line per change, in user terms.

## Evidence
| Claim | How it was verified | Result |
|---|---|---|
| Retention deletes unpinned captures past N days | store::tests::prune_forgets_old_unpinned_captures… | pass |
| Help page renders FAQ | Playwright, /#help, screenshot | seen |

## Checks
Paste the table from target/verify/report.md.

## Not verified
What wasn't tested or seen, and why (Windows-only path on Linux CI, needs a signing cert, …). Never empty by default: if everything was verified, say so explicitly.

## Follow-ups
Gaps worth a test later, highest risk first.
```

Then give the user the verdict, the not-verified list, and the path to the report. Keep it short.
