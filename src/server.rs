//! Local UI + JSON API on 127.0.0.1 only. Host-header check blocks DNS-rebinding;
//! JSON-only POSTs force a CORS preflight, which we never answer, so other sites can't drive it.

use axum::{
    extract::{Path, Query, Request, State},
    http::{header, StatusCode},
    middleware::{self, Next},
    response::{Html, IntoResponse, Response},
    routing::{get, post},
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
}

pub fn router(state: AppState) -> Router {
    Router::new()
        .route("/", get(index))
        .route("/api/status", get(status))
        .route("/api/pause", post(pause))
        .route("/api/timeline", get(timeline))
        .route("/api/graph", get(graph))
        .route("/api/node/{id}", get(node))
        .route("/api/search", get(search))
        .route("/api/note", post(note))
        .route("/api/ask", post(ask))
        .route("/api/act", post(act))
        .route("/api/digest", post(digest))
        .route("/api/focus", get(focus))
        .route("/api/commit", post(commit))
        .route("/api/resume", get(resume))
        .route("/api/brief", post(brief))
        .route("/api/enrich/{id}", post(enrich))
        .route("/api/pin/{id}", post(pin))
        .route("/api/event/{id}", get(get_event).delete(remove))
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
        "model": s.assistant.llm.name(),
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

async fn graph(State(s): State<AppState>, Query(w): Query<Window>) -> ApiResult {
    let g = s
        .store
        .graph(since(&w, 24), w.limit.unwrap_or(80))
        .map_err(err)?;
    Ok(Json(json!(g)))
}

async fn node(State(s): State<AppState>, Path(id): Path<i64>) -> ApiResult {
    let (neighbors, events) = s.store.node_context(id, 25).map_err(err)?;
    Ok(Json(json!({ "neighbors": neighbors, "events": events })))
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

async fn get_event(State(s): State<AppState>, Path(id): Path<i64>) -> ApiResult {
    Ok(Json(json!(s.store.get_event(id).map_err(err)?)))
}

async fn remove(State(s): State<AppState>, Path(id): Path<i64>) -> ApiResult {
    s.store.delete_event(id).map_err(err)?;
    Ok(Json(json!({ "ok": true })))
}
