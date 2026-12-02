//! In-process model hosting with candle (pure Rust, no Python, no server).
//! Targets the Qwen2.5 Instruct GGUF family (0.5B / 1.5B / 3B, Q4_K_M runs fine on a laptop CPU).
//! Download once, point config at the .gguf and tokenizer.json, build with `--features embedded`.

use anyhow::{anyhow, Context, Result};
use async_trait::async_trait;
use candle_core::quantized::gguf_file;
use candle_core::{Device, Tensor};
use candle_transformers::generation::LogitsProcessor;
use candle_transformers::models::quantized_qwen2::ModelWeights;
use std::sync::{Arc, Mutex};
use tokenizers::Tokenizer;

use super::Llm;
use crate::config::LlmConfig;

struct Loaded {
    model: ModelWeights,
    tokenizer: Tokenizer,
    eos: u32,
}

pub struct Embedded {
    gguf: String,
    tok: String,
    max_tokens: usize,
    temperature: f64,
    // Lazily loaded on first use so startup stays instant.
    inner: Arc<Mutex<Option<Loaded>>>,
}

impl Embedded {
    pub fn new(cfg: &LlmConfig) -> Result<Self> {
        let e = &cfg.embedded;
        if e.gguf_path.is_empty() || e.tokenizer_path.is_empty() {
            anyhow::bail!("set [llm.embedded] gguf_path and tokenizer_path in config.toml");
        }
        Ok(Self {
            gguf: e.gguf_path.clone(),
            tok: e.tokenizer_path.clone(),
            max_tokens: cfg.max_tokens.max(16) as usize,
            temperature: cfg.temperature as f64,
            inner: Arc::new(Mutex::new(None)),
        })
    }
}

fn load(gguf: &str, tok: &str) -> Result<Loaded> {
    let device = Device::Cpu;
    let mut file = std::fs::File::open(gguf).with_context(|| format!("opening {gguf}"))?;
    let content = gguf_file::Content::read(&mut file).map_err(|e| anyhow!("reading gguf: {e}"))?;
    let model = ModelWeights::from_gguf(content, &mut file, &device)?;
    let tokenizer = Tokenizer::from_file(tok).map_err(|e| anyhow!("tokenizer: {e}"))?;
    let eos = tokenizer
        .token_to_id("<|im_end|>")
        .or_else(|| tokenizer.token_to_id("<|endoftext|>"))
        .context("no EOS token in tokenizer")?;
    Ok(Loaded {
        model,
        tokenizer,
        eos,
    })
}

fn generate(
    l: &mut Loaded,
    system: &str,
    user: &str,
    max_tokens: usize,
    temperature: f64,
) -> Result<String> {
    let device = Device::Cpu;
    let prompt = format!(
        "<|im_start|>system\n{system}<|im_end|>\n<|im_start|>user\n{user}<|im_end|>\n<|im_start|>assistant\n"
    );
    let tokens = l
        .tokenizer
        .encode(prompt, true)
        .map_err(|e| anyhow!("{e}"))?
        .get_ids()
        .to_vec();
    // Keep the prompt inside a modest window for small models.
    let tokens: Vec<u32> = if tokens.len() > 6000 {
        tokens[tokens.len() - 6000..].to_vec()
    } else {
        tokens
    };

    let temp = if temperature <= 0.0 {
        None
    } else {
        Some(temperature)
    };
    let mut sampler = LogitsProcessor::new(42, temp, Some(0.9));

    let input = Tensor::new(tokens.as_slice(), &device)?.unsqueeze(0)?;
    let logits = l.model.forward(&input, 0)?.squeeze(0)?;
    let mut next = sampler.sample(&logits)?;
    let mut out = Vec::new();

    for i in 0..max_tokens {
        if next == l.eos {
            break;
        }
        out.push(next);
        let input = Tensor::new(&[next], &device)?.unsqueeze(0)?;
        let logits = l.model.forward(&input, tokens.len() + i)?.squeeze(0)?;
        next = sampler.sample(&logits)?;
    }
    l.tokenizer.decode(&out, true).map_err(|e| anyhow!("{e}"))
}

#[async_trait]
impl Llm for Embedded {
    fn name(&self) -> String {
        let f = std::path::Path::new(&self.gguf)
            .file_name()
            .map(|s| s.to_string_lossy().to_string());
        format!("embedded:{}", f.unwrap_or_default())
    }

    async fn chat(&self, system: &str, user: &str) -> Result<String> {
        let (inner, gguf, tok) = (self.inner.clone(), self.gguf.clone(), self.tok.clone());
        let (system, user) = (system.to_string(), user.to_string());
        let (max_tokens, temperature) = (self.max_tokens, self.temperature);
        tokio::task::spawn_blocking(move || {
            let mut guard = inner.lock().unwrap();
            if guard.is_none() {
                tracing::info!("loading embedded model {gguf}");
                *guard = Some(load(&gguf, &tok)?);
            }
            let loaded = guard.as_mut().unwrap();
            // quantized_qwen2 drops its KV cache when index_pos == 0, so each request starts clean.
            generate(loaded, &system, &user, max_tokens, temperature)
        })
        .await?
    }
}
