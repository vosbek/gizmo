//! Configuration: `%APPDATA%\gizmo\config.toml` on Windows (created on first run).

use anyhow::{Context, Result};
use directories::ProjectDirs;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    /// Port for the local UI/API. Always bound to 127.0.0.1.
    pub port: u16,
    pub capture: CaptureConfig,
    pub privacy: PrivacyConfig,
    pub llm: LlmConfig,
    pub hotkeys: HotkeyConfig,
    pub code: CodeConfig,
    pub team: TeamConfig,
    pub ui: UiConfig,
}

/// Appearance and accessibility of the window (read by the UI; no restart needed).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct UiConfig {
    /// Text size in percent, 90..=150.
    pub text_scale: u16,
    /// "system" (follow Windows) | "on" | "off"
    pub reduce_motion: String,
    pub high_contrast: bool,
    /// "comfortable" | "compact"
    pub density: String,
    pub underline_links: bool,
    /// Rail tabs not shown (Settings and Help are always shown).
    pub hidden_tabs: Vec<String>,
}

impl Default for UiConfig {
    fn default() -> Self {
        Self {
            text_scale: 100,
            reduce_motion: "system".into(),
            high_contrast: false,
            density: "comfortable".into(),
            underline_links: false,
            hidden_tabs: vec![],
        }
    }
}

/// Why a config can't be saved: the field's path (as the Settings page names it) and a message.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct FieldError {
    pub field: String,
    pub message: String,
}

impl FieldError {
    fn new(field: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            field: field.into(),
            message: message.into(),
        }
    }
}

impl std::fmt::Display for FieldError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: {}", self.field, self.message)
    }
}

/// Model providers this build can use, in the order Settings offers them.
pub fn providers() -> Vec<&'static str> {
    let mut p = vec!["anthropic", "bedrock", "local"];
    if cfg!(feature = "embedded") {
        p.push("embedded");
    }
    p.push("none");
    p
}

/// Team threads (see team.rs).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct TeamConfig {
    /// Publish this machine's thread handovers when you push. Teammates' handovers are always
    /// readable if your repo has them.
    pub share: bool,
}

impl Default for TeamConfig {
    fn default() -> Self {
        Self { share: true }
    }
}

/// Machine-wide rules an administrator sets in `%ProgramData%\Gizmo\policy.toml`. They win over
/// each user's config.toml. A missing file allows everything.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Policy {
    /// Screen text (OCR) may be captured.
    pub allow_ocr: bool,
    /// Thread handovers may be pushed to git remotes.
    pub allow_team_share: bool,
    /// Captures are kept at most this many days (0: no limit).
    pub max_retention_days: u32,
}

impl Default for Policy {
    fn default() -> Self {
        Self {
            allow_ocr: true,
            allow_team_share: true,
            max_retention_days: 0,
        }
    }
}

impl Policy {
    pub fn path() -> Option<PathBuf> {
        std::env::var_os("ProgramData").map(|d| PathBuf::from(d).join("Gizmo").join("policy.toml"))
    }

    /// The policy file, or the permissive default. An unreadable file denies OCR and sharing.
    pub fn load() -> Self {
        let Some(path) = Self::path() else {
            return Self::default();
        };
        match std::fs::read_to_string(&path) {
            Err(_) => Self::default(),
            Ok(raw) => toml::from_str(&raw).unwrap_or_else(|e| {
                tracing::warn!(
                    "{}: {e}; OCR and team sharing off until it's fixed",
                    path.display()
                );
                Self {
                    allow_ocr: false,
                    allow_team_share: false,
                    max_retention_days: 0,
                }
            }),
        }
    }
}

/// Local code index. Repos are also discovered from agent hooks and git commits.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct CodeConfig {
    pub enabled: bool,
    /// Extra repos to index (any path inside a git repo).
    pub roots: Vec<String>,
    /// Seconds between incremental re-index passes.
    pub reindex_secs: u64,
    /// Token budget for context injected on each agent prompt.
    pub prompt_budget_tokens: usize,
}

impl Default for CodeConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            roots: vec![],
            reindex_secs: 60,
            prompt_budget_tokens: 1800,
        }
    }
}

/// Global hotkeys, e.g. "ctrl+alt+Space", "shift+alt+KeyK". Empty disables one.
/// Defaults avoid VS Code / IntelliJ / Office bindings.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct HotkeyConfig {
    pub open: String,
    pub stash_clipboard: String,
}

impl Default for HotkeyConfig {
    fn default() -> Self {
        Self {
            open: "ctrl+alt+Space".into(),
            stash_clipboard: "ctrl+alt+KeyK".into(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct CaptureConfig {
    pub enabled: bool,
    /// How often to sample the foreground window and clipboard.
    pub poll_ms: u64,
    /// Seconds of no keyboard/mouse input before you're treated as idle.
    pub idle_after_secs: u64,
    /// Capture clipboard text (subject to privacy rules).
    pub clipboard: bool,
    /// Ignore clipboard text longer than this (characters).
    pub clipboard_max_chars: usize,
    /// Read the text in each window you switch to with on-device Windows OCR (nothing leaves
    /// the machine). Runs in a short-lived child process; the same window is re-read at most
    /// once a minute. Excluded apps and titles are never read.
    pub ocr: bool,
    /// Keep at most this many characters of OCR text per window.
    pub ocr_max_chars: usize,
    /// Forget unpinned captures older than this many days (0: keep everything).
    pub retention_days: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct PrivacyConfig {
    /// Process names (case-insensitive, without path) that are never captured.
    pub exclude_apps: Vec<String>,
    /// Window titles containing any of these (case-insensitive) are never captured.
    pub exclude_title_contains: Vec<String>,
    /// Regexes whose matches are replaced with [REDACTED] before anything is stored.
    pub redact_patterns: Vec<String>,
    /// Send captured content to an LLM automatically (enrichment). Off by default:
    /// the model is only called when you click an action.
    pub auto_enrich: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct LlmConfig {
    /// "anthropic" | "bedrock" | "local" | "embedded" | "none"
    pub provider: String,
    pub anthropic: AnthropicConfig,
    pub bedrock: BedrockConfig,
    pub local: LocalConfig,
    pub embedded: EmbeddedConfig,
    pub max_tokens: i32,
    pub temperature: f32,
    /// US dollars per million tokens, for a model Gizmo has no list price for (a Bedrock
    /// application inference profile ARN, say). 0 uses the built-in Claude API list prices.
    pub price_input_per_mtok: f64,
    pub price_output_per_mtok: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct AnthropicConfig {
    /// Claude API model ID, e.g. claude-sonnet-5-5 or claude-haiku-5-5.
    pub model: String,
    /// Legacy. Prefer saving the key in Settings (Credential Manager), which wins over this;
    /// leave empty to fall back to ANTHROPIC_API_KEY from the environment.
    pub api_key: String,
    pub base_url: String,
}

impl Default for AnthropicConfig {
    fn default() -> Self {
        Self {
            model: "claude-sonnet-5-5".into(),
            api_key: String::new(),
            base_url: "https://api.anthropic.com".into(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct BedrockConfig {
    pub region: String,
    /// Optional named profile from ~/.aws/config (SSO etc.). Empty = default chain.
    pub aws_profile: String,
    /// Application inference profile ARN (or a model / system profile ID) for chat.
    pub chat_model: String,
    /// Optional AIP ARN / model ID for embeddings (e.g. Titan Text Embeddings V2).
    pub embed_model: String,
    /// Some older models (e.g. Titan Text G1) reject system prompts in Converse.
    /// When true, the system prompt is folded into the first user message.
    pub fold_system_prompt: bool,
    /// AWS access portal URL to sign in with from Settings (IAM Identity Center), e.g.
    /// https://my-company.awsapps.com/start. When set, Gizmo keeps `[profile gizmo]` and
    /// `[sso-session gizmo]` in ~/.aws/config and uses that profile.
    pub sso_start_url: String,
    /// Region of the access portal (required with `sso_start_url`).
    pub sso_region: String,
    /// The account and role (permission set) to call Bedrock with, chosen after signing in.
    pub sso_account_id: String,
    pub sso_role_name: String,
    /// What `aws_profile` was before Gizmo's sign-in took it over; put back when
    /// `sso_start_url` is cleared.
    pub previous_aws_profile: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct LocalConfig {
    /// Any OpenAI-compatible server: llama.cpp `llama-server`, Ollama, Foundry Local, LM Studio.
    pub base_url: String,
    pub model: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
#[derive(Default)]
pub struct EmbeddedConfig {
    /// Path to a GGUF file, e.g. qwen2.5-1.5b-instruct-q4_k_m.gguf
    pub gguf_path: String,
    /// Path to the matching tokenizer.json
    pub tokenizer_path: String,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            port: 7878,
            capture: CaptureConfig::default(),
            privacy: PrivacyConfig::default(),
            llm: LlmConfig::default(),
            hotkeys: HotkeyConfig::default(),
            code: CodeConfig::default(),
            team: TeamConfig::default(),
            ui: UiConfig::default(),
        }
    }
}

impl Default for CaptureConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            poll_ms: 1500,
            idle_after_secs: 180,
            clipboard: true,
            clipboard_max_chars: 20_000,
            ocr: true,
            ocr_max_chars: 8_000,
            retention_days: 90,
        }
    }
}

impl Default for PrivacyConfig {
    fn default() -> Self {
        Self {
            exclude_apps: vec![
                "keepass.exe".into(),
                "keepassxc.exe".into(),
                "1password.exe".into(),
                "bitwarden.exe".into(),
                "credentialuibroker.exe".into(),
                "lockapp.exe".into(),
            ],
            exclude_title_contains: vec![
                "inprivate".into(),        // Edge
                "incognito".into(),        // Chrome
                "private browsing".into(), // Firefox
                "password".into(),
            ],
            redact_patterns: vec![
                // US SSN
                r"\b\d{3}-\d{2}-\d{4}\b".into(),
                // Payment card-ish digit runs
                r"\b(?:\d[ -]?){13,19}\b".into(),
                // AWS access key IDs
                r"\b(?:AKIA|ASIA)[A-Z0-9]{16}\b".into(),
                // Bearer tokens / JWTs
                r"\beyJ[A-Za-z0-9_-]{10,}\.[A-Za-z0-9_-]{10,}\.[A-Za-z0-9_-]{10,}\b".into(),
                // key=value secrets
                r"(?i)\b(password|passwd|secret|api[_-]?key|token)\s*[:=]\s*\S+".into(),
            ],
            auto_enrich: false,
        }
    }
}

impl Default for LlmConfig {
    fn default() -> Self {
        Self {
            provider: "bedrock".into(),
            anthropic: AnthropicConfig::default(),
            bedrock: BedrockConfig::default(),
            local: LocalConfig::default(),
            embedded: EmbeddedConfig::default(),
            // Current Claude models think by default and thinking counts toward this limit.
            max_tokens: 4000,
            temperature: 0.2,
            price_input_per_mtok: 0.0,
            price_output_per_mtok: 0.0,
        }
    }
}

impl BedrockConfig {
    /// No inference profile chosen yet: empty, or the placeholder older versions wrote.
    pub fn chat_model_unset(&self) -> bool {
        let m = self.chat_model.trim();
        m.is_empty() || m.ends_with("/REPLACE_ME")
    }
}

/// What Bedrock says when there's no inference profile to call.
pub const NO_INFERENCE_PROFILE: &str =
    "Set an inference profile first: in Settings, under Model, paste your application inference profile ARN.";

impl Default for BedrockConfig {
    fn default() -> Self {
        Self {
            region: "us-east-1".into(),
            aws_profile: String::new(),
            chat_model: String::new(),
            embed_model: String::new(),
            fold_system_prompt: false,
            sso_start_url: String::new(),
            sso_region: String::new(),
            sso_account_id: String::new(),
            sso_role_name: String::new(),
            previous_aws_profile: String::new(),
        }
    }
}

impl Default for LocalConfig {
    fn default() -> Self {
        Self {
            base_url: "http://127.0.0.1:8080/v1".into(),
            model: "local".into(),
        }
    }
}

pub struct Paths {
    pub config_file: PathBuf,
    pub db_file: PathBuf,
}

impl Paths {
    /// Holds the port the running Gizmo listens on, written once it's bound. A port saved in
    /// Settings waits for a restart; until then, helpers must still reach the running one.
    pub fn port_file(&self) -> PathBuf {
        self.db_file.with_file_name("port")
    }

    /// The port hooks, MCP and `gizmo commit` call: the running Gizmo's, else config.toml's.
    /// The file is `<port> <pid>`; once that process is gone (quit, crash) it no longer counts,
    /// so a port another app now holds is never used.
    pub fn helper_port(&self, configured: u16) -> u16 {
        std::fs::read_to_string(self.port_file())
            .ok()
            .and_then(|s| {
                let mut it = s.split_whitespace();
                let port = it.next()?.parse::<u16>().ok().filter(|p| *p != 0)?;
                let pid = it.next()?.parse::<u32>().ok()?;
                process_alive(pid).then_some(port)
            })
            .unwrap_or(configured)
    }

    /// Best effort: without the file, helpers fall back to config.toml's port.
    pub fn record_port(&self, port: u16) {
        let line = format!("{port} {}", std::process::id());
        if let Err(e) = std::fs::write(self.port_file(), line) {
            tracing::warn!("couldn't record the port: {e}");
        }
    }
}

/// Whether process `pid` is still running.
pub fn process_alive(pid: u32) -> bool {
    #[cfg(windows)]
    // SAFETY: the handle from OpenProcess is checked for null and closed before returning.
    unsafe {
        use windows_sys::Win32::Foundation::{CloseHandle, STILL_ACTIVE};
        use windows_sys::Win32::System::Threading::{
            GetExitCodeProcess, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION,
        };
        let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if h.is_null() {
            return false;
        }
        let mut code = 0u32;
        let ok = GetExitCodeProcess(h, &mut code) != 0;
        CloseHandle(h);
        ok && code == STILL_ACTIVE as u32
    }
    #[cfg(not(windows))]
    {
        std::path::Path::new(&format!("/proc/{pid}")).exists()
    }
}

/// Where config and data live. `GIZMO_HOME=<folder>` puts both in one folder (config.toml,
/// data\gizmo.db, data\logs), for a portable install or a second copy for testing;
/// otherwise the per-user folders (%APPDATA%\gizmo and %LOCALAPPDATA%\gizmo on Windows).
pub fn paths() -> Result<Paths> {
    if let Some(home) = std::env::var_os("GIZMO_HOME").filter(|h| !h.is_empty()) {
        return paths_in(Path::new(&home));
    }
    let dirs = ProjectDirs::from("", "", "gizmo").context("no home directory")?;
    migrate_from_cairn(&dirs);
    std::fs::create_dir_all(dirs.config_dir())?;
    std::fs::create_dir_all(dirs.data_local_dir())?;
    Ok(Paths {
        config_file: dirs.config_dir().join("config.toml"),
        db_file: dirs.data_local_dir().join("gizmo.db"),
    })
}

fn paths_in(home: &Path) -> Result<Paths> {
    let data = home.join("data");
    std::fs::create_dir_all(&data).with_context(|| format!("creating {}", data.display()))?;
    Ok(Paths {
        config_file: home.join("config.toml"),
        db_file: data.join("gizmo.db"),
    })
}

/// Gizmo was called Cairn. Move an existing Cairn install's config and database across
/// once, so nothing captured before the rename is lost. Best effort: any failure just
/// means Gizmo starts fresh, and the old folders are left untouched.
fn migrate_from_cairn(dirs: &ProjectDirs) {
    let Some(old) = ProjectDirs::from("", "", "cairn") else {
        return;
    };
    let moves = [
        (
            old.config_dir().to_path_buf(),
            dirs.config_dir().to_path_buf(),
        ),
        (
            old.data_local_dir().to_path_buf(),
            dirs.data_local_dir().to_path_buf(),
        ),
    ];
    for (from, to) in moves {
        if from == to || !from.exists() || to.exists() {
            continue;
        }
        if let Some(parent) = to.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        if std::fs::rename(&from, &to).is_ok() {
            tracing::info!("moved {} to {}", from.display(), to.display());
        }
    }
    // The database files inside keep their old names until renamed here (WAL files too).
    for suffix in ["", "-wal", "-shm"] {
        let from = dirs.data_local_dir().join(format!("cairn.db{suffix}"));
        let to = dirs.data_local_dir().join(format!("gizmo.db{suffix}"));
        if from.exists() && !to.exists() {
            let _ = std::fs::rename(from, to);
        }
    }
}

impl Config {
    /// What the administrator's policy leaves of this config.
    pub fn apply(&mut self, policy: &Policy) {
        self.capture.ocr &= policy.allow_ocr;
        self.team.share &= policy.allow_team_share;
        let max = policy.max_retention_days;
        if max > 0 && (self.capture.retention_days == 0 || self.capture.retention_days > max) {
            self.capture.retention_days = max;
        }
    }

    /// Checks what Settings is about to save, field by field; the first problem wins.
    /// Policy limits are errors here, not silently applied: the page must not offer them.
    pub fn validate(&self, policy: &Policy) -> std::result::Result<(), FieldError> {
        if self.port < 1024 {
            return Err(FieldError::new(
                "port",
                "Use a port from 1024 to 65535; lower ones need administrator rights.",
            ));
        }
        for (field, spec) in [
            ("hotkeys.open", &self.hotkeys.open),
            ("hotkeys.stash_clipboard", &self.hotkeys.stash_clipboard),
        ] {
            if let Err(e) = check_hotkey(spec) {
                return Err(FieldError::new(field, e));
            }
        }
        if self.capture.ocr && !policy.allow_ocr {
            return Err(FieldError::new(
                "capture.ocr",
                "Your administrator has turned screen text off.",
            ));
        }
        let max = policy.max_retention_days;
        if max > 0 && (self.capture.retention_days == 0 || self.capture.retention_days > max) {
            return Err(FieldError::new(
                "capture.retention_days",
                format!("Your administrator allows at most {max} days."),
            ));
        }
        if self.team.share && !policy.allow_team_share {
            return Err(FieldError::new(
                "team.share",
                "Your administrator has turned team sharing off.",
            ));
        }
        for (i, p) in self.privacy.redact_patterns.iter().enumerate() {
            if let Err(e) = regex::Regex::new(p) {
                let first = e
                    .to_string()
                    .lines()
                    .last()
                    .unwrap_or("")
                    .trim()
                    .to_string();
                return Err(FieldError::new(
                    format!("privacy.redact_patterns[{i}]"),
                    format!("Not a valid pattern: {first}"),
                ));
            }
        }
        if !providers().contains(&self.llm.provider.as_str()) {
            return Err(FieldError::new(
                "llm.provider",
                format!("Choose one of: {}.", providers().join(", ")),
            ));
        }
        let b = &self.llm.bedrock;
        for (field, check) in [
            (
                "llm.bedrock.sso_start_url",
                crate::sso::check_start_url(&b.sso_start_url),
            ),
            (
                "llm.bedrock.sso_region",
                crate::sso::check_region(&b.sso_region),
            ),
            (
                "llm.bedrock.sso_account_id",
                crate::sso::check_account_id(&b.sso_account_id),
            ),
            (
                "llm.bedrock.sso_role_name",
                crate::sso::check_role_name(&b.sso_role_name),
            ),
        ] {
            if let Err(e) = check {
                return Err(FieldError::new(field, e));
            }
        }
        if !b.sso_start_url.trim().is_empty() {
            // With a start URL, both regions go into ~/.aws/config and neither has a default.
            if b.sso_region.trim().is_empty() {
                return Err(FieldError::new(
                    "llm.bedrock.sso_region",
                    "Enter the region of your AWS access portal, like us-east-1.",
                ));
            }
            if b.region.trim().is_empty() {
                return Err(FieldError::new(
                    "llm.bedrock.region",
                    "Enter the Bedrock region, like us-east-1.",
                ));
            }
            if let Err(e) = crate::sso::check_region(&b.region) {
                return Err(FieldError::new("llm.bedrock.region", e));
            }
        }
        if !(90..=150).contains(&self.ui.text_scale) {
            return Err(FieldError::new(
                "ui.text_scale",
                "Text size is 90 to 150 percent.",
            ));
        }
        if !["system", "on", "off"].contains(&self.ui.reduce_motion.as_str()) {
            return Err(FieldError::new(
                "ui.reduce_motion",
                "Choose system, on or off.",
            ));
        }
        if !["comfortable", "compact"].contains(&self.ui.density.as_str()) {
            return Err(FieldError::new(
                "ui.density",
                "Choose comfortable or compact.",
            ));
        }
        if self
            .ui
            .hidden_tabs
            .iter()
            .any(|t| t == "settings" || t == "help")
        {
            return Err(FieldError::new(
                "ui.hidden_tabs",
                "Settings and Help can't be hidden.",
            ));
        }
        Ok(())
    }

    /// `validate` for a save from Settings. A policy-limited field the user left as it was in
    /// `before` passes (the file keeps their preference; the policy still wins when running);
    /// changing one to something the policy doesn't allow is an error.
    pub fn validate_change(
        &self,
        before: &Config,
        policy: &Policy,
    ) -> std::result::Result<(), FieldError> {
        let mut check = self.clone();
        if check.capture.ocr == before.capture.ocr {
            check.capture.ocr &= policy.allow_ocr;
        }
        if check.team.share == before.team.share {
            check.team.share &= policy.allow_team_share;
        }
        let max = policy.max_retention_days;
        if max > 0 && check.capture.retention_days == before.capture.retention_days {
            check.capture.retention_days = max;
        }
        check.validate(policy)
    }

    /// Writes this config into `path`, keeping what's already there that Gizmo doesn't manage:
    /// comments, formatting, unknown keys. `[llm.anthropic].api_key` is never written: a legacy
    /// key in the file stays as it is, and keys are saved only to Credential Manager.
    pub fn save_to(&self, path: &Path) -> Result<()> {
        let mut doc: toml_edit::DocumentMut = match std::fs::read_to_string(path) {
            Ok(raw) => raw
                .parse()
                .with_context(|| format!("parsing {}", path.display()))?,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Default::default(),
            Err(e) => return Err(e).with_context(|| format!("reading {}", path.display())),
        };
        let mut new: toml_edit::DocumentMut = toml::to_string(self)?.parse()?;
        if let Some(a) = new
            .get_mut("llm")
            .and_then(|l| l.get_mut("anthropic"))
            .and_then(|a| a.as_table_like_mut())
        {
            a.remove("api_key");
        }
        let mut next = last_position(doc.as_table()) + 1;
        merge_table(doc.as_table_mut(), new.as_table(), &mut next);
        let tmp = path.with_extension("toml.tmp");
        std::fs::write(&tmp, doc.to_string())
            .with_context(|| format!("writing {}", tmp.display()))?;
        std::fs::rename(&tmp, path).with_context(|| format!("replacing {}", path.display()))?;
        Ok(())
    }

    pub fn load_or_create(path: &Path) -> Result<Self> {
        if path.exists() {
            let raw = std::fs::read_to_string(path)?;
            Ok(toml::from_str(&raw).with_context(|| format!("parsing {}", path.display()))?)
        } else {
            let cfg = Config::default();
            std::fs::write(path, toml::to_string_pretty(&cfg)?)?;
            tracing::info!("wrote default config to {}", path.display());
            Ok(cfg)
        }
    }
}

/// The highest table position in the file, so tables Gizmo adds go after the user's.
fn last_position(t: &toml_edit::Table) -> isize {
    t.iter()
        .filter_map(|(_, i)| i.as_table())
        .map(last_position)
        .fold(t.position().unwrap_or(0), isize::max)
}

/// A table copied from the serialized config, renumbered to sit at the end of the file.
fn placed(mut t: toml_edit::Table, next: &mut isize) -> toml_edit::Table {
    t.set_position(Some(*next));
    *next += 1;
    for (_, item) in t.iter_mut() {
        if let toml_edit::Item::Table(sub) = item {
            *sub = placed(std::mem::take(sub), next);
        }
    }
    t
}

/// Copies every key of `new` into `old`. Values that changed take the new value but keep the
/// old one's comments; tables merge recursively; keys only in `old` stay.
fn merge_table(old: &mut toml_edit::Table, new: &toml_edit::Table, next: &mut isize) {
    use toml_edit::Item;
    for (key, item) in new.iter() {
        match (old.get_mut(key), item) {
            (Some(o), Item::Table(n)) if o.is_table_like() => match o {
                Item::Table(ot) => merge_table(ot, n, next),
                // An inline table in the user's file: keep it inline.
                Item::Value(toml_edit::Value::InlineTable(it)) => {
                    let mut t = it.clone().into_table();
                    merge_table(&mut t, n, next);
                    *it = t.into_inline_table();
                }
                _ => {
                    old.insert(key, Item::Table(placed(n.clone(), next)));
                }
            },
            (None, Item::Table(n)) => {
                old.insert(key, Item::Table(placed(n.clone(), next)));
            }
            (Some(Item::Value(ov)), Item::Value(nv)) => {
                if !same_value(ov, nv) {
                    let decor = ov.decor().clone();
                    *ov = nv.clone();
                    *ov.decor_mut() = decor;
                }
            }
            _ => {
                old.insert(key, item.clone());
            }
        }
    }
}

/// Same TOML value, ignoring formatting (so `0.2` stays `0.2` and `[ "a" ]` keeps its spacing).
fn same_value(a: &toml_edit::Value, b: &toml_edit::Value) -> bool {
    let parse = |v: &toml_edit::Value| -> Option<toml::Value> {
        let s = format!("v = {}", v.clone().decorated("", ""));
        toml::from_str::<toml::Table>(&s).ok()?.remove("v")
    };
    match (parse(a), parse(b)) {
        (Some(toml::Value::Float(x)), Some(toml::Value::Float(y))) => (x as f32) == (y as f32),
        (Some(x), Some(y)) => x == y,
        _ => false,
    }
}

/// A global hotkey spec as the shell parses it; empty means "off".
fn check_hotkey(spec: &str) -> std::result::Result<(), String> {
    if spec.trim().is_empty() {
        return Ok(());
    }
    #[cfg(feature = "tray")]
    {
        spec.parse::<global_hotkey::hotkey::HotKey>()
            .map(|_| ())
            .map_err(|e| format!("Not a hotkey Gizmo understands ({e}). Try ctrl+alt+KeyK."))
    }
    #[cfg(not(feature = "tray"))]
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn helpers_prefer_the_running_port_to_a_saved_one() {
        let tmp = tempfile::tempdir().unwrap();
        let p = paths_in(tmp.path()).unwrap();
        // Nothing running yet: config.toml's port.
        assert_eq!(p.helper_port(7878), 7878);
        // Running on 7878; Settings then saved 7900, waiting for a restart.
        p.record_port(7878);
        assert_eq!(p.helper_port(7900), 7878);
        // After the restart the new one records its port.
        p.record_port(7900);
        assert_eq!(p.helper_port(7900), 7900);
        // A file that isn't a port is ignored, and so is one without a process id (older Gizmo).
        std::fs::write(p.port_file(), "nope").unwrap();
        assert_eq!(p.helper_port(7900), 7900);
        std::fs::write(p.port_file(), "7878").unwrap();
        assert_eq!(p.helper_port(7900), 7900);
    }

    #[test]
    fn a_port_left_by_a_gizmo_that_quit_is_ignored() {
        let tmp = tempfile::tempdir().unwrap();
        let p = paths_in(tmp.path()).unwrap();
        // A child that has already exited stands in for a Gizmo that quit without restarting.
        let mut child = std::process::Command::new(if cfg!(windows) { "cmd" } else { "true" })
            .args(if cfg!(windows) {
                &["/C", "exit"][..]
            } else {
                &[][..]
            })
            .spawn()
            .unwrap();
        let gone = child.id();
        child.wait().unwrap();
        std::fs::write(p.port_file(), format!("7878 {gone}")).unwrap();
        assert_eq!(p.helper_port(7900), 7900);
        assert!(process_alive(std::process::id()));
    }

    #[test]
    fn gizmo_home_keeps_config_and_data_in_one_folder() {
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path().join("g");
        let p = paths_in(&home).unwrap();
        assert_eq!(p.config_file, home.join("config.toml"));
        assert_eq!(p.db_file, home.join("data").join("gizmo.db"));
        assert!(home.join("data").is_dir());
        // A config that names only a port is a whole config.
        std::fs::write(
            &p.config_file,
            "port = 7911
",
        )
        .unwrap();
        let c = Config::load_or_create(&p.config_file).unwrap();
        assert_eq!(
            (c.port, c.capture.clipboard),
            (7911, Config::default().capture.clipboard)
        );
    }

    #[test]
    fn policy_wins_over_user_config() {
        let mut c = Config::default();
        c.capture.retention_days = 0; // user keeps everything
        c.apply(&Policy {
            allow_ocr: false,
            allow_team_share: false,
            max_retention_days: 30,
        });
        assert!(!c.capture.ocr && !c.team.share);
        assert_eq!(c.capture.retention_days, 30);

        let mut c = Config::default();
        c.capture.retention_days = 7;
        c.apply(&Policy::default());
        assert!(
            c.capture.ocr && c.team.share,
            "a missing policy allows everything"
        );
        assert_eq!(c.capture.retention_days, 7);
    }

    #[test]
    fn save_keeps_comments_and_unknown_keys() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("config.toml");
        std::fs::write(
            &path,
            "# my settings
port = 7911 # chosen port
mystery = \"kept\"

[llm]
provider = \"local\"

[llm.anthropic]
# old key, keep it
api_key = \"sk-ant-legacy\"

[extra]
answer = 42
",
        )
        .unwrap();
        let mut c = Config::load_or_create(&path).unwrap();
        c.port = 7912;
        c.llm.anthropic.api_key = String::new(); // what the API hands back: never a key
        c.ui.text_scale = 120;
        c.save_to(&path).unwrap();
        let raw = std::fs::read_to_string(&path).unwrap();
        for kept in [
            "# my settings",
            "# chosen port",
            "mystery = \"kept\"",
            "# old key, keep it",
            "api_key = \"sk-ant-legacy\"",
            "[extra]",
            "answer = 42",
        ] {
            assert!(
                raw.contains(kept),
                "lost {kept:?} in:
{raw}"
            );
        }
        let back = Config::load_or_create(&path).unwrap();
        assert_eq!(back.port, 7912);
        assert_eq!(back.ui.text_scale, 120);
        assert_eq!(back.llm.provider, "local");
        assert_eq!(back.llm.anthropic.api_key, "sk-ant-legacy");
        assert!((back.llm.temperature - 0.2).abs() < 1e-6);
        // Saving a key-less config over a file without one never writes an api_key line.
        let fresh = tmp.path().join("fresh.toml");
        Config::default().save_to(&fresh).unwrap();
        assert!(!std::fs::read_to_string(&fresh).unwrap().contains("api_key"));
    }

    fn field_err(c: &Config, policy: &Policy) -> String {
        c.validate(policy).unwrap_err().field
    }

    #[test]
    fn validate_rejects_bad_regex() {
        let mut c = Config::default();
        c.privacy.redact_patterns = vec!["(unclosed".into()];
        assert_eq!(
            field_err(&c, &Policy::default()),
            "privacy.redact_patterns[0]"
        );
        assert!(Config::default().validate(&Policy::default()).is_ok());
    }

    #[cfg(feature = "tray")]
    #[test]
    fn validate_rejects_bad_hotkey() {
        let mut c = Config::default();
        c.hotkeys.stash_clipboard = "ctrl+alt+NotAKey".into();
        assert_eq!(field_err(&c, &Policy::default()), "hotkeys.stash_clipboard");
        c.hotkeys.stash_clipboard = String::new(); // empty disables it
        assert!(c.validate(&Policy::default()).is_ok());
    }

    #[test]
    fn validate_rejects_bad_sso_fields() {
        let ok = Policy::default();
        let mut c = Config::default();
        c.llm.bedrock.sso_start_url = "https://example.awsapps.com/start".into();
        c.llm.bedrock.sso_region = "us-east-1".into();
        c.llm.bedrock.sso_account_id = "123456789012".into();
        c.llm.bedrock.sso_role_name = "Developer".into();
        assert!(c.validate(&ok).is_ok());
        for (set, field) in [
            (
                (|c| c.llm.bedrock.sso_start_url = "not a url".into()) as fn(&mut Config),
                "llm.bedrock.sso_start_url",
            ),
            (
                |c| c.llm.bedrock.sso_start_url = "https://x.example/start\n[default]".into(),
                "llm.bedrock.sso_start_url",
            ),
            (
                |c| c.llm.bedrock.sso_region = "us east".into(),
                "llm.bedrock.sso_region",
            ),
            (
                |c| c.llm.bedrock.sso_account_id = "1234".into(),
                "llm.bedrock.sso_account_id",
            ),
            (
                |c| c.llm.bedrock.sso_role_name = "Dev\nregion = x".into(),
                "llm.bedrock.sso_role_name",
            ),
            (
                |c| c.llm.bedrock.region = "us-east-1\nx = y".into(),
                "llm.bedrock.region",
            ),
            // With a start URL, neither region may be empty.
            (
                |c| c.llm.bedrock.sso_region = " ".into(),
                "llm.bedrock.sso_region",
            ),
            (
                |c| c.llm.bedrock.region = String::new(),
                "llm.bedrock.region",
            ),
        ] {
            let mut bad = c.clone();
            set(&mut bad);
            assert_eq!(bad.validate(&ok).unwrap_err().field, field);
        }
        // Without a start URL the regions are not this check's business.
        let mut none = Config::default();
        none.llm.bedrock.sso_region = String::new();
        none.llm.bedrock.region = String::new();
        assert!(none.validate(&ok).is_ok());
    }

    #[test]
    fn validate_rejects_low_port() {
        let c = Config {
            port: 80,
            ..Config::default()
        };
        let e = c.validate(&Policy::default()).unwrap_err();
        assert_eq!(e.field, "port");
        assert!(!e.message.is_empty());
    }

    #[test]
    fn validate_respects_policy_retention() {
        let policy = Policy {
            max_retention_days: 30,
            ..Policy::default()
        };
        let mut c = Config::default();
        c.capture.retention_days = 90;
        assert_eq!(field_err(&c, &policy), "capture.retention_days");
        c.capture.retention_days = 0; // keep everything: also beyond the limit
        assert_eq!(field_err(&c, &policy), "capture.retention_days");
        c.capture.retention_days = 30;
        assert!(c.validate(&policy).is_ok());

        let strict = Policy {
            allow_ocr: false,
            allow_team_share: false,
            max_retention_days: 0,
        };
        let mut c = Config::default();
        c.team.share = false;
        assert_eq!(field_err(&c, &strict), "capture.ocr");
        c.capture.ocr = false;
        c.team.share = true;
        assert_eq!(field_err(&c, &strict), "team.share");
    }

    #[test]
    fn validate_change_lets_unchanged_policy_fields_through() {
        let strict = Policy {
            allow_ocr: false,
            allow_team_share: false,
            max_retention_days: 30,
        };
        let mut before = Config::default();
        before.capture.retention_days = 0;
        let mut c = before.clone();
        c.ui.text_scale = 120;
        assert!(c.validate_change(&before, &strict).is_ok());
        let mut raised = before.clone();
        raised.capture.retention_days = 60;
        assert_eq!(
            raised.validate_change(&before, &strict).unwrap_err().field,
            "capture.retention_days"
        );
        let mut off = before.clone();
        off.capture.ocr = false;
        let mut on = off.clone();
        on.capture.ocr = true;
        assert_eq!(
            on.validate_change(&off, &strict).unwrap_err().field,
            "capture.ocr"
        );
    }

    #[test]
    fn ui_defaults() {
        let c: Config = toml::from_str("port = 7911").unwrap();
        assert_eq!(c.ui.text_scale, 100);
        assert_eq!(c.ui.reduce_motion, "system");
        assert!(!c.ui.high_contrast && !c.ui.underline_links);
        assert_eq!(c.ui.density, "comfortable");
        assert!(c.ui.hidden_tabs.is_empty());
        let mut c = Config::default();
        c.ui.text_scale = 200;
        assert_eq!(field_err(&c, &Policy::default()), "ui.text_scale");
        let mut c = Config::default();
        c.ui.density = "tiny".into();
        assert_eq!(field_err(&c, &Policy::default()), "ui.density");
        let mut c = Config::default();
        c.ui.hidden_tabs = vec!["settings".into()];
        assert_eq!(field_err(&c, &Policy::default()), "ui.hidden_tabs");
    }

    #[test]
    fn policy_file_parses_partially() {
        let p: Policy = toml::from_str("allow_ocr = false").unwrap();
        assert_eq!(
            p,
            Policy {
                allow_ocr: false,
                ..Policy::default()
            }
        );
    }
}
