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
        }
    }
}

impl Default for BedrockConfig {
    fn default() -> Self {
        Self {
            region: "us-east-1".into(),
            aws_profile: String::new(),
            chat_model:
                "arn:aws:bedrock:us-east-1:123456789012:application-inference-profile/REPLACE_ME"
                    .into(),
            embed_model: String::new(),
            fold_system_prompt: false,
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

#[cfg(test)]
mod tests {
    use super::*;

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
