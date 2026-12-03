//! Local UI + JSON API on 127.0.0.1 only. Host-header check blocks DNS-rebinding;
//! JSON-only POSTs force a CORS preflight, which we never answer, so other sites can't drive it.

use axum::{
    extract::{Path, Query, Request, State},
    http::{header, StatusCode},
    middleware::{self, Next},
    response::{Html, IntoResponse, Response},
    routing::{delete, get, post},
    Json, Router,
};
use serde::Deserialize;
use serde_json::json;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use crate::assist::{Action, Assistant};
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
}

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
    next.run(req).await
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
    Ok(Json(json!(pack)))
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
    Ok(Json(json!({
        "info": *s.info,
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
    if !s.info.team_share {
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
