//! Claude via the Anthropic Messages API. The key comes from Windows Credential Manager
//! (saved from Settings), then the legacy `[llm.anthropic].api_key`, then ANTHROPIC_API_KEY,
//! so it never has to sit in config.toml.

use anyhow::{bail, Context, Result};
use async_trait::async_trait;
use serde_json::{json, Value};

use super::Llm;
use crate::config::LlmConfig;

pub struct Anthropic {
    http: reqwest::Client,
    url: String,
    key: String,
    model: String,
    max_tokens: i32,
}

impl Anthropic {
    pub fn new(cfg: &LlmConfig) -> Result<Self> {
        let key = resolve_key(
            crate::secret::get(crate::secret::ANTHROPIC_KEY),
            &cfg.anthropic.api_key,
            super::env_var("ANTHROPIC_API_KEY"),
        )
        .context("save a Claude API key in Settings, or set ANTHROPIC_API_KEY")?;
        Ok(Self {
            http: super::http_client(super::CALL_TIMEOUT, false),
            url: format!(
                "{}/v1/messages",
                cfg.anthropic.base_url.trim_end_matches('/')
            ),
            key,
            model: cfg.anthropic.model.clone(),
            max_tokens: cfg.max_tokens,
        })
    }
}

/// First non-blank of: Credential Manager, config.toml (legacy), environment.
fn resolve_key(stored: Option<String>, configured: &str, env: Option<String>) -> Option<String> {
    [stored, Some(configured.to_string()), env]
        .into_iter()
        .flatten()
        .map(|k| k.trim().to_string())
        .find(|k| !k.is_empty())
}

/// No `temperature`: current Claude models reject it, so `[llm].temperature` is ignored here.
fn request_body(model: &str, max_tokens: i32, system: &str, user: &str) -> Value {
    let mut body = json!({
        "model": model,
        "max_tokens": max_tokens,
        "messages": [{"role": "user", "content": user}],
    });
    if !system.trim().is_empty() {
        body["system"] = json!(system);
    }
    body
}

/// Joins the text blocks of a Messages API response, saying so when it was cut off or refused.
fn response_text(v: &Value) -> Result<String> {
    if let Some(err) = v.get("error") {
        bail!(
            "Claude API error: {}",
            err["message"].as_str().unwrap_or("unknown")
        );
    }
    if v["stop_reason"] == "refusal" {
        bail!("Claude declined this request");
    }
    let blocks = v["content"].as_array().context("Claude API: no content")?;
    let mut text = blocks
        .iter()
        .filter(|b| b["type"] == "text")
        .filter_map(|b| b["text"].as_str())
        .collect::<Vec<_>>()
        .join("");
    if v["stop_reason"] == "max_tokens" {
        // Thinking counts toward max_tokens, so long answers can stop short.
        text.push_str(
            "

_(Answer cut off at the length limit. Raise `[llm] max_tokens` in config.toml.)_",
        );
    }
    Ok(text)
}

#[async_trait]
impl Llm for Anthropic {
    fn name(&self) -> String {
        format!("anthropic:{}", self.model)
    }

    async fn chat(&self, system: &str, user: &str) -> Result<String> {
        Ok(self.chat_usage(system, user).await?.0)
    }

    async fn chat_usage(
        &self,
        system: &str,
        user: &str,
    ) -> Result<(String, Option<super::usage::Usage>)> {
        let body = request_body(&self.model, self.max_tokens, system, user);
        let resp = self
            .http
            .post(&self.url)
            .header("x-api-key", &self.key)
            .header("anthropic-version", "2023-06-01")
            .json(&body)
            .send()
            .await
            .context("Claude API unreachable")?;
        let status = resp.status();
        let v: Value = resp
            .json()
            .await
            .context("Claude API: unreadable response")?;
        if !status.is_success() && v.get("error").is_none() {
            bail!("Claude API returned {status}");
        }
        Ok((response_text(&v)?, usage_of(&v, &self.model)))
    }
}

/// The `usage` block of a Messages API response; `model` names the model that answered.
fn usage_of(v: &Value, asked: &str) -> Option<super::usage::Usage> {
    let u = v.get("usage")?;
    let n = |k: &str| u[k].as_i64().unwrap_or(0);
    Some(super::usage::Usage {
        model: v["model"].as_str().unwrap_or(asked).to_string(),
        input: n("input_tokens"),
        output: n("output_tokens"),
        cache_write: n("cache_creation_input_tokens"),
        cache_read: n("cache_read_input_tokens"),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stored_key_wins_then_configured_then_env_then_none() {
        assert_eq!(
            resolve_key(Some(" cred ".into()), "cfg", Some("env".into())).as_deref(),
            Some("cred")
        );
        assert_eq!(
            resolve_key(Some(" ".into()), " cfg ", Some("env".into())).as_deref(),
            Some("cfg")
        );
        assert_eq!(
            resolve_key(None, "", Some(" env ".into())).as_deref(),
            Some("env")
        );
        assert_eq!(resolve_key(None, "", Some("  ".into())), None);
        assert_eq!(resolve_key(None, "", None), None);
    }

    #[test]
    fn body_has_system_only_when_given() {
        let b = request_body("claude-haiku-5-5", 600, "be brief", "hi");
        assert_eq!(b["model"], "claude-haiku-5-5");
        assert_eq!(b["max_tokens"], 600);
        assert_eq!(b["system"], "be brief");
        assert_eq!(b["messages"][0]["role"], "user");
        assert_eq!(b["messages"][0]["content"], "hi");
        // Current Claude models reject `temperature`.
        assert!(b.get("temperature").is_none());
        assert!(request_body("m", 1, " ", "hi").get("system").is_none());
    }

    #[test]
    fn says_when_an_answer_was_cut_off() {
        let v =
            json!({"stop_reason": "max_tokens", "content": [{"type": "text", "text": "Part one"}]});
        let t = response_text(&v).unwrap();
        assert!(t.starts_with("Part one"), "{t}");
        assert!(t.contains("cut off") && t.contains("max_tokens"), "{t}");
    }

    #[test]
    fn a_refusal_is_an_error_not_an_empty_answer() {
        let v = json!({"stop_reason": "refusal", "content": []});
        assert!(response_text(&v)
            .unwrap_err()
            .to_string()
            .contains("declined"));
    }

    #[test]
    fn reads_usage_from_the_response() {
        let v = json!({"model": "claude-sonnet-5-5", "content": [],
            "usage": {"input_tokens": 12, "output_tokens": 34, "cache_read_input_tokens": 5}});
        let u = usage_of(&v, "asked").unwrap();
        assert_eq!(
            (
                u.model.as_str(),
                u.input,
                u.output,
                u.cache_write,
                u.cache_read
            ),
            ("claude-sonnet-5-5", 12, 34, 0, 5)
        );
        assert!(usage_of(&json!({"content": []}), "m").is_none());
    }

    #[test]
    fn joins_text_blocks_and_surfaces_errors() {
        let ok = json!({"content": [
            {"type": "thinking", "thinking": "hmm"},
            {"type": "text", "text": "a"},
            {"type": "text", "text": "b"}
        ]});
        assert_eq!(response_text(&ok).unwrap(), "ab");
        let err = json!({"type": "error", "error": {"type": "authentication_error", "message": "invalid x-api-key"}});
        assert!(response_text(&err)
            .unwrap_err()
            .to_string()
            .contains("invalid x-api-key"));
    }
}
