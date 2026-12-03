//! Local UI + JSON API on 127.0.0.1 only. Host-header check blocks DNS-rebinding;
//! JSON-only POSTs force a CORS preflight, which we never answer, and any other change from
//! a page on another origin is refused by its `Origin` header, so other sites can't drive it.

use axum::{
    extract::{Path, Query, Request, State},
    http::{header, Method, StatusCode},
    middleware::{self, Next},
    response::{Html, IntoResponse, Response},
    routing::{delete, get, post, put},
    Json, Router,
};
use serde::Deserialize;
use serde_json::json;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

use crate::assist::{Action, Assistant};
use crate::config::{Config, Policy};
use crate::store::{self, Store};

#[derive(Clone)]
pub struct AppState {
    pub store: Store,
    pub assistant: Arc<Assistant>,
    pub paused: Arc<AtomicBool>,
    pub port: u16,
    /// Wakes the indexer when a new repo is registered.
    pub index_kick: Arc<AtomicBool>,
    pub prompt_budget: usize,
    pub info: Arc<Info>,
    /// The config as the user saved it, policy not applied: Settings edits and saves this.
    /// What runs is `effective`: this with the policy applied.
    pub config: Arc<Mutex<Config>>,
    /// The config this process started with: restart fields apply only after a restart.
    pub started: Arc<Config>,
    /// Where the AWS sign-in keeps its files (`~/.aws`), and the sign-in in progress.
    pub sso: Arc<crate::sso::Ctx>,
}

/// How the background process quits cleanly (the tray loop sets it, so the tray icon goes away).
/// Without it, `/api/restart` ends the process directly.
pub static QUIT: OnceLock<Box<dyn Fn() + Send + Sync>> = OnceLock::new();

/// What Help shows about this install: version, where things are, what policy allows.
#[derive(Debug, serde::Serialize)]
pub struct Info {
    pub version: &'static str,
    pub commit: &'static str,
    pub config_file: String,
    pub db_file: String,
    pub log_dir: String,
    pub policy_file: String,
    pub policy: crate::config::Policy,
    pub ocr: bool,
    pub team_share: bool,
    pub retention_days: u32,
    pub demo: bool,
}

pub fn router(state: AppState) -> Router {
    Router::new()
        .route("/", get(index))
        .route("/api/status", get(status))
        .route("/api/pause", post(pause))
        .route("/api/timeline", get(timeline))
        .route("/api/top", get(top))
        .route("/api/related", get(related))
        .route("/api/graph/map", get(graph_map))
        .route("/api/search", get(search))
        .route("/api/note", post(note))
        .route("/api/ask", post(ask))
        .route("/api/act", post(act))
        .route("/api/digest", post(digest))
        .route("/api/focus", get(focus))
        .route("/api/commit", post(commit))
        .route("/api/context", post(context))
        .route("/api/context/recent", get(recent_packs))
        .route("/api/agent/event", post(agent_event))
        .route("/api/agent/stats", get(agent_stats))
        .route("/api/code/repos", get(code_repos).post(add_repo))
        .route("/api/code/repos/{id}", delete(remove_repo))
        .route("/api/code/reindex", post(reindex))
        .route("/api/resume", get(resume))
        .route("/api/brief", post(brief))
        .route("/api/enrich/{id}", post(enrich))
        .route("/api/pin/{id}", post(pin))
        .route("/api/event/{id}", get(get_event).delete(remove))
        .route("/api/event/{id}/thread", post(put_on_thread))
        .route("/api/threads", get(list_threads).post(create_thread))
        .route("/api/threads/{id}", get(thread_events).post(change_thread))
        .route("/api/threads/{id}/merge", post(merge_thread))
        .route("/api/threads/{id}/team", get(thread_team))
        .route("/api/team/handover", post(team_handover))
        .route("/api/about", get(about))
        .route("/api/autostart", post(set_autostart))
        .route("/api/notice", post(ack_notice))
        .route("/api/logs/open", post(open_logs))
        .route("/api/data/delete", post(delete_data))
        .route("/api/setup", get(setup_status))
        .route("/api/setup/install", post(setup_install))
        .route("/api/setup/remove", post(setup_remove))
        .route("/api/settings", get(get_settings).put(put_settings))
        .route("/api/llm/key", put(put_key))
        .route("/api/llm/test", post(test_model))
        .route("/api/llm/usage", get(llm_usage))
        .route("/api/llm/sso/start", post(sso_start))
        .route("/api/llm/sso/status", get(sso_status))
        .route("/api/llm/sso/accounts", get(sso_accounts))
        .route("/api/llm/sso/cancel", post(sso_cancel))
        .route("/api/llm/sso/open", post(sso_open))
        .route("/api/llm/sso/signout", post(sso_signout))
        .route("/api/restart", post(restart))
        .layer(middleware::from_fn_with_state(
            state.clone(),
            only_localhost,
        ))
        .with_state(state)
}

async fn only_localhost(State(s): State<AppState>, req: Request, next: Next) -> Response {
    let host = req
        .headers()
        .get(header::HOST)
        .and_then(|h| h.to_str().ok())
        .unwrap_or("");
    let ok = [
        format!("127.0.0.1:{}", s.port),
        format!("localhost:{}", s.port),
    ];
    if !ok.iter().any(|h| h == host) {
        return (StatusCode::FORBIDDEN, "bad host").into_response();
    }
    if !same_origin_or_none(req.method(), req.headers(), s.port) {
        return (StatusCode::FORBIDDEN, "bad origin").into_response();
    }
    next.run(req).await
}

/// A page on another site can still send a simple POST here (`mode: "no-cors"`): the browser
/// labels it with that site's `Origin`. Anything that changes something must come from Gizmo's
/// own page, or from a client that sends no `Origin` at all (hooks, MCP, the CLI). GET and HEAD
/// stay open: the restart flow probes `/api/about` on a new port from the old one.
fn same_origin_or_none(method: &Method, headers: &axum::http::HeaderMap, port: u16) -> bool {
    if method == Method::GET || method == Method::HEAD {
        return true;
    }
    let Some(origin) = headers.get(header::ORIGIN) else {
        return true;
    };
    // `Origin: null` (sandboxed frames, file pages) is someone else too.
    let origin = origin.to_str().unwrap_or("null");
    origin == format!("http://127.0.0.1:{port}") || origin == format!("http://localhost:{port}")
}

type ApiResult = Result<Json<serde_json::Value>, (StatusCode, String)>;

fn err(e: anyhow::Error) -> (StatusCode, String) {
    tracing::warn!("{e:#}");
    (StatusCode::INTERNAL_SERVER_ERROR, format!("{e:#}"))
}

async fn index() -> Html<&'static str> {
    Html(include_str!("../ui/dist/index.html"))
}

async fn status(State(s): State<AppState>) -> ApiResult {
    Ok(Json(json!({
        "model": s.assistant.llm().name(),
        "paused": s.paused.load(Ordering::Relaxed),
    })))
}

#[derive(Deserialize)]
struct PauseReq {
    paused: bool,
}
async fn pause(State(s): State<AppState>, Json(r): Json<PauseReq>) -> ApiResult {
    s.paused.store(r.paused, Ordering::Relaxed);
    Ok(Json(json!({ "paused": r.paused })))
}

#[derive(Deserialize)]
struct Window {
    hours: Option<i64>,
    limit: Option<usize>,
}
fn since(w: &Window, default_h: i64) -> i64 {
    store::now_ms() - w.hours.unwrap_or(default_h) * 3_600_000
}

async fn timeline(State(s): State<AppState>, Query(w): Query<Window>) -> ApiResult {
    let since = since(&w, 12);
    let events = s
        .store
        .recent_events(since, w.limit.unwrap_or(300))
        .map_err(err)?;
    let apps = s.store.app_time(since).map_err(err)?;
    Ok(Json(json!({ "events": events, "apps": apps })))
}

/// The most-touched things in the last `hours` (default 24).
async fn top(State(s): State<AppState>, Query(w): Query<Window>) -> ApiResult {
    let now = store::now_ms();
    let nodes = s
        .store
        .top_nodes_between(since(&w, 24), now + 1, w.limit.unwrap_or(30).min(200))
        .map_err(err)?;
    Ok(Json(json!(nodes)))
}

/// Typed relations of one subject (`graph.rs`): `?node=<id>`, `?thread=<id>`, `?commit=<sha>`
/// or `?name=<text>`, with optional `rels=<comma list>` and `limit=<rows per relation>`.
/// A subject's two-hop neighbourhood, shaped for the Graph page's transit map.
async fn graph_map(State(s): State<AppState>, Query(q): Query<crate::graph::Lookup>) -> ApiResult {
    let store = s.store.clone();
    let map = tokio::task::spawn_blocking(move || crate::graph::map(&store, &q, 60))
        .await
        .map_err(|e| err(e.into()))?
        .map_err(err)?;
    match map {
        Some(m) => Ok(Json(json!(m))),
        None => Err((StatusCode::NOT_FOUND, "nothing matches".into())),
    }
}

async fn related(State(s): State<AppState>, Query(q): Query<crate::graph::Lookup>) -> ApiResult {
    let store = s.store.clone();
    let answer = tokio::task::spawn_blocking(move || {
        let known = crate::graph::lookup(&store, &q);
        (known, q)
    })
    .await
    .map_err(|e| err(e.into()))?;
    match answer {
        (Ok(Some(a)), _) => Ok(Json(json!(a))),
        (Ok(None), q) => Err((
            StatusCode::NOT_FOUND,
            match q.name {
                Some(name) => format!("Nothing matches '{name}'"),
                None => "Nothing matches".to_string(),
            },
        )),
        (Err(e), _) => Err((StatusCode::BAD_REQUEST, format!("{e:#}"))),
    }
}

#[derive(Deserialize)]
struct SearchQ {
    q: String,
}
async fn search(State(s): State<AppState>, Query(q): Query<SearchQ>) -> ApiResult {
    let events = s.store.search(&q.q, 40).map_err(err)?;
    let nodes = s.store.find_nodes(&q.q, 20).map_err(err)?;
    Ok(Json(json!({ "events": events, "nodes": nodes })))
}

#[derive(Deserialize)]
struct NoteReq {
    text: String,
    #[serde(default)]
    pinned: bool,
}
async fn note(State(s): State<AppState>, Json(r): Json<NoteReq>) -> ApiResult {
    let id = s.assistant.note(&r.text, r.pinned).await.map_err(err)?;
    Ok(Json(json!({ "id": id })))
}

#[derive(Deserialize)]
struct AskReq {
    question: String,
}
async fn ask(State(s): State<AppState>, Json(r): Json<AskReq>) -> ApiResult {
    Ok(Json(json!(s
        .assistant
        .ask(&r.question)
        .await
        .map_err(err)?)))
}

#[derive(Deserialize)]
struct ActReq {
    action: Action,
    text: String,
}
async fn act(State(s): State<AppState>, Json(r): Json<ActReq>) -> ApiResult {
    Ok(Json(json!(s
        .assistant
        .act(r.action, &r.text)
        .await
        .map_err(err)?)))
}

async fn digest(State(s): State<AppState>) -> ApiResult {
    Ok(Json(json!(s.assistant.digest().await.map_err(err)?)))
}

// ---------------------------------------------------------------- context engine

#[derive(Deserialize)]
struct ContextReq {
    task: String,
    #[serde(default)]
    cwd: Option<String>,
    #[serde(default)]
    budget_tokens: Option<usize>,
}

async fn context(State(s): State<AppState>, Json(r): Json<ContextReq>) -> ApiResult {
    if let Some(cwd) = &r.cwd {
        register_and_kick(&s, cwd);
    }
    let store = s.store.clone();
    let pack = tokio::task::spawn_blocking(move || {
        crate::code::pack::build(
            &store,
            &crate::code::pack::Request {
                task: &r.task,
                cwd: r.cwd.as_deref(),
                budget_tokens: r.budget_tokens.unwrap_or(4000),
                session: "",
                agent: "ui",
            },
        )
    })
    .await
    .map_err(|e| err(e.into()))?
    .map_err(err)?;
    Ok(Json(json!(scrub(&s, pack))))
}

/// Code in a pack is read from disk when the pack is built, after redaction ran on everything
/// stored. Scrub the pack's text too, so a key hard-coded in a source file never reaches an agent.
fn scrub(s: &AppState, mut pack: crate::code::pack::Pack) -> crate::code::pack::Pack {
    pack.markdown = s.assistant.redactor.apply(&pack.markdown);
    pack
}

fn register_and_kick(s: &AppState, cwd: &str) {
    let before = crate::code::index::repo_for_path(&s.store, std::path::Path::new(cwd))
        .ok()
        .flatten();
    if before.is_none() {
        if let Ok(Some(_)) = crate::code::index::register(&s.store, std::path::Path::new(cwd)) {
            s.index_kick.store(true, Ordering::Relaxed);
            if let Some(root) = crate::code::index::git_root(std::path::Path::new(cwd)) {
                crate::setup::on_new_repo(&s.store, &root);
            }
        }
    }
}

/// Every hook from Claude Code, Copilot and Codex lands here.
async fn agent_event(
    State(s): State<AppState>,
    Json(ev): Json<crate::agent::HookEvent>,
) -> ApiResult {
    use crate::agent::{is_post_tool, is_prompt, is_start};
    if !ev.cwd.is_empty() {
        register_and_kick(&s, &ev.cwd);
    }
    crate::agent::record_session(&s.store, &ev).map_err(err)?;
    let agent_name = match ev.agent.as_str() {
        "claude" => "Claude Code",
        "copilot" => "Copilot",
        "codex" => "Codex",
        other => other,
    }
    .to_string();

    if is_post_tool(&ev.event) {
        let rels = crate::agent::record_edits(&s.store, &ev).map_err(err)?;
        if !rels.is_empty() {
            let title = format!("{agent_name} edited {}", rels.join(", "));
            let id = s
                .store
                .insert_event("agent", &agent_name, &title, "", 0)
                .map_err(err)?;
            let mut ents: Vec<_> = rels
                .iter()
                .map(|r| crate::extract::Entity::new("file", r.rsplit('/').next().unwrap_or(r)))
                .collect();
            ents.extend(crate::threads::branch_at(&ev.cwd));
            s.store.link_event(id, &ents, 0.5).map_err(err)?;
            crate::threads::assign(&s.store, id, true).map_err(err)?;
        }
        return Ok(Json(json!({ "context": "" })));
    }

    let (task, budget) = if is_prompt(&ev.event) {
        let p = ev.prompt.trim();
        if !crate::agent::is_user_prompt(p) {
            return Ok(Json(json!({ "context": "" })));
        }
        let redacted = s.assistant.redactor.apply(p);
        let title: String = format!(
            "Asked {agent_name}: {}",
            redacted.chars().take(90).collect::<String>()
        );
        let id = s
            .store
            .insert_event("agent", &agent_name, &title, &redacted, 0)
            .map_err(err)?;
        let mut ents = crate::extract::from_text(&redacted);
        ents.extend(crate::threads::branch_at(&ev.cwd));
        s.store.link_event(id, &ents, 0.5).map_err(err)?;
        crate::threads::assign(&s.store, id, true).map_err(err)?;
        (redacted, s.prompt_budget)
    } else if is_start(&ev.event) {
        (
            "What this engineer has been working on recently in this repo".to_string(),
            700,
        )
    } else {
        return Ok(Json(json!({ "context": "" })));
    };

    let store = s.store.clone();
    let cwd = ev.cwd.clone();
    let team = tokio::task::spawn_blocking(move || team_context(&cwd));
    let pack = tokio::task::spawn_blocking(move || {
        crate::code::pack::build(
            &store,
            &crate::code::pack::Request {
                task: &task,
                cwd: (!ev.cwd.is_empty()).then_some(ev.cwd.as_str()),
                budget_tokens: budget,
                session: &ev.session,
                agent: &ev.agent,
            },
        )
    })
    .await
    .map_err(|e| err(e.into()))?
    .map_err(err)?;
    let pack = scrub(&s, pack);
    let team = team.await.unwrap_or_default();
    let context = match (pack.items.is_empty(), team.is_empty()) {
        (true, _) => team,
        (false, true) => pack.markdown,
        (false, false) => format!(
            "{}

{team}",
            pack.markdown
        ),
    };
    Ok(Json(json!({ "context": context, "pack_id": pack.id })))
}

/// Teammates' handovers for the branch checked out at `cwd`; empty on any failure.
fn team_context(cwd: &str) -> String {
    let Some(root) = crate::code::index::git_root(std::path::Path::new(cwd)) else {
        return String::new();
    };
    let Some(branch) = crate::threads::git_branch(&root) else {
        return String::new();
    };
    if crate::threads::branch_entities("repo", &branch).is_empty() {
        return String::new(); // default branch: no thread
    }
    let team = crate::team::read_team(&root, &branch, &crate::team::author(&root));
    crate::team::render(&team, 1_800)
}

async fn agent_stats(State(s): State<AppState>, Query(w): Query<Window>) -> ApiResult {
    let since = store::now_ms() - w.hours.unwrap_or(24 * 7) * 3_600_000;
    Ok(Json(json!(
        crate::agent::stats(&s.store, since).map_err(err)?
    )))
}

async fn recent_packs(State(s): State<AppState>) -> ApiResult {
    let rows = s
        .store
        .with_conn(|c| {
            let mut st = c.prepare(
                "SELECT p.id, p.ts, p.agent, p.task, p.tokens, p.files, COALESCE(r.name, '') FROM context_packs p
                 LEFT JOIN repos r ON r.id = p.repo_id ORDER BY p.ts DESC LIMIT 20",
            )?;
            let rows = st.query_map([], |r| {
                let files: String = r.get(5)?;
                Ok(json!({
                    "id": r.get::<_, i64>(0)?, "ts": r.get::<_, i64>(1)?, "agent": r.get::<_, String>(2)?,
                    "task": r.get::<_, String>(3)?, "tokens": r.get::<_, i64>(4)?,
                    "files": serde_json::from_str::<serde_json::Value>(&files).unwrap_or(json!([])),
                    "repo": r.get::<_, String>(6)?
                }))
            })?;
            Ok(rows.collect::<Result<Vec<_>, _>>()?)
        })
        .map_err(err)?;
    Ok(Json(json!(rows)))
}

async fn code_repos(State(s): State<AppState>) -> ApiResult {
    Ok(Json(json!(
        crate::code::index::repos(&s.store).map_err(err)?
    )))
}

#[derive(Deserialize)]
struct AddRepo {
    path: String,
}

async fn add_repo(State(s): State<AppState>, Json(r): Json<AddRepo>) -> ApiResult {
    let id =
        crate::code::index::register(&s.store, std::path::Path::new(r.path.trim())).map_err(err)?;
    if id.is_none() {
        return Err((
            StatusCode::BAD_REQUEST,
            "That path isn't inside a git repository.".into(),
        ));
    }
    s.index_kick.store(true, Ordering::Relaxed);
    if let Some(root) = crate::code::index::git_root(std::path::Path::new(r.path.trim())) {
        crate::setup::on_new_repo(&s.store, &root);
    }
    Ok(Json(json!({ "id": id })))
}

async fn remove_repo(State(s): State<AppState>, Path(id): Path<i64>) -> ApiResult {
    crate::code::index::remove_repo(&s.store, id).map_err(err)?;
    Ok(Json(json!({ "ok": true })))
}

async fn reindex(State(s): State<AppState>) -> ApiResult {
    s.index_kick.store(true, Ordering::Relaxed);
    Ok(Json(json!({ "ok": true })))
}

async fn commit(State(s): State<AppState>, Json(c): Json<crate::assist::CommitIn>) -> ApiResult {
    Ok(Json(json!({ "id": s.assistant.commit(&c).map_err(err)? })))
}

async fn focus(State(s): State<AppState>, Query(w): Query<Window>) -> ApiResult {
    let since = match w.hours {
        Some(h) => store::now_ms() - h * 3_600_000,
        None => store::start_of_today_ms(),
    };
    Ok(Json(json!(s
        .assistant
        .focus_stats(since, i64::MAX)
        .map_err(err)?)))
}

async fn resume(State(s): State<AppState>) -> ApiResult {
    Ok(Json(json!(s.assistant.resume().map_err(err)?)))
}

async fn brief(State(s): State<AppState>) -> ApiResult {
    Ok(Json(json!(s.assistant.brief().await.map_err(err)?)))
}

async fn enrich(State(s): State<AppState>, Path(id): Path<i64>) -> ApiResult {
    let ents = s.assistant.enrich(id).await.map_err(err)?;
    Ok(Json(json!({ "entities": ents })))
}

#[derive(Deserialize)]
struct PinReq {
    pinned: bool,
}
async fn pin(State(s): State<AppState>, Path(id): Path<i64>, Json(r): Json<PinReq>) -> ApiResult {
    s.store.set_pinned(id, r.pinned).map_err(err)?;
    Ok(Json(json!({ "ok": true })))
}

#[derive(Deserialize)]
struct ThreadsQuery {
    #[serde(default)]
    status: String,
}
async fn list_threads(State(s): State<AppState>, Query(q): Query<ThreadsQuery>) -> ApiResult {
    let today = store::start_of_today_ms();
    Ok(Json(json!(crate::threads::list(
        &s.store, &q.status, today, 60
    )
    .map_err(err)?)))
}

#[derive(Deserialize)]
struct NewThread {
    name: String,
}
async fn create_thread(State(s): State<AppState>, Json(t): Json<NewThread>) -> ApiResult {
    Ok(Json(
        json!({ "id": crate::threads::create(&s.store, &t.name).map_err(err)? }),
    ))
}

async fn thread_events(State(s): State<AppState>, Path(id): Path<i64>) -> ApiResult {
    Ok(Json(
        json!({ "events": s.store.thread_events(id, 200).map_err(err)? }),
    ))
}

#[derive(Deserialize)]
struct ThreadChange {
    name: Option<String>,
    status: Option<String>,
    workstream: Option<String>,
}
async fn change_thread(
    State(s): State<AppState>,
    Path(id): Path<i64>,
    Json(c): Json<ThreadChange>,
) -> ApiResult {
    if let Some(name) = c.name {
        crate::threads::rename(&s.store, id, &name).map_err(err)?;
    }
    if let Some(status) = c.status {
        crate::threads::set_status(&s.store, id, &status).map_err(err)?;
    }
    if let Some(w) = c.workstream {
        crate::threads::set_workstream(&s.store, id, &w).map_err(err)?;
    }
    Ok(Json(json!({ "ok": true })))
}

#[derive(Deserialize)]
struct MergeReq {
    into: i64,
}
async fn merge_thread(
    State(s): State<AppState>,
    Path(id): Path<i64>,
    Json(m): Json<MergeReq>,
) -> ApiResult {
    crate::threads::merge(&s.store, id, m.into).map_err(err)?;
    Ok(Json(json!({ "ok": true })))
}

const NOTICE_KEY: &str = "notice.ack";

async fn about(State(s): State<AppState>) -> ApiResult {
    let store = s.store.clone();
    let (autostart, ack) = tokio::task::spawn_blocking(move || {
        (
            crate::autostart::is_on(),
            store.setting(NOTICE_KEY).ok().flatten().is_some(),
        )
    })
    .await
    .map_err(|e| err(e.into()))?;
    // Policy-limited values as they are now (after any save), not as they were at startup.
    let mut info = json!(*s.info);
    let eff = effective(&s);
    info["ocr"] = json!(eff.capture.ocr);
    info["team_share"] = json!(eff.team.share);
    info["retention_days"] = json!(eff.capture.retention_days);
    Ok(Json(json!({
        "info": info,
        "autostart": autostart,
        "notice_ack": ack,
        "model": s.assistant.llm().name(),
    })))
}

#[derive(Deserialize)]
struct OnOff {
    on: bool,
}
async fn set_autostart(Json(o): Json<OnOff>) -> ApiResult {
    tokio::task::spawn_blocking(move || crate::autostart::set(o.on))
        .await
        .map_err(|e| err(e.into()))?
        .map_err(err)?;
    Ok(Json(json!({ "ok": true })))
}

async fn ack_notice(State(s): State<AppState>) -> ApiResult {
    s.store
        .set_setting(NOTICE_KEY, &store::now_ms().to_string())
        .map_err(err)?;
    Ok(Json(json!({ "ok": true })))
}

/// Opens the log folder in Explorer, so a user can attach the log to a bug report.
async fn open_logs(State(s): State<AppState>) -> ApiResult {
    let dir = s.info.log_dir.clone();
    std::fs::create_dir_all(&dir).map_err(|e| err(e.into()))?;
    #[cfg(windows)]
    std::process::Command::new("explorer")
        .arg(&dir)
        .spawn()
        .map_err(|e| err(e.into()))?;
    Ok(Json(json!({ "dir": dir })))
}

#[derive(Deserialize)]
struct DeleteReq {
    confirm: String,
}
/// "Delete my data". The caller must send confirm = "delete".
async fn delete_data(State(s): State<AppState>, Json(d): Json<DeleteReq>) -> ApiResult {
    if d.confirm.trim().to_lowercase() != "delete" {
        return Err((StatusCode::BAD_REQUEST, "Type delete to confirm.".into()));
    }
    let store = s.store.clone();
    tokio::task::spawn_blocking(move || store.delete_all_captures())
        .await
        .map_err(|e| err(e.into()))?
        .map_err(err)?;
    tracing::info!("all captures deleted at the user's request");
    Ok(Json(json!({ "ok": true })))
}

async fn setup_status(State(s): State<AppState>) -> ApiResult {
    let store = s.store.clone();
    let st = tokio::task::spawn_blocking(move || crate::setup::status(&store))
        .await
        .map_err(|e| err(e.into()))?
        .map_err(err)?;
    Ok(Json(json!(st)))
}
async fn setup_install(State(s): State<AppState>) -> ApiResult {
    let store = s.store.clone();
    let st = tokio::task::spawn_blocking(move || crate::setup::install_all(&store))
        .await
        .map_err(|e| err(e.into()))?
        .map_err(err)?;
    Ok(Json(json!(st)))
}
async fn setup_remove(State(s): State<AppState>) -> ApiResult {
    let store = s.store.clone();
    let st = tokio::task::spawn_blocking(move || crate::setup::remove_all(&store))
        .await
        .map_err(|e| err(e.into()))?
        .map_err(err)?;
    Ok(Json(json!(st)))
}

#[derive(Deserialize)]
struct HandoverReq {
    repo: String,
    branch: String,
    author: String,
}
/// What the pre-push hook publishes for this branch (null when there's nothing to share).
async fn team_handover(State(s): State<AppState>, Json(r): Json<HandoverReq>) -> ApiResult {
    // Saved settings (validated against the policy), so turning sharing off applies at once.
    if !effective(&s).team.share {
        return Ok(Json(serde_json::Value::Null)); // sharing is off ([team] share, or the admin's policy)
    }
    let h = crate::team::build(&s.store, &r.repo, &r.branch, &r.author).map_err(err)?;
    Ok(Json(json!(h)))
}

/// Teammates' handovers for a thread's branches, from refs already fetched.
async fn thread_team(State(s): State<AppState>, Path(id): Path<i64>) -> ApiResult {
    let store = s.store.clone();
    let team =
        tokio::task::spawn_blocking(move || -> anyhow::Result<Vec<crate::team::Handover>> {
            let anchors: Vec<String> = store.with_conn(|c| {
                let mut st = c.prepare(
                    "SELECT n.label FROM thread_members tm JOIN nodes n ON n.id = tm.node_id
                 WHERE tm.thread_id = ?1 AND tm.anchor = 1 AND n.kind = 'branch'",
                )?;
                let rows = st
                    .query_map([id], |r| r.get(0))?
                    .collect::<Result<_, _>>()?;
                Ok(rows)
            })?;
            let repos = crate::code::index::repos(&store)?;
            let mut out = Vec::new();
            for a in anchors {
                let Some((repo, branch)) = a.split_once('@') else {
                    continue;
                };
                if let Some(r) = repos.iter().find(|r| r.name.eq_ignore_ascii_case(repo)) {
                    let root = std::path::Path::new(&r.root);
                    out.extend(crate::team::read_team(
                        root,
                        branch,
                        &crate::team::author(root),
                    ));
                }
            }
            Ok(out)
        })
        .await
        .map_err(|e| err(e.into()))?
        .map_err(err)?;
    Ok(Json(json!({ "team": team })))
}

#[derive(Deserialize)]
struct PutOnThread {
    thread_id: i64,
}
async fn put_on_thread(
    State(s): State<AppState>,
    Path(id): Path<i64>,
    Json(p): Json<PutOnThread>,
) -> ApiResult {
    crate::threads::assign_manual(&s.store, id, p.thread_id).map_err(err)?;
    Ok(Json(json!({ "ok": true })))
}

async fn get_event(State(s): State<AppState>, Path(id): Path<i64>) -> ApiResult {
    Ok(Json(json!(s.store.get_event(id).map_err(err)?)))
}

async fn remove(State(s): State<AppState>, Path(id): Path<i64>) -> ApiResult {
    s.store.delete_event(id).map_err(err)?;
    Ok(Json(json!({ "ok": true })))
}

// ---------------------------------------------------------------- settings

/// Fields that take effect only after Gizmo restarts. `llm`, `ui` and `team` apply at once.
const RESTART_FIELDS: [&str; 5] = ["port", "hotkeys.*", "capture.*", "privacy.*", "code.*"];

fn current(s: &AppState) -> Config {
    s.config.lock().unwrap_or_else(|e| e.into_inner()).clone()
}

/// The saved config with the administrator's policy applied: what Gizmo actually does.
fn effective(s: &AppState) -> Config {
    let mut c = current(s);
    c.apply(&s.info.policy);
    c
}

/// Whether `cfg` differs from what this process started with in a field that needs a restart.
fn restart_needed(started: &Config, cfg: &Config) -> bool {
    let parts = |c: &Config| json!([c.port, c.hotkeys, c.capture, c.privacy, c.code]);
    parts(started) != parts(cfg)
}

/// Fields the administrator's policy constrains; Settings shows them as set by the administrator.
fn locked(policy: &Policy) -> Vec<&'static str> {
    let mut l = vec![];
    if !policy.allow_ocr {
        l.push("capture.ocr");
    }
    if policy.max_retention_days > 0 {
        l.push("capture.retention_days");
    }
    if !policy.allow_team_share {
        l.push("team.share");
    }
    l
}

/// Which Claude API key Gizmo would use, for display: never the key itself.
fn key_state(stored: Option<String>, configured: &str, env: Option<String>) -> serde_json::Value {
    let found = [
        ("settings", stored),
        ("config", Some(configured.to_string())),
        ("environment", env),
    ]
    .into_iter()
    .find_map(|(src, k)| {
        k.map(|k| k.trim().to_string())
            .filter(|k| !k.is_empty())
            .map(|k| (src, k))
    });
    match found {
        Some((src, k)) => json!({ "set": true, "mask": crate::secret::mask(&k), "source": src }),
        None => json!({ "set": false, "mask": "", "source": "" }),
    }
}

fn current_key_state(cfg: &Config) -> serde_json::Value {
    key_state(
        crate::secret::get(crate::secret::ANTHROPIC_KEY),
        &cfg.llm.anthropic.api_key,
        crate::llm::env_var("ANTHROPIC_API_KEY"),
    )
}

/// What `GET /api/settings` returns. The legacy key in config.toml is blanked.
fn settings_json(
    cfg: &Config,
    policy: &Policy,
    key: serde_json::Value,
    restart_needed: bool,
) -> serde_json::Value {
    let mut shown = cfg.clone();
    shown.llm.anthropic.api_key = String::new();
    let mut eff = shown.clone();
    eff.apply(policy);
    json!({
        "config": shown,
        "effective": eff,
        "locked": locked(policy),
        "policy": policy,
        "restart": RESTART_FIELDS,
        "restart_needed": restart_needed,
        "key": key,
        "providers": crate::config::providers(),
    })
}

async fn get_settings(State(s): State<AppState>) -> ApiResult {
    let cfg = current(&s);
    let key = {
        let cfg = cfg.clone();
        tokio::task::spawn_blocking(move || current_key_state(&cfg))
            .await
            .map_err(|e| err(e.into()))?
    };
    let restart = restart_needed(&s.started, &effective(&s));
    Ok(Json(settings_json(&cfg, &s.info.policy, key, restart)))
}

/// `new` over `base`, object by object: fields the body leaves out keep their current value.
fn merge_json(base: &mut serde_json::Value, new: serde_json::Value) {
    match (base, new) {
        (serde_json::Value::Object(b), serde_json::Value::Object(n)) => {
            for (k, v) in n {
                match b.get_mut(&k) {
                    Some(slot) => merge_json(slot, v),
                    None => {
                        b.insert(k, v);
                    }
                }
            }
        }
        (b, n) => *b = n,
    }
}

fn field_error(field: &str, message: impl Into<String>) -> Response {
    (
        StatusCode::BAD_REQUEST,
        Json(crate::config::FieldError {
            field: field.into(),
            message: message.into(),
        }),
    )
        .into_response()
}

/// The config a `PUT /api/settings` body asks for, on top of `cur`. Any API key in the body is
/// ignored: the legacy value in config.toml stays, and keys go through `PUT /api/llm/key`.
fn requested_config(
    cur: &Config,
    body: serde_json::Value,
) -> Result<Config, crate::config::FieldError> {
    let mut merged = json!(cur);
    merge_json(&mut merged, body);
    let mut cfg: Config =
        serde_json::from_value(merged).map_err(|e| crate::config::FieldError {
            field: "config".into(),
            message: format!("Can't read these settings: {e}"),
        })?;
    cfg.llm.anthropic.api_key = cur.llm.anthropic.api_key.clone();
    Ok(cfg)
}

/// Builds the model for `cfg` and puts it in the assistant's slot. A model that can't start
/// (say, Anthropic without a key) leaves Gizmo capture-only; the error says why.
async fn switch_model(s: &AppState, cfg: &crate::config::LlmConfig) -> Option<String> {
    match crate::llm::build(cfg).await {
        Ok(l) => {
            tracing::info!("model: {}", l.name());
            let pricing = crate::llm::usage::Pricing::from_config(cfg);
            s.assistant.set_llm(crate::llm::usage::Metered::wrap(
                l,
                s.store.clone(),
                pricing,
            ));
            None
        }
        Err(e) => {
            tracing::warn!("model provider unavailable ({e:#}); running capture-only");
            s.assistant.set_llm(Arc::new(crate::llm::NoLlm));
            Some(format!("{e:#}"))
        }
    }
}

/// With Bedrock and an AWS access portal URL, the model uses the profile Gizmo keeps in
/// `~/.aws/config` for its own sign-in; the profile it replaces is remembered. When a save
/// clears the URL, that profile comes back. Returns whether Gizmo's profile is in use.
fn use_sso_profile(new: &mut Config, cur: &Config) -> bool {
    let has_url = |c: &Config| !c.llm.bedrock.sso_start_url.trim().is_empty();
    let on = new.llm.provider == "bedrock" && has_url(new);
    let cleared = !has_url(new) && has_url(cur);
    let b = &mut new.llm.bedrock;
    if on && b.aws_profile != crate::sso::NAME {
        b.previous_aws_profile = std::mem::replace(&mut b.aws_profile, crate::sso::NAME.into());
    } else if cleared {
        if b.aws_profile == crate::sso::NAME {
            b.aws_profile = std::mem::take(&mut b.previous_aws_profile);
        }
        // Nothing to give back once the URL is gone.
        b.previous_aws_profile.clear();
    }
    // Gizmo's own profile is never the one to go back to.
    if b.previous_aws_profile == crate::sso::NAME {
        b.previous_aws_profile.clear();
    }
    on
}

/// One save at a time, so the file and the in-memory config can't disagree.
static SAVING: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

#[derive(Deserialize)]
struct SettingsReq {
    config: serde_json::Value,
}
async fn put_settings(State(s): State<AppState>, Json(r): Json<SettingsReq>) -> Response {
    let _one = SAVING.lock().await;
    let cur = current(&s);
    let mut new = match requested_config(&cur, r.config) {
        Ok(c) => c,
        Err(e) => return (StatusCode::BAD_REQUEST, Json(e)).into_response(),
    };
    let sso_profile = use_sso_profile(&mut new, &cur);
    if let Err(e) = new.validate_change(&cur, &s.info.policy) {
        return (StatusCode::BAD_REQUEST, Json(e)).into_response();
    }
    let path = std::path::PathBuf::from(&s.info.config_file);
    let to_save = new.clone();
    match tokio::task::spawn_blocking(move || to_save.save_to(&path)).await {
        Ok(Ok(())) => {}
        Ok(Err(e)) => return err(e).into_response(),
        Err(e) => return err(e.into()).into_response(),
    }
    let llm_changed = json!(cur.llm) != json!(new.llm);
    *s.config.lock().unwrap_or_else(|e| e.into_inner()) = new.clone();
    // `~/.aws/config` is touched only when the model settings change, and only once config.toml
    // has them: a save of anything else never depends on that file. If it can't be written,
    // the settings stay saved and the reply says why the model may not sign in.
    let mut model_error = None;
    if llm_changed && sso_profile {
        let (b, ctx) = (new.llm.bedrock.clone(), s.sso.clone());
        let written = tokio::task::spawn_blocking(move || {
            crate::sso::write_profile(
                &ctx.config_file,
                &b.sso_start_url,
                &b.sso_region,
                &b.sso_account_id,
                &b.sso_role_name,
                &b.region,
            )
        })
        .await
        .map_err(anyhow::Error::from)
        .and_then(|r| r);
        if let Err(e) = written {
            tracing::warn!("couldn't write the sign-in profile: {e:#}");
            model_error = Some(format!(
                "Saved, but Gizmo couldn't write its sign-in profile to {}: {e:#}",
                s.sso.config_file.display()
            ));
        }
    }
    if llm_changed {
        let switched = switch_model(&s, &new.llm).await;
        model_error = model_error.or(switched);
    }
    let mut out = json!({
        "restart_needed": restart_needed(&s.started, &effective(&s)),
        "model": s.assistant.llm().name(),
    });
    if let Some(e) = model_error {
        out["model_error"] = json!(e);
    }
    Json(out).into_response()
}

#[derive(Deserialize)]
struct KeyReq {
    key: String,
}
/// Saves the Claude API key to Credential Manager (an empty key removes it).
async fn put_key(State(s): State<AppState>, Json(r): Json<KeyReq>) -> Response {
    // Same lock as saving settings, so a provider switch can't race this rebuild.
    let _one = SAVING.lock().await;
    let key = r.key.trim().to_string();
    if key.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return field_error("key", "A key has no spaces in it; paste just the key.");
    }
    let stored = tokio::task::spawn_blocking(move || {
        if key.is_empty() {
            crate::secret::delete(crate::secret::ANTHROPIC_KEY)
        } else {
            crate::secret::set(crate::secret::ANTHROPIC_KEY, &key)
        }
    })
    .await;
    match stored {
        Ok(Ok(())) => {}
        Ok(Err(e)) => return err(e).into_response(),
        Err(e) => return err(e.into()).into_response(),
    }
    let cfg = current(&s);
    if cfg.llm.provider == "anthropic" {
        switch_model(&s, &cfg.llm).await;
    }
    let key = tokio::task::spawn_blocking(move || current_key_state(&cfg)).await;
    match key {
        Ok(k) => Json(k).into_response(),
        Err(e) => err(e.into()).into_response(),
    }
}

/// Model calls, tokens and estimated cost: today, the last 7 and 30 days, all time.
async fn llm_usage(State(s): State<AppState>) -> ApiResult {
    let store = s.store.clone();
    let sum = tokio::task::spawn_blocking(move || {
        crate::llm::usage::summary(&store, crate::store::now_ms())
    })
    .await
    .map_err(|e| err(e.into()))?
    .map_err(err)?;
    Ok(Json(json!(sum)))
}

/// "Test connection": one tiny call to the current model, only when the user clicks.
async fn test_model(State(s): State<AppState>) -> ApiResult {
    let cfg = current(&s);
    if cfg.llm.provider == "bedrock" && cfg.llm.bedrock.chat_model_unset() {
        // Nothing to call: say what's missing rather than sending a request.
        return Ok(Json(json!({
            "ok": false,
            "model": "bedrock",
            "ms": 0,
            "error": crate::config::NO_INFERENCE_PROFILE,
        })));
    }
    let llm = s.assistant.llm();
    let started = std::time::Instant::now();
    let r = tokio::time::timeout(crate::llm::CALL_TIMEOUT, llm.chat("Reply with OK.", "OK?")).await;
    let ms = started.elapsed().as_millis() as u64;
    let mut out = json!({ "ok": false, "model": llm.name(), "ms": ms });
    match r {
        Ok(Ok(_)) => out["ok"] = json!(true),
        Ok(Err(e)) => out["error"] = json!(format!("{e:#}")),
        Err(_) => out["error"] = json!("The model didn't answer in time."),
    }
    Ok(Json(out))
}

// ---------------------------------------------------------------- AWS sign-in

#[derive(Deserialize, Default)]
#[serde(default)]
struct SsoStartReq {
    /// What the Settings form shows, saved or not; empty means the saved value.
    start_url: String,
    sso_region: String,
}
/// Starts an AWS sign-in and opens the approval page in the default browser. The page polls
/// `/api/llm/sso/status` until it is no longer "pending".
async fn sso_start(State(s): State<AppState>, Json(r): Json<SsoStartReq>) -> Response {
    let saved = current(&s).llm.bedrock;
    let or_saved = |asked: String, saved: &str| {
        if asked.trim().is_empty() {
            saved.to_string()
        } else {
            asked
        }
    };
    let start_url = or_saved(r.start_url, &saved.sso_start_url);
    let region = or_saved(r.sso_region, &saved.sso_region);
    if start_url.trim().is_empty() {
        return field_error(
            "llm.bedrock.sso_start_url",
            "Enter your AWS access portal URL first.",
        );
    }
    if region.trim().is_empty() {
        return field_error(
            "llm.bedrock.sso_region",
            "Enter the region of your AWS access portal, like us-east-1.",
        );
    }
    match crate::sso::start(&s.sso, &start_url, &region).await {
        Ok(pending) => {
            let url = pending.verify_url.clone();
            let opened = tokio::task::spawn_blocking(move || webbrowser::open(&url).is_ok())
                .await
                .unwrap_or(false);
            let mut out = json!(pending);
            out["opened"] = json!(opened);
            Json(out).into_response()
        }
        Err(e) => field_error("llm.bedrock.sso_start_url", format!("{e:#}")),
    }
}

async fn sso_status(State(s): State<AppState>) -> ApiResult {
    Ok(Json(json!(crate::sso::status(&s.sso).await)))
}

/// The accounts and roles the signed-in user can pick from. Not signed in, or a session that
/// has run out, is a 401 with a sentence to show.
async fn sso_accounts(State(s): State<AppState>) -> ApiResult {
    match crate::sso::accounts(&s.sso).await {
        Ok(accounts) => Ok(Json(json!({ "accounts": accounts }))),
        Err(e) => {
            let message = format!("{e:#}");
            let code = if [crate::sso::EXPIRED, crate::sso::SIGNED_OUT].contains(&message.as_str())
            {
                StatusCode::UNAUTHORIZED
            } else {
                StatusCode::BAD_GATEWAY
            };
            Err((code, message))
        }
    }
}

/// Opens the waiting sign-in's approval page in the default browser again. Only that page: the
/// URL comes from AWS's answer, never from the request.
async fn sso_open(State(s): State<AppState>) -> ApiResult {
    let status = crate::sso::status(&s.sso).await;
    let url = match (status.state, status.verify_url) {
        ("pending", Some(url)) => url,
        _ => return Err((StatusCode::CONFLICT, "No sign-in is waiting.".into())),
    };
    let opened = tokio::task::spawn_blocking(move || webbrowser::open(&url).is_ok())
        .await
        .unwrap_or(false);
    Ok(Json(json!({ "opened": opened })))
}

async fn sso_cancel(State(s): State<AppState>) -> ApiResult {
    crate::sso::cancel(&s.sso);
    Ok(Json(json!(crate::sso::status(&s.sso).await)))
}

/// Forgets the AWS sign-in: deletes the cached token and stops a sign-in that is waiting.
async fn sso_signout(State(s): State<AppState>) -> ApiResult {
    crate::sso::sign_out(&s.sso).await.map_err(err)?;
    // A Bedrock client holds the role credentials it fetched; a new one starts without them.
    let _one = SAVING.lock().await;
    let cfg = current(&s);
    if cfg.llm.provider == "bedrock" {
        switch_model(&s, &cfg.llm).await;
    }
    Ok(Json(json!(crate::sso::status(&s.sso).await)))
}

/// Starts a new Gizmo that waits for this one to exit, then quits this one.
async fn restart(State(s): State<AppState>) -> ApiResult {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let exe = std::env::current_exe().map_err(|e| err(e.into()))?;
    std::process::Command::new(exe)
        .args(crate::restart_args(&args, std::process::id()))
        .spawn()
        .map_err(|e| err(e.into()))?;
    tracing::info!("restarting at the user's request");
    tokio::spawn(async {
        // Let this response reach the page first.
        tokio::time::sleep(std::time::Duration::from_millis(300)).await;
        if let Some(quit) = QUIT.get() {
            quit();
            // The tray loop normally ends the process; if it doesn't, stop here.
            tokio::time::sleep(std::time::Duration::from_secs(5)).await;
        }
        std::process::exit(0);
    });
    let port = current(&s).port;
    Ok(Json(
        json!({ "ok": true, "url": format!("http://127.0.0.1:{port}") }),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_gizmo_pages_or_no_origin_may_change_things() {
        let with = |origin: Option<&str>| {
            let mut h = axum::http::HeaderMap::new();
            if let Some(o) = origin {
                h.insert(header::ORIGIN, o.parse().unwrap());
            }
            h
        };
        let post = Method::POST;
        assert!(!same_origin_or_none(
            &post,
            &with(Some("https://evil.example")),
            7878
        ));
        assert!(!same_origin_or_none(&post, &with(Some("null")), 7878));
        // Gizmo on another port is another origin: the restart flow only GETs there.
        assert!(!same_origin_or_none(
            &post,
            &with(Some("http://127.0.0.1:7879")),
            7878
        ));
        assert!(!same_origin_or_none(
            &Method::PUT,
            &with(Some("http://evil.example")),
            7878
        ));
        assert!(same_origin_or_none(
            &post,
            &with(Some("http://127.0.0.1:7878")),
            7878
        ));
        assert!(same_origin_or_none(
            &post,
            &with(Some("http://localhost:7878")),
            7878
        ));
        assert!(same_origin_or_none(&post, &with(None), 7878));
        assert!(same_origin_or_none(
            &Method::GET,
            &with(Some("https://evil.example")),
            7878
        ));
        assert!(same_origin_or_none(
            &Method::HEAD,
            &with(Some("null")),
            7878
        ));
    }

    #[tokio::test]
    async fn packs_never_carry_a_secret_from_source() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("svc");
        let src = root.join("src");
        std::fs::create_dir_all(&src).unwrap();
        // Built at runtime so no scanner mistakes the test for a leaked key.
        let key = ["sk-ant-api03-", "AbCdEf0123456789_AbCdEf0123456789-xyz"].concat();
        std::fs::write(
            src.join("Billing.java"),
            format!(
                "class Billing {{
  void charge() {{
    String k = \"{key}\";
  }}
}}
"
            ),
        )
        .unwrap();
        for args in [
            &["init", "-q"][..],
            &["add", "-A"],
            &["commit", "-qm", "init"],
        ] {
            crate::team::git_in(
                &root,
                &[&["-c", "user.name=t", "-c", "user.email=t@t"][..], args].concat(),
                None,
            )
            .unwrap();
        }
        let c = Config::default();
        let s = state_in(tmp.path(), Policy::default(), c.clone(), c);
        crate::code::index::register(&s.store, &src)
            .unwrap()
            .unwrap();
        let repo = crate::code::index::repos(&s.store).unwrap().remove(0);
        crate::code::index::index_repo(&s.store, &repo).unwrap();

        let Json(v) = context(
            State(s),
            Json(ContextReq {
                task: "Billing.charge is broken".into(),
                cwd: Some(root.to_string_lossy().to_string()),
                budget_tokens: Some(2000),
            }),
        )
        .await
        .unwrap();
        let md = v["markdown"].as_str().unwrap();
        assert!(
            md.contains("Billing"),
            "the method is in the pack:
{md}"
        );
        assert!(
            !md.contains(&key),
            "the key is not:
{md}"
        );
        assert!(md.contains("[REDACTED]"));
    }

    /// The guard as the router runs it, over a real socket.
    #[tokio::test]
    async fn router_refuses_a_foreign_origin_post() {
        let tmp = tempfile::tempdir().unwrap();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let c = Config::default();
        let mut s = state_in(tmp.path(), Policy::default(), c.clone(), c);
        s.port = port;
        let paused = s.paused.clone();
        tokio::spawn(async move { axum::serve(listener, router(s)).await });
        let base = format!("http://127.0.0.1:{port}");
        let http = reqwest::Client::new();
        let pause = |origin: Option<String>| {
            let mut r = http
                .post(format!("{base}/api/pause"))
                .json(&json!({ "paused": true }));
            if let Some(o) = origin {
                r = r.header("Origin", o);
            }
            r.send()
        };
        let r = pause(Some("https://evil.example".into())).await.unwrap();
        assert_eq!(r.status(), StatusCode::FORBIDDEN);
        assert!(
            !paused.load(Ordering::Relaxed),
            "a refused request changes nothing"
        );
        let r = pause(Some(base.clone())).await.unwrap();
        assert_eq!(r.status(), StatusCode::OK);
        assert!(paused.load(Ordering::Relaxed));
        let r = pause(None).await.unwrap();
        assert_eq!(r.status(), StatusCode::OK);
        let r = http
            .get(format!("{base}/api/status"))
            .header("Origin", "https://evil.example")
            .send()
            .await
            .unwrap();
        assert_eq!(r.status(), StatusCode::OK);
    }

    #[test]
    fn settings_get_never_contains_key() {
        let mut cfg = Config::default();
        // The default redaction patterns mention the word "secret"; none here, so any
        // "secret" in the response could only be the key.
        cfg.privacy.redact_patterns.clear();
        cfg.llm.anthropic.api_key = "sk-ant-secret".into();
        let key = key_state(None, &cfg.llm.anthropic.api_key, None);
        let out = settings_json(&cfg, &Policy::default(), key, false).to_string();
        assert!(!out.contains("secret"), "{out}");
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&out).unwrap()["key"]["set"],
            json!(true)
        );
    }

    #[test]
    fn key_state_prefers_settings_then_config_then_environment() {
        let k = key_state(
            Some("sk-ant-api03-abcdefgh1111".into()),
            "sk-ant-api03-zzzzzzzz2222",
            None,
        );
        assert_eq!(k["source"], "settings");
        assert_eq!(k["mask"], "sk-ant-…1111");
        let k = key_state(None, " ", Some("sk-ant-api03-abcdefgh3333".into()));
        assert_eq!(k["source"], "environment");
        let k = key_state(None, "", None);
        assert_eq!(
            (k["set"].clone(), k["mask"].clone()),
            (json!(false), json!(""))
        );
    }

    #[test]
    fn put_body_cannot_set_or_erase_the_key() {
        let mut cur = Config::default();
        cur.llm.anthropic.api_key = "sk-ant-legacy".into();
        let body =
            json!({ "llm": { "provider": "anthropic", "anthropic": { "api_key": "sk-ant-new" } } });
        let c = requested_config(&cur, body).unwrap();
        assert_eq!(c.llm.provider, "anthropic");
        assert_eq!(c.llm.anthropic.api_key, "sk-ant-legacy");
        // A partial body keeps every field it leaves out.
        assert_eq!(c.port, cur.port);
        assert_eq!(c.privacy.redact_patterns, cur.privacy.redact_patterns);
        let blank =
            requested_config(&cur, json!({ "llm": { "anthropic": { "api_key": "" } } })).unwrap();
        assert_eq!(blank.llm.anthropic.api_key, "sk-ant-legacy");
        assert_eq!(
            requested_config(&cur, json!({ "port": "x" }))
                .unwrap_err()
                .field,
            "config"
        );
    }

    #[test]
    fn restart_needed_only_for_restart_fields() {
        let started = Config::default();
        let mut c = started.clone();
        c.llm.provider = "local".into();
        c.ui.text_scale = 120;
        c.team.share = false;
        assert!(!restart_needed(&started, &c));
        c.capture.poll_ms += 1;
        assert!(restart_needed(&started, &c));
        let mut c = started.clone();
        c.port = 7999;
        assert!(restart_needed(&started, &c));
    }

    /// An app over `dir`: config.toml and the database in it, and `dir` as the AWS home.
    fn state_in(dir: &std::path::Path, policy: Policy, saved: Config, started: Config) -> AppState {
        let store = Store::open(&dir.join("gizmo.db")).unwrap();
        AppState {
            store: store.clone(),
            assistant: Arc::new(Assistant::new(
                store,
                Arc::new(crate::llm::NoLlm),
                Arc::new(crate::extract::Redactor::new(&[])),
            )),
            paused: Arc::new(AtomicBool::new(false)),
            port: 7878,
            index_kick: Arc::new(AtomicBool::new(false)),
            prompt_budget: 1800,
            info: Arc::new(Info {
                version: "test",
                commit: "test",
                config_file: dir.join("config.toml").display().to_string(),
                db_file: String::new(),
                log_dir: String::new(),
                policy_file: String::new(),
                ocr: policy.allow_ocr,
                team_share: policy.allow_team_share,
                retention_days: policy.max_retention_days,
                policy,
                demo: false,
            }),
            config: Arc::new(Mutex::new(saved)),
            started: Arc::new(started),
            sso: Arc::new(crate::sso::Ctx::at(dir)),
        }
    }

    /// Saving Bedrock settings rebuilds the model, and building it loads the AWS config chain.
    /// This gives that chain `home` as its home folder, so the real `~/.aws` is never read.
    async fn put_with_aws_home(
        s: &AppState,
        home: &std::path::Path,
        config: serde_json::Value,
    ) -> Response {
        let home = home.to_str().unwrap().to_string();
        let env = aws_types::os_shim_internal::Env::from_slice(&[
            ("HOME", &home),
            ("USERPROFILE", &home),
        ]);
        let hook: crate::llm::LoaderHook = Arc::new(move |loader| loader.env(env.clone()));
        let body = serde_json::from_value(json!({ "config": config })).unwrap();
        crate::llm::TEST_LOADER
            .scope(hook, put_settings(State(s.clone()), Json(body)))
            .await
    }

    #[tokio::test]
    async fn saving_bedrock_with_a_start_url_writes_the_gizmo_profile() {
        let tmp = tempfile::tempdir().unwrap();
        let mut saved = Config::default();
        saved.llm.provider = "none".into();
        saved.llm.bedrock.aws_profile = "work".into();
        let s = state_in(tmp.path(), Policy::default(), saved.clone(), saved);
        let aws_config = tmp.path().join(".aws").join("config");

        // A start URL while another provider is chosen: saved, but ~/.aws is left alone.
        let url = "https://example.awsapps.com/start";
        // A start URL needs the access portal's region: 400 with the field, nothing saved.
        let no_region = json!({ "llm": { "bedrock": { "sso_start_url": url } } });
        let r = put_with_aws_home(&s, tmp.path(), no_region).await;
        assert_eq!(r.status(), StatusCode::BAD_REQUEST);
        let body = axum::body::to_bytes(r.into_body(), 4096).await.unwrap();
        let e: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(e["field"], "llm.bedrock.sso_region");
        assert_eq!(current(&s).llm.bedrock.sso_start_url, "");

        let bedrock = json!({
            "region": "us-west-2",
            "chat_model": "arn:aws:bedrock:us-west-2:111111111111:application-inference-profile/test",
            "sso_region": "eu-west-1",
            "sso_start_url": url,
            "sso_account_id": "111111111111",
            "sso_role_name": "Developer",
        });
        let r = put_with_aws_home(&s, tmp.path(), json!({ "llm": { "bedrock": bedrock } })).await;
        assert_eq!(r.status(), StatusCode::OK);
        assert_eq!(current(&s).llm.bedrock.aws_profile, "work");
        assert!(!aws_config.exists());

        // Choosing Bedrock: Gizmo's profile is written and becomes the one in use.
        let r =
            put_with_aws_home(&s, tmp.path(), json!({ "llm": { "provider": "bedrock" } })).await;
        assert_eq!(r.status(), StatusCode::OK);
        let back = Config::load_or_create(&tmp.path().join("config.toml")).unwrap();
        assert_eq!(back.llm.bedrock.aws_profile, "gizmo");
        assert_eq!(back.llm.bedrock.sso_start_url, url);
        assert_eq!(current(&s).llm.bedrock.aws_profile, "gizmo");
        let written = std::fs::read_to_string(&aws_config).unwrap();
        assert_eq!(
            written,
            "[sso-session gizmo]\nsso_start_url = https://example.awsapps.com/start\nsso_region = eu-west-1\nsso_registration_scopes = sso:account:access\n\n[profile gizmo]\nsso_session = gizmo\nsso_account_id = 111111111111\nsso_role_name = Developer\nregion = us-west-2\n"
        );
        assert!(s.assistant.llm().name().starts_with("bedrock:"));

        // A value that can't be a line of ~/.aws/config: 400 with the field, nothing written.
        let bad = json!({ "llm": { "bedrock": { "sso_role_name": "Dev\nregion = x" } } });
        let r = put_with_aws_home(&s, tmp.path(), bad).await;
        assert_eq!(r.status(), StatusCode::BAD_REQUEST);
        assert_eq!(std::fs::read_to_string(&aws_config).unwrap(), written);
        assert_eq!(current(&s).llm.bedrock.sso_role_name, "Developer");

        // The profile Gizmo's replaced is remembered, and a later save doesn't forget it.
        assert_eq!(current(&s).llm.bedrock.previous_aws_profile, "work");
        let r = put_with_aws_home(&s, tmp.path(), json!({ "llm": { "max_tokens": 4001 } })).await;
        assert_eq!(r.status(), StatusCode::OK);
        assert_eq!(current(&s).llm.bedrock.aws_profile, "gizmo");
        assert_eq!(current(&s).llm.bedrock.previous_aws_profile, "work");

        // Clearing the start URL gives the earlier profile back, in memory and in the file.
        // The sections in ~/.aws/config stay: they hold no secret and the AWS CLI can use them.
        let clear = json!({ "llm": { "bedrock": { "sso_start_url": "" } } });
        let r = put_with_aws_home(&s, tmp.path(), clear).await;
        assert_eq!(r.status(), StatusCode::OK);
        let back = Config::load_or_create(&tmp.path().join("config.toml")).unwrap();
        assert_eq!(back.llm.bedrock.aws_profile, "work");
        assert_eq!(back.llm.bedrock.previous_aws_profile, "");
        assert_eq!(current(&s).llm.bedrock.aws_profile, "work");
        assert_eq!(std::fs::read_to_string(&aws_config).unwrap(), written);
    }

    #[tokio::test]
    async fn an_unwritable_aws_config_never_blocks_a_save() {
        let tmp = tempfile::tempdir().unwrap();
        let mut saved = Config::default();
        saved.llm.provider = "bedrock".into();
        saved.llm.bedrock.region = "us-west-2".into();
        saved.llm.bedrock.chat_model =
            "arn:aws:bedrock:us-west-2:111111111111:application-inference-profile/test".into();
        saved.llm.bedrock.sso_start_url = "https://example.awsapps.com/start".into();
        saved.llm.bedrock.sso_region = "eu-west-1".into();
        saved.llm.bedrock.aws_profile = crate::sso::NAME.into();
        let s = state_in(tmp.path(), Policy::default(), saved.clone(), saved);
        // A folder where the file should be: it can be neither read nor written.
        let aws_config = tmp.path().join(".aws").join("config");
        std::fs::create_dir_all(&aws_config).unwrap();
        let toml = tmp.path().join("config.toml");

        let r = put_with_aws_home(&s, tmp.path(), json!({ "ui": { "text_scale": 120 } })).await;
        assert_eq!(r.status(), StatusCode::OK);
        let body = axum::body::to_bytes(r.into_body(), 4096).await.unwrap();
        let out: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert!(out.get("model_error").is_none(), "{out}");
        assert_eq!(Config::load_or_create(&toml).unwrap().ui.text_scale, 120);

        // A model change is saved too; the reply says the profile couldn't be written.
        let r = put_with_aws_home(&s, tmp.path(), json!({ "llm": { "max_tokens": 4001 } })).await;
        assert_eq!(r.status(), StatusCode::OK);
        let body = axum::body::to_bytes(r.into_body(), 4096).await.unwrap();
        let out: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert!(
            out["model_error"]
                .as_str()
                .unwrap()
                .contains("sign-in profile"),
            "{out}"
        );
        assert_eq!(Config::load_or_create(&toml).unwrap().llm.max_tokens, 4001);
        assert_eq!(current(&s).llm.max_tokens, 4001);
    }

    #[tokio::test]
    async fn sso_routes_report_signed_out_without_a_token() {
        let tmp = tempfile::tempdir().unwrap();
        let c = Config::default();
        let s = state_in(tmp.path(), Policy::default(), c.clone(), c);
        let Json(status) = sso_status(State(s.clone())).await.unwrap();
        assert_eq!(status, json!({ "state": "signed_out", "renews": false }));
        let (code, message) = sso_accounts(State(s.clone())).await.unwrap_err();
        assert_eq!(code, StatusCode::UNAUTHORIZED);
        assert_eq!(message, crate::sso::SIGNED_OUT);
        // No start URL saved or given: a field error, before anything is sent anywhere.
        let r = sso_start(State(s.clone()), Json(SsoStartReq::default())).await;
        assert_eq!(r.status(), StatusCode::BAD_REQUEST);
        let Json(status) = sso_cancel(State(s.clone())).await.unwrap();
        assert_eq!(status["state"], "signed_out");
        // Nothing waiting: nothing to open (and nothing from the request is ever opened).
        let (code, _) = sso_open(State(s.clone())).await.unwrap_err();
        assert_eq!(code, StatusCode::CONFLICT);

        // A saved start URL without a region names the region field.
        s.config.lock().unwrap().llm.bedrock.sso_start_url =
            "https://example.awsapps.com/start".into();
        let r = sso_start(State(s.clone()), Json(SsoStartReq::default())).await;
        assert_eq!(r.status(), StatusCode::BAD_REQUEST);
        let body = axum::body::to_bytes(r.into_body(), 4096).await.unwrap();
        let e: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(e["field"], "llm.bedrock.sso_region");

        // Signed in, then signed out through the route: the cached token is deleted.
        let cache = crate::sso::cache_path(tmp.path());
        let token = crate::sso::Token {
            access_token: "unit-test-access-token".into(),
            expires_at: "2099-01-01T00:00:00Z".into(),
            ..Default::default()
        };
        crate::sso::write_token(&cache, &token).unwrap();
        let Json(status) = sso_status(State(s.clone())).await.unwrap();
        assert_eq!(status["state"], "signed_in");
        let Json(status) = sso_signout(State(s.clone())).await.unwrap();
        assert_eq!(status, json!({ "state": "signed_out", "renews": false }));
        assert!(!cache.exists());
    }

    #[test]
    fn the_gizmo_profile_is_never_remembered_and_clearing_the_url_forgets_the_old_one() {
        let url = "https://example.awsapps.com/start";
        let mut cur = Config::default();
        cur.llm.provider = "bedrock".into();
        cur.llm.bedrock.sso_start_url = url.into();
        cur.llm.bedrock.aws_profile = "gizmo".into();
        // A file that already says "gizmo" as the earlier profile: dropped on the next save.
        cur.llm.bedrock.previous_aws_profile = "gizmo".into();
        let mut new = cur.clone();
        assert!(use_sso_profile(&mut new, &cur));
        assert_eq!(new.llm.bedrock.aws_profile, "gizmo");
        assert_eq!(new.llm.bedrock.previous_aws_profile, "");

        // The URL cleared while another profile is in use: that profile stays, and the
        // remembered one is forgotten.
        let mut cur = Config::default();
        cur.llm.provider = "none".into();
        cur.llm.bedrock.sso_start_url = url.into();
        cur.llm.bedrock.aws_profile = "mine".into();
        cur.llm.bedrock.previous_aws_profile = "work".into();
        let mut new = cur.clone();
        new.llm.bedrock.sso_start_url = String::new();
        assert!(!use_sso_profile(&mut new, &cur));
        assert_eq!(new.llm.bedrock.aws_profile, "mine");
        assert_eq!(new.llm.bedrock.previous_aws_profile, "");

        // The URL cleared while Gizmo's profile is in use: the earlier one comes back.
        let mut cur = Config::default();
        cur.llm.provider = "bedrock".into();
        cur.llm.bedrock.sso_start_url = url.into();
        cur.llm.bedrock.aws_profile = "gizmo".into();
        cur.llm.bedrock.previous_aws_profile = "work".into();
        let mut new = cur.clone();
        new.llm.bedrock.sso_start_url = "  ".into();
        assert!(!use_sso_profile(&mut new, &cur));
        assert_eq!(new.llm.bedrock.aws_profile, "work");
        assert_eq!(new.llm.bedrock.previous_aws_profile, "");
    }

    #[tokio::test]
    async fn testing_bedrock_without_an_inference_profile_says_so_without_calling() {
        let tmp = tempfile::tempdir().unwrap();
        let mut c = Config::default();
        c.llm.provider = "bedrock".into();
        assert!(c.llm.bedrock.chat_model_unset());
        let s = state_in(tmp.path(), Policy::default(), c.clone(), c);
        let Json(r) = test_model(State(s.clone())).await.unwrap();
        assert_eq!(r["ok"], false);
        assert_eq!(r["error"], crate::config::NO_INFERENCE_PROFILE);
        // The placeholder older versions wrote counts as not set.
        s.config.lock().unwrap().llm.bedrock.chat_model =
            "arn:aws:bedrock:us-east-1:123456789012:application-inference-profile/REPLACE_ME"
                .into();
        let Json(r) = test_model(State(s)).await.unwrap();
        assert_eq!(r["error"], crate::config::NO_INFERENCE_PROFILE);
    }

    #[tokio::test]
    async fn signing_out_rebuilds_the_bedrock_model() {
        let tmp = tempfile::tempdir().unwrap();
        let mut c = Config::default();
        c.llm.provider = "bedrock".into();
        c.llm.bedrock.region = "us-east-1".into();
        c.llm.bedrock.chat_model = "anthropic.test-model".into();
        let s = state_in(tmp.path(), Policy::default(), c.clone(), c);
        assert_eq!(s.assistant.llm().name(), "none");
        let home = tmp.path().to_str().unwrap().to_string();
        let env = aws_types::os_shim_internal::Env::from_slice(&[
            ("HOME", &home),
            ("USERPROFILE", &home),
        ]);
        let hook: crate::llm::LoaderHook = Arc::new(move |loader| loader.env(env.clone()));
        let Json(status) = crate::llm::TEST_LOADER
            .scope(hook, sso_signout(State(s.clone())))
            .await
            .unwrap();
        assert_eq!(status["state"], "signed_out");
        // A fresh client took the old one's place (it had no cached role credentials).
        assert!(s.assistant.llm().name().starts_with("bedrock:"));
    }

    #[tokio::test]
    async fn saving_keeps_policy_limited_preferences_in_the_file() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("config.toml");
        std::fs::write(&path, "[capture]\nocr = true\nretention_days = 0\n").unwrap();
        let saved = Config::load_or_create(&path).unwrap();
        let policy = Policy {
            allow_ocr: false,
            allow_team_share: true,
            max_retention_days: 30,
        };
        let mut started = saved.clone();
        started.apply(&policy);
        let s = state_in(tmp.path(), policy, saved, started);
        let body = json!({ "config": { "ui": { "text_scale": 120 } } });
        let r = put_settings(
            State(s.clone()),
            Json(serde_json::from_value(body).unwrap()),
        )
        .await;
        assert_eq!(r.status(), StatusCode::OK);
        let back = Config::load_or_create(&path).unwrap();
        assert!(back.capture.ocr, "the user's preference stays in the file");
        assert_eq!(back.capture.retention_days, 0);
        assert_eq!(back.ui.text_scale, 120);
        let eff = effective(&s);
        assert!(!eff.capture.ocr, "the policy still wins when running");
        assert_eq!(eff.capture.retention_days, 30);

        // Raising a limited field is still refused, and nothing is written.
        let before = std::fs::read_to_string(&path).unwrap();
        let body = json!({ "config": { "capture": { "retention_days": 60 } } });
        let r = put_settings(
            State(s.clone()),
            Json(serde_json::from_value(body).unwrap()),
        )
        .await;
        assert_eq!(r.status(), StatusCode::BAD_REQUEST);
        assert_eq!(std::fs::read_to_string(&path).unwrap(), before);
    }

    #[test]
    fn locked_follows_policy() {
        assert!(locked(&Policy::default()).is_empty());
        let strict = Policy {
            allow_ocr: false,
            allow_team_share: false,
            max_retention_days: 30,
        };
        assert_eq!(
            locked(&strict),
            ["capture.ocr", "capture.retention_days", "team.share"]
        );
    }
}
