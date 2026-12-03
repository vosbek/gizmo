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
            "name": "gizmo_entity",
            "description": "Everything connected to one thing in the user's knowledge graph (a repo, file, ticket, PR, error, \
                            person or topic): neighbors by strength and recent mentions.",
            "inputSchema": {"type": "object", "required": ["name"], "properties": {
                "name": {"type": "string", "description": "e.g. 'claims-api', 'DEVXP-123', 'ClaimService.java'"}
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
                .get(&format!("/api/graph?hours={hours}&limit=30"))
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
            for n in g["nodes"]
                .as_array()
                .into_iter()
                .flatten()
                .filter(|n| n["kind"] != "app")
                .take(20)
            {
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
        "gizmo_entity" => {
            let name = args["name"].as_str().unwrap_or_default();
            let r = client
                .get(&format!("/api/search?q={}", urlencode(name)))
                .await?;
            let Some(node) = r["nodes"].as_array().and_then(|a| a.first()).cloned() else {
                return Ok(format!("No graph node matches '{name}'. Try gizmo_search."));
            };
            let c = client.get(&format!("/api/node/{}", node["id"])).await?;
            let mut s = format!(
                "# {} ({})\n\n## Connected to\n",
                node["label"].as_str().unwrap_or(""),
                node["kind"].as_str().unwrap_or("")
            );
            for n in c["neighbors"].as_array().into_iter().flatten() {
                let _ = writeln!(
                    s,
                    "- {}: {}",
                    n["kind"].as_str().unwrap_or(""),
                    n["label"].as_str().unwrap_or("")
                );
            }
            let _ = writeln!(s, "\n## Recent mentions");
            for e in c["events"].as_array().into_iter().flatten() {
                let _ = writeln!(
                    s,
                    "- [#{}] {} — {}",
                    e["id"],
                    e["kind"].as_str().unwrap_or(""),
                    e["title"].as_str().unwrap_or("")
                );
            }
            Ok(s)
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
                                 into a local knowledge graph. Use it to recover context the user didn't type."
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
