//! Model providers behind one trait. Pick one in config.toml:
//!   bedrock  — Converse API; `chat_model` is your application inference profile ARN
//!   local    — any OpenAI-compatible server on localhost (llama.cpp, Ollama, Foundry Local)
//!   embedded — a GGUF model hosted in-process with candle (build with `--features embedded`)

use anyhow::Result;
use async_trait::async_trait;
use std::sync::Arc;

use crate::config::LlmConfig;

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

pub async fn build(cfg: &LlmConfig) -> Result<Arc<dyn Llm>> {
    Ok(match cfg.provider.as_str() {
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
