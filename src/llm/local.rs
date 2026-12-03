//! Any OpenAI-compatible endpoint on your machine: llama.cpp `llama-server`, Ollama,
//! Foundry Local, LM Studio. Nothing leaves the box.

use anyhow::{Context, Result};
use async_trait::async_trait;
use serde_json::json;

use super::Llm;
use crate::config::LlmConfig;

pub struct Local {
    http: reqwest::Client,
    base: String,
    model: String,
    max_tokens: i32,
    temperature: f32,
}

impl Local {
    pub fn new(cfg: &LlmConfig) -> Self {
        // Corporate HTTPS_PROXY settings shouldn't capture calls to a server on this machine.
        let is_loopback = url::Url::parse(&cfg.local.base_url)
            .ok()
            .and_then(|u| {
                u.host_str()
                    .map(|h| h == "127.0.0.1" || h == "localhost" || h == "[::1]")
            })
            .unwrap_or(false);
        Self {
            http: super::http_client(super::CALL_TIMEOUT, is_loopback),
            base: cfg.local.base_url.trim_end_matches('/').to_string(),
            model: cfg.local.model.clone(),
            max_tokens: cfg.max_tokens,
            temperature: cfg.temperature,
        }
    }
}

#[async_trait]
impl Llm for Local {
    fn name(&self) -> String {
        format!("local:{}", self.model)
    }

    async fn chat(&self, system: &str, user: &str) -> Result<String> {
        Ok(self.chat_usage(system, user).await?.0)
    }

    async fn chat_usage(
        &self,
        system: &str,
        user: &str,
    ) -> Result<(String, Option<super::usage::Usage>)> {
        let body = json!({
            "model": self.model,
            "messages": [
                {"role": "system", "content": system},
                {"role": "user", "content": user}
            ],
            "max_tokens": self.max_tokens,
            "temperature": self.temperature,
            "stream": false
        });
        let v: serde_json::Value = self
            .http
            .post(format!("{}/chat/completions", self.base))
            .json(&body)
            .send()
            .await
            .context("local model unreachable — is llama-server/Ollama running?")?
            .error_for_status()?
            .json()
            .await?;
        let text = v["choices"][0]["message"]["content"]
            .as_str()
            .unwrap_or_default()
            .to_string();
        let usage = v.get("usage").map(|u| super::usage::Usage {
            model: format!("local:{}", self.model),
            input: u["prompt_tokens"].as_i64().unwrap_or(0),
            output: u["completion_tokens"].as_i64().unwrap_or(0),
            ..Default::default()
        });
        Ok((text, usage))
    }

    async fn embed(&self, text: &str) -> Result<Option<Vec<f32>>> {
        let resp = self
            .http
            .post(format!("{}/embeddings", self.base))
            .json(&json!({"model": self.model, "input": text}))
            .send()
            .await;
        let Ok(resp) = resp else { return Ok(None) };
        if !resp.status().is_success() {
            return Ok(None);
        }
        let v: serde_json::Value = resp.json().await?;
        Ok(v["data"][0]["embedding"].as_array().map(|a| {
            a.iter()
                .filter_map(|x| x.as_f64().map(|f| f as f32))
                .collect()
        }))
    }
}
