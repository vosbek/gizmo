//! Model providers behind one trait. Pick one in config.toml:
//!   anthropic — Claude API; key from ANTHROPIC_API_KEY (or `[llm.anthropic].api_key`)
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

#[async_trait]
pub trait Llm: Send + Sync {
    fn name(&self) -> String;
    async fn chat(&self, system: &str, user: &str) -> Result<String>;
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
        "embedded" => Arc::new(embedded::Embedded::new(cfg)?),
        #[cfg(not(feature = "embedded"))]
        "embedded" => anyhow::bail!(
            "rebuild with `cargo build --release --features embedded` to host a model in-process"
        ),
        _ => Arc::new(NoLlm),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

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
