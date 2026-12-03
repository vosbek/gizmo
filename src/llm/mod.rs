//! Model providers behind one trait. Pick one in config.toml:
//!   anthropic — Claude API; key from Credential Manager (Settings), `[llm.anthropic].api_key`, or ANTHROPIC_API_KEY
//!   bedrock  — Converse API; `chat_model` is your application inference profile ARN
//!   local    — any OpenAI-compatible server on localhost (llama.cpp, Ollama, Foundry Local)
//!   embedded — a GGUF model hosted in-process with candle (build with `--features embedded`)

use anyhow::Result;
use async_trait::async_trait;
use std::sync::Arc;

use crate::config::LlmConfig;

mod anthropic;
mod bedrock;
#[cfg(feature = "embedded")]
mod embedded;
mod local;
pub mod usage;

#[cfg(test)]
pub(crate) use bedrock::{LoaderHook, TEST_LOADER};

#[async_trait]
pub trait Llm: Send + Sync {
    fn name(&self) -> String;
    async fn chat(&self, system: &str, user: &str) -> Result<String>;
    /// `chat`, plus the tokens it used when the provider reports them. `Metered` calls this.
    async fn chat_usage(&self, system: &str, user: &str) -> Result<(String, Option<usage::Usage>)> {
        Ok((self.chat(system, user).await?, None))
    }
    /// Optional; return Ok(None) if the provider has no embedding model configured.
    async fn embed(&self, _text: &str) -> Result<Option<Vec<f32>>> {
        Ok(None)
    }
}

/// Longest a model call may take before the action fails with an error instead of spinning.
pub const CALL_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(120);

/// HTTP client for model providers: bounded connect and total time, so a stalled
/// connection fails instead of hanging the Workbench. `loopback` skips proxies.
pub fn http_client(timeout: std::time::Duration, loopback: bool) -> reqwest::Client {
    let mut b = reqwest::Client::builder()
        .connect_timeout(timeout.min(std::time::Duration::from_secs(10)))
        .timeout(timeout);
    if loopback {
        b = b.no_proxy();
    }
    b.build().unwrap_or_default()
}

pub async fn build(cfg: &LlmConfig) -> Result<Arc<dyn Llm>> {
    Ok(match cfg.provider.as_str() {
        "anthropic" => Arc::new(anthropic::Anthropic::new(cfg)?),
        "bedrock" => Arc::new(bedrock::Bedrock::new(cfg).await?),
        "local" => Arc::new(local::Local::new(cfg)),
        #[cfg(feature = "embedded")]
        // Loading the weights is slow, synchronous work: keep it off the runtime's two workers.
        "embedded" => {
            let cfg = cfg.clone();
            Arc::new(tokio::task::spawn_blocking(move || embedded::Embedded::new(&cfg)).await??)
        }
        #[cfg(not(feature = "embedded"))]
        "embedded" => anyhow::bail!(
            "rebuild with `cargo build --release --features embedded` to host a model in-process"
        ),
        _ => Arc::new(NoLlm),
    })
}

/// An environment variable, falling back on Windows to the user's saved environment
/// (HKCU\Environment). A variable set with `setx` or in Settings only reaches processes
/// started afterwards by Explorer; Gizmo started from an older shell would miss it.
pub fn env_var(name: &str) -> Option<String> {
    if let Some(v) = std::env::var(name).ok().filter(|v| !v.trim().is_empty()) {
        return Some(v);
    }
    #[cfg(windows)]
    {
        saved_user_env(name)
    }
    #[cfg(not(windows))]
    {
        None
    }
}

#[cfg(windows)]
fn saved_user_env(name: &str) -> Option<String> {
    use windows_sys::Win32::System::Registry::{RegGetValueW, HKEY_CURRENT_USER, RRF_RT_REG_SZ};
    let wide = |s: &str| s.encode_utf16().chain(Some(0)).collect::<Vec<u16>>();
    let (key, value) = (wide("Environment"), wide(name));
    let mut buf = vec![0u16; 2048];
    let mut bytes = (buf.len() * 2) as u32;
    // SAFETY: both names are NUL-terminated; `bytes` is the buffer's size in bytes.
    let rc = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            key.as_ptr(),
            value.as_ptr(),
            RRF_RT_REG_SZ,
            std::ptr::null_mut(),
            buf.as_mut_ptr().cast(),
            &mut bytes,
        )
    };
    if rc != 0 {
        return None;
    }
    let len = (bytes as usize / 2).saturating_sub(1);
    let v = String::from_utf16_lossy(&buf[..len.min(buf.len())]);
    Some(v).filter(|v| !v.trim().is_empty())
}

pub struct NoLlm;

#[async_trait]
impl Llm for NoLlm {
    fn name(&self) -> String {
        "none".into()
    }
    async fn chat(&self, _: &str, _: &str) -> Result<String> {
        anyhow::bail!("no model configured — set [llm].provider in config.toml")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(windows)]
    #[test]
    fn env_var_reads_the_saved_user_environment() {
        // TEMP is always in HKCU\Environment; a name nobody sets is absent.
        assert!(saved_user_env("TEMP").is_some());
        assert_eq!(env_var("GIZMO_SURELY_UNSET_VAR_8F3A"), None);
    }

    #[tokio::test]
    async fn http_client_gives_up_on_a_server_that_never_answers() {
        // Accepts the connection, never responds: without a timeout this hangs forever.
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            let _held = listener.accept().await;
            tokio::time::sleep(std::time::Duration::from_secs(30)).await;
        });
        let client = http_client(std::time::Duration::from_millis(300), false);
        let started = std::time::Instant::now();
        let r = client.get(format!("http://{addr}/")).send().await;
        assert!(r.unwrap_err().is_timeout());
        assert!(started.elapsed() < std::time::Duration::from_secs(5));
    }
}
