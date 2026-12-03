//! What model calls cost. Every chat call goes through `Metered`, which records the tokens the
//! provider reported and an estimate in US dollars at Claude API list prices. Local and embedded
//! models cost nothing. A model Gizmo has no price for (a Bedrock application inference profile
//! ARN, say) is counted but unpriced, unless `[llm] price_input_per_mtok` / `price_output_per_mtok`
//! are set in config.toml.

use anyhow::Result;
use async_trait::async_trait;
use rusqlite::params;
use serde::Serialize;
use std::sync::Arc;

use super::Llm;
use crate::store::{now_ms, start_of_day_ms, Store};

pub const SCHEMA: &str = r#"
CREATE TABLE IF NOT EXISTS llm_usage (
  id          INTEGER PRIMARY KEY,
  ts          INTEGER NOT NULL,
  model       TEXT NOT NULL,
  input       INTEGER NOT NULL,
  output      INTEGER NOT NULL,
  cache_write INTEGER NOT NULL DEFAULT 0,
  cache_read  INTEGER NOT NULL DEFAULT 0,
  priced      INTEGER NOT NULL,    -- 0: no price known for this model
  cost_micros INTEGER NOT NULL     -- estimated US dollars × 1,000,000
);
CREATE INDEX IF NOT EXISTS llm_usage_ts ON llm_usage(ts);
"#;

/// Tokens one call used, as the provider reported them.
#[derive(Debug, Default, Clone, PartialEq)]
pub struct Usage {
    /// The model that answered, as precise as the provider knows it.
    pub model: String,
    pub input: i64,
    pub output: i64,
    pub cache_write: i64,
    pub cache_read: i64,
}

/// US dollars per million tokens.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Price {
    pub input: f64,
    pub output: f64,
    pub cache_read: f64,
    /// Haiku 5.5 charges more once a prompt passes 100K tokens: (input, output) above that.
    pub long: Option<(f64, f64)>,
}

const fn p(input: f64, output: f64, cache_read: f64) -> Price {
    Price {
        input,
        output,
        cache_read,
        long: None,
    }
}

/// Claude API list prices, most specific id first ("claude-opus-5-5" before "claude-opus-5").
const PRICES: &[(&str, Price)] = &[
    ("claude-fable-5-2", p(8.0, 40.0, 0.20)),
    ("claude-mythos-5-2", p(8.0, 40.0, 0.20)),
    ("claude-fable-5-1", p(10.0, 50.0, 0.25)),
    ("claude-mythos-5-1", p(10.0, 50.0, 0.25)),
    ("claude-fable-5", p(10.0, 50.0, 1.0)),
    ("claude-mythos-5", p(10.0, 50.0, 1.0)),
    ("claude-opus-5-5", p(4.0, 20.0, 0.20)),
    ("claude-opus-5", p(5.0, 25.0, 0.50)),
    ("claude-opus-4-8", p(5.0, 25.0, 0.50)),
    ("claude-sonnet-5-5", p(2.0, 10.0, 0.10)),
    ("claude-sonnet-5", p(2.0, 10.0, 0.20)),
    (
        "claude-haiku-5-5",
        Price {
            input: 0.10,
            output: 0.50,
            cache_read: 0.01,
            long: Some((0.50, 2.50)),
        },
    ),
];

/// Prompts longer than this are billed at Haiku 5.5's higher rate.
const LONG_PROMPT: i64 = 100_000;

/// The list price for a model id. Matches Bedrock ids too ("us.anthropic.claude-sonnet-5-5-v1:0").
pub fn price_of(model: &str) -> Option<Price> {
    let m = model.to_lowercase().replace('.', "-");
    PRICES
        .iter()
        .find(|(id, _)| {
            m.match_indices(id)
                .any(|(at, _)| !continues(&m[at + id.len()..]))
        })
        .map(|(_, p)| *p)
}

/// True when `rest` carries on the version just matched: "-5" after "claude-opus-5" is
/// Opus 5.5, while "-20260101" (a date) or "-v1:0" (Bedrock) is not.
fn continues(rest: &str) -> bool {
    let b = rest.as_bytes();
    let digit = |i: usize| b.get(i).is_some_and(u8::is_ascii_digit);
    digit(0) || (b.first() == Some(&b'-') && digit(1) && !digit(2))
}

/// Estimated cost in micro-dollars. Cache writes are billed at 1.25× input (5-minute TTL).
pub fn cost_micros(price: &Price, u: &Usage) -> i64 {
    let prompt = u.input + u.cache_write + u.cache_read;
    let (input, output) = match price.long {
        Some(long) if prompt > LONG_PROMPT => long,
        _ => (price.input, price.output),
    };
    let dollars = (u.input as f64 * input
        + u.output as f64 * output
        + u.cache_write as f64 * input * 1.25
        + u.cache_read as f64 * price.cache_read)
        / 1_000_000.0;
    (dollars * 1_000_000.0).round() as i64
}

/// How a call is priced: free for models on this machine, the override, or the list price.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Pricing {
    Free,
    Override(Price),
    List,
}

impl Pricing {
    pub fn from_config(cfg: &crate::config::LlmConfig) -> Self {
        match cfg.provider.as_str() {
            "local" | "embedded" | "none" => Pricing::Free,
            _ if cfg.price_input_per_mtok > 0.0 || cfg.price_output_per_mtok > 0.0 => {
                Pricing::Override(p(
                    cfg.price_input_per_mtok,
                    cfg.price_output_per_mtok,
                    cfg.price_input_per_mtok * 0.1,
                ))
            }
            _ => Pricing::List,
        }
    }

    /// (priced, micro-dollars) for one call.
    fn cost(self, u: &Usage) -> (bool, i64) {
        match self {
            Pricing::Free => (true, 0),
            Pricing::Override(price) => (true, cost_micros(&price, u)),
            Pricing::List => match price_of(&u.model) {
                Some(price) => (true, cost_micros(&price, u)),
                None => (false, 0),
            },
        }
    }
}

pub fn record(store: &Store, ts: i64, u: &Usage, pricing: Pricing) -> Result<()> {
    let (priced, cost) = pricing.cost(u);
    store.with_conn(|c| {
        c.execute(
            "INSERT INTO llm_usage(ts, model, input, output, cache_write, cache_read, priced, cost_micros)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
            params![ts, u.model, u.input, u.output, u.cache_write, u.cache_read, priced, cost],
        )?;
        Ok(())
    })
}

#[derive(Debug, Serialize, PartialEq)]
pub struct Period {
    pub label: &'static str,
    pub calls: i64,
    pub input: i64,
    pub output: i64,
    /// Estimated US dollars for the priced calls.
    pub cost: f64,
    /// Calls on a model with no known price; not in `cost`.
    pub unpriced: i64,
}

#[derive(Debug, Serialize)]
pub struct Summary {
    pub periods: Vec<Period>,
    /// Models used in the last 30 days, most expensive first: (model, calls, cost, priced).
    pub models: Vec<(String, i64, f64, bool)>,
}

const DAY_MS: i64 = 24 * 60 * 60 * 1000;

/// Today (since local midnight), the last 7 and 30 days, and all time.
pub fn summary(store: &Store, now: i64) -> Result<Summary> {
    let today = start_of_day_ms(now);
    let spans: [(&'static str, i64); 4] = [
        ("Today", today),
        ("Last 7 days", today - 6 * DAY_MS),
        ("Last 30 days", today - 29 * DAY_MS),
        ("All time", i64::MIN),
    ];
    store.with_conn(|c| {
        let mut periods = Vec::new();
        for (label, since) in spans {
            let (calls, input, output, micros, unpriced): (i64, i64, i64, i64, i64) = c.query_row(
                "SELECT COUNT(*), COALESCE(SUM(input + cache_write + cache_read), 0),
                        COALESCE(SUM(output), 0), COALESCE(SUM(cost_micros), 0),
                        COALESCE(SUM(priced = 0), 0)
                 FROM llm_usage WHERE ts >= ?1",
                [since],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
            )?;
            periods.push(Period {
                label,
                calls,
                input,
                output,
                cost: micros as f64 / 1_000_000.0,
                unpriced,
            });
        }
        let mut st = c.prepare(
            "SELECT model, COUNT(*), SUM(cost_micros), MIN(priced) FROM llm_usage WHERE ts >= ?1
             GROUP BY model ORDER BY SUM(cost_micros) DESC, COUNT(*) DESC LIMIT 8",
        )?;
        let models = st
            .query_map([today - 29 * DAY_MS], |r| {
                Ok((
                    r.get(0)?,
                    r.get(1)?,
                    r.get::<_, i64>(2)? as f64 / 1_000_000.0,
                    r.get(3)?,
                ))
            })?
            .collect::<rusqlite::Result<_>>()?;
        Ok(Summary { periods, models })
    })
}

/// A model whose chat calls are recorded in `llm_usage`. Recording never fails a call.
pub struct Metered {
    inner: Arc<dyn Llm>,
    store: Store,
    pricing: Pricing,
}

impl Metered {
    pub fn wrap(inner: Arc<dyn Llm>, store: Store, pricing: Pricing) -> Arc<dyn Llm> {
        Arc::new(Self {
            inner,
            store,
            pricing,
        })
    }
}

#[async_trait]
impl Llm for Metered {
    fn name(&self) -> String {
        self.inner.name()
    }

    async fn chat(&self, system: &str, user: &str) -> Result<String> {
        Ok(self.chat_usage(system, user).await?.0)
    }

    async fn chat_usage(&self, system: &str, user: &str) -> Result<(String, Option<Usage>)> {
        let (text, usage) = self.inner.chat_usage(system, user).await?;
        let u = usage.clone().unwrap_or_else(|| Usage {
            model: self.inner.name(),
            ..Usage::default()
        });
        if let Err(e) = record(&self.store, now_ms(), &u, self.pricing) {
            tracing::warn!("couldn't record model usage: {e:#}");
        }
        Ok((text, usage))
    }

    async fn embed(&self, text: &str) -> Result<Option<Vec<f32>>> {
        self.inner.embed(text).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn u(model: &str, input: i64, output: i64) -> Usage {
        Usage {
            model: model.into(),
            input,
            output,
            ..Usage::default()
        }
    }

    #[test]
    fn prices_match_api_and_bedrock_ids_without_prefix_confusion() {
        assert_eq!(price_of("claude-opus-5-5").unwrap().input, 4.0);
        assert_eq!(price_of("claude-opus-5").unwrap().input, 5.0);
        assert_eq!(price_of("claude-opus-5-20260101").unwrap().input, 5.0);
        assert_eq!(
            price_of("us.anthropic.claude-sonnet-5-5-v1:0")
                .unwrap()
                .output,
            10.0
        );
        assert_eq!(price_of("claude-fable-5-2").unwrap().input, 8.0);
        assert_eq!(price_of("claude-fable-5").unwrap().input, 10.0);
        assert!(
            price_of("arn:aws:bedrock:us-east-1:123:application-inference-profile/abc").is_none()
        );
        assert!(price_of("local:qwen").is_none());
    }

    #[test]
    fn cost_counts_input_output_and_cache_and_haiku_long_prompts() {
        // 1M in + 1M out on Sonnet 5.5: $2 + $10.
        let sonnet = price_of("claude-sonnet-5-5").unwrap();
        assert_eq!(
            cost_micros(&sonnet, &u("x", 1_000_000, 1_000_000)),
            12_000_000
        );
        let cached = Usage {
            cache_write: 1_000_000,
            cache_read: 1_000_000,
            ..u("x", 0, 0)
        };
        assert_eq!(cost_micros(&sonnet, &cached), 2_500_000 + 100_000);
        let haiku = price_of("claude-haiku-5-5").unwrap();
        assert_eq!(cost_micros(&haiku, &u("x", 100_000, 1000)), 10_000 + 500);
        assert_eq!(cost_micros(&haiku, &u("x", 100_001, 1000)), 50_001 + 2_500);
    }

    #[test]
    fn summary_buckets_by_period_and_keeps_unpriced_calls_apart() {
        let s = Store::open_in_memory().unwrap();
        let now = now_ms();
        let today = start_of_day_ms(now);
        let sonnet = "claude-sonnet-5-5";
        record(&s, now, &u(sonnet, 1_000_000, 0), Pricing::List).unwrap(); // $2 today
        record(
            &s,
            today - 3 * DAY_MS,
            &u(sonnet, 0, 100_000),
            Pricing::List,
        )
        .unwrap(); // $1, this week
        record(
            &s,
            today - 20 * DAY_MS,
            &u(sonnet, 500_000, 0),
            Pricing::List,
        )
        .unwrap(); // $1, this month
        record(
            &s,
            today - 90 * DAY_MS,
            &u(sonnet, 500_000, 0),
            Pricing::List,
        )
        .unwrap(); // $1, older
        record(&s, now, &u("arn:aws:bedrock:x", 10, 10), Pricing::List).unwrap(); // unpriced
        record(&s, now, &u("local:qwen", 10, 10), Pricing::Free).unwrap(); // free
        let sum = summary(&s, now).unwrap();
        let got: Vec<(&str, i64, f64, i64)> = sum
            .periods
            .iter()
            .map(|p| (p.label, p.calls, p.cost, p.unpriced))
            .collect();
        assert_eq!(
            got,
            [
                ("Today", 3, 2.0, 1),
                ("Last 7 days", 4, 3.0, 1),
                ("Last 30 days", 5, 4.0, 1),
                ("All time", 6, 5.0, 1),
            ]
        );
        assert_eq!(sum.periods[0].input, 1_000_020);
        assert_eq!(sum.models[0], (sonnet.to_string(), 3, 4.0, true));
        assert!(sum
            .models
            .iter()
            .any(|m| m.0 == "arn:aws:bedrock:x" && !m.3));
    }

    #[test]
    fn pricing_follows_the_provider_and_the_override() {
        let mut cfg = crate::config::LlmConfig {
            provider: "local".into(),
            ..Default::default()
        };
        assert_eq!(Pricing::from_config(&cfg), Pricing::Free);
        cfg.provider = "bedrock".into();
        assert_eq!(Pricing::from_config(&cfg), Pricing::List);
        cfg.price_input_per_mtok = 3.0;
        cfg.price_output_per_mtok = 15.0;
        let Pricing::Override(p) = Pricing::from_config(&cfg) else {
            panic!("override")
        };
        assert_eq!(
            cost_micros(&p, &u("arn:x", 1_000_000, 1_000_000)),
            18_000_000
        );
    }

    struct Fixed;
    #[async_trait]
    impl Llm for Fixed {
        fn name(&self) -> String {
            "anthropic:claude-sonnet-5-5".into()
        }
        async fn chat(&self, _: &str, _: &str) -> Result<String> {
            Ok("hi".into())
        }
        async fn chat_usage(&self, _: &str, _: &str) -> Result<(String, Option<Usage>)> {
            Ok(("hi".into(), Some(u("claude-sonnet-5-5", 1_000_000, 0))))
        }
    }

    #[tokio::test]
    async fn metered_calls_are_recorded() {
        let s = Store::open_in_memory().unwrap();
        let m = Metered::wrap(Arc::new(Fixed), s.clone(), Pricing::List);
        assert_eq!(m.chat("", "").await.unwrap(), "hi");
        assert_eq!(m.name(), "anthropic:claude-sonnet-5-5");
        let sum = summary(&s, now_ms()).unwrap();
        assert_eq!((sum.periods[0].calls, sum.periods[0].cost), (1, 2.0));
    }
}
