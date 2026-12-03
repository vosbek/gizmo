//! `gizmo mcp`: a stdio MCP server so Claude Code (or any MCP client) can ask
//! Gizmo what you've been working on. It proxies to the running Gizmo instance
//! over localhost, so capture keeps running in one place.
//!
//!   claude mcp add gizmo -- "C:\path\to\gizmo.exe" mcp

use anyhow::{Context, Result};
use serde_json::{json, Value};
use std::fmt::Write as _;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

const PROTOCOL: &str = "2025-06-18";

pub struct Client {
    http: reqwest::Client,
    base: String,
}

impl Client {
    pub fn new(port: u16) -> Self {
        Self {
            http: reqwest::Client::builder()
                .no_proxy()
                .build()
                .unwrap_or_default(),
            base: format!("http://127.0.0.1:{port}"),
        }
    }

    pub async fn get(&self, path: &str) -> Result<Value> {
        let r = self
            .http
            .get(format!("{}{}", self.base, path))
            .send()
            .await
            .context(
                "Gizmo isn't running. Start gizmo.exe (it lives in the tray) and try again.",
            )?;
        Ok(r.error_for_status()?.json().await?)
    }

    pub async fn post(&self, path: &str, body: Value) -> Result<Value> {
        let r = self
            .http
            .post(format!("{}{}", self.base, path))
            .json(&body)
            .send()
            .await
            .context("Gizmo isn't running. Start gizmo.exe and try again.")?;
        Ok(r.error_for_status()?.json().await?)
    }
}

fn tools() -> Value {
    json!([
        {
            "name": "gizmo_context",
            "description": "A ranked context pack for a coding task: the most relevant methods (with code), related errors, \
                            notes, commits and files, each with the reason it was picked. Ranking combines what the task names, \
                            stack traces the user hit, their recent attention, git co-change and call relationships. \
                            Call this first when starting a task in a repo.",
            "inputSchema": {"type": "object", "required": ["task"], "properties": {
                "task": {"type": "string", "description": "The task in the user's words, e.g. 'fix CLM-490 double posts'"},
                "cwd": {"type": "string", "description": "Working directory, to pick the repo"},
                "budget_tokens": {"type": "number", "description": "Approximate size limit. Default 4000."}
            }}
        },
        {
            "name": "gizmo_recent_context",
            "description": "What the user has been working on recently on this workstation: repos, files, tickets, errors, \
                            long focus spans, notes and clipboard snippets. Call this at the start of a task to pick up context \
                            the user didn't type, or when they say 'the thing I was just looking at'.",
            "inputSchema": {"type": "object", "properties": {
                "hours": {"type": "number", "description": "How far back to look. Default 4."}
            }}
        },
        {
            "name": "gizmo_search",
            "description": "Full-text search over everything Gizmo captured: window titles, clipboard text, notes, commits and past \
                            AI answers. Use for errors seen earlier, ticket keys, file names, decisions.",
            "inputSchema": {"type": "object", "required": ["query"], "properties": {
                "query": {"type": "string"}
            }}
        },
        {
            "name": "gizmo_related",
            "description": "Typed relations for one thing the user works on (a file, symbol, ticket, branch, commit, error, \
                            document, design, conversation, meeting, person or work thread): which thread it is part of, where \
                            it was discussed and with whom, which commits changed it, which agent sessions edited it, what it \
                            defines, calls and changes with. Each line cites its evidence (#id is a capture; open it with gizmo_search).",
            "inputSchema": {"type": "object", "required": ["name"], "properties": {
                "name": {"type": "string", "description": "src/ocr.rs, Gate.allow, CLAIM-482, a commit SHA, an error name, a document or person"},
                "relations": {"type": "array", "description": "Only these relations. Default: all.",
                              "items": {"enum": crate::graph::Rel::ALL.map(crate::graph::Rel::name)}},
                "cwd": {"type": "string", "description": "Working directory. Reserved: names resolve across all repos for now."},
                "limit": {"type": "number", "description": "Rows per relation. Default 10."}
            }}
        },
        {
            "name": "gizmo_save_note",
            "description": "Save a note into the user's Gizmo timeline and graph, e.g. a decision made or a summary of work done \
                            in this session. Only call when the user asks to remember or log something.",
            "inputSchema": {"type": "object", "required": ["text"], "properties": {
                "text": {"type": "string"},
                "pinned": {"type": "boolean"}
            }}
        }
    ])
}

async fn call(client: &Client, name: &str, args: &Value) -> Result<String> {
    match name {
        "gizmo_context" => {
            let mut body = json!({"task": args["task"].as_str().unwrap_or_default()});
            let cwd = args["cwd"].as_str().map(str::to_string).or_else(|| {
                std::env::current_dir()
                    .ok()
                    .map(|p| p.to_string_lossy().to_string())
            });
            if let Some(cwd) = cwd {
                body["cwd"] = json!(cwd);
            }
            if let Some(b) = args["budget_tokens"].as_f64() {
                body["budget_tokens"] = json!(b as usize);
            }
            let pack = client.post("/api/context", body).await?;
            Ok(pack["markdown"].as_str().unwrap_or_default().to_string())
        }
        "gizmo_recent_context" => {
            let hours = args["hours"]
                .as_f64()
                .unwrap_or(4.0)
                .clamp(0.25, 24.0 * 14.0)
                .ceil() as i64;
            let g = client
                .get(&format!("/api/top?hours={hours}&limit=30"))
                .await?;
            let t = client
                .get(&format!("/api/timeline?hours={hours}&limit=400"))
                .await?;
            let f = client.get(&format!("/api/focus?hours={hours}")).await?;
            let mut s = format!("# Last {hours}h on this workstation\n\n");
            let _ = writeln!(
                s,
                "Focus: {:.0} active min, {} app switches, longest deep-work run {:.0} min{}\n",
                f["active_minutes"].as_f64().unwrap_or(0.0),
                f["switches"].as_u64().unwrap_or(0),
                f["longest_deep_minutes"].as_f64().unwrap_or(0.0),
                f["longest_deep_repo"]
                    .as_str()
                    .map(|r| format!(" in {r}"))
                    .unwrap_or_default()
            );
            let _ = writeln!(s, "## Most-touched");
            for n in g.as_array().into_iter().flatten().take(20) {
                let _ = writeln!(
                    s,
                    "- {}: {}",
                    n["kind"].as_str().unwrap_or(""),
                    n["label"].as_str().unwrap_or("")
                );
            }
            let _ = writeln!(s, "\n## Timeline (newest first)");
            for e in t["events"].as_array().into_iter().flatten().take(400) {
                let kind = e["kind"].as_str().unwrap_or("");
                let dur = e["duration_ms"].as_i64().unwrap_or(0);
                if kind == "focus" && dur < 120_000 {
                    continue;
                }
                let _ = write!(
                    s,
                    "- [#{}] {} {} — {}",
                    e["id"],
                    kind,
                    e["app"].as_str().unwrap_or(""),
                    e["title"].as_str().unwrap_or("")
                );
                if kind == "focus" {
                    let _ = write!(s, " ({} min)", dur / 60_000);
                }
                let text = e["text"].as_str().unwrap_or("");
                if !text.is_empty() && kind != "focus" {
                    let snip: String = text.chars().take(400).collect();
                    let _ = write!(s, "\n  > {}", snip.replace('\n', "\n  > "));
                }
                s.push('\n');
            }
            Ok(s)
        }
        "gizmo_search" => {
            let q = args["query"].as_str().unwrap_or_default();
            let r = client
                .get(&format!("/api/search?q={}", urlencode(q)))
                .await?;
            let mut s = String::new();
            let nodes: Vec<String> = r["nodes"]
                .as_array()
                .into_iter()
                .flatten()
                .map(|n| {
                    format!(
                        "{}: {}",
                        n["kind"].as_str().unwrap_or(""),
                        n["label"].as_str().unwrap_or("")
                    )
                })
                .collect();
            if !nodes.is_empty() {
                let _ = writeln!(s, "Matching graph nodes: {}\n", nodes.join(", "));
            }
            for e in r["events"].as_array().into_iter().flatten().take(25) {
                let _ = writeln!(
                    s,
                    "[#{}] {} {} — {}\n{}\n",
                    e["id"],
                    e["kind"].as_str().unwrap_or(""),
                    e["app"].as_str().unwrap_or(""),
                    e["title"].as_str().unwrap_or(""),
                    e["text"]
                        .as_str()
                        .unwrap_or("")
                        .chars()
                        .take(1200)
                        .collect::<String>()
                );
            }
            Ok(if s.is_empty() {
                format!("Nothing captured matches '{q}'.")
            } else {
                s
            })
        }
        "gizmo_related" => {
            let name = args["name"].as_str().unwrap_or_default().trim();
            if name.is_empty() {
                anyhow::bail!("name is empty");
            }
            let mut path = format!(
                "/api/related?name={}&limit={}",
                urlencode(name),
                args["limit"].as_f64().unwrap_or(10.0).clamp(1.0, 50.0) as usize
            );
            let rels: Vec<&str> = args["relations"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|r| r.as_str())
                .collect();
            if !rels.is_empty() {
                path.push_str(&format!("&rels={}", urlencode(&rels.join(","))));
            }
            match client.get(&path).await {
                Ok(v) => Ok(render_related(&v)),
                Err(e) if is_status(&e, 404) => Ok(format!(
                    "Nothing in Gizmo matches '{name}'. Try gizmo_search for captured text."
                )),
                Err(e) => Err(e),
            }
        }
        "gizmo_save_note" => {
            let text = args["text"].as_str().unwrap_or_default();
            if text.trim().is_empty() {
                anyhow::bail!("text is empty");
            }
            let r = client
                .post(
                    "/api/note",
                    json!({"text": text, "pinned": args["pinned"].as_bool().unwrap_or(false)}),
                )
                .await?;
            Ok(format!("Saved as note #{}.", r["id"]))
        }
        other => anyhow::bail!("unknown tool {other}"),
    }
}

fn is_status(e: &anyhow::Error, code: u16) -> bool {
    e.downcast_ref::<reqwest::Error>()
        .and_then(|e| e.status())
        .is_some_and(|s| s.as_u16() == code)
}

/// An `/api/related` answer as text for an agent: a header, then one section per relation,
/// each line a related thing with its count and the evidence for it.
fn render_related(v: &Value) -> String {
    let text = |v: &Value| v.as_str().unwrap_or("").to_string();
    let named = |n: &Value| {
        let kind = text(&n["kind"]);
        // Captures and apps are described by their label alone.
        if matches!(kind.as_str(), "capture" | "app" | "") {
            text(&n["label"])
        } else {
            format!("{} ({kind})", text(&n["label"]))
        }
    };
    let mut s = format!(
        "# {} ({})\n",
        text(&v["subject"]["label"]),
        text(&v["subject"]["kind"])
    );
    let others: Vec<String> = v["alternatives"]
        .as_array()
        .into_iter()
        .flatten()
        .map(named)
        .collect();
    if !others.is_empty() {
        let _ = writeln!(s, "Also matches: {}", others.join(", "));
    }
    let mut heading = String::new();
    for r in v["related"].as_array().into_iter().flatten() {
        let h = text(&r["heading"]);
        if h != heading {
            let _ = writeln!(s, "\n## {h}");
            heading = h;
        }
        let _ = write!(
            s,
            "- {} — {}×",
            named(&r["node"]),
            r["count"].as_i64().unwrap_or(1)
        );
        if let Some(m) = r["minutes"].as_i64() {
            let _ = write!(s, " · {m} min");
        }
        let evidence: Vec<String> = r["evidence"]
            .as_array()
            .into_iter()
            .flatten()
            .map(text)
            .collect();
        let _ = write!(s, " · {}", evidence.join(" "));
        if r["derived"].as_bool().unwrap_or(false) {
            s.push_str(if r["rel"] == "calls" {
                " (name-based)"
            } else {
                " (probable)"
            });
        }
        s.push('\n');
    }
    if heading.is_empty() {
        s.push_str("\nNo relations recorded yet.\n");
    }
    s
}

fn urlencode(s: &str) -> String {
    url::form_urlencoded::byte_serialize(s.as_bytes()).collect()
}

pub async fn serve(port: u16) -> Result<()> {
    let client = Client::new(port);
    let mut lines = BufReader::new(tokio::io::stdin()).lines();
    let mut out = tokio::io::stdout();

    while let Some(line) = lines.next_line().await? {
        if line.trim().is_empty() {
            continue;
        }
        let msg: Value = match serde_json::from_str(&line) {
            Ok(v) => v,
            Err(e) => {
                let resp = json!({"jsonrpc": "2.0", "id": null, "error": {"code": -32700, "message": e.to_string()}});
                out.write_all(format!("{resp}\n").as_bytes()).await?;
                out.flush().await?;
                continue;
            }
        };
        let Some(id) = msg.get("id").cloned() else {
            continue;
        }; // notification
        let method = msg["method"].as_str().unwrap_or_default();
        let result: Result<Value, (i64, String)> = match method {
            "initialize" => Ok(json!({
                "protocolVersion": msg["params"]["protocolVersion"].as_str().unwrap_or(PROTOCOL),
                "capabilities": {"tools": {}},
                "serverInfo": {"name": "gizmo", "version": env!("CARGO_PKG_VERSION")},
                "instructions": "Gizmo records what this user works on (windows, clipboard, notes, commits) \
                                 into a local work graph. Use it to recover context the user didn't type."
            })),
            "ping" => Ok(json!({})),
            "tools/list" => Ok(json!({"tools": tools()})),
            "tools/call" => {
                let name = msg["params"]["name"].as_str().unwrap_or_default();
                let empty = json!({});
                let args = msg["params"].get("arguments").unwrap_or(&empty);
                Ok(match call(&client, name, args).await {
                    Ok(text) => json!({"content": [{"type": "text", "text": text}]}),
                    Err(e) => {
                        json!({"content": [{"type": "text", "text": format!("{e:#}")}], "isError": true})
                    }
                })
            }
            _ => Err((-32601, format!("method not found: {method}"))),
        };
        let resp = match result {
            Ok(r) => json!({"jsonrpc": "2.0", "id": id, "result": r}),
            Err((code, message)) => {
                json!({"jsonrpc": "2.0", "id": id, "error": {"code": code, "message": message}})
            }
        };
        out.write_all(format!("{resp}\n").as_bytes()).await?;
        out.flush().await?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tools_list_has_related_not_entity() {
        let tools = tools();
        let names: Vec<&str> = tools
            .as_array()
            .unwrap()
            .iter()
            .map(|t| t["name"].as_str().unwrap())
            .collect();
        assert!(names.contains(&"gizmo_related"), "{names:?}");
        assert!(!names.contains(&"gizmo_entity"), "{names:?}");
        // The relations an agent may ask for are exactly this release's vocabulary.
        let related = tools
            .as_array()
            .unwrap()
            .iter()
            .find(|t| t["name"] == "gizmo_related")
            .unwrap();
        let schema = &related["inputSchema"];
        assert_eq!(schema["required"], json!(["name"]));
        let offered: Vec<&str> = schema["properties"]["relations"]["items"]["enum"]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| v.as_str().unwrap())
            .collect();
        let all: Vec<&str> = crate::graph::Rel::ALL.iter().map(|r| r.name()).collect();
        assert_eq!(offered, all);
        for p in ["name", "relations", "cwd", "limit"] {
            assert!(schema["properties"][p].is_object(), "{p}");
        }
    }

    #[test]
    fn related_renders_sections_with_evidence() {
        let v = json!({
            "subject": {"kind": "file", "key": "ocr.rs", "label": "ocr.rs", "id": 7},
            "alternatives": [{"kind": "page", "key": "ocr.rs", "label": "ocr.rs", "id": 9}],
            "related": [
                {"rel": "part_of", "heading": "Part of", "outgoing": true, "count": 12, "last": 1,
                 "node": {"kind": "thread", "key": "3", "label": "gizmo · ocr", "id": 3},
                 "evidence": ["#412", "#388"], "derived": false},
                {"rel": "worked_on", "heading": "Worked on in", "outgoing": false, "count": 2, "last": 1,
                 "node": {"kind": "app", "key": "vs code", "label": "VS Code", "id": null},
                 "evidence": ["#401"], "derived": false, "minutes": 42},
                {"rel": "calls", "heading": "Calls", "outgoing": true, "count": 1, "last": 0,
                 "node": {"kind": "symbol", "key": "gizmo/src/ocr.rs#gate.allow", "label": "Gate.allow", "id": null},
                 "evidence": ["code index (name-based)"], "derived": true},
                {"rel": "calls", "heading": "Called by", "outgoing": false, "count": 3, "last": 0,
                 "node": {"kind": "symbol", "key": "k", "label": "OcrWorker.read", "id": null},
                 "evidence": ["code index (name-based)"], "derived": true},
                {"rel": "mentions", "heading": "Mentioned in", "outgoing": false, "count": 1, "last": 1,
                 "node": {"kind": "capture", "key": "#5", "label": "a note", "id": null},
                 "evidence": ["#5"], "derived": true}
            ]
        });
        let s = render_related(&v);
        let lines: Vec<&str> = s.lines().collect();
        assert_eq!(lines[0], "# ocr.rs (file)");
        assert!(s.contains("Also matches: ocr.rs (page)"), "{s}");
        assert!(
            s.contains("\n## Part of\n- gizmo · ocr (thread) — 12× · #412 #388\n"),
            "{s}"
        );
        assert!(
            s.contains("\n## Worked on in\n- VS Code — 2× · 42 min · #401\n"),
            "{s}"
        );
        assert!(
            s.contains(
                "\n## Calls\n- Gate.allow (symbol) — 1× · code index (name-based) (name-based)\n"
            ),
            "{s}"
        );
        assert!(
            s.contains("\n## Called by\n- OcrWorker.read (symbol) — 3× ·"),
            "{s}"
        );
        assert!(s.contains("- a note — 1× · #5 (probable)"), "{s}");
        // Nothing related: say so rather than print an empty page.
        let empty = json!({"subject": {"kind": "ticket", "key": "x-1", "label": "X-1"}, "alternatives": [], "related": []});
        assert_eq!(
            render_related(&empty),
            "# X-1 (ticket)\n\nNo relations recorded yet.\n"
        );
    }
}
