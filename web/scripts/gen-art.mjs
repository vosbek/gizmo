#!/usr/bin/env node
// Generate the UI's art with Codex CLI's built-in $imagegen tool.
//
//   pnpm art                 every slot that doesn't have an image yet
//   pnpm art today-morning   just these slots (regenerates them)
//   pnpm art --force         every slot, overwriting
//
// Needs Codex CLI signed in (`codex login`); images use your Codex plan.
// Extra flags for `codex exec` can go in CODEX_FLAGS, e.g. CODEX_FLAGS="--model gpt-5.5".
// Each image is shrunk to a 900px WebP with Python Pillow when available.
// After it finishes, `pnpm build` bakes the images into ui/dist/index.html.
import { spawnSync } from "node:child_process"
import { existsSync, mkdirSync, readFileSync, statSync, unlinkSync } from "node:fs"
import { dirname, join, resolve } from "node:path"
import { fileURLToPath } from "node:url"

const here = dirname(fileURLToPath(import.meta.url))
const web = resolve(here, "..")
const outDir = join(web, "src", "art", "generated")
const { slots, style } = JSON.parse(readFileSync(join(web, "src", "art", "prompts.json"), "utf8"))

const args = process.argv.slice(2)
const force = args.includes("--force")
const named = args.filter((a) => !a.startsWith("--"))
const unknown = named.filter((n) => !(n in slots))
if (unknown.length > 0) {
  console.error(`Unknown slot(s): ${unknown.join(", ")}\nSlots: ${Object.keys(slots).join(", ")}`)
  process.exit(1)
}
const has = (name) => existsSync(join(outDir, `${name}.webp`)) || existsSync(join(outDir, `${name}.png`))
const targets = Object.keys(slots).filter((name) =>
  named.length > 0 ? named.includes(name) : force || !has(name)
)
if (targets.length === 0) {
  console.log("Every slot already has an image. Use --force or name slots to regenerate.")
  process.exit(0)
}
mkdirSync(outDir, { recursive: true })

const which = spawnSync(process.platform === "win32" ? "where" : "which", ["codex"], { encoding: "utf8" })
if (which.status !== 0) {
  console.error("Codex CLI not found. Install it with `npm i -g @openai/codex`, then `codex login`.")
  process.exit(1)
}

const SHRINK = [
  "import sys",
  "from PIL import Image",
  "im = Image.open(sys.argv[1]).convert('RGB')",
  "s = min(1, 900 / max(im.size))",
  "im = im.resize((round(im.width * s), round(im.height * s)), Image.LANCZOS)",
  "im.save(sys.argv[2], 'WEBP', quality=80, method=6)"
].join("\n")

const extra = (process.env.CODEX_FLAGS ?? "").split(" ").filter(Boolean)
let failed = 0
for (const name of targets) {
  const slot = slots[name]
  const out = join("src", "art", "generated", `${name}.png`).replaceAll("\\", "/")
  const instruction = [
    `Use $imagegen to create one image and save it as ${out} (PNG, ${slot.size}).`,
    `Subject: ${slot.prompt}`,
    `Style: ${style}`,
    `Do not create or modify any other file. Reply with just the path when done.`
  ].join("\n\n")
  console.log(`\n▸ ${name}`)
  const started = Date.now()
  // The instruction goes in on stdin ("-"): through a Windows shell, an argument is split on
  // spaces. No shell, so this finds codex(.exe) on PATH directly.
  const run = spawnSync("codex", ["exec", "--sandbox", "workspace-write", ...extra, "-"], {
    cwd: web,
    input: instruction,
    stdio: ["pipe", "inherit", "inherit"],
    shell: false
  })
  if (run.error) console.log(`  ${run.error.message}`)
  const path = join(web, out)
  if (run.status === 0 && existsSync(path)) {
    // Every image is baked into gizmo.exe: shrink to a 900px WebP (about 70 KB for line art).
    const webp = path.replace(/\.png$/, ".webp")
    const shrink = spawnSync("python", ["-c", SHRINK, path, webp], { encoding: "utf8" })
    const kept = shrink.status === 0 && existsSync(webp) ? (unlinkSync(path), webp) : path
    if (kept === path) console.log("  note: Python Pillow not found; kept the full-size PNG.")
    const kb = Math.round(statSync(kept).size / 1024)
    console.log(`  saved ${kept.slice(web.length + 1).replaceAll("\\", "/")} (${kb} KB, ${Math.round((Date.now() - started) / 1000)}s)`)
  } else {
    failed++
    console.log(`  ✗ no image for ${name}`)
  }
}
console.log(failed === 0 ? "\nDone. Run `pnpm build` to bake the art into the UI." : `\n${failed} slot(s) failed; rerun with their names.`)
process.exit(failed === 0 ? 0 : 1)
