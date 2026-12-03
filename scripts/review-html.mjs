#!/usr/bin/env node
// Turns a review in markdown into one self-contained HTML page where the owner picks options.
//
//   node scripts/review-html.mjs docs/graph-review.md [docs/graph-review.html]
//
// Decisions are written in the markdown as:
//   ### DECISION: some-id — The question
//   - **Option A (recommended): Name** — details
//   - **Option B: Name** — details
// Each becomes a set of radio options (recommended pre-selected) with a notes box. Choices are
// kept in the browser (localStorage, per revision of the report) and can be copied as text or saved as JSON to hand back.
// No dependencies: a small markdown subset (headings, lists, tables, code, emphasis, links).

import { createHash } from "node:crypto"
import { readFileSync, writeFileSync } from "node:fs"

const [src, out = src.replace(/\.md$/, ".html")] = process.argv.slice(2)
if (!src) {
  console.error("usage: node scripts/review-html.mjs <review.md> [out.html]")
  process.exit(2)
}
const md = readFileSync(src, "utf8").replace(/\r\n/g, "\n")

const esc = (s) => s.replace(/&/g, "&amp;").replace(/</g, "&lt;").replace(/>/g, "&gt;").replace(/"/g, "&quot;")
const inline = (s) =>
  esc(s)
    .replace(/`([^`]+)`/g, "<code>$1</code>")
    .replace(/\*\*([^*]+)\*\*/g, "<strong>$1</strong>")
    .replace(/(^|[^*])\*([^*\s][^*]*)\*/g, "$1<em>$2</em>")
    .replace(/\[([^\]]+)\]\(([^)\s]+)\)/g, '<a href="$2">$1</a>')
const slug = (s) => s.toLowerCase().replace(/[^a-z0-9]+/g, "-").replace(/^-|-$/g, "")

const lines = md.split("\n")
const html = []
const decisions = []
const toc = []
let title = "Review"
let i = 0

const OPTION = /^\s*[-*]\s+\*\*Option\s+([A-Z0-9]+)(\s*\((?:recommended|Recommended)\))?\s*:?\s*([^*]*?)\*\*\s*[—–:-]?\s*(.*)$/

while (i < lines.length) {
  const line = lines[i]

  // fenced code
  if (/^```/.test(line)) {
    const buf = []
    i++
    while (i < lines.length && !/^```/.test(lines[i])) buf.push(lines[i++])
    i++
    html.push(`<pre><code>${esc(buf.join("\n"))}</code></pre>`)
    continue
  }

  // decision block
  const d = line.match(/^#{2,4}\s+DECISION:\s*([\w-]+)\s*[—–:-]+\s*(.+)$/)
  if (d) {
    const [, id, question] = d
    const options = []
    const prose = []
    const call = []
    i++
    while (i < lines.length && !/^#{1,4}\s/.test(lines[i])) {
      const o = lines[i].match(OPTION)
      if (o) {
        let detail = o[4]
        // continuation lines indented under the option
        while (i + 1 < lines.length && /^\s{2,}\S/.test(lines[i + 1]) && !OPTION.test(lines[i + 1])) detail += " " + lines[++i].trim()
        options.push({ key: o[1], recommended: !!o[2], name: o[3].trim(), detail: detail.trim() })
      } else if (/^\s*[-*]?\s*\*\*Call:?\*\*/.test(lines[i]) || call.length) {
        if (lines[i].trim()) call.push(lines[i].trim().replace(/^[-*]\s+(?=\*\*)/, "").replace(/^\*\*Call:?\*\*:?\s*/, ""))
      } else if (lines[i].trim()) prose.push(lines[i].trim())
      i++
    }
    if (options.length && !options.some((o) => o.recommended)) options[0].recommended = true
    decisions.push({ id, question, options })
    html.push(
      `<section class="decision" id="d-${id}" data-id="${id}">`,
      `<div class="d-head"><span class="d-tag">Decision</span><h3>${inline(question)}</h3><code class="d-id">${id}</code></div>`,
      prose.length ? `<p>${inline(prose.join(" "))}</p>` : "",
      `<div class="options">`,
      ...options.map(
        (o) =>
          `<label class="opt${o.recommended ? " rec" : ""}"><input type="radio" name="${id}" value="${o.key}"${o.recommended ? " checked" : ""}>` +
          `<span class="opt-body"><span class="opt-name">${o.key}. ${inline(o.name)}${o.recommended ? ' <span class="badge">recommended</span>' : ""}</span>` +
          `<span class="opt-detail">${inline(o.detail)}</span></span></label>`
      ),
      `<label class="opt other"><input type="radio" name="${id}" value="other"><span class="opt-body"><span class="opt-name">Something else</span><span class="opt-detail">Describe it in the note.</span></span></label>`,
      `</div>`,
      call.length ? `<div class="call"><span class="call-tag">Reviewer's call</span> ${inline(call.join(" "))}</div>` : "",
      `<textarea name="${id}-note" placeholder="Notes or conditions (optional)"></textarea>`,
      `</section>`
    )
    continue
  }

  // headings
  const h = line.match(/^(#{1,4})\s+(.+)$/)
  if (h) {
    const level = h[1].length
    const text = h[2].trim()
    if (level === 1) title = text
    const id = slug(text)
    if (level === 2) toc.push({ id, text })
    html.push(`<h${level} id="${id}">${inline(text)}</h${level}>`)
    i++
    continue
  }

  // table
  if (/^\|/.test(line) && i + 1 < lines.length && /^\|[\s:|-]+\|?\s*$/.test(lines[i + 1])) {
    const row = (l) => l.replace(/^\||\|\s*$/g, "").split("|").map((c) => c.trim())
    const head = row(line)
    i += 2
    const body = []
    while (i < lines.length && /^\|/.test(lines[i])) body.push(row(lines[i++]))
    html.push(
      `<table><thead><tr>${head.map((c) => `<th>${inline(c)}</th>`).join("")}</tr></thead><tbody>` +
        body.map((r) => `<tr>${r.map((c) => `<td>${inline(c)}</td>`).join("")}</tr>`).join("") +
        `</tbody></table>`
    )
    continue
  }

  // lists (one level of nesting)
  if (/^\s*([-*]|\d+\.)\s+/.test(line)) {
    const ordered = /^\s*\d+\./.test(line)
    const items = []
    while (i < lines.length && (/^\s*([-*]|\d+\.)\s+/.test(lines[i]) || (/^\s{2,}\S/.test(lines[i]) && items.length))) {
      const l = lines[i]
      const m = l.match(/^(\s*)([-*]|\d+\.)\s+(.*)$/)
      if (m && m[1].length >= 2 && items.length) items[items.length - 1].sub.push(m[3])
      else if (m) items.push({ text: m[3], sub: [] })
      else items[items.length - 1].text += " " + l.trim()
      i++
    }
    const tag = ordered ? "ol" : "ul"
    html.push(
      `<${tag}>${items
        .map((it) => `<li>${inline(it.text)}${it.sub.length ? `<ul>${it.sub.map((s) => `<li>${inline(s)}</li>`).join("")}</ul>` : ""}</li>`)
        .join("")}</${tag}>`
    )
    continue
  }

  if (/^>\s?/.test(line)) {
    const buf = []
    while (i < lines.length && /^>\s?/.test(lines[i])) buf.push(lines[i++].replace(/^>\s?/, ""))
    html.push(`<blockquote>${inline(buf.join(" "))}</blockquote>`)
    continue
  }
  if (/^---+\s*$/.test(line)) {
    html.push("<hr>")
    i++
    continue
  }
  if (!line.trim()) {
    i++
    continue
  }
  const buf = []
  while (i < lines.length && lines[i].trim() && !/^(#{1,4}\s|```|\||\s*([-*]|\d+\.)\s|>)/.test(lines[i])) buf.push(lines[i++].trim())
  html.push(`<p>${inline(buf.join(" "))}</p>`)
}

const page = `<!DOCTYPE html>
<html lang="en"><head><meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1">
<title>${esc(title)}</title>
<style>
:root{--paper:#fff;--wash:#f3f5f8;--ink:#15191f;--muted:#5a6370;--rule:#d8dde4;--blue:#1c57a5;--deep:#0d2f63;--tint:#e8eff9;
--display:"Source Serif 4",Georgia,serif;--text:"IBM Plex Sans","Segoe UI",system-ui,sans-serif;--mono:"IBM Plex Mono",Consolas,monospace}
*{box-sizing:border-box}body{margin:0;background:var(--paper);color:var(--ink);font:15px/1.6 var(--text)}
.layout{display:grid;grid-template-columns:260px minmax(0,1fr);max-width:1240px;margin:0 auto}
nav{position:sticky;top:0;height:100vh;overflow:auto;padding:28px 18px;border-right:1px solid var(--rule);font-size:13px}
nav h2{font:600 13px var(--text);text-transform:uppercase;letter-spacing:.06em;color:var(--muted);margin:18px 0 6px}
nav a{display:block;color:var(--ink);text-decoration:none;padding:3px 6px;border-radius:4px}nav a:hover{background:var(--wash)}
nav a.dec{display:flex;justify-content:space-between;gap:8px}nav a.dec .pick{font-family:var(--mono);color:var(--blue)}
main{padding:36px 48px 120px;max-width:900px}
h1{font:600 30px/1.2 var(--display);margin:0 0 6px}h2{font:600 22px/1.3 var(--display);margin:40px 0 10px;padding-top:18px;border-top:1px solid var(--rule)}
h3{font:600 17px/1.35 var(--display);margin:24px 0 8px}h4{font-size:15px;margin:18px 0 6px}
code{font:13px var(--mono);background:var(--wash);padding:1px 4px;border-radius:3px}
pre{background:var(--wash);border:1px solid var(--rule);border-radius:4px;padding:12px 14px;overflow:auto}pre code{background:none;padding:0}
table{border-collapse:collapse;width:100%;margin:12px 0;font-size:14px}th,td{border-bottom:1px solid var(--rule);padding:6px 8px;text-align:left;vertical-align:top}th{background:var(--wash);font-weight:600}
blockquote{margin:12px 0;padding:8px 14px;border-left:3px solid var(--rule);color:var(--muted)}a{color:var(--blue)}
.decision{margin:24px 0;padding:18px 20px;background:var(--paper);border:1px solid var(--rule);border-radius:6px;box-shadow:0 1px 2px rgba(21,25,31,.05),0 4px 14px rgba(21,25,31,.05)}
.d-head{display:flex;align-items:baseline;gap:10px;flex-wrap:wrap}.d-head h3{margin:0;flex:1}
.d-tag{font:600 11px var(--text);letter-spacing:.08em;text-transform:uppercase;color:var(--blue)}.d-id{color:var(--muted);font-size:12px}
.options{display:grid;gap:8px;margin:12px 0}
.opt{display:flex;gap:10px;padding:10px 12px;border:1px solid var(--rule);border-radius:5px;cursor:pointer;background:#fff}
.opt:hover{border-color:#b9c1cc}.opt:has(input:checked){border-color:var(--blue);background:var(--tint)}
.opt input{margin-top:4px;accent-color:var(--blue)}.opt-body{display:flex;flex-direction:column;gap:2px}
.opt-name{font-weight:600}.opt-detail{color:#3a414b;font-size:14px}
.badge{font:600 10px var(--text);text-transform:uppercase;letter-spacing:.06em;color:var(--deep);background:var(--tint);border:1px solid #8fb0dc;border-radius:999px;padding:1px 7px;margin-left:6px;vertical-align:2px}
.call{margin:4px 0 12px;padding:10px 12px;background:var(--wash);border-left:3px solid var(--blue);border-radius:0 4px 4px 0;font-size:14px;color:#3a414b}
.call-tag{font:600 11px var(--text);text-transform:uppercase;letter-spacing:.06em;color:var(--blue);margin-right:6px}
textarea{width:100%;min-height:54px;font:14px var(--text);padding:8px 10px;border:1px solid var(--rule);border-radius:4px;resize:vertical}
textarea:focus,.opt:focus-within{outline:2px solid var(--blue);outline-offset:1px}
.bar{position:fixed;bottom:0;left:0;right:0;background:#fff;border-top:1px solid var(--rule);padding:10px 24px;display:flex;gap:12px;align-items:center;justify-content:flex-end;box-shadow:0 -4px 14px rgba(21,25,31,.06)}
.bar .count{margin-right:auto;color:var(--muted);font-size:14px}
button{font:14px var(--text);padding:7px 14px;border-radius:4px;border:1px solid #b9c1cc;background:#fff;cursor:pointer}
button.primary{background:var(--blue);border-color:var(--blue);color:#fff}button.primary:hover{background:var(--deep)}
@media(max-width:900px){.layout{grid-template-columns:1fr}nav{display:none}main{padding:24px 18px 120px}}
</style></head><body>
<div class="layout">
<nav>
<h2>Sections</h2>${toc.map((t) => `<a href="#${t.id}">${esc(t.text)}</a>`).join("")}
<h2>Decisions (${decisions.length})</h2>${decisions.map((d) => `<a class="dec" href="#d-${d.id}"><span>${esc(d.id)}</span><span class="pick" data-for="${d.id}"></span></a>`).join("")}
</nav>
<main>${html.join("\n")}</main>
</div>
<div class="bar"><span class="count" id="count"></span>
<button type="button" id="reset">Reset to recommended</button>
<button type="button" id="save">Save choices (.json)</button>
<button type="button" class="primary" id="copy">Copy my choices</button></div>
<script>
const DECISIONS = ${JSON.stringify(decisions)};
const KEY = "review:" + ${JSON.stringify(src)} + ":" + ${JSON.stringify(createHash("sha1").update(md).digest("hex").slice(0, 10))};
const state = () => DECISIONS.map(d => ({
  id: d.id, question: d.question,
  choice: (document.querySelector('input[name="' + d.id + '"]:checked') || {}).value || null,
  recommended: (d.options.find(o => o.recommended) || {}).key || null,
  note: document.querySelector('textarea[name="' + d.id + '-note"]').value.trim()
}));
const label = (d, key) => key === "other" ? "something else" : key + ". " + ((d.options.find(o => o.key === key) || {}).name || "");
function refresh() {
  const s = state();
  localStorage.setItem(KEY, JSON.stringify(s));
  let changed = 0;
  for (const x of s) {
    const el = document.querySelector('.pick[data-for="' + x.id + '"]');
    if (el) el.textContent = x.choice || "";
    if (x.choice !== x.recommended || x.note) changed++;
  }
  document.getElementById("count").textContent = s.length + " decisions · " + changed + " changed from the recommendation or noted";
}
function text() {
  return "Graph review choices\\n\\n" + state().map(x => {
    const d = DECISIONS.find(d => d.id === x.id);
    return "- " + x.id + ": " + label(d, x.choice) + (x.choice === x.recommended ? " (recommended)" : "") + (x.note ? "\\n  note: " + x.note : "");
  }).join("\\n");
}
try {
  for (const x of JSON.parse(localStorage.getItem(KEY) || "[]")) {
    const r = document.querySelector('input[name="' + x.id + '"][value="' + x.choice + '"]'); if (r) r.checked = true;
    const t = document.querySelector('textarea[name="' + x.id + '-note"]'); if (t && x.note) t.value = x.note;
  }
} catch {}
document.addEventListener("input", refresh);
document.getElementById("copy").onclick = async (e) => {
  await navigator.clipboard.writeText(text());
  e.target.textContent = "Copied — paste it back to Claude"; setTimeout(() => e.target.textContent = "Copy my choices", 2500);
};
document.getElementById("save").onclick = () => {
  const a = document.createElement("a");
  a.href = URL.createObjectURL(new Blob([JSON.stringify(state(), null, 2)], { type: "application/json" }));
  a.download = "graph-review-choices.json"; a.click();
};
document.getElementById("reset").onclick = () => {
  for (const d of DECISIONS) {
    const rec = d.options.find(o => o.recommended);
    const r = rec && document.querySelector('input[name="' + d.id + '"][value="' + rec.key + '"]'); if (r) r.checked = true;
    document.querySelector('textarea[name="' + d.id + '-note"]').value = "";
  }
  refresh();
};
refresh();
</script></body></html>
`
writeFileSync(out, page)
console.log(`${out}: ${decisions.length} decisions, ${toc.length} sections`)
