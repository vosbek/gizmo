#!/usr/bin/env node
// Gizmo's verification report: every check a change must pass, run the same way locally, by the
// /verify skill and in CI. Writes target/verify/report.md (for people) and report.json (for
// tools), and exits non-zero if any required check failed.
//
//   node scripts/verify.mjs [--base <ref>] [--quick] [--no-web] [--no-coverage]
//
//   --base       compare against this ref for "what changed" (default: main, else HEAD)
//   --quick      skip clippy's embedded feature build and coverage (fast local loop)
//   --no-web     skip the UI typecheck and bundle check
//   --no-coverage  run tests without coverage even if cargo-llvm-cov is installed
//
// No dependencies beyond node, cargo, git and (for the UI) pnpm.

import { spawnSync } from "node:child_process"
import { existsSync, mkdirSync, readFileSync, statSync, writeFileSync } from "node:fs"
import { join, relative } from "node:path"

const ROOT = new URL("..", import.meta.url).pathname.replace(/^\/([A-Za-z]:)/, "$1")
const OUT = join(ROOT, "target", "verify")
const args = process.argv.slice(2)
const flag = (f) => args.includes(f)
const opt = (f, d) => (args.indexOf(f) >= 0 ? args[args.indexOf(f) + 1] : d)
const quick = flag("--quick")
const web = !flag("--no-web")
mkdirSync(OUT, { recursive: true })

const run = (cmd, argv, cwd = ROOT) => {
  const t = Date.now()
  const r = spawnSync(cmd, argv, { cwd, encoding: "utf8", shell: process.platform === "win32" && cmd === "pnpm", maxBuffer: 256 << 20 })
  return { ok: r.status === 0, code: r.status, out: `${r.stdout ?? ""}${r.stderr ?? ""}`, ms: Date.now() - t }
}
// The last n lines, without cargo's progress noise.
const tail = (s, n = 40) =>
  s
    .trimEnd()
    .split(/\r?\n/)
    .filter((l) => !/^\s*(Compiling|Checking|Downloaded|Downloading|Blocking|Updating) /.test(l))
    .slice(-n)
    .join("\n")
const has = (cmd, argv) => run(cmd, argv).ok

const checks = []
const check = (id, title, required, fn) => {
  process.stderr.write(`verify: ${title}… `)
  let c
  try {
    c = fn()
  } catch (e) {
    c = { status: "fail", summary: String(e?.message ?? e) }
  }
  checks.push({ id, title, required, ...c })
  process.stderr.write(`${c.status}${c.summary ? ` (${c.summary})` : ""}\n`)
  return c
}

// ---------------------------------------------------------------- what changed
const base = opt("--base", ["main", "origin/main"].find((r) => has("git", ["rev-parse", "--verify", "-q", r])) ?? "HEAD")
const mergeBase = run("git", ["merge-base", "HEAD", base]).out.trim() || base
const changed = [
  ...new Set(
    [
      ...run("git", ["diff", "--name-only", mergeBase]).out.split(/\r?\n/),
      ...run("git", ["ls-files", "--others", "--exclude-standard"]).out.split(/\r?\n/)
    ].map((s) => s.trim()).filter(Boolean)
  )
].sort()

// ---------------------------------------------------------------- Rust
check("fmt", "Rust formatting", true, () => {
  const r = run("cargo", ["fmt", "--check"])
  const files = [...new Set([...r.out.matchAll(/^Diff in (.+?)(?: at line| :|:\d)/gm)].map((m) => relative(ROOT, m[1])))]
  return r.ok ? { status: "pass" } : { status: "fail", summary: `${files.length || "some"} files need cargo fmt`, detail: tail(r.out) }
})

check("clippy", "Clippy, warnings denied", true, () => {
  const feat = quick ? [] : ["--features", "embedded"]
  const r = run("cargo", ["clippy", "--all-targets", ...feat, "--", "-D", "warnings"])
  const n = (r.out.match(/^(warning|error)(\[\w+\])?:/gm) ?? []).filter((l) => !/aborting|generated/.test(l)).length
  return r.ok
    ? { status: "pass", summary: quick ? "default features" : "with embedded" }
    : { status: "fail", summary: `${n} findings`, detail: tail(r.out, 60) }
})

const covTool = !quick && !flag("--no-coverage") && has("cargo", ["llvm-cov", "--version"])
let coverage = null
check("tests", "Tests", true, () => {
  const covJson = join(OUT, "coverage.json")
  const r = covTool
    ? run("cargo", ["llvm-cov", "--json", "--summary-only", "--output-path", covJson])
    : run("cargo", ["test"])
  const results = [...r.out.matchAll(/^test (\S+) \.\.\. (ok|FAILED|ignored)/gm)].map((m) => ({ name: m[1], result: m[2] }))
  const failed = results.filter((t) => t.result === "FAILED").map((t) => t.name)
  const passed = results.filter((t) => t.result === "ok").length
  const byModule = {}
  for (const t of results) {
    const mod = t.name.split("::").slice(0, -2).join("::") || t.name.split("::")[0]
    byModule[mod] = (byModule[mod] ?? 0) + 1
  }
  if (covTool && r.ok && existsSync(covJson)) {
    const d = JSON.parse(readFileSync(covJson, "utf8")).data[0]
    coverage = {
      lines: d.totals.lines.percent,
      functions: d.totals.functions.percent,
      files: Object.fromEntries(
        d.files.map((f) => [relative(ROOT, f.filename).replaceAll("\\", "/"), { lines: f.summary.lines.percent, count: f.summary.lines.count }])
      )
    }
  }
  return {
    status: r.ok ? "pass" : "fail",
    summary: `${passed} passed, ${failed.length} failed${covTool ? ", with coverage" : ""}`,
    detail: r.ok ? undefined : tail(r.out, 80),
    data: { passed, failed, byModule }
  }
})

// ---------------------------------------------------------------- project rules (CLAUDE.md)
// Each rule is mechanical: a regex over the source, no judgement. A rule that can't be checked this
// way belongs in the /verify skill's review step instead.
const src = (p) => (existsSync(join(ROOT, p)) ? readFileSync(join(ROOT, p), "utf8") : "")
const RULES = [
  {
    id: "rt-caps",
    rule: "Background runtime capped at 2 workers and 4 blocking threads",
    ok: () => /worker_threads\(2\)/.test(src("src/main.rs")) && /max_blocking_threads\(4\)/.test(src("src/main.rs"))
  },
  {
    id: "no-model-on-capture",
    rule: "No model calls on capture paths (capture, ocr, gitcap, clipboard)",
    ok: () => ["src/capture.rs", "src/ocr.rs", "src/gitcap.rs"].every((f) => !/\bllm::|\.chat\(|\.embed\(|Assistant/.test(src(f)))
  },
  {
    id: "web-engine-in-window",
    rule: "Only the window process (shell.rs) loads a web engine",
    ok: () => {
      const hits = run("git", ["grep", "-l", "-E", "\\b(wry|WebView)\\b", "--", "src"]).out.split(/\r?\n/).filter(Boolean)
      return hits.every((f) => f.replaceAll("\\", "/") === "src/shell.rs")
    }
  },
  {
    id: "hooks-never-block",
    rule: "Agent and git hooks swallow errors (never fail the agent or the push)",
    ok: () => /"agent-hook" =>[\s\S]{0,400}let _ = rt\.block_on/.test(src("src/main.rs")) && /"team-push" =>[\s\S]{0,400}let _ = rt\.block_on/.test(src("src/main.rs"))
  },
  {
    id: "parse-tests",
    rule: "Every parser language has a test in parse::tests",
    ok: () => {
      const p = src("src/code/parse.rs")
      const body = p.match(/pub enum Lang \{([^}]*)\}/)?.[1] ?? ""
      const langs = [...body.matchAll(/^\s*(\w+),?\s*$/gm)].map((m) => m[1])
      const tests = p.slice(p.indexOf("mod tests"))
      return langs.length > 0 && langs.every((l) => new RegExp(`Lang::${l}\\b`).test(tests))
    }
  }
]
check("rules", "Project rules (CLAUDE.md)", true, () => {
  const results = RULES.map((r) => ({ id: r.id, rule: r.rule, ok: r.ok() }))
  const broken = results.filter((r) => !r.ok)
  return {
    status: broken.length ? "fail" : "pass",
    summary: `${results.length - broken.length}/${results.length} hold`,
    detail: broken.map((r) => `broken: ${r.rule}`).join("\n") || undefined,
    data: results
  }
})

// ---------------------------------------------------------------- UI
if (web) {
  const webDir = join(ROOT, "web")
  const pnpm = has("pnpm", ["--version"])
  check("web-types", "UI typecheck", true, () => {
    if (!pnpm) return { status: "skip", summary: "pnpm not installed" }
    if (!existsSync(join(webDir, "node_modules"))) run("pnpm", ["install", "--frozen-lockfile"], webDir)
    const r = run("pnpm", ["check"], webDir)
    return r.ok ? { status: "pass" } : { status: "fail", summary: `${(r.out.match(/error TS/g) ?? []).length} type errors`, detail: tail(r.out) }
  })
  check("bundle", "Embedded UI bundle is current", true, () => {
    if (!pnpm) return { status: "skip", summary: "pnpm not installed" }
    const r = run("pnpm", ["build"], webDir)
    if (!r.ok) return { status: "fail", summary: "pnpm build failed", detail: tail(r.out) }
    const diff = run("git", ["diff", "--quiet", "--", "ui/dist"])
    const kb = Math.round(statSync(join(ROOT, "ui/dist/index.html")).size / 1024)
    return diff.ok
      ? { status: "pass", summary: `${kb} KB` }
      : { status: "fail", summary: "ui/dist differs from a fresh build: commit the rebuilt bundle" }
  })
}

// ---------------------------------------------------------------- changed code vs tests
const changedRust = changed.filter((f) => f.startsWith("src/") && f.endsWith(".rs") && existsSync(join(ROOT, f)))
const changedFiles = changedRust.map((f) => ({
  path: f,
  hasTests: /#\[cfg\(test\)\]/.test(src(f)),
  coverage: coverage?.files[f]?.lines ?? null
}))
check("changed", "Changed Rust files have tests", false, () => {
  const untested = changedFiles.filter((f) => !f.hasTests && !(f.coverage > 0))
  return {
    status: untested.length ? "warn" : "pass",
    summary: `${changedFiles.length} changed, ${untested.length} with no tests`,
    detail: untested.map((f) => `no tests: ${f.path}`).join("\n") || undefined
  }
})

// ---------------------------------------------------------------- report
const failed = checks.filter((c) => c.required && c.status === "fail")
const verdict = failed.length ? "FAIL" : "PASS"
const commit = run("git", ["rev-parse", "--short", "HEAD"]).out.trim()
const branch = run("git", ["rev-parse", "--abbrev-ref", "HEAD"]).out.trim()
const exe = ["target/release/gizmo.exe", "target/release/gizmo"].map((p) => join(ROOT, p)).find(existsSync)
const report = {
  verdict,
  commit,
  branch,
  base,
  when: new Date().toISOString(),
  mode: quick ? "quick" : "full",
  checks,
  changed,
  changedFiles,
  coverage: coverage && { lines: coverage.lines, functions: coverage.functions },
  sizes: { exeMB: exe ? +(statSync(exe).size / 2 ** 20).toFixed(1) : null }
}
writeFileSync(join(OUT, "report.json"), JSON.stringify(report, null, 2))

const icon = { pass: "pass", fail: "**FAIL**", warn: "warn", skip: "skipped" }
const pct = (n) => (n == null ? "—" : `${n.toFixed(1)}%`)
const md = [
  `## Verification: ${verdict}`,
  "",
  `\`${branch}\` at \`${commit}\`, compared with \`${base}\` · ${report.mode} run · ${report.when.slice(0, 16).replace("T", " ")} UTC`,
  "",
  "| Check | Result | |",
  "|---|---|---|",
  ...checks.map((c) => `| ${c.title}${c.required ? "" : " (advisory)"} | ${icon[c.status]} | ${c.summary ?? ""} |`),
  "",
  coverage && `**Coverage:** ${pct(coverage.lines)} of lines, ${pct(coverage.functions)} of functions.`,
  report.sizes.exeMB && `**Exe:** ${report.sizes.exeMB} MB.`,
  "",
  changedFiles.length > 0 && [
    `### Changed Rust files (${changedFiles.length})`,
    "",
    "| File | Tests in file | Line coverage |",
    "|---|---|---|",
    ...changedFiles.map((f) => `| \`${f.path}\` | ${f.hasTests ? "yes" : "no"} | ${pct(f.coverage)} |`),
    ""
  ].join("\n"),
  `### Project rules`,
  "",
  ...(checks.find((c) => c.id === "rules")?.data ?? []).map((r) => `- ${r.ok ? "holds" : "**broken**"}: ${r.rule}`),
  "",
  ...checks
    .filter((c) => c.detail)
    .map((c) => `<details><summary>${c.title}: output</summary>\n\n\`\`\`\n${c.detail}\n\`\`\`\n</details>\n`)
]
  .flat()
  .filter((l) => l !== false && l !== null && l !== undefined)
  .join("\n")
writeFileSync(join(OUT, "report.md"), md + "\n")
if (process.env.GITHUB_STEP_SUMMARY) writeFileSync(process.env.GITHUB_STEP_SUMMARY, md + "\n", { flag: "a" })

process.stderr.write(`\nverify: ${verdict} → ${relative(process.cwd(), join(OUT, "report.md"))}\n`)
process.exit(failed.length ? 1 : 0)
