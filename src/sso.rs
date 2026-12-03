//! AWS sign-in for Bedrock from inside Gizmo (IAM Identity Center, device code flow).
//!
//! Gizmo writes the same files `aws sso login` does: an `[sso-session gizmo]` and a
//! `[profile gizmo]` in `~/.aws/config`, and the token in `~/.aws/sso/cache/<sha1("gizmo")>.json`.
//! The AWS SDK then loads that profile like any other and renews the session on use; nothing
//! here holds a credential in memory. Tokens and client secrets never go into errors or logs.
//!
//! Only `Ctx::from_env` looks at the process environment (the home folder, endpoint overrides);
//! every function takes a `Ctx`, so tests point it at a temp folder and a local mock.

use anyhow::{anyhow, bail, Context, Result};
use aws_sdk_sso::error::{ProvideErrorMetadata, SdkError};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

/// The profile and sso-session name Gizmo owns in `~/.aws/config`.
pub const NAME: &str = "gizmo";
const SCOPE: &str = "sso:account:access";
const DEVICE_GRANT: &str = "urn:ietf:params:oauth:grant-type:device_code";

pub const EXPIRED: &str = "AWS sign-in expired — open Settings and sign in again.";
pub const SIGNED_OUT: &str = "Not signed in to AWS — open Settings and sign in.";
pub const UNREACHABLE: &str = "Couldn't reach AWS — check your connection.";
const CODE_EXPIRED: &str = "The sign-in code ran out before it was approved. Start again.";

/// After a refresh is refused, don't ask again for this long (Settings polls `status`).
const REFRESH_RETRY: Duration = Duration::from_secs(30);

/// Where the AWS files are and which endpoints to call, plus the sign-in in progress.
pub struct Ctx {
    pub home: PathBuf,
    /// `~/.aws/config`, or `AWS_CONFIG_FILE`.
    pub config_file: PathBuf,
    oidc_endpoint: Option<String>,
    portal_endpoint: Option<String>,
    flow: Mutex<Flow>,
    /// One renewal at a time: a refresh token is good for one use.
    refreshing: tokio::sync::Mutex<()>,
}

#[derive(Default)]
struct Flow {
    pending: Option<Pending>,
    /// The poll task of `pending`.
    task: Option<tokio::task::AbortHandle>,
    /// Goes up with every start and cancel; a poll task from an older one changes nothing.
    generation: u64,
    /// Why the last sign-in ended without a token (declined, code ran out).
    error: Option<String>,
    refresh_refused: Option<Instant>,
}

/// A sign-in waiting for the user to approve it in the browser.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Pending {
    pub user_code: String,
    pub verify_url: String,
    /// RFC 3339 UTC: when the code stops working.
    pub expires_at: String,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Status {
    /// "signed_out" | "pending" | "signed_in" | "expired" | "unreachable". "expired" is AWS
    /// saying no (sign in again); "unreachable" is AWS not answering (the sign-in may be fine).
    pub state: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub user_code: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub verify_url: Option<String>,
    /// RFC 3339 UTC: when the current access token ends. With `renews`, the SDK gets a new one
    /// before then, for as long as the organisation's session length allows.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub session_ends: Option<String>,
    /// The session renews itself (there is a refresh token).
    pub renews: bool,
    /// Why the last sign-in didn't finish, if it didn't; or, when "unreachable", that.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Account {
    pub id: String,
    pub name: String,
    pub roles: Vec<String>,
}

/// The cached token file, in the shape the AWS CLI and SDKs read and write.
#[derive(Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Token {
    #[serde(skip_serializing_if = "String::is_empty")]
    pub start_url: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub region: String,
    pub access_token: String,
    /// RFC 3339 UTC.
    pub expires_at: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub client_id: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub client_secret: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub registration_expires_at: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub refresh_token: Option<String>,
}

impl std::fmt::Debug for Token {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Token")
            .field("start_url", &self.start_url)
            .field("region", &self.region)
            .field("expires_at", &self.expires_at)
            .field("registration_expires_at", &self.registration_expires_at)
            .field("renews", &self.refresh_token.is_some())
            .finish_non_exhaustive()
    }
}

impl Token {
    fn expires(&self) -> Option<DateTime<Utc>> {
        parse_time(&self.expires_at)
    }

    /// Has what a refresh needs: a refresh token and a client registration that is still good.
    fn renews(&self) -> bool {
        self.refresh_token.as_deref().is_some_and(|t| !t.is_empty())
            && !self.client_id.is_empty()
            && !self.client_secret.is_empty()
            && !self.region.is_empty()
            && parse_time(&self.registration_expires_at).is_some_and(|t| t > Utc::now())
    }
}

fn rfc3339(t: DateTime<Utc>) -> String {
    t.format("%Y-%m-%dT%H:%M:%SZ").to_string()
}

fn parse_time(s: &str) -> Option<DateTime<Utc>> {
    DateTime::parse_from_rfc3339(s)
        .ok()
        .map(|t| t.with_timezone(&Utc))
}

// ---------------------------------------------------------------- where things are

/// The home folder the AWS SDK uses for `~/.aws`, found the way it finds it: `HOME`, then on
/// Windows `USERPROFILE`, then `HOMEDRIVE` + `HOMEPATH`.
fn home_from(get: &dyn Fn(&str) -> Option<String>, windows: bool) -> Option<PathBuf> {
    if let Some(home) = get("HOME") {
        return Some(PathBuf::from(home));
    }
    if windows {
        if let Some(home) = get("USERPROFILE") {
            return Some(PathBuf::from(home));
        }
        if let (Some(drive), Some(path)) = (get("HOMEDRIVE"), get("HOMEPATH")) {
            return Some(PathBuf::from(format!("{drive}{path}")));
        }
    }
    None
}

/// The one place Gizmo decides where `~/.aws` is. A test instance redirects it with `HOME` and
/// `USERPROFILE`, which redirects the SDK the same way.
pub fn aws_home() -> PathBuf {
    home_from(&|k| std::env::var(k).ok(), cfg!(windows))
        .or_else(|| directories::BaseDirs::new().map(|d| d.home_dir().to_path_buf()))
        .unwrap_or_else(|| PathBuf::from("."))
}

impl Ctx {
    /// The AWS files under `home`, real endpoints.
    pub fn at(home: &Path) -> Self {
        Self {
            home: home.to_path_buf(),
            config_file: home.join(".aws").join("config"),
            oidc_endpoint: None,
            portal_endpoint: None,
            flow: Mutex::new(Flow::default()),
            refreshing: tokio::sync::Mutex::new(()),
        }
    }

    /// What this process's environment says: the home folder, `AWS_CONFIG_FILE`, and the
    /// endpoint overrides a test instance sets to reach a local mock. Read once, never saved.
    pub fn from_env() -> Self {
        let var = |k: &str| {
            std::env::var(k)
                .ok()
                .map(|v| v.trim().to_string())
                .filter(|v| !v.is_empty())
        };
        let home = aws_home();
        let mut ctx = Self::at(&home);
        if let Some(file) = var("AWS_CONFIG_FILE") {
            ctx.config_file = match file.strip_prefix("~/").or_else(|| file.strip_prefix("~\\")) {
                Some(rest) => home.join(rest),
                None => PathBuf::from(file),
            };
        }
        ctx.oidc_endpoint = var("AWS_ENDPOINT_URL_SSO_OIDC");
        ctx.portal_endpoint = var("AWS_ENDPOINT_URL_SSO");
        ctx
    }

    #[cfg(test)]
    fn with_endpoints(mut self, oidc: &str, portal: &str) -> Self {
        self.oidc_endpoint = Some(oidc.to_string());
        self.portal_endpoint = Some(portal.to_string());
        self
    }

    fn flow(&self) -> MutexGuard<'_, Flow> {
        self.flow.lock().unwrap_or_else(|e| e.into_inner())
    }

    // The clients are built directly, not through `aws_config::load_defaults`: none of these
    // calls is signed, so there is no reason to read the user's profiles or credentials.
    fn oidc(&self, region: &str, retry: bool) -> aws_sdk_ssooidc::Client {
        use aws_sdk_ssooidc::config::{retry::RetryConfig, BehaviorVersion, Region};
        let mut b = aws_sdk_ssooidc::Config::builder()
            .behavior_version(BehaviorVersion::latest())
            .region(Region::new(region.to_string()))
            .timeout_config(timeouts());
        if !retry {
            // Renewing is asked for again soon enough (Settings polls); answer quickly instead.
            b = b.retry_config(RetryConfig::disabled());
        }
        if let Some(url) = &self.oidc_endpoint {
            b = b.endpoint_url(url);
        }
        aws_sdk_ssooidc::Client::from_conf(b.build())
    }

    fn portal(&self, region: &str) -> aws_sdk_sso::Client {
        use aws_sdk_sso::config::{BehaviorVersion, Region};
        let mut b = aws_sdk_sso::Config::builder()
            .behavior_version(BehaviorVersion::latest())
            .region(Region::new(region.to_string()))
            .timeout_config(timeouts());
        if let Some(url) = &self.portal_endpoint {
            b = b.endpoint_url(url);
        }
        aws_sdk_sso::Client::from_conf(b.build())
    }
}

fn timeouts() -> aws_sdk_sso::config::timeout::TimeoutConfig {
    aws_sdk_sso::config::timeout::TimeoutConfig::builder()
        .connect_timeout(Duration::from_secs(10))
        .operation_timeout(Duration::from_secs(30))
        .build()
}

/// A failed AWS call as one sentence for the page. Never the SDK's debug output.
fn explain<E: ProvideErrorMetadata, R>(what: &str, e: &SdkError<E, R>) -> anyhow::Error {
    match e {
        SdkError::ServiceError(_) if e.code() == Some("UnauthorizedException") => anyhow!(EXPIRED),
        SdkError::ServiceError(_) => anyhow!(
            "{what}: {}",
            e.message()
                .or(e.code())
                .unwrap_or("AWS refused the request.")
        ),
        SdkError::TimeoutError(_) => anyhow!("{what}: AWS didn't answer in time."),
        SdkError::DispatchFailure(_) => {
            anyhow!("{what}: couldn't reach AWS. Check your network or VPN.")
        }
        _ => anyhow!("{what}: unexpected answer from AWS."),
    }
}

/// When a signed call (Bedrock) failed before it was sent because the SDK couldn't get
/// credentials from the SSO session: what to tell the user. `None` for any other failure.
pub fn sign_in_problem<E, R>(e: &SdkError<E, R>) -> Option<&'static str>
where
    E: std::error::Error + 'static,
    R: std::fmt::Debug,
{
    if matches!(e, SdkError::ServiceError(_)) {
        return None;
    }
    // The cause is several layers down, behind type-erased errors; its text is what there is.
    let all = aws_smithy_types::error::display::DisplayErrorContext(e).to_string();
    if [
        "UnauthorizedException",
        "SSO token has expired",
        "InvalidGrantException",
    ]
    .iter()
    .any(|sign| all.contains(sign))
    {
        Some(EXPIRED)
    } else if all.contains("cached SSO token") {
        Some(SIGNED_OUT)
    } else {
        None
    }
}

// ---------------------------------------------------------------- what Settings may save

fn no_control(s: &str) -> bool {
    !s.chars().any(char::is_control)
}

/// Each check passes an empty value (not set yet) and refuses anything that could not be one
/// line of `~/.aws/config`.
pub fn check_start_url(s: &str) -> std::result::Result<(), String> {
    let s = s.trim();
    let ok = s.is_empty()
        || (no_control(s)
            && !s.contains(char::is_whitespace)
            && url::Url::parse(s)
                .is_ok_and(|u| matches!(u.scheme(), "https" | "http") && u.has_host()));
    ok.then_some(()).ok_or_else(|| {
        "Use your AWS access portal URL, like https://my-company.awsapps.com/start.".to_string()
    })
}

pub fn check_region(s: &str) -> std::result::Result<(), String> {
    let s = s.trim();
    let ok = s.len() <= 40
        && s.chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-');
    ok.then_some(())
        .ok_or_else(|| "Use an AWS region name, like us-east-1.".to_string())
}

pub fn check_account_id(s: &str) -> std::result::Result<(), String> {
    let s = s.trim();
    let ok = s.is_empty() || (s.len() == 12 && s.chars().all(|c| c.is_ascii_digit()));
    ok.then_some(())
        .ok_or_else(|| "An AWS account ID is 12 digits.".to_string())
}

pub fn check_role_name(s: &str) -> std::result::Result<(), String> {
    let s = s.trim();
    let ok = s.len() <= 64
        && s.chars()
            .all(|c| c.is_ascii_alphanumeric() || "_+=,.@-".contains(c));
    ok.then_some(())
        .ok_or_else(|| "Choose one of the roles AWS lists for the account.".to_string())
}

// ---------------------------------------------------------------- ~/.aws/config

/// The name in a section header line (`[profile  gizmo]` → `profile gizmo`), if it is one.
fn section_name(line: &str) -> Option<String> {
    let rest = line.trim_start().strip_prefix('[')?;
    let inner = &rest[..rest.find(']')?];
    Some(inner.split_whitespace().collect::<Vec<_>>().join(" "))
}

/// The key of a `key = value` line; `None` for comments, blanks and indented sub-properties.
fn key_of(line: &str) -> Option<&str> {
    if line.starts_with([' ', '\t', '#', ';']) {
        return None;
    }
    let (key, _) = line.split_once('=')?;
    Some(key.trim())
}

fn ending(line: &str) -> &'static str {
    if line.ends_with("\r\n") {
        "\r\n"
    } else if line.ends_with('\n') {
        "\n"
    } else {
        ""
    }
}

/// Sets `keys` in section `name`, touching only those lines; an empty value removes its line.
/// A section that isn't there is added at the end.
fn upsert_section(lines: &mut Vec<String>, name: &str, keys: &[(&str, &str)], eol: &str) {
    let Some(head) = lines
        .iter()
        .position(|l| section_name(l).as_deref() == Some(name))
    else {
        if let Some(last) = lines.last_mut() {
            if ending(last).is_empty() {
                last.push_str(eol);
            }
            if !last.trim().is_empty() {
                lines.push(eol.to_string());
            }
        }
        lines.push(format!("[{name}]{eol}"));
        for (key, value) in keys.iter().filter(|(_, v)| !v.is_empty()) {
            lines.push(format!("{key} = {value}{eol}"));
        }
        return;
    };
    for (key, value) in keys {
        let end = lines[head + 1..]
            .iter()
            .position(|l| section_name(l).is_some())
            .map_or(lines.len(), |n| head + 1 + n);
        let at = (head + 1..end).find(|&i| key_of(&lines[i]) == Some(*key));
        match (at, value.is_empty()) {
            (Some(i), true) => {
                lines.remove(i);
            }
            (Some(i), false) => {
                lines[i] = format!("{key} = {value}{}", ending(&lines[i]));
            }
            (None, true) => {}
            (None, false) => {
                // After the section's last setting, before any blank lines or comments that
                // lead into the next section.
                let after = (head..end)
                    .rev()
                    .find(|&i| i == head || key_of(&lines[i]).is_some())
                    .unwrap_or(head);
                if ending(&lines[after]).is_empty() {
                    lines[after].push_str(eol);
                }
                lines.insert(after + 1, format!("{key} = {value}{eol}"));
            }
        }
    }
}

/// Replaces `path` in one step, so a reader never sees half a file.
fn write_whole(path: &Path, bytes: &[u8], private: bool) -> Result<()> {
    let dir = path.parent().context("no folder for the file")?;
    std::fs::create_dir_all(dir).with_context(|| format!("creating {}", dir.display()))?;
    // A name of its own for every write, so two writers never share a temp file.
    static WRITES: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let n = WRITES.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let mut name = path.file_name().unwrap_or_default().to_os_string();
    name.push(format!(".gizmo-{}-{n}.tmp", std::process::id()));
    let tmp = dir.join(name);
    let written = (|| -> std::io::Result<()> {
        std::fs::write(&tmp, bytes)?;
        #[cfg(unix)]
        if private {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o600))?;
        }
        std::fs::rename(&tmp, path)
    })();
    // On Windows the user's profile folder is already private to them.
    let _ = private;
    if written.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    written.with_context(|| format!("writing {}", path.display()))
}

/// Puts Gizmo's sign-in into `~/.aws/config`: `[sso-session gizmo]` and `[profile gizmo]`.
/// Only the settings Gizmo owns in those two sections change; every other line of the file,
/// line endings included, stays as it is. An empty account or role is left out.
pub fn write_profile(
    aws_config: &Path,
    start_url: &str,
    sso_region: &str,
    account_id: &str,
    role_name: &str,
    region: &str,
) -> Result<()> {
    let values = [start_url, sso_region, account_id, role_name, region].map(str::trim);
    if values.iter().any(|v| !no_control(v)) {
        bail!("AWS sign-in settings can't contain line breaks.");
    }
    let [start_url, sso_region, account_id, role_name, region] = values;
    let before = match std::fs::read(aws_config) {
        Ok(bytes) => String::from_utf8(bytes).map_err(|_| {
            anyhow!(
                "{} isn't plain text; Gizmo left it alone.",
                aws_config.display()
            )
        })?,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(e) => return Err(e).with_context(|| format!("reading {}", aws_config.display())),
    };
    let eol = if before.contains("\r\n") {
        "\r\n"
    } else {
        "\n"
    };
    let mut lines: Vec<String> = before.split_inclusive('\n').map(str::to_string).collect();
    upsert_section(
        &mut lines,
        &format!("sso-session {NAME}"),
        &[
            ("sso_start_url", start_url),
            ("sso_region", sso_region),
            ("sso_registration_scopes", SCOPE),
        ],
        eol,
    );
    upsert_section(
        &mut lines,
        &format!("profile {NAME}"),
        &[
            ("sso_session", NAME),
            ("sso_account_id", account_id),
            ("sso_role_name", role_name),
            ("region", region),
        ],
        eol,
    );
    let after = lines.concat();
    if after == before {
        return Ok(());
    }
    write_whole(aws_config, after.as_bytes(), false)
}

// ---------------------------------------------------------------- the token cache

/// `~/.aws/sso/cache/<hex sha1("gizmo")>.json`: where the AWS CLI and SDKs keep the token of
/// the sso-session named `gizmo`.
pub fn cache_path(home: &Path) -> PathBuf {
    use sha1::{Digest, Sha1};
    let hex: String = Sha1::digest(NAME.as_bytes())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    home.join(".aws")
        .join("sso")
        .join("cache")
        .join(format!("{hex}.json"))
}

pub fn write_token(path: &Path, token: &Token) -> Result<()> {
    write_whole(path, &serde_json::to_vec_pretty(token)?, true)
}

/// The cached token, if there is a usable one (an access token and a readable expiry).
fn read_token(path: &Path) -> Option<Token> {
    let token: Token = serde_json::from_slice(&std::fs::read(path).ok()?).ok()?;
    (!token.access_token.is_empty() && token.expires().is_some()).then_some(token)
}

/// Why an access token that ran out could not be renewed.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Renew {
    /// AWS said no, or there is nothing to renew with: the user has to sign in again.
    Refused,
    /// AWS didn't answer (offline, VPN, a timeout): the sign-in itself may be fine.
    Unreachable,
}

impl Renew {
    fn message(self) -> &'static str {
        match self {
            Renew::Refused => EXPIRED,
            Renew::Unreachable => UNREACHABLE,
        }
    }
}

/// Whether a failed refresh is AWS turning the refresh token (or this client) down. Anything
/// else (no connection, a timeout, a server error) says nothing about the sign-in.
fn refused<E: ProvideErrorMetadata, R>(e: &SdkError<E, R>) -> bool {
    matches!(e, SdkError::ServiceError(_))
        && matches!(
            e.code(),
            Some("InvalidGrantException" | "UnauthorizedException" | "InvalidClientException")
        )
}

/// Trades the refresh token for a new access token and caches it, as the SDK does on use.
/// One at a time: whoever waited finds the token the first one cached and uses that.
async fn refresh(ctx: &Ctx) -> std::result::Result<Token, Renew> {
    let _one = ctx.refreshing.lock().await;
    // Read again now that it is our turn: another request (or the SDK) may have renewed it,
    // or the user may have signed out.
    let Some(token) = read_token(&cache_path(&ctx.home)) else {
        return Err(Renew::Refused);
    };
    if token.expires().is_some_and(|t| t > Utc::now()) {
        return Ok(token);
    }
    let refresh_token = token.refresh_token.as_deref().filter(|_| token.renews());
    let recently_refused = ctx
        .flow()
        .refresh_refused
        .is_some_and(|t| t.elapsed() < REFRESH_RETRY);
    let (Some(refresh_token), false) = (refresh_token, recently_refused) else {
        return Err(Renew::Refused);
    };
    let sent = ctx
        .oidc(&token.region, false)
        .create_token()
        .grant_type("refresh_token")
        .client_id(&token.client_id)
        .client_secret(&token.client_secret)
        .refresh_token(refresh_token)
        .send()
        .await;
    let out = match sent {
        Ok(out) if out.access_token.as_deref().is_some_and(|t| !t.is_empty()) => out,
        Ok(_) => return Err(Renew::Unreachable),
        Err(e) if refused(&e) => {
            tracing::info!("AWS sign-in could not be renewed; the user has to sign in again");
            ctx.flow().refresh_refused = Some(Instant::now());
            return Err(Renew::Refused);
        }
        Err(_) => {
            tracing::info!("AWS could not be reached to renew the sign-in");
            return Err(Renew::Unreachable);
        }
    };
    let renewed = Token {
        access_token: out.access_token.unwrap_or_default(),
        expires_at: rfc3339(Utc::now() + chrono::Duration::seconds(out.expires_in.max(0) as i64)),
        refresh_token: out.refresh_token.or_else(|| token.refresh_token.clone()),
        ..token
    };
    if write_token(&cache_path(&ctx.home), &renewed).is_err() {
        // Still good for this call; the next one renews again.
        tracing::warn!("couldn't save the renewed AWS sign-in to the .aws folder");
    }
    Ok(renewed)
}

/// An access token that works right now, renewing the cached one if it has run out.
async fn usable_token(ctx: &Ctx) -> Result<Token> {
    let Some(token) = read_token(&cache_path(&ctx.home)) else {
        bail!(SIGNED_OUT);
    };
    if token.expires().is_some_and(|t| t > Utc::now()) {
        return Ok(token);
    }
    refresh(ctx).await.map_err(|why| anyhow!(why.message()))
}

// ---------------------------------------------------------------- sign-in

#[derive(Debug, PartialEq)]
enum Poll {
    /// Ask again after this many seconds.
    Wait(u64),
    /// The sign-in is over; why.
    Stop(&'static str),
}

/// What a failed `CreateToken` poll means (RFC 8628): `code` is the service's error code,
/// `None` when the request never got an answer.
fn after_poll(code: Option<&str>, interval: u64) -> Poll {
    match code {
        Some("AuthorizationPendingException") | None => Poll::Wait(interval),
        Some("SlowDownException") => Poll::Wait(interval + 5),
        Some("AccessDeniedException") => Poll::Stop("The sign-in was declined in the browser."),
        Some("ExpiredTokenException") => Poll::Stop(CODE_EXPIRED),
        Some(_) => Poll::Stop("AWS refused the sign-in. Start again."),
    }
}

/// Starts a sign-in: registers Gizmo as a client, asks for a device code, and polls in a task
/// until the user approves it in the browser, the code runs out, or `cancel`. The caller opens
/// `verify_url`. A sign-in already waiting is replaced.
pub async fn start(ctx: &Arc<Ctx>, start_url: &str, sso_region: &str) -> Result<Pending> {
    let (start_url, sso_region) = (start_url.trim(), sso_region.trim());
    if start_url.is_empty() {
        bail!("Enter your AWS access portal URL first.");
    }
    check_start_url(start_url).map_err(|e| anyhow!(e))?;
    if sso_region.is_empty() {
        bail!("Enter the region of your AWS access portal first.");
    }
    check_region(sso_region).map_err(|e| anyhow!(e))?;
    cancel(ctx);

    const WHAT: &str = "Couldn't start the AWS sign-in";
    let client = ctx.oidc(sso_region, true);
    let registered = client
        .register_client()
        .client_name(NAME)
        .client_type("public")
        .scopes(SCOPE)
        .grant_types(DEVICE_GRANT)
        .grant_types("refresh_token")
        .send()
        .await
        .map_err(|e| explain(WHAT, &e))?;
    let (Some(client_id), Some(client_secret)) = (registered.client_id, registered.client_secret)
    else {
        bail!("{WHAT}: unexpected answer from AWS.");
    };
    let device = client
        .start_device_authorization()
        .client_id(&client_id)
        .client_secret(&client_secret)
        .start_url(start_url)
        .send()
        .await
        .map_err(|e| explain(WHAT, &e))?;
    let verify_url = device
        .verification_uri_complete
        .or(device.verification_uri)
        .filter(|u| u.starts_with("https://") || u.starts_with("http://"));
    let (Some(device_code), Some(user_code), Some(verify_url)) =
        (device.device_code, device.user_code, verify_url)
    else {
        bail!("{WHAT}: unexpected answer from AWS.");
    };
    let lifetime = Duration::from_secs(device.expires_in.max(0) as u64);
    let pending = Pending {
        user_code,
        verify_url,
        expires_at: rfc3339(Utc::now() + chrono::Duration::seconds(lifetime.as_secs() as i64)),
    };
    let registration = Token {
        start_url: start_url.to_string(),
        region: sso_region.to_string(),
        client_id,
        client_secret,
        registration_expires_at: DateTime::from_timestamp(registered.client_secret_expires_at, 0)
            .map(rfc3339)
            .unwrap_or_default(),
        ..Token::default()
    };

    let mut flow = ctx.flow();
    if let Some(old) = flow.task.take() {
        old.abort();
    }
    flow.generation += 1;
    flow.pending = Some(pending.clone());
    flow.error = None;
    let poll = Polling {
        ctx: ctx.clone(),
        generation: flow.generation,
        client,
        device_code,
        interval: device.interval.max(1) as u64,
        deadline: Instant::now() + lifetime,
        registration,
    };
    flow.task = Some(tokio::spawn(poll.run()).abort_handle());
    Ok(pending)
}

struct Polling {
    ctx: Arc<Ctx>,
    generation: u64,
    client: aws_sdk_ssooidc::Client,
    device_code: String,
    interval: u64,
    deadline: Instant,
    /// The token to cache, complete but for what `CreateToken` answers.
    registration: Token,
}

impl Polling {
    /// Ends on approval, when the device code runs out, on a refusal, or when aborted by
    /// `cancel` or a newer `start`.
    async fn run(mut self) {
        let approved = self.wait_for_approval().await;
        // From the check that this sign-in is still the current one to the token being on
        // disk, the lock is held: `cancel` and `sign_out` take the same lock, so neither can
        // be followed by this token landing.
        let mut flow = self.ctx.flow();
        if flow.generation != self.generation {
            return;
        }
        let outcome = approved.and_then(|token| {
            write_token(&cache_path(&self.ctx.home), &token)
                .map_err(|_| anyhow!("Couldn't save the AWS sign-in to your .aws folder."))
        });
        flow.pending = None;
        flow.task = None;
        match outcome {
            Ok(()) => {
                flow.refresh_refused = None;
                tracing::info!("signed in to AWS");
            }
            Err(e) => {
                tracing::info!("AWS sign-in did not finish: {e}");
                flow.error = Some(e.to_string());
            }
        }
    }

    /// The token to cache, once the user has approved the sign-in.
    async fn wait_for_approval(&mut self) -> Result<Token> {
        loop {
            tokio::time::sleep(Duration::from_secs(self.interval)).await;
            if Instant::now() >= self.deadline {
                bail!(CODE_EXPIRED);
            }
            let sent = self
                .client
                .create_token()
                .grant_type(DEVICE_GRANT)
                .client_id(&self.registration.client_id)
                .client_secret(&self.registration.client_secret)
                .device_code(&self.device_code)
                .send()
                .await;
            let out = match sent {
                Ok(out) => out,
                Err(e) => match after_poll(e.code(), self.interval) {
                    Poll::Wait(secs) => {
                        self.interval = secs;
                        continue;
                    }
                    Poll::Stop(why) => bail!(why),
                },
            };
            let Some(access_token) = out.access_token.filter(|t| !t.is_empty()) else {
                bail!("AWS refused the sign-in. Start again.");
            };
            return Ok(Token {
                access_token,
                expires_at: rfc3339(
                    Utc::now() + chrono::Duration::seconds(out.expires_in.max(0) as i64),
                ),
                refresh_token: out.refresh_token,
                ..self.registration.clone()
            });
        }
    }
}

/// Stops a sign-in that is waiting for approval. The cached token, if any, stays.
pub fn cancel(ctx: &Ctx) {
    let mut flow = ctx.flow();
    flow.generation += 1;
    flow.pending = None;
    flow.error = None;
    if let Some(task) = flow.task.take() {
        task.abort();
    }
}

/// Signs out of AWS as far as Gizmo is concerned: stops a sign-in that is waiting and deletes
/// the cached token. `[profile gizmo]` and `[sso-session gizmo]` stay in `~/.aws/config`; they
/// hold no secret and the AWS CLI can use them too.
pub async fn sign_out(ctx: &Ctx) -> Result<()> {
    cancel(ctx);
    // After any renewal in flight, so it can't put the token back.
    let _one = ctx.refreshing.lock().await;
    let mut flow = ctx.flow();
    flow.refresh_refused = None;
    match std::fs::remove_file(cache_path(&ctx.home)) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(_) => bail!("Couldn't remove the AWS sign-in from your .aws folder."),
    }
}

/// Where the sign-in stands. An access token that has run out is renewed here if it can be:
/// "expired" means AWS refused (the user has to sign in again), "unreachable" means AWS could
/// not be asked.
pub async fn status(ctx: &Ctx) -> Status {
    let (pending, error) = {
        let flow = ctx.flow();
        (flow.pending.clone(), flow.error.clone())
    };
    let mut status = Status {
        state: "signed_out",
        user_code: None,
        verify_url: None,
        session_ends: None,
        renews: false,
        error,
    };
    if let Some(p) = pending {
        status.state = "pending";
        status.user_code = Some(p.user_code);
        status.verify_url = Some(p.verify_url);
        return status;
    }
    let Some(mut token) = read_token(&cache_path(&ctx.home)) else {
        return status;
    };
    if token.expires().is_none_or(|t| t <= Utc::now()) {
        match refresh(ctx).await {
            Ok(renewed) => token = renewed,
            Err(Renew::Refused) => {
                status.state = "expired";
                return status;
            }
            Err(Renew::Unreachable) => {
                status.state = "unreachable";
                status.error = Some(UNREACHABLE.to_string());
                return status;
            }
        }
    }
    status.state = "signed_in";
    status.renews = token.renews();
    status.session_ends = Some(token.expires_at);
    status
}

/// The accounts the signed-in user can use, each with its roles (permission sets).
pub async fn accounts(ctx: &Ctx) -> Result<Vec<Account>> {
    const WHAT: &str = "Couldn't list your AWS accounts";
    let token = usable_token(ctx).await?;
    let client = ctx.portal(&token.region);
    let found = client
        .list_accounts()
        .access_token(&token.access_token)
        .into_paginator()
        .items()
        .send()
        .collect::<std::result::Result<Vec<_>, _>>()
        .await
        .map_err(|e| explain(WHAT, &e))?;
    let mut accounts = Vec::with_capacity(found.len());
    for a in found {
        let Some(id) = a.account_id else { continue };
        let roles = client
            .list_account_roles()
            .access_token(&token.access_token)
            .account_id(&id)
            .into_paginator()
            .items()
            .send()
            .collect::<std::result::Result<Vec<_>, _>>()
            .await
            .map_err(|e| explain(WHAT, &e))?;
        accounts.push(Account {
            name: a.account_name.unwrap_or_else(|| id.clone()),
            roles: roles.into_iter().filter_map(|r| r.role_name).collect(),
            id,
        });
    }
    Ok(accounts)
}

#[cfg(test)]
#[path = "../tests/support/aws_mock.rs"]
mod aws_mock;

#[cfg(test)]
mod tests {
    use super::aws_mock::{self, AwsMock};
    use super::*;
    use aws_types::os_shim_internal::Env;
    use serde_json::json;
    use std::time::Duration;

    const AIP: &str = "arn:aws:bedrock:us-east-1:123456789012:application-inference-profile/abc";

    fn token(expires_in_secs: i64, refresh: Option<&str>) -> Token {
        Token {
            start_url: "https://example.awsapps.com/start".into(),
            region: "us-east-1".into(),
            access_token: "unit-test-access-token".into(),
            expires_at: rfc3339(Utc::now() + chrono::Duration::seconds(expires_in_secs)),
            client_id: "unit-client".into(),
            client_secret: "unit-client-secret".into(),
            registration_expires_at: rfc3339(Utc::now() + chrono::Duration::days(60)),
            refresh_token: refresh.map(str::to_string),
        }
    }

    fn count(haystack: &str, needle: &str) -> usize {
        haystack.matches(needle).count()
    }

    /// Makes the token in the cache file look expired, whoever wrote it (Gizmo or the SDK).
    fn expire_cached_token(home: &Path) {
        set_cached_expiry(home, "2020-01-01T00:00:00Z");
    }

    fn set_cached_expiry(home: &Path, expires_at: &str) {
        let path = cache_path(home);
        let mut v: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        v["expiresAt"] = json!(expires_at);
        std::fs::write(&path, serde_json::to_vec(&v).unwrap()).unwrap();
    }

    fn cached(home: &Path) -> Token {
        read_token(&cache_path(home)).unwrap()
    }

    #[test]
    fn write_profile_upserts_and_preserves() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join(".aws").join("config");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        // CRLF line endings, a comment, someone else's profile and session, no final newline.
        let before = "[default]\r\nregion = eu-west-1\r\noutput = json\r\n\r\n# work account\r\n[profile work]\r\nsso_session = corp\r\nsso_account_id = 999999999999\r\nsso_role_name = Admin\r\n\r\n[sso-session corp]\r\nsso_start_url = https://corp.awsapps.com/start\r\nsso_region = eu-west-1";
        std::fs::write(&path, before).unwrap();

        let url = "https://example.awsapps.com/start";
        write_profile(
            &path,
            url,
            "us-west-2",
            "111111111111",
            "Developer",
            "us-east-1",
        )
        .unwrap();
        let once = std::fs::read_to_string(&path).unwrap();
        // Signing in again, with a different account and role.
        write_profile(
            &path,
            url,
            "us-west-2",
            "222222222222",
            "BedrockUser",
            "us-east-1",
        )
        .unwrap();
        let twice = std::fs::read_to_string(&path).unwrap();

        for out in [&once, &twice] {
            assert!(
                out.starts_with(before),
                "everything already in the file stays byte for byte:\n{out:?}"
            );
            assert_eq!(count(out, "[profile gizmo]"), 1, "{out}");
            assert_eq!(count(out, "[sso-session gizmo]"), 1, "{out}");
            assert_eq!(count(out, "sso_session = gizmo"), 1, "{out}");
            assert_eq!(
                count(out, "\n"),
                count(out, "\r\n"),
                "new lines use the file's CRLF endings:\n{out:?}"
            );
            assert!(out.contains("sso_start_url = https://example.awsapps.com/start\r\n"));
            assert!(out.contains("sso_region = us-west-2\r\n"));
            assert!(out.contains("sso_registration_scopes = sso:account:access\r\n"));
            assert!(out.contains("region = us-east-1\r\n"));
        }
        assert!(once.contains("sso_account_id = 111111111111\r\n"));
        assert!(once.contains("sso_role_name = Developer\r\n"));
        assert!(twice.contains("sso_account_id = 222222222222\r\n"));
        assert!(twice.contains("sso_role_name = BedrockUser\r\n"));
        assert!(!twice.contains("111111111111"));
        assert_eq!(
            once.len(),
            twice.len() + "Developer".len() - "BedrockUser".len()
        );

        // Saving the same thing again changes nothing at all.
        write_profile(
            &path,
            url,
            "us-west-2",
            "222222222222",
            "BedrockUser",
            "us-east-1",
        )
        .unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), twice);
    }

    #[test]
    fn write_profile_updates_sections_in_the_middle_of_the_file() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("config");
        // Gizmo's sections first, with a key the user added, then other people's lines.
        let before = "[profile gizmo]\nsso_session = gizmo\nsso_account_id = 000000000000\noutput = json\n\n# keep me\n[profile other]\nregion = ap-south-1\n[sso-session gizmo]\nsso_start_url = https://old.awsapps.com/start\n\n[default]\nregion = eu-west-1\n";
        std::fs::write(&path, before).unwrap();
        write_profile(
            &path,
            "https://new.awsapps.com/start",
            "us-east-1",
            "111111111111",
            "Developer",
            "us-east-2",
        )
        .unwrap();
        let after = std::fs::read_to_string(&path).unwrap();
        assert_eq!(
            after,
            "[profile gizmo]\nsso_session = gizmo\nsso_account_id = 111111111111\noutput = json\nsso_role_name = Developer\nregion = us-east-2\n\n# keep me\n[profile other]\nregion = ap-south-1\n[sso-session gizmo]\nsso_start_url = https://new.awsapps.com/start\nsso_region = us-east-1\nsso_registration_scopes = sso:account:access\n\n[default]\nregion = eu-west-1\n"
        );
        assert!(!after.contains('\r'));

        // A file that doesn't exist yet is created, folders included.
        let fresh = tmp.path().join("nested").join(".aws").join("config");
        write_profile(
            &fresh,
            "https://new.awsapps.com/start",
            "us-east-1",
            "",
            "",
            "us-east-1",
        )
        .unwrap();
        let made = std::fs::read_to_string(&fresh).unwrap();
        assert!(made.starts_with("[sso-session gizmo]\n"), "{made}");
        assert!(made.contains("[profile gizmo]\nsso_session = gizmo\nregion = us-east-1\n"));
        assert!(
            !made.contains("sso_account_id"),
            "no account chosen yet: {made}"
        );

        // A value that would start a new line is refused, and nothing is written.
        assert!(write_profile(
            &fresh,
            "https://x.example/start\n[default]",
            "us-east-1",
            "",
            "",
            "us-east-1"
        )
        .is_err());
        assert_eq!(std::fs::read_to_string(&fresh).unwrap(), made);
    }

    #[tokio::test]
    async fn cache_file_name_matches_aws_cli() {
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path();
        let path = cache_path(home);
        // `aws sso login --sso-session gizmo` writes ~/.aws/sso/cache/<sha1("gizmo")>.json.
        assert_eq!(
            path,
            home.join(".aws")
                .join("sso")
                .join("cache")
                .join("2a8a759074f3b400336f38c8c6c706bfe8480196.json")
        );

        // And it is the file aws-config's SSO token provider loads for session `gizmo`: the
        // provider is built the way the SDK builds it for `[profile gizmo]`, with this temp
        // folder as its home.
        write_token(&path, &token(3600, Some("unit-refresh"))).unwrap();
        let ctx = Ctx::at(home);
        let url = "https://example.awsapps.com/start";
        write_profile(
            &ctx.config_file,
            url,
            "us-east-1",
            "111111111111",
            "Developer",
            "us-east-1",
        )
        .unwrap();
        let home_str = home.to_str().unwrap();
        let sdk = aws_config::defaults(aws_config::BehaviorVersion::latest())
            .env(Env::from_slice(&[
                ("HOME", home_str),
                ("USERPROFILE", home_str),
            ]))
            .profile_name(NAME)
            .region(aws_config::Region::new("us-east-1"))
            .load()
            .await;
        use aws_credential_types::provider::token::ProvideToken;
        let loaded = sdk
            .token_provider()
            .expect("a token provider for the profile")
            .provide_token()
            .await
            .expect("the SDK loads the token Gizmo cached");
        assert_eq!(loaded.token(), "unit-test-access-token");
    }

    #[tokio::test]
    async fn status_reports_expired_without_refresh_token() {
        let tmp = tempfile::tempdir().unwrap();
        let ctx = Ctx::at(tmp.path());
        assert_eq!(status(&ctx).await.state, "signed_out");

        let path = cache_path(tmp.path());
        write_token(&path, &token(3600, None)).unwrap();
        let s = status(&ctx).await;
        assert_eq!(s.state, "signed_in");
        assert_eq!(s.session_ends, Some(cached(tmp.path()).expires_at));

        write_token(&path, &token(-60, None)).unwrap();
        let s = status(&ctx).await;
        assert_eq!(s.state, "expired");
        assert_eq!(s.user_code, None);

        // A file that isn't a token is "signed out", not a crash.
        std::fs::write(&path, "not json").unwrap();
        assert_eq!(status(&ctx).await.state, "signed_out");
    }

    #[test]
    fn token_file_has_the_cli_field_names_and_debug_hides_secrets() {
        let t = token(3600, Some("unit-refresh"));
        let v = serde_json::to_value(&t).unwrap();
        let mut keys: Vec<&str> = v.as_object().unwrap().keys().map(String::as_str).collect();
        keys.sort_unstable();
        assert_eq!(
            keys,
            [
                "accessToken",
                "clientId",
                "clientSecret",
                "expiresAt",
                "refreshToken",
                "region",
                "registrationExpiresAt",
                "startUrl"
            ]
        );
        // RFC 3339 UTC, to the second.
        assert_eq!(t.expires_at.len(), "2026-01-01T00:00:00Z".len());
        assert!(t.expires_at.ends_with('Z'));
        let shown = format!("{t:?}");
        for secret in [
            "unit-test-access-token",
            "unit-client-secret",
            "unit-refresh",
        ] {
            assert!(!shown.contains(secret), "{shown}");
        }
    }

    #[test]
    fn home_is_resolved_like_the_aws_sdk() {
        let env = |vars: &'static [(&'static str, &'static str)]| {
            move |k: &str| {
                vars.iter()
                    .find(|(name, _)| *name == k)
                    .map(|(_, v)| v.to_string())
            }
        };
        let both = env(&[("HOME", "/h"), ("USERPROFILE", "C:\\u")]);
        assert_eq!(home_from(&both, true), Some(PathBuf::from("/h")));
        let win = env(&[("USERPROFILE", "C:\\u")]);
        assert_eq!(home_from(&win, true), Some(PathBuf::from("C:\\u")));
        assert_eq!(home_from(&win, false), None);
        let drive = env(&[("HOMEDRIVE", "C:"), ("HOMEPATH", "\\Users\\u")]);
        assert_eq!(home_from(&drive, true), Some(PathBuf::from("C:\\Users\\u")));
        // Exactly as the SDK: a HOME that is set wins, even when empty.
        assert_eq!(
            home_from(&env(&[("HOME", ""), ("USERPROFILE", "C:\\u")]), true),
            Some(PathBuf::new())
        );
    }

    #[test]
    fn polling_follows_the_device_flow_rules() {
        assert_eq!(
            after_poll(Some("AuthorizationPendingException"), 5),
            Poll::Wait(5)
        );
        // slow_down: wait five seconds longer from now on.
        assert_eq!(after_poll(Some("SlowDownException"), 5), Poll::Wait(10));
        // A network blip is not the end of the sign-in.
        assert_eq!(after_poll(None, 5), Poll::Wait(5));
        assert!(matches!(
            after_poll(Some("AccessDeniedException"), 5),
            Poll::Stop(_)
        ));
        assert!(matches!(
            after_poll(Some("ExpiredTokenException"), 5),
            Poll::Stop(_)
        ));
        assert!(matches!(
            after_poll(Some("InvalidClientException"), 5),
            Poll::Stop(_)
        ));
    }

    #[test]
    fn checks_accept_real_values_and_refuse_line_breaks() {
        assert!(check_start_url("").is_ok());
        assert!(check_start_url("https://d-1234567890.awsapps.com/start").is_ok());
        assert!(check_start_url("https://example.awsapps.com/start/#/").is_ok());
        assert!(check_start_url("example.awsapps.com/start").is_err());
        assert!(check_start_url("ftp://example.com/start").is_err());
        assert!(check_start_url("https://example.com/start\n[default]").is_err());
        assert!(check_region("").is_ok());
        assert!(check_region("us-gov-west-1").is_ok());
        assert!(check_region("US East").is_err());
        assert!(check_account_id("123456789012").is_ok());
        assert!(check_account_id("12345678901").is_err());
        assert!(check_role_name("AWSReservedSSO_Dev+x=1,a.b@c-d").is_ok());
        assert!(check_role_name("Dev\nregion = x").is_err());
    }

    /// The SDK and the mock share one clock, so advancing it ages tokens and credentials on
    /// both sides the way waiting would.
    #[derive(Debug, Clone)]
    struct MockClock(AwsMock);
    impl std::fmt::Debug for AwsMock {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            write!(f, "AwsMock({})", self.addr)
        }
    }
    impl aws_smithy_async::time::TimeSource for MockClock {
        fn now(&self) -> std::time::SystemTime {
            self.0.now()
        }
    }

    async fn wait_until_signed_in(ctx: &Ctx) -> Status {
        for _ in 0..100 {
            let s = status(ctx).await;
            if s.state != "pending" {
                return s;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        panic!("the sign-in never finished");
    }

    /// The whole feature against the local mock: sign in, files on disk, accounts, a model call
    /// through the SDK's own credential chain, the SDK renewing the session, and what the user
    /// sees when it can't be renewed.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn sign_in_refresh_and_converse_against_mock() {
        let mock = AwsMock::start(0).await.unwrap();
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path();
        let ctx = Arc::new(Ctx::at(home).with_endpoints(&mock.url(), &mock.url()));
        assert_eq!(status(&ctx).await.state, "signed_out");

        // --- start → poll → token cached
        let pending = start(&ctx, &mock.start_url(), "us-east-1").await.unwrap();
        assert_eq!(pending.user_code, aws_mock::USER_CODE);
        assert!(pending.verify_url.ends_with("/device?user_code=MOCK-CODE"));
        let s = status(&ctx).await;
        assert_eq!(s.state, "pending");
        assert_eq!(s.user_code.as_deref(), Some(aws_mock::USER_CODE));
        assert_eq!(s.verify_url, Some(pending.verify_url.clone()));
        // The mock answers authorization_pending once, then approves.
        let s = wait_until_signed_in(&ctx).await;
        assert_eq!(s.state, "signed_in", "{s:?}");
        let reg = &mock.registrations()[0];
        assert_eq!(reg["clientType"], "public");
        assert_eq!(reg["scopes"], json!(["sso:account:access"]));
        assert_eq!(
            reg["grantTypes"],
            json!([
                "urn:ietf:params:oauth:grant-type:device_code",
                "refresh_token"
            ])
        );
        let first = cached(home);
        assert!(first.access_token.starts_with("mock-access-device-"));
        assert_eq!(first.start_url, mock.start_url());
        assert_eq!(first.region, "us-east-1");
        assert_eq!(first.client_id, "mock-client-id");
        assert!(first.refresh_token.is_some());
        assert_eq!(s.session_ends, Some(first.expires_at.clone()));

        // --- accounts and roles (two pages of accounts)
        let accounts = accounts(&ctx).await.unwrap();
        assert_eq!(
            accounts,
            [
                Account {
                    id: "111111111111".into(),
                    name: "Mock Sandbox".into(),
                    roles: vec!["Developer".into(), "ReadOnly".into()],
                },
                Account {
                    id: "222222222222".into(),
                    name: "Mock Production".into(),
                    roles: vec!["BedrockUser".into()],
                },
            ]
        );

        // --- write_profile → llm::build → chat, all through the SDK's default chain
        write_profile(
            &ctx.config_file,
            &mock.start_url(),
            "us-east-1",
            &accounts[0].id,
            &accounts[0].roles[0],
            "us-east-1",
        )
        .unwrap();
        let cfg = crate::config::LlmConfig {
            provider: "bedrock".into(),
            bedrock: crate::config::BedrockConfig {
                region: "us-east-1".into(),
                aws_profile: NAME.into(),
                chat_model: AIP.into(),
                ..Default::default()
            },
            ..Default::default()
        };
        // What the test instance sets in its own process environment, given to the SDK as its
        // environment here so parallel tests (and the real ~/.aws) are left alone.
        let (home_str, url) = (home.to_str().unwrap().to_string(), mock.url());
        let env = Env::from_slice(&[
            ("HOME", &home_str),
            ("USERPROFILE", &home_str),
            ("AWS_ENDPOINT_URL_SSO_OIDC", &url),
            ("AWS_ENDPOINT_URL_SSO", &url),
            ("AWS_ENDPOINT_URL_BEDROCK_RUNTIME", &url),
        ]);
        let clock = MockClock(mock.clone());
        let hook: crate::llm::LoaderHook =
            Arc::new(move |loader| loader.env(env.clone()).time_source(clock.clone()));
        let llm = crate::llm::TEST_LOADER
            .scope(hook, crate::llm::build(&cfg))
            .await
            .unwrap();
        assert_eq!(
            llm.chat("Be brief.", "Hello?").await.unwrap(),
            aws_mock::REPLY
        );
        let calls = mock.converse_calls();
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0].model_id, AIP);
        assert_eq!(
            calls[0].raw_path,
            "/model/arn%3Aaws%3Abedrock%3Aus-east-1%3A123456789012%3Aapplication-inference-profile%2Fabc/converse"
        );
        assert!(calls[0].sigv4, "signed with SigV4");
        assert!(
            calls[0].mock_credentials,
            "with the role credentials from the SSO portal"
        );
        assert_eq!((mock.refreshes(), mock.credential_calls()), (0, 1));

        // --- the access token expires → the SDK renews it with the refresh token
        expire_cached_token(home);
        mock.advance_clock(Duration::from_secs(2 * 3600));
        assert_eq!(llm.chat("", "Again?").await.unwrap(), aws_mock::REPLY);
        assert_eq!((mock.refreshes(), mock.credential_calls()), (1, 2));
        let renewed = cached(home);
        assert!(renewed.access_token.starts_with("mock-access-refreshed-"));
        assert_ne!(renewed.refresh_token, first.refresh_token);
        assert_eq!(renewed.client_id, "mock-client-id");
        assert_eq!(status(&ctx).await.state, "signed_in");

        // --- the session can't be renewed any more → "expired", and a readable error
        mock.set_refresh_fails(true);
        expire_cached_token(home);
        mock.advance_clock(Duration::from_secs(2 * 3600));
        let s = status(&ctx).await;
        assert_eq!(s.state, "expired", "{s:?}");
        let err = format!("{:#}", llm.chat("", "Still there?").await.unwrap_err());
        assert_eq!(err, EXPIRED);
        assert!(err.contains("sign in again"));
        assert!(
            !err.contains("mock-"),
            "no token or secret in the error: {err}"
        );
        assert!(accounts_err(&ctx).await.contains("sign in again"));
        assert_eq!(mock.converse_calls().len(), 2, "nothing was sent unsigned");

        // --- signing in again fixes the same running model, no restart
        mock.set_refresh_fails(false);
        start(&ctx, &mock.start_url(), "us-east-1").await.unwrap();
        assert_eq!(wait_until_signed_in(&ctx).await.state, "signed_in");
        // Gizmo stamped the new token with the real time; the SDK in this test runs on the
        // mock's clock, four hours ahead. Restate the expiry on that clock (as the mock sees it).
        let ends: DateTime<Utc> = (mock.now() + Duration::from_secs(3600)).into();
        set_cached_expiry(home, &rfc3339(ends));
        assert_eq!(llm.chat("", "Back?").await.unwrap(), aws_mock::REPLY);
        assert!(cached(home).access_token.starts_with("mock-access-device-"));
        assert_eq!(mock.converse_calls().len(), 3);
    }

    fn expired_token_with_refresh(mock: &AwsMock) -> Token {
        Token {
            start_url: mock.start_url(),
            refresh_token: Some("mock-refresh-1".into()),
            client_id: "mock-client-id".into(),
            client_secret: "mock-client-secret".into(),
            ..token(-60, None)
        }
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn offline_is_unreachable_not_expired() {
        let mock = AwsMock::start(0).await.unwrap();
        let tmp = tempfile::tempdir().unwrap();
        let ctx = Ctx::at(tmp.path()).with_endpoints(&mock.url(), &mock.url());
        let path = cache_path(tmp.path());
        write_token(&path, &expired_token_with_refresh(&mock)).unwrap();
        let before = std::fs::read(&path).unwrap();

        // AWS can't be reached: the sign-in is not "expired", and nothing is thrown away.
        mock.stop().await;
        let s = status(&ctx).await;
        assert_eq!(s.state, "unreachable", "{s:?}");
        assert_eq!(s.error.as_deref(), Some(UNREACHABLE));
        assert_eq!(accounts_err(&ctx).await, UNREACHABLE);
        assert_eq!(std::fs::read(&path).unwrap(), before);

        // Back online: it renews at once, with no waiting period as after a refusal.
        let again = AwsMock::start(mock.addr.port()).await.unwrap();
        let s = status(&ctx).await;
        assert_eq!(s.state, "signed_in", "{s:?}");
        assert_eq!(s.error, None);
        assert_eq!(again.refreshes(), 1);

        // A refusal is still "expired", and is not asked again straight away.
        again.set_refresh_fails(true);
        expire_cached_token(tmp.path());
        assert_eq!(status(&ctx).await.state, "expired");
        again.set_refresh_fails(false);
        assert_eq!(status(&ctx).await.state, "expired");
        assert_eq!(again.refreshes(), 1);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn concurrent_refreshes_ask_aws_once() {
        let mock = AwsMock::start(0).await.unwrap();
        let tmp = tempfile::tempdir().unwrap();
        let ctx = Ctx::at(tmp.path()).with_endpoints(&mock.url(), &mock.url());
        write_token(&cache_path(tmp.path()), &expired_token_with_refresh(&mock)).unwrap();
        let (a, b, c, listed) =
            tokio::join!(status(&ctx), status(&ctx), status(&ctx), accounts(&ctx));
        for s in [a, b, c] {
            assert_eq!(s.state, "signed_in", "{s:?}");
        }
        assert_eq!(listed.unwrap().len(), 2);
        assert_eq!(mock.refreshes(), 1, "the refresh token was used once");
        assert!(cached(tmp.path())
            .access_token
            .starts_with("mock-access-refreshed-"));
        // No temp files left next to the token.
        let left: Vec<_> = std::fs::read_dir(cache_path(tmp.path()).parent().unwrap())
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        assert_eq!(left.len(), 1, "{left:?}");
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn sign_out_deletes_the_token_and_cancels() {
        let mock = AwsMock::start(0).await.unwrap();
        let tmp = tempfile::tempdir().unwrap();
        let ctx = Arc::new(Ctx::at(tmp.path()).with_endpoints(&mock.url(), &mock.url()));
        let path = cache_path(tmp.path());
        write_token(&path, &token(3600, Some("mock-refresh-1"))).unwrap();
        write_profile(
            &ctx.config_file,
            &mock.start_url(),
            "us-east-1",
            "",
            "",
            "us-east-1",
        )
        .unwrap();
        let profile = std::fs::read(&ctx.config_file).unwrap();
        // Signed in, and a new sign-in waiting for approval on top.
        start(&ctx, &mock.start_url(), "us-east-1").await.unwrap();
        assert_eq!(status(&ctx).await.state, "pending");

        sign_out(&ctx).await.unwrap();
        assert_eq!(status(&ctx).await.state, "signed_out");
        assert!(!path.exists());
        // The waiting sign-in is gone too: the mock would have approved it by now.
        tokio::time::sleep(Duration::from_millis(2500)).await;
        assert!(!path.exists());
        assert_eq!(status(&ctx).await.state, "signed_out");
        assert_eq!(std::fs::read(&ctx.config_file).unwrap(), profile);
        // Signing out twice is fine.
        sign_out(&ctx).await.unwrap();
    }

    async fn accounts_err(ctx: &Ctx) -> String {
        format!("{:#}", accounts(ctx).await.unwrap_err())
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn cancel_ends_a_pending_sign_in() {
        let mock = AwsMock::start(0).await.unwrap();
        let tmp = tempfile::tempdir().unwrap();
        let ctx = Arc::new(Ctx::at(tmp.path()).with_endpoints(&mock.url(), &mock.url()));
        start(&ctx, &mock.start_url(), "us-east-1").await.unwrap();
        assert_eq!(status(&ctx).await.state, "pending");
        cancel(&ctx);
        assert_eq!(status(&ctx).await.state, "signed_out");
        // The poll task is gone: no token ever shows up.
        tokio::time::sleep(Duration::from_millis(2500)).await;
        assert!(!cache_path(tmp.path()).exists());
        assert_eq!(accounts_err(&ctx).await, SIGNED_OUT);
    }
}
