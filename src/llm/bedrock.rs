//! Amazon Bedrock via the Converse API. Works with an application inference profile ARN
//! (cost-tagged per app/team), a system inference profile ID, or a plain model ID.
//! Credentials come from the standard AWS chain (SSO profile, env, etc.).

use anyhow::{anyhow, Context, Result};
use async_trait::async_trait;
use aws_config::{BehaviorVersion, Region};
use aws_sdk_bedrockruntime::primitives::Blob;
use aws_sdk_bedrockruntime::types::{
    ContentBlock, ConversationRole, InferenceConfiguration, Message, SystemContentBlock,
};
use aws_sdk_bedrockruntime::Client;

use super::Llm;
use crate::config::LlmConfig;

/// Tests give the AWS config chain a made-up environment (a temp home, mock endpoints) and
/// clock through this, instead of changing the process environment other tests share.
#[cfg(test)]
pub(crate) type LoaderHook = std::sync::Arc<
    dyn Fn(aws_config::ConfigLoader) -> aws_config::ConfigLoader + Send + Sync + 'static,
>;
#[cfg(test)]
tokio::task_local! {
    pub(crate) static TEST_LOADER: LoaderHook;
}

pub struct Bedrock {
    client: Client,
    chat_model: String,
    embed_model: String,
    fold_system: bool,
    max_tokens: i32,
    temperature: f32,
}

impl Bedrock {
    pub async fn new(cfg: &LlmConfig) -> Result<Self> {
        let b = &cfg.bedrock;
        // Embeddings work without a chat model; `chat` says what's missing when it's called.
        if b.chat_model_unset() && b.embed_model.trim().is_empty() {
            anyhow::bail!(crate::config::NO_INFERENCE_PROFILE);
        }
        let mut loader =
            aws_config::defaults(BehaviorVersion::latest()).region(Region::new(b.region.clone()));
        #[cfg(test)]
        if let Ok(with) = TEST_LOADER.try_with(|f| f.clone()) {
            loader = with(loader);
        }
        if !b.aws_profile.is_empty() {
            loader = loader.profile_name(&b.aws_profile);
        }
        let loader = loader.timeout_config(
            aws_config::timeout::TimeoutConfig::builder()
                .connect_timeout(std::time::Duration::from_secs(10))
                .operation_timeout(super::CALL_TIMEOUT)
                .build(),
        );
        let sdk = loader.load().await;
        Ok(Self {
            client: Client::new(&sdk),
            chat_model: if b.chat_model_unset() {
                String::new()
            } else {
                b.chat_model.clone()
            },
            embed_model: b.embed_model.clone(),
            fold_system: b.fold_system_prompt,
            max_tokens: cfg.max_tokens,
            temperature: cfg.temperature,
        })
    }
}

#[async_trait]
impl Llm for Bedrock {
    fn name(&self) -> String {
        format!("bedrock:{}", short(&self.chat_model))
    }

    async fn chat(&self, system: &str, user: &str) -> Result<String> {
        Ok(self.chat_usage(system, user).await?.0)
    }

    async fn chat_usage(
        &self,
        system: &str,
        user: &str,
    ) -> Result<(String, Option<super::usage::Usage>)> {
        if self.chat_model.is_empty() {
            anyhow::bail!(crate::config::NO_INFERENCE_PROFILE);
        }
        let user_text = if self.fold_system && !system.is_empty() {
            format!("{system}\n\n---\n\n{user}")
        } else {
            user.to_string()
        };
        let msg = Message::builder()
            .role(ConversationRole::User)
            .content(ContentBlock::Text(user_text))
            .build()
            .map_err(|e| anyhow!("building message: {e}"))?;

        let mut req = self
            .client
            .converse()
            .model_id(&self.chat_model)
            .messages(msg)
            .inference_config(
                InferenceConfiguration::builder()
                    .max_tokens(self.max_tokens)
                    .temperature(self.temperature)
                    .build(),
            );
        if !self.fold_system && !system.is_empty() {
            req = req.system(SystemContentBlock::Text(system.to_string()));
        }

        let resp = req
            .send()
            .await
            .map_err(|e| match crate::sso::sign_in_problem(&e) {
                Some(sign_in) => anyhow!(sign_in),
                None => anyhow!("bedrock converse: {}", e.into_service_error()),
            })?;
        let text = resp
            .output()
            .and_then(|o| o.as_message().ok())
            .map(|m| {
                m.content()
                    .iter()
                    .filter_map(|c| c.as_text().ok().cloned())
                    .collect::<Vec<_>>()
                    .join("")
            })
            .unwrap_or_default();
        let usage = resp.usage().map(|u| super::usage::Usage {
            model: self.chat_model.clone(),
            input: i64::from(u.input_tokens()),
            output: i64::from(u.output_tokens()),
            cache_write: i64::from(u.cache_write_input_tokens().unwrap_or(0)),
            cache_read: i64::from(u.cache_read_input_tokens().unwrap_or(0)),
        });
        Ok((text, usage))
    }

    /// Titan Text Embeddings V2 request shape (works through an AIP ARN too).
    async fn embed(&self, text: &str) -> Result<Option<Vec<f32>>> {
        if self.embed_model.is_empty() {
            return Ok(None);
        }
        let body = serde_json::json!({
            "inputText": truncate(text, 20_000),
            "dimensions": 512,
            "normalize": true
        });
        let resp = self
            .client
            .invoke_model()
            .model_id(&self.embed_model)
            .content_type("application/json")
            .accept("application/json")
            .body(Blob::new(serde_json::to_vec(&body)?))
            .send()
            .await
            .map_err(|e| match crate::sso::sign_in_problem(&e) {
                Some(sign_in) => anyhow!(sign_in),
                None => anyhow!("bedrock embed: {}", e.into_service_error()),
            })?;
        let v: serde_json::Value =
            serde_json::from_slice(resp.body().as_ref()).context("embed response")?;
        let emb = v["embedding"]
            .as_array()
            .context("no embedding in response")?
            .iter()
            .filter_map(|x| x.as_f64().map(|f| f as f32))
            .collect();
        Ok(Some(emb))
    }
}

fn short(id: &str) -> &str {
    id.rsplit('/').next().unwrap_or(id)
}

fn truncate(s: &str, max_chars: usize) -> String {
    s.chars().take(max_chars).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::BedrockConfig;
    use aws_types::os_shim_internal::Env;

    /// The SDK sees a temp home and no real credentials or ~/.aws.
    async fn build_in(home: &std::path::Path, bedrock: BedrockConfig) -> Result<Bedrock> {
        let home = home.to_str().unwrap().to_string();
        let env = Env::from_slice(&[("HOME", &home), ("USERPROFILE", &home)]);
        let hook: LoaderHook = std::sync::Arc::new(move |loader| loader.env(env.clone()));
        let cfg = LlmConfig {
            provider: "bedrock".into(),
            bedrock,
            ..Default::default()
        };
        TEST_LOADER.scope(hook, Bedrock::new(&cfg)).await
    }

    #[tokio::test]
    async fn embeddings_only_builds_and_chat_asks_for_an_inference_profile() {
        let tmp = tempfile::tempdir().unwrap();
        let b = build_in(
            tmp.path(),
            BedrockConfig {
                embed_model: "amazon.titan-embed-text-v2:0".into(),
                ..Default::default()
            },
        )
        .await
        .expect("an embed model alone is enough to build");
        let e = b.chat("", "Hello?").await.unwrap_err();
        assert_eq!(e.to_string(), crate::config::NO_INFERENCE_PROFILE);
    }

    #[tokio::test]
    async fn nothing_set_fails_to_build_with_the_inference_profile_message() {
        let tmp = tempfile::tempdir().unwrap();
        let e = build_in(tmp.path(), BedrockConfig::default())
            .await
            .err()
            .expect("fails");
        assert_eq!(e.to_string(), crate::config::NO_INFERENCE_PROFILE);
    }
}
