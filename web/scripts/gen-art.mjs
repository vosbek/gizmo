#!/usr/bin/env node
// Generate the UI's art with Codex CLI's built-in $imagegen tool.
//
//   pnpm art                 every slot that doesn't have an image yet
//   pnpm art today-morning   just these slots (regenerates them)
//   pnpm art --force         every slot, overwriting
//
// Needs Codex CLI signed in (`codex login`); images use your Codex plan.
// Extra flags for `codex exec` can go in CODEX_FLAGS, e.g. CODEX_FLAGS="--model gpt-5.5".
// After it finishes, `pnpm build` bakes the images into ui/dist/index.html.
import { spawnSync } from "node:child_process"
import { existsSync, mkdirSync, readFileSync, statSync } from "node:fs"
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
const targets = Object.keys(slots).filter((name) =>
  named.length > 0 ? named.includes(name) : force || !existsSync(join(outDir, `${name}.png`))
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

const extra = (process.env.CODEX_FLAGS ?? "").split(" ").filter(Boolean)
let failed = 0
for (const name of targets) {
  const slot = slots[name]
  const out = join("src", "art", "generated", `${name}.png`).replaceAll("\\", "/")
  const instruction = [
    `Use $imagegen to create one image and save it as ${out} (PNG, ${slot.size}).`,
    `Subject: ${slot.prompt}`,
    `Style: ${style}`,
    "After saving, if Python Pillow or ImageMagick is available, downscale it so the longest side is at most 1400px and keep it a PNG under 900KB.",
    `Do not create or modify any other file. Reply with just the path when done.`
  ].join("\n\n")
  console.log(`\n▸ ${name}`)
  const started = Date.now()
  const run = spawnSync("codex", ["exec", "--sandbox", "workspace-write", ...extra, instruction], {
    cwd: web,
    stdio: "inherit",
    shell: process.platform === "win32"
  })
  const path = join(web, out)
  if (run.status === 0 && existsSync(path)) {
    const kb = Math.round(statSync(path).size / 1024)
    console.log(`  saved ${out} (${kb} KB, ${Math.round((Date.now() - started) / 1000)}s)`)
    if (kb > 1200) console.log("  note: large image; it will be embedded in the exe. Consider shrinking it.")
  } else {
    failed++
    console.log(`  ✗ no image for ${name}`)
  }
}
console.log(failed === 0 ? "\nDone. Run `pnpm build` to bake the art into the UI." : `\n${failed} slot(s) failed; rerun with their names.`)
process.exit(failed === 0 ? 0 : 1)
