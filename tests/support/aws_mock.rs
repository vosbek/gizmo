//! A local stand-in for the AWS endpoints Gizmo's Bedrock sign-in uses, for machines with no AWS
//! access: SSO OIDC (device code and refresh), the SSO portal (accounts, roles, role
//! credentials) and Bedrock runtime `Converse`. It speaks the REST shapes the AWS SDKs call.
//!
//! Shared by `sso::tests` (through `#[path]`) and `examples/aws_mock.rs` (manual runs).
//! Everything it hands out is made up; nothing here is a real credential.
#![allow(dead_code)]

use axum::{
    extract::{Path, Query, State},
    http::{HeaderMap, StatusCode, Uri},
    response::{Html, IntoResponse, Response},
    routing::{get, post},
    Json, Router,
};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// What `Converse` answers, whatever it is asked.
pub const REPLY: &str = "Hello from the mock Bedrock.";
pub const USER_CODE: &str = "MOCK-CODE";
/// The access key id of the role credentials; a signed request carries it in `Authorization`.
pub const ACCESS_KEY_ID: &str = "ASIAMOCKMOCKMOCKMOCK";
/// Lifetimes, like the real services': a one-hour access token, short-lived role credentials.
pub const TOKEN_SECS: i64 = 3600;
pub const CREDENTIALS_SECS: i64 = 900;
const DEVICE_GRANT: &str = "urn:ietf:params:oauth:grant-type:device_code";

/// One `Converse` call the mock received.
#[derive(Debug, Clone)]
pub struct Converse {
    /// The model id, decoded from the path.
    pub model_id: String,
    /// The path as it arrived, still URL-encoded.
    pub raw_path: String,
    /// The `Authorization` header was a SigV4 signature.
    pub sigv4: bool,
    /// The request was signed with the role credentials this mock handed out.
    pub mock_credentials: bool,
}

#[derive(Default)]
struct Inner {
    /// `RegisterClient` request bodies.
    registrations: Mutex<Vec<Value>>,
    /// `CreateToken` polls per device code.
    polls: Mutex<HashMap<String, u32>>,
    /// Access tokens handed out, with when each expires (seconds since the epoch, mock clock).
    tokens: Mutex<HashMap<String, i64>>,
    serial: AtomicU32,
    refreshes: AtomicU32,
    credential_calls: AtomicU32,
    fail_refresh: AtomicBool,
    /// Seconds the mock's clock runs ahead of the real one.
    clock_offset: AtomicI64,
    converse: Mutex<Vec<Converse>>,
}

/// A running mock. Dropping it does not stop the server; it ends with the runtime (or process).
#[derive(Clone)]
pub struct AwsMock {
    pub addr: std::net::SocketAddr,
    inner: Arc<Inner>,
    server: tokio::task::AbortHandle,
}

impl AwsMock {
    /// Starts the mock on 127.0.0.1; `port` 0 picks a free one.
    pub async fn start(port: u16) -> std::io::Result<Self> {
        let listener = tokio::net::TcpListener::bind(("127.0.0.1", port)).await?;
        let addr = listener.local_addr()?;
        let inner = Arc::new(Inner::default());
        let app = router(inner.clone());
        let server = tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        })
        .abort_handle();
        Ok(Self {
            addr,
            inner,
            server,
        })
    }

    /// Stops listening, as if AWS could not be reached; returns once the port refuses
    /// connections. `AwsMock::start(port)` on the same port brings a fresh one back.
    pub async fn stop(&self) {
        self.server.abort();
        for _ in 0..100 {
            if tokio::net::TcpStream::connect(self.addr).await.is_err() {
                return;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    }

    /// The base URL: use it as the endpoint of all three services.
    pub fn url(&self) -> String {
        format!("http://{}", self.addr)
    }

    /// The SSO start URL to sign in with (any URL works; this one shows a page).
    pub fn start_url(&self) -> String {
        format!("{}/start", self.url())
    }

    /// From now on, the `refresh_token` grant fails with `invalid_grant` (or works again).
    pub fn set_refresh_fails(&self, fails: bool) {
        self.inner.fail_refresh.store(fails, Ordering::SeqCst);
    }

    /// Moves the mock's clock forward: tokens and credentials it gave out age by this much.
    pub fn advance_clock(&self, by: Duration) {
        self.inner
            .clock_offset
            .fetch_add(by.as_secs() as i64, Ordering::SeqCst);
    }

    /// The mock's idea of now. Give the SDK the same clock so both agree on what has expired.
    pub fn now(&self) -> SystemTime {
        self.inner.now()
    }

    /// How many times the `refresh_token` grant succeeded.
    pub fn refreshes(&self) -> u32 {
        self.inner.refreshes.load(Ordering::SeqCst)
    }

    /// How many times role credentials were handed out.
    pub fn credential_calls(&self) -> u32 {
        self.inner.credential_calls.load(Ordering::SeqCst)
    }

    pub fn registrations(&self) -> Vec<Value> {
        self.inner.registrations.lock().unwrap().clone()
    }

    pub fn converse_calls(&self) -> Vec<Converse> {
        self.inner.converse.lock().unwrap().clone()
    }
}

impl Inner {
    fn now(&self) -> SystemTime {
        let ahead = self.clock_offset.load(Ordering::SeqCst).max(0) as u64;
        SystemTime::now() + Duration::from_secs(ahead)
    }

    fn now_secs(&self) -> i64 {
        self.now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs() as i64)
            .unwrap_or(0)
    }

    fn issue(&self, kind: &str) -> String {
        let n = self.serial.fetch_add(1, Ordering::SeqCst) + 1;
        let token = format!("mock-access-{kind}-{n}");
        self.tokens
            .lock()
            .unwrap()
            .insert(token.clone(), self.now_secs() + TOKEN_SECS);
        token
    }

    /// Whether the portal request carries an access token this mock issued and that is still good.
    fn authorized(&self, headers: &HeaderMap) -> bool {
        let Some(token) = headers
            .get("x-amz-sso_bearer_token")
            .and_then(|v| v.to_str().ok())
        else {
            return false;
        };
        self.tokens
            .lock()
            .unwrap()
            .get(token)
            .is_some_and(|expires| *expires > self.now_secs())
    }
}

fn router(inner: Arc<Inner>) -> Router {
    Router::new()
        .route("/start", get(page))
        .route("/device", get(page))
        .route("/client/register", post(register))
        .route("/device_authorization", post(device_authorization))
        .route("/token", post(token))
        .route("/assignment/accounts", get(accounts))
        .route("/assignment/roles", get(roles))
        .route("/federation/credentials", get(credentials))
        .route("/model/{id}/converse", post(converse))
        .route("/mock/refresh-fails/{on}", get(control_refresh))
        .route("/mock/advance/{secs}", get(control_advance))
        .with_state(inner)
}

/// An error the way AWS REST-JSON services send one: the SDKs read the type from the header.
fn aws_error(status: StatusCode, kind: &str, oauth: &str, message: &str) -> Response {
    (
        status,
        [("x-amzn-ErrorType", kind.to_string())],
        Json(json!({
            "__type": kind,
            "error": oauth,
            "error_description": message,
            "message": message,
        })),
    )
        .into_response()
}

fn unauthorized() -> Response {
    aws_error(
        StatusCode::UNAUTHORIZED,
        "UnauthorizedException",
        "unauthorized",
        "Session token not found or invalid",
    )
}

async fn page() -> Html<&'static str> {
    Html("<!doctype html><title>Mock AWS sign-in</title><p>Mock AWS access portal: this sign-in is approved. You can close this tab.</p>")
}

/// For manual runs (open in a browser or curl): `/mock/refresh-fails/true` makes renewing the
/// session fail from now on, `/mock/refresh-fails/false` lets it work again.
async fn control_refresh(State(m): State<Arc<Inner>>, Path(on): Path<bool>) -> String {
    m.fail_refresh.store(on, Ordering::SeqCst);
    format!("refresh_token grant fails: {on}\n")
}

/// For manual runs: `/mock/advance/7200` ages every token and credential handed out by two
/// hours on the mock's side. (Gizmo's own clock doesn't move: to see a renewal, also set
/// `expiresAt` in the cached token file to a past time.)
async fn control_advance(State(m): State<Arc<Inner>>, Path(secs): Path<u32>) -> String {
    m.clock_offset.fetch_add(secs as i64, Ordering::SeqCst);
    format!(
        "mock clock is {} s ahead\n",
        m.clock_offset.load(Ordering::SeqCst)
    )
}

async fn register(State(m): State<Arc<Inner>>, Json(body): Json<Value>) -> Json<Value> {
    m.registrations.lock().unwrap().push(body);
    let now = m.now_secs();
    Json(json!({
        "clientId": "mock-client-id",
        "clientSecret": "mock-client-secret",
        "clientIdIssuedAt": now,
        "clientSecretExpiresAt": now + 90 * 24 * 3600,
    }))
}

async fn device_authorization(
    State(m): State<Arc<Inner>>,
    headers: HeaderMap,
    Json(body): Json<Value>,
) -> Response {
    if body["clientId"] != "mock-client-id" || body["clientSecret"] != "mock-client-secret" {
        return aws_error(
            StatusCode::BAD_REQUEST,
            "InvalidClientException",
            "invalid_client",
            "Unknown client",
        );
    }
    let host = headers
        .get("host")
        .and_then(|h| h.to_str().ok())
        .unwrap_or("127.0.0.1");
    let n = m.serial.fetch_add(1, Ordering::SeqCst) + 1;
    Json(json!({
        "deviceCode": format!("mock-device-code-{n}"),
        "userCode": USER_CODE,
        "verificationUri": format!("http://{host}/device"),
        "verificationUriComplete": format!("http://{host}/device?user_code={USER_CODE}"),
        "expiresIn": 600,
        "interval": 1,
    }))
    .into_response()
}

async fn token(State(m): State<Arc<Inner>>, Json(body): Json<Value>) -> Response {
    let grant = body["grantType"].as_str().unwrap_or("");
    if grant == DEVICE_GRANT {
        let code = body["deviceCode"].as_str().unwrap_or("").to_string();
        if !code.starts_with("mock-device-code-") {
            return aws_error(
                StatusCode::BAD_REQUEST,
                "InvalidGrantException",
                "invalid_grant",
                "Unknown device code",
            );
        }
        let polls = {
            let mut all = m.polls.lock().unwrap();
            let n = all.entry(code).or_insert(0);
            *n += 1;
            *n
        };
        // The first poll is "the user hasn't approved yet"; the second succeeds.
        if polls < 2 {
            return aws_error(
                StatusCode::BAD_REQUEST,
                "AuthorizationPendingException",
                "authorization_pending",
                "The user has not approved the request yet",
            );
        }
        let n = m.serial.load(Ordering::SeqCst);
        return Json(json!({
            "accessToken": m.issue("device"),
            "tokenType": "Bearer",
            "expiresIn": TOKEN_SECS,
            "refreshToken": format!("mock-refresh-{n}"),
        }))
        .into_response();
    }
    if grant == "refresh_token" {
        let known = body["refreshToken"]
            .as_str()
            .is_some_and(|t| t.starts_with("mock-refresh-"));
        if m.fail_refresh.load(Ordering::SeqCst) || !known {
            return aws_error(
                StatusCode::BAD_REQUEST,
                "InvalidGrantException",
                "invalid_grant",
                "The refresh token is expired or revoked",
            );
        }
        let n = m.refreshes.fetch_add(1, Ordering::SeqCst) + 1;
        return Json(json!({
            "accessToken": m.issue("refreshed"),
            "tokenType": "Bearer",
            "expiresIn": TOKEN_SECS,
            "refreshToken": format!("mock-refresh-again-{n}"),
        }))
        .into_response();
    }
    aws_error(
        StatusCode::BAD_REQUEST,
        "UnsupportedGrantTypeException",
        "unsupported_grant_type",
        "Unsupported grant type",
    )
}

const ACCOUNTS: [(&str, &str, &[&str]); 2] = [
    ("111111111111", "Mock Sandbox", &["Developer", "ReadOnly"]),
    ("222222222222", "Mock Production", &["BedrockUser"]),
];

/// One account per page, so callers have to follow `nextToken`.
async fn accounts(
    State(m): State<Arc<Inner>>,
    headers: HeaderMap,
    Query(q): Query<HashMap<String, String>>,
) -> Response {
    if !m.authorized(&headers) {
        return unauthorized();
    }
    let at: usize = q
        .get("next_token")
        .and_then(|t| t.parse().ok())
        .unwrap_or(0)
        .min(ACCOUNTS.len() - 1);
    let (id, name, _) = ACCOUNTS[at];
    let next = (at + 1 < ACCOUNTS.len()).then(|| (at + 1).to_string());
    Json(json!({
        "accountList": [{
            "accountId": id,
            "accountName": name,
            "emailAddress": format!("{id}@example.com"),
        }],
        "nextToken": next,
    }))
    .into_response()
}

async fn roles(
    State(m): State<Arc<Inner>>,
    headers: HeaderMap,
    Query(q): Query<HashMap<String, String>>,
) -> Response {
    if !m.authorized(&headers) {
        return unauthorized();
    }
    let account = q.get("account_id").map(String::as_str).unwrap_or("");
    let roles: Vec<Value> = ACCOUNTS
        .iter()
        .filter(|(id, ..)| *id == account)
        .flat_map(|(id, _, roles)| {
            roles
                .iter()
                .map(move |r| json!({ "roleName": r, "accountId": id }))
        })
        .collect();
    Json(json!({ "roleList": roles })).into_response()
}

async fn credentials(State(m): State<Arc<Inner>>, headers: HeaderMap) -> Response {
    if !m.authorized(&headers) {
        return unauthorized();
    }
    let n = m.credential_calls.fetch_add(1, Ordering::SeqCst) + 1;
    Json(json!({
        "roleCredentials": {
            "accessKeyId": ACCESS_KEY_ID,
            "secretAccessKey": format!("mock-secret-access-key-{n}"),
            "sessionToken": format!("mock-session-token-{n}"),
            "expiration": (m.now_secs() + CREDENTIALS_SECS) * 1000,
        }
    }))
    .into_response()
}

async fn converse(
    State(m): State<Arc<Inner>>,
    Path(id): Path<String>,
    uri: Uri,
    headers: HeaderMap,
) -> Response {
    let auth = headers
        .get("authorization")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    let call = Converse {
        model_id: id,
        raw_path: uri.path().to_string(),
        sigv4: auth.starts_with("AWS4-HMAC-SHA256 "),
        mock_credentials: auth.contains(&format!("Credential={ACCESS_KEY_ID}/"))
            && headers.contains_key("x-amz-security-token"),
    };
    let signed = call.sigv4;
    m.converse.lock().unwrap().push(call);
    if !signed {
        return aws_error(
            StatusCode::FORBIDDEN,
            "AccessDeniedException",
            "access_denied",
            "Missing Authentication Token",
        );
    }
    Json(json!({
        "output": { "message": { "role": "assistant", "content": [{ "text": REPLY }] } },
        "stopReason": "end_turn",
        "usage": { "inputTokens": 3, "outputTokens": 6, "totalTokens": 9 },
        "metrics": { "latencyMs": 1 },
    }))
    .into_response()
}
