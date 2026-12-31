//! Token pricing catalog, usage record DTOs, and multi-window cost rollups.
//!
//! Honors provider telemetry availability: when included records have no token
//! data (e.g., Antigravity hooks), [`CostRollup::activity_only`] is `true`,
//! [`CostRollup::total_cost_usd`] is `None`, and [`CostRollup::display_note`]
//! carries [`ACTIVITY_ONLY_LABEL`] so UI views never display a misleading `$0.00`.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::agent::{AgentProvider, ProviderSessionKey};

/// Honest display note shown when a provider supplies activity counts without token metrics.
pub const ACTIVITY_ONLY_LABEL: &str = "Activity only · Tokens N/A";

const MS_PER_DAY: u64 = 86_400_000;

/// Per-million-token pricing entry for a model family or local runtime.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ModelPricing {
    /// Canonical lowercase identifier/prefix used for catalog matching.
    pub model_id: String,
    /// Human-readable display label for Usage breakdowns.
    pub display_name: String,
    /// USD per 1M input tokens.
    pub input_per_mtok: f64,
    /// USD per 1M output tokens.
    pub output_per_mtok: f64,
    /// USD per 1M cache-read tokens.
    pub cache_read_per_mtok: f64,
    /// USD per 1M cache-write tokens.
    pub cache_write_per_mtok: f64,
    /// `true` for zero-cost local inference models.
    pub is_local: bool,
}

impl ModelPricing {
    /// Estimates USD cost for the given 4 token buckets.
    #[must_use]
    pub fn estimate_cost_usd(
        &self,
        input_tokens: u64,
        output_tokens: u64,
        cache_read_tokens: u64,
        cache_write_tokens: u64,
    ) -> f64 {
        if self.is_local {
            return 0.0;
        }
        let scale = 1.0 / 1_000_000.0;
        let cost = (input_tokens as f64) * sanitize_rate(self.input_per_mtok) * scale
            + (output_tokens as f64) * sanitize_rate(self.output_per_mtok) * scale
            + (cache_read_tokens as f64) * sanitize_rate(self.cache_read_per_mtok) * scale
            + (cache_write_tokens as f64) * sanitize_rate(self.cache_write_per_mtok) * scale;
        if cost.is_finite() && cost >= 0.0 {
            cost
        } else {
            0.0
        }
    }
}

fn sanitize_rate(rate: f64) -> f64 {
    if rate.is_finite() && rate > 0.0 {
        rate
    } else {
        0.0
    }
}

/// Pricing catalog covering Google Antigravity and OpenCode provider models.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PricingCatalog {
    /// Ordered catalog entries.
    pub models: Vec<ModelPricing>,
}

impl Default for PricingCatalog {
    fn default() -> Self {
        Self::default_catalog()
    }
}

impl PricingCatalog {
    /// Returns the built-in reference pricing catalog covering Google Antigravity
    /// (Gemini Neon, Helium, Carbon, Hydrogen, Argon) and OpenCode provider models
    /// (Claude Opus/Sonnet/Haiku, GPT-4o/5/o3, Gemini 2.5 Pro/Flash, DeepSeek V3/R1,
    /// and local `$0` models).
    #[must_use]
    pub fn default_catalog() -> Self {
        let m = |id: &str, name: &str, input: f64, output: f64, cr: f64, cw: f64, local: bool| {
            ModelPricing {
                model_id: id.to_owned(),
                display_name: name.to_owned(),
                input_per_mtok: input,
                output_per_mtok: output,
                cache_read_per_mtok: cr,
                cache_write_per_mtok: cw,
                is_local: local,
            }
        };
        Self {
            models: vec![
                // Google Antigravity models (reference rates + Hieu-NM17/token-monitor catalog).
                m("gemini-neon", "Gemini Neon", 3.00, 15.00, 0.30, 3.75, false),
                m(
                    "gemini-4-neon",
                    "Gemini 4 Neon",
                    2.50,
                    15.00,
                    0.25,
                    0.625,
                    false,
                ),
                m(
                    "orchestrator-neon",
                    "Orchestrator Neon",
                    2.50,
                    15.00,
                    0.25,
                    0.625,
                    false,
                ),
                m(
                    "gemini-helium",
                    "Gemini Helium",
                    0.50,
                    3.00,
                    0.05,
                    0.625,
                    false,
                ),
                m(
                    "gemini-4-helium",
                    "Gemini 4 Helium",
                    0.40,
                    2.00,
                    0.04,
                    0.10,
                    false,
                ),
                m(
                    "gemini-4-helix",
                    "Gemini 4 Helix",
                    0.40,
                    2.00,
                    0.04,
                    0.10,
                    false,
                ),
                m(
                    "gemini-carbon",
                    "Gemini Carbon",
                    1.25,
                    10.00,
                    0.125,
                    1.56,
                    false,
                ),
                m(
                    "gemini-4-carbon",
                    "Gemini 4 Carbon",
                    3.00,
                    15.00,
                    0.30,
                    3.75,
                    false,
                ),
                m(
                    "orchestrator-carbon",
                    "Orchestrator Carbon",
                    3.00,
                    15.00,
                    0.30,
                    3.75,
                    false,
                ),
                m(
                    "gemini-hydrogen",
                    "Gemini Hydrogen",
                    0.30,
                    2.50,
                    0.03,
                    0.375,
                    false,
                ),
                m(
                    "gemini-4-hydrogen",
                    "Gemini 4 Hydrogen",
                    1.00,
                    5.00,
                    0.10,
                    0.25,
                    false,
                ),
                m(
                    "gemini-argon",
                    "Gemini Argon",
                    5.00,
                    25.00,
                    0.50,
                    6.25,
                    false,
                ),
                m(
                    "gemini-4-argon",
                    "Gemini 4 Argon",
                    5.00,
                    25.00,
                    0.50,
                    6.25,
                    false,
                ),
                m(
                    "orchestrator-argon",
                    "Orchestrator Argon",
                    5.00,
                    25.00,
                    0.50,
                    6.25,
                    false,
                ),
                m(
                    "orchestrator-opus",
                    "Orchestrator Opus",
                    5.00,
                    25.00,
                    0.50,
                    6.25,
                    false,
                ),
                // token-monitor Antigravity placeholder IDs
                m(
                    "model_placeholder_m26",
                    "Claude Opus 4.6",
                    5.00,
                    25.00,
                    0.50,
                    6.25,
                    false,
                ),
                m(
                    "model_placeholder_m35",
                    "Claude Sonnet 4.6",
                    3.00,
                    15.00,
                    0.30,
                    3.75,
                    false,
                ),
                m(
                    "model_placeholder_m37",
                    "Gemini 3.1 Pro",
                    2.00,
                    12.00,
                    0.20,
                    0.50,
                    false,
                ),
                m(
                    "model_placeholder_m47",
                    "Gemini 3.1 Pro",
                    2.00,
                    12.00,
                    0.20,
                    0.50,
                    false,
                ),
                m(
                    "model_placeholder_m48",
                    "Gemini 3 Flash",
                    0.50,
                    3.00,
                    0.05,
                    0.125,
                    false,
                ),
                m(
                    "model_placeholder_m18",
                    "Gemini 2.5 Flash",
                    0.30,
                    2.50,
                    0.075,
                    0.0,
                    false,
                ),
                m(
                    "model_placeholder_m41",
                    "Gemini 2.5 Flash Lite",
                    0.10,
                    0.40,
                    0.01,
                    0.025,
                    false,
                ),
                m(
                    "model_placeholder_m19",
                    "GPT-OSS 120B",
                    0.15,
                    0.60,
                    0.015,
                    0.0,
                    false,
                ),
                // Anthropic Claude family
                m(
                    "claude-opus",
                    "Claude Opus",
                    15.00,
                    75.00,
                    1.50,
                    18.75,
                    false,
                ),
                m(
                    "claude-sonnet",
                    "Claude Sonnet",
                    3.00,
                    15.00,
                    0.30,
                    3.75,
                    false,
                ),
                m(
                    "claude-haiku",
                    "Claude Haiku",
                    0.80,
                    4.00,
                    0.08,
                    1.00,
                    false,
                ),
                // OpenAI family
                m("gpt-5", "GPT-5", 1.25, 10.00, 0.125, 0.0, false),
                m("gpt-4o-mini", "GPT-4o mini", 0.15, 0.60, 0.075, 0.0, false),
                m("gpt-4o", "GPT-4o", 2.50, 10.00, 1.25, 0.0, false),
                m("o3-mini", "o3-mini", 1.10, 4.40, 0.55, 0.0, false),
                m("o3", "o3", 2.00, 8.00, 0.50, 0.0, false),
                // Google Gemini 3 & 2.5 families
                m(
                    "gemini-3.1-flash-low",
                    "Gemini 3.1 Flash Low",
                    0.10,
                    0.40,
                    0.01,
                    0.025,
                    false,
                ),
                m(
                    "gemini-3-flash-low",
                    "Gemini 3 Flash Low",
                    0.10,
                    0.40,
                    0.01,
                    0.025,
                    false,
                ),
                m(
                    "gemini-3.1-flash",
                    "Gemini 3.1 Flash",
                    0.50,
                    3.00,
                    0.05,
                    0.125,
                    false,
                ),
                m(
                    "gemini-3-flash",
                    "Gemini 3 Flash",
                    0.50,
                    3.00,
                    0.05,
                    0.125,
                    false,
                ),
                m(
                    "gemini-3.1-pro",
                    "Gemini 3.1 Pro",
                    2.00,
                    12.00,
                    0.20,
                    0.50,
                    false,
                ),
                m(
                    "gemini-3-pro",
                    "Gemini 3 Pro",
                    2.00,
                    12.00,
                    0.20,
                    0.50,
                    false,
                ),
                m(
                    "gemini-2.5-flash-lite",
                    "Gemini 2.5 Flash Lite",
                    0.10,
                    0.40,
                    0.01,
                    0.025,
                    false,
                ),
                m(
                    "gemini-2.5-pro",
                    "Gemini 2.5 Pro",
                    1.25,
                    10.00,
                    0.31,
                    0.0,
                    false,
                ),
                m(
                    "gemini-2.5-flash",
                    "Gemini 2.5 Flash",
                    0.30,
                    2.50,
                    0.075,
                    0.0,
                    false,
                ),
                // DeepSeek family
                m("deepseek-v3", "DeepSeek V3", 0.27, 1.10, 0.07, 0.0, false),
                m("deepseek-chat", "DeepSeek V3", 0.27, 1.10, 0.07, 0.0, false),
                m("deepseek-r1", "DeepSeek R1", 0.55, 2.19, 0.14, 0.0, false),
                m(
                    "deepseek-reasoner",
                    "DeepSeek R1",
                    0.55,
                    2.19,
                    0.14,
                    0.0,
                    false,
                ),
                // Local zero-cost providers
                m("ollama/", "Local (Ollama)", 0.0, 0.0, 0.0, 0.0, true),
                m("lmstudio/", "Local (LM Studio)", 0.0, 0.0, 0.0, 0.0, true),
                m("local/", "Local Model", 0.0, 0.0, 0.0, 0.0, true),
                m("local", "Local Model", 0.0, 0.0, 0.0, 0.0, true),
            ],
        }
    }

    /// Merges pricing entries from `Hieu-NM17/token-monitor`'s `pricing-cache.json`
    /// (`{ "catalog": { "models": { "<key>": { "input_per_1m": ..., ... } } } }`).
    /// Returns the number of valid model entries inserted or updated.
    pub fn merge_token_monitor_cache_json(&mut self, raw: &str) -> usize {
        const MAX_CACHE_ENTRIES: usize = 512;
        const MAX_RATE_USD: f64 = 1_000.0;
        let Ok(doc) = serde_json::from_str::<serde_json::Value>(raw) else {
            return 0;
        };
        let Some(models_obj) = doc
            .get("catalog")
            .and_then(|c| c.get("models"))
            .and_then(serde_json::Value::as_object)
        else {
            return 0;
        };
        let valid_rate = |v: Option<&serde_json::Value>| -> Option<f64> {
            let n = v.and_then(serde_json::Value::as_f64)?;
            (n.is_finite() && (0.0..=MAX_RATE_USD).contains(&n)).then_some(n)
        };
        let mut updated = 0usize;
        for (raw_key, val) in models_obj.iter().take(MAX_CACHE_ENTRIES) {
            let key = raw_key.trim().to_ascii_lowercase();
            if key.is_empty() || key.len() > 128 {
                continue;
            }
            let Some(obj) = val.as_object() else {
                continue;
            };
            let Some(input) = valid_rate(
                obj.get("input_per_1m")
                    .or_else(|| obj.get("input_per_mtok")),
            ) else {
                continue;
            };
            let Some(output) = valid_rate(
                obj.get("output_per_1m")
                    .or_else(|| obj.get("output_per_mtok")),
            ) else {
                continue;
            };
            let cache_read = valid_rate(
                obj.get("cache_read_per_1m")
                    .or_else(|| obj.get("cache_read_per_mtok")),
            )
            .unwrap_or(0.0);
            let cache_write = valid_rate(
                obj.get("cache_write_per_1m")
                    .or_else(|| obj.get("cache_write_per_mtok")),
            )
            .unwrap_or(0.0);
            let display_name = obj
                .get("display_name")
                .and_then(serde_json::Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or(raw_key)
                .to_owned();
            let entry = ModelPricing {
                model_id: key.clone(),
                display_name,
                input_per_mtok: input,
                output_per_mtok: output,
                cache_read_per_mtok: cache_read,
                cache_write_per_mtok: cache_write,
                is_local: input == 0.0 && output == 0.0 && cache_read == 0.0 && cache_write == 0.0,
            };
            if let Some(existing) = self.models.iter_mut().find(|m| m.model_id == key) {
                *existing = entry;
            } else if self.models.len() < MAX_CACHE_ENTRIES + 64 {
                self.models.push(entry);
            } else {
                continue;
            }
            updated += 1;
        }
        updated
    }

    /// Finds the best matching pricing entry for a provider model string.
    ///
    /// Performs case-insensitive exact match first, then strips provider namespaces
    /// (e.g., `anthropic/claude-sonnet-4` -> `claude-sonnet-4`) and picks the longest
    /// matching catalog identifier so specific entries (`gpt-4o-mini`, `o3-mini`)
    /// beat shorter prefixes (`gpt-4o`, `o3`).
    #[must_use]
    pub fn lookup(&self, model: &str) -> Option<&ModelPricing> {
        let key = model.trim().to_ascii_lowercase();
        if key.is_empty() {
            return None;
        }
        if let Some(exact) = self.models.iter().find(|entry| entry.model_id == key) {
            return Some(exact);
        }
        // Check local provider prefixes before stripping namespaces.
        if key.starts_with("ollama/") || key.starts_with("lmstudio/") || key.starts_with("local/") {
            if let Some(local) = self
                .models
                .iter()
                .find(|entry| entry.is_local && key.starts_with(&entry.model_id))
            {
                return Some(local);
            }
        }
        let bare = key.rsplit('/').next().unwrap_or(key.as_str());
        self.models
            .iter()
            .filter(|entry| {
                if entry.model_id.ends_with('/') {
                    return false;
                }
                if entry.model_id == "local" {
                    return bare == "local";
                }
                matches_model_token(bare, &entry.model_id)
            })
            .max_by_key(|entry| entry.model_id.len())
    }

    /// Estimates USD cost for `model` and token counts, returning `None` if unknown.
    #[must_use]
    pub fn estimate_usd(
        &self,
        model: &str,
        input_tokens: u64,
        output_tokens: u64,
        cache_read_tokens: u64,
        cache_write_tokens: u64,
    ) -> Option<f64> {
        self.lookup(model).map(|p| {
            p.estimate_cost_usd(
                input_tokens,
                output_tokens,
                cache_read_tokens,
                cache_write_tokens,
            )
        })
    }
}

fn matches_model_token(bare: &str, pattern: &str) -> bool {
    let Some(rest) = bare.strip_prefix(pattern) else {
        // Also match e.g. `google-gemini-neon` or `antigravity-argon`.
        return bare.contains(pattern) && pattern.len() >= 5;
    };
    rest.is_empty()
        || matches!(
            rest.as_bytes().first(),
            Some(b'-' | b'_' | b'.' | b':' | b' ')
        )
}

/// Normalized usage/activity record from hooks or OpenCode storage.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct UsageRecord {
    /// Originating provider.
    pub provider: AgentProvider,
    /// Provider-native session identifier.
    pub session_id: String,
    /// Optional message ID for deduplication.
    #[serde(default)]
    pub message_id: Option<String>,
    /// Optional model identifier.
    #[serde(default)]
    pub model: Option<String>,
    /// Timestamp in Unix epoch milliseconds.
    pub ts_ms: u64,
    /// Non-cached input tokens.
    #[serde(default)]
    pub input_tokens: u64,
    /// Output tokens generated.
    #[serde(default)]
    pub output_tokens: u64,
    /// Cache-read input tokens.
    #[serde(default)]
    pub cache_read_tokens: u64,
    /// Cache-write input tokens.
    #[serde(default)]
    pub cache_write_tokens: u64,
    /// Provider-reported USD cost when available.
    #[serde(default)]
    pub reported_cost_usd: Option<f64>,
    /// `true` when this record carries genuine token telemetry; `false` for activity-only rows.
    #[serde(default = "default_tokens_available")]
    pub tokens_available: bool,
    /// Tool invocations recorded by this entry.
    #[serde(default)]
    pub tool_calls: u32,
}

const fn default_tokens_available() -> bool {
    true
}

impl UsageRecord {
    /// Returns the saturating sum of all four token buckets.
    #[must_use]
    pub const fn total_tokens(&self) -> u64 {
        self.input_tokens
            .saturating_add(self.output_tokens)
            .saturating_add(self.cache_read_tokens)
            .saturating_add(self.cache_write_tokens)
    }
}

/// Aggregation range for the Usage tab.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CostWindow {
    /// Currently selected session only.
    Session,
    /// Trailing 24 hours.
    #[default]
    Today,
    /// Trailing 7 days.
    Days7,
    /// Trailing 30 days.
    Days30,
}

impl CostWindow {
    /// Returns the rolling lookback window in milliseconds, or `None` for [`Self::Session`].
    #[must_use]
    pub const fn duration_ms(&self) -> Option<u64> {
        match self {
            Self::Session => None,
            Self::Today => Some(MS_PER_DAY),
            Self::Days7 => Some(MS_PER_DAY * 7),
            Self::Days30 => Some(MS_PER_DAY * 30),
        }
    }
}

/// Per-model aggregated token and cost metrics.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ModelCostBreakdown {
    /// Model identifier (or `"unknown"`).
    pub model: String,
    /// Aggregated non-cached input tokens.
    pub input_tokens: u64,
    /// Aggregated output tokens.
    pub output_tokens: u64,
    /// Aggregated cache-read tokens.
    pub cache_read_tokens: u64,
    /// Aggregated cache-write tokens.
    pub cache_write_tokens: u64,
    /// Total USD cost (reported or catalog-estimated).
    pub cost_usd: f64,
    /// Number of aggregated records.
    pub record_count: u32,
}

impl ModelCostBreakdown {
    /// Returns the saturating sum across all token buckets.
    #[must_use]
    pub const fn total_tokens(&self) -> u64 {
        self.input_tokens
            .saturating_add(self.output_tokens)
            .saturating_add(self.cache_read_tokens)
            .saturating_add(self.cache_write_tokens)
    }
}

/// Aggregated usage and cost summary for a [`CostWindow`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CostRollup {
    /// Window over which records were aggregated.
    pub window: CostWindow,
    /// Optional provider filter applied.
    pub provider_filter: Option<AgentProvider>,
    /// Total non-cached input tokens.
    pub total_input_tokens: u64,
    /// Total output tokens.
    pub total_output_tokens: u64,
    /// Total cache-read tokens.
    pub total_cache_read_tokens: u64,
    /// Total cache-write tokens.
    pub total_cache_write_tokens: u64,
    /// Total USD cost, or `None` when [`Self::activity_only`] is `true`.
    pub total_cost_usd: Option<f64>,
    /// Total tool invocations.
    pub total_tool_calls: u64,
    /// Distinct session count included in this rollup.
    pub session_count: u32,
    /// Total record count included in this rollup.
    pub record_count: u32,
    /// `true` when included telemetry has no token/cost measurements.
    pub activity_only: bool,
    /// Honest UI label populated with [`ACTIVITY_ONLY_LABEL`] when `activity_only` is `true`.
    pub display_note: Option<String>,
    /// Per-model breakdown sorted descending by cost, then tokens.
    pub by_model: Vec<ModelCostBreakdown>,
}

impl CostRollup {
    /// Returns the saturating sum across all four token buckets.
    #[must_use]
    pub const fn total_tokens(&self) -> u64 {
        self.total_input_tokens
            .saturating_add(self.total_output_tokens)
            .saturating_add(self.total_cache_read_tokens)
            .saturating_add(self.total_cache_write_tokens)
    }

    /// Computes a [`CostRollup`] from raw records over `window`.
    ///
    /// When `provider_filter` is `Some(AgentProvider::Antigravity)` and no records
    /// provide token telemetry (or when no included record has `tokens_available == true`),
    /// `activity_only` is set to `true`, `total_cost_usd` is `None`, and `display_note`
    /// is set to [`ACTIVITY_ONLY_LABEL`].
    #[must_use]
    pub fn compute_rollup(
        records: &[UsageRecord],
        catalog: &PricingCatalog,
        window: CostWindow,
        now_ms: u64,
        provider_filter: Option<AgentProvider>,
        active_session: Option<&ProviderSessionKey>,
    ) -> Self {
        let cutoff_ms = window.duration_ms().map(|dur| now_ms.saturating_sub(dur));

        let mut total_input = 0_u64;
        let mut total_output = 0_u64;
        let mut total_cache_read = 0_u64;
        let mut total_cache_write = 0_u64;
        let mut total_cost = 0.0_f64;
        let mut total_tool_calls = 0_u64;
        let mut record_count = 0_u32;
        let mut any_tokens = false;
        let mut sessions = std::collections::BTreeSet::new();
        let mut by_model_map: BTreeMap<String, ModelCostBreakdown> = BTreeMap::new();

        for rec in records {
            if let Some(filter) = provider_filter {
                if rec.provider != filter {
                    continue;
                }
            }
            if window == CostWindow::Session {
                if let Some(target) = active_session {
                    if rec.provider != target.provider || rec.session_id != target.session_id {
                        continue;
                    }
                }
            } else if let Some(cutoff) = cutoff_ms {
                if rec.ts_ms < cutoff || rec.ts_ms > now_ms {
                    continue;
                }
            }

            record_count = record_count.saturating_add(1);
            total_tool_calls = total_tool_calls.saturating_add(u64::from(rec.tool_calls));
            sessions.insert((rec.provider, rec.session_id.as_str()));

            if rec.tokens_available {
                any_tokens = true;
                total_input = total_input.saturating_add(rec.input_tokens);
                total_output = total_output.saturating_add(rec.output_tokens);
                total_cache_read = total_cache_read.saturating_add(rec.cache_read_tokens);
                total_cache_write = total_cache_write.saturating_add(rec.cache_write_tokens);

                let model_key = rec
                    .model
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .unwrap_or("unknown")
                    .to_owned();
                let cost = rec
                    .reported_cost_usd
                    .filter(|c| c.is_finite() && *c >= 0.0)
                    .or_else(|| {
                        catalog.estimate_usd(
                            &model_key,
                            rec.input_tokens,
                            rec.output_tokens,
                            rec.cache_read_tokens,
                            rec.cache_write_tokens,
                        )
                    })
                    .unwrap_or(0.0);
                total_cost += cost;

                let entry =
                    by_model_map
                        .entry(model_key.clone())
                        .or_insert_with(|| ModelCostBreakdown {
                            model: model_key,
                            input_tokens: 0,
                            output_tokens: 0,
                            cache_read_tokens: 0,
                            cache_write_tokens: 0,
                            cost_usd: 0.0,
                            record_count: 0,
                        });
                entry.input_tokens = entry.input_tokens.saturating_add(rec.input_tokens);
                entry.output_tokens = entry.output_tokens.saturating_add(rec.output_tokens);
                entry.cache_read_tokens = entry
                    .cache_read_tokens
                    .saturating_add(rec.cache_read_tokens);
                entry.cache_write_tokens = entry
                    .cache_write_tokens
                    .saturating_add(rec.cache_write_tokens);
                entry.cost_usd += cost;
                entry.record_count = entry.record_count.saturating_add(1);
            }
        }

        let activity_only = if provider_filter == Some(AgentProvider::Antigravity) {
            !any_tokens
        } else {
            !any_tokens && record_count > 0
        };

        let mut by_model: Vec<ModelCostBreakdown> = by_model_map.into_values().collect();
        by_model.sort_by(|a, b| {
            b.cost_usd
                .total_cmp(&a.cost_usd)
                .then_with(|| b.total_tokens().cmp(&a.total_tokens()))
                .then_with(|| a.model.cmp(&b.model))
        });

        Self {
            window,
            provider_filter,
            total_input_tokens: total_input,
            total_output_tokens: total_output,
            total_cache_read_tokens: total_cache_read,
            total_cache_write_tokens: total_cache_write,
            total_cost_usd: if activity_only {
                None
            } else {
                Some(total_cost)
            },
            total_tool_calls,
            session_count: u32::try_from(sessions.len()).unwrap_or(u32::MAX),
            record_count,
            activity_only,
            display_note: if activity_only {
                Some(ACTIVITY_ONLY_LABEL.to_owned())
            } else {
                None
            },
            by_model,
        }
    }

    /// Computes spend pace relative to elapsed window fraction (`1.0` = on pace,
    /// `> 1.0` = burning faster than budget).
    ///
    /// Returns `None` when `activity_only`, when cost is unavailable, or when
    /// `budget_usd` or `elapsed_fraction` is non-positive or non-finite.
    #[must_use]
    pub fn usage_pace_ratio(&self, budget_usd: f64, elapsed_fraction: f64) -> Option<f64> {
        if self.activity_only {
            return None;
        }
        let cost = self.total_cost_usd?;
        if !cost.is_finite()
            || !budget_usd.is_finite()
            || budget_usd <= 0.0
            || !elapsed_fraction.is_finite()
            || elapsed_fraction <= 0.0
        {
            return None;
        }
        let frac = elapsed_fraction.min(1.0);
        let ratio = (cost / budget_usd) / frac;
        ratio.is_finite().then_some(ratio)
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;

    fn opencode_rec(
        model: &str,
        ts_ms: u64,
        input: u64,
        output: u64,
        cost: Option<f64>,
    ) -> UsageRecord {
        UsageRecord {
            provider: AgentProvider::OpenCode,
            session_id: "oc-1".to_owned(),
            message_id: None,
            model: Some(model.to_owned()),
            ts_ms,
            input_tokens: input,
            output_tokens: output,
            cache_read_tokens: 0,
            cache_write_tokens: 0,
            reported_cost_usd: cost,
            tokens_available: true,
            tool_calls: 1,
        }
    }

    #[test]
    fn catalog_covers_antigravity_gemini_models() {
        let cat = PricingCatalog::default_catalog();
        for name in [
            "gemini-neon",
            "gemini-helium",
            "gemini-carbon",
            "gemini-hydrogen",
            "gemini-argon",
        ] {
            let entry = cat.lookup(name).expect("antigravity model missing");
            assert!(!entry.is_local);
            assert!(entry.output_per_mtok > 0.0);
        }
    }

    #[test]
    fn catalog_covers_opencode_families_and_prefers_specific_match() {
        let cat = PricingCatalog::default_catalog();
        assert_eq!(
            cat.lookup("anthropic/claude-opus-4-6").unwrap().model_id,
            "claude-opus"
        );
        assert_eq!(
            cat.lookup("anthropic/claude-sonnet-4").unwrap().model_id,
            "claude-sonnet"
        );
        assert_eq!(
            cat.lookup("anthropic/claude-haiku-4.5").unwrap().model_id,
            "claude-haiku"
        );
        assert_eq!(cat.lookup("openai/gpt-5-codex").unwrap().model_id, "gpt-5");
        assert_eq!(
            cat.lookup("gpt-4o-mini-2024").unwrap().model_id,
            "gpt-4o-mini"
        );
        assert_eq!(cat.lookup("gpt-4o-2024").unwrap().model_id, "gpt-4o");
        assert_eq!(cat.lookup("o3-mini").unwrap().model_id, "o3-mini");
        assert_eq!(cat.lookup("o3").unwrap().model_id, "o3");
        assert_eq!(
            cat.lookup("google/gemini-2.5-pro").unwrap().model_id,
            "gemini-2.5-pro"
        );
        assert_eq!(
            cat.lookup("google/gemini-2.5-flash").unwrap().model_id,
            "gemini-2.5-flash"
        );
        assert_eq!(
            cat.lookup("deepseek/deepseek-v3").unwrap().model_id,
            "deepseek-v3"
        );
        assert_eq!(cat.lookup("deepseek-r1").unwrap().model_id, "deepseek-r1");
    }

    #[test]
    fn catalog_local_models_are_zero_cost() {
        let cat = PricingCatalog::default_catalog();
        for model in [
            "ollama/qwen3-coder:30b",
            "lmstudio/llama-3",
            "local/phi-4",
            "local",
        ] {
            let entry = cat.lookup(model).unwrap();
            assert!(entry.is_local);
            assert_eq!(
                cat.estimate_usd(model, 1_000_000, 1_000_000, 0, 0),
                Some(0.0)
            );
        }
        assert!(cat.lookup("   ").is_none());
        assert!(cat.lookup("unknown-vendor/mystery-99").is_none());
    }

    #[test]
    fn model_pricing_estimate_cost_accuracy() {
        let cat = PricingCatalog::default_catalog();
        // claude-sonnet: 3.00 in, 15.00 out, 0.30 cache read, 3.75 cache write per MTok
        let cost = cat
            .estimate_usd("claude-sonnet", 1_000_000, 200_000, 500_000, 100_000)
            .unwrap();
        let expected = 3.0 + 3.0 + 0.15 + 0.375;
        assert!((cost - expected).abs() < 1e-9);
    }

    #[test]
    fn antigravity_rollup_reports_activity_only_never_zero_dollars() {
        let cat = PricingCatalog::default_catalog();
        let recs = vec![UsageRecord {
            provider: AgentProvider::Antigravity,
            session_id: "ag-1".to_owned(),
            message_id: None,
            model: Some("gemini-neon".to_owned()),
            ts_ms: 1_000,
            input_tokens: 0,
            output_tokens: 0,
            cache_read_tokens: 0,
            cache_write_tokens: 0,
            reported_cost_usd: None,
            tokens_available: false,
            tool_calls: 7,
        }];
        let rollup = CostRollup::compute_rollup(
            &recs,
            &cat,
            CostWindow::Today,
            2_000,
            Some(AgentProvider::Antigravity),
            None,
        );
        assert!(rollup.activity_only);
        assert_eq!(rollup.total_cost_usd, None);
        assert_eq!(rollup.display_note.as_deref(), Some(ACTIVITY_ONLY_LABEL));
        assert_eq!(rollup.total_tool_calls, 7);
        assert_eq!(rollup.session_count, 1);
        assert_eq!(rollup.usage_pace_ratio(10.0, 0.5), None);
    }

    #[test]
    fn rollup_empty_antigravity_remains_activity_only() {
        let cat = PricingCatalog::default_catalog();
        let rollup = CostRollup::compute_rollup(
            &[],
            &cat,
            CostWindow::Today,
            2_000,
            Some(AgentProvider::Antigravity),
            None,
        );
        assert!(rollup.activity_only);
        assert_eq!(rollup.total_cost_usd, None);
    }

    #[test]
    fn rollup_windows_sorting_and_reported_cost_override() {
        let cat = PricingCatalog::default_catalog();
        let now = 35 * MS_PER_DAY;
        let recs = vec![
            // Inside Today, explicit reported cost $2.00
            opencode_rec("claude-opus", now - 1_000, 1_000, 1_000, Some(2.0)),
            // Inside Days7 only, catalog estimate for gpt-4o: 1M in = $2.50
            opencode_rec("gpt-4o", now - 3 * MS_PER_DAY, 1_000_000, 0, None),
            // Inside Days30 only
            opencode_rec("deepseek-v3", now - 15 * MS_PER_DAY, 1_000_000, 0, None),
            // Future record ignored
            opencode_rec("gpt-5", now + 5_000, 1_000_000, 0, Some(99.0)),
        ];

        let today = CostRollup::compute_rollup(&recs, &cat, CostWindow::Today, now, None, None);
        assert!(!today.activity_only);
        assert!((today.total_cost_usd.unwrap() - 2.0).abs() < 1e-9);
        assert_eq!(today.record_count, 1);

        let d7 = CostRollup::compute_rollup(&recs, &cat, CostWindow::Days7, now, None, None);
        assert!((d7.total_cost_usd.unwrap() - 4.5).abs() < 1e-9);
        assert_eq!(d7.by_model[0].model, "gpt-4o");
        assert_eq!(d7.by_model[1].model, "claude-opus");

        let d30 = CostRollup::compute_rollup(&recs, &cat, CostWindow::Days30, now, None, None);
        assert!((d30.total_cost_usd.unwrap() - 4.77).abs() < 1e-9);
        assert_eq!(d30.total_tokens(), 2_002_000);
    }

    #[test]
    fn rollup_session_filter_matches_active_session_key() {
        let cat = PricingCatalog::default_catalog();
        let mut r2 = opencode_rec("gpt-4o", 1_000, 100, 50, Some(0.5));
        r2.session_id = "oc-2".to_owned();
        let recs = vec![opencode_rec("gpt-4o", 1_000, 100, 50, Some(1.0)), r2];
        let active = ProviderSessionKey::new(AgentProvider::OpenCode, "oc-2");
        let rollup = CostRollup::compute_rollup(
            &recs,
            &cat,
            CostWindow::Session,
            2_000,
            None,
            Some(&active),
        );
        assert_eq!(rollup.record_count, 1);
        assert!((rollup.total_cost_usd.unwrap() - 0.5).abs() < 1e-9);
    }

    #[test]
    fn usage_pace_ratio_edge_cases() {
        let cat = PricingCatalog::default_catalog();
        let recs = vec![opencode_rec("claude-sonnet", 100, 0, 0, Some(5.0))];
        let rollup = CostRollup::compute_rollup(&recs, &cat, CostWindow::Today, 200, None, None);
        assert!((rollup.usage_pace_ratio(10.0, 0.5).unwrap() - 1.0).abs() < 1e-9);
        assert!((rollup.usage_pace_ratio(10.0, 0.25).unwrap() - 2.0).abs() < 1e-9);
        assert_eq!(rollup.usage_pace_ratio(0.0, 0.5), None);
        assert_eq!(rollup.usage_pace_ratio(10.0, 0.0), None);
        assert_eq!(rollup.usage_pace_ratio(f64::NAN, 0.5), None);
    }

    #[test]
    fn token_monitor_models_and_pricing_cache_json_merge() {
        let mut cat = PricingCatalog::default_catalog();
        assert_eq!(
            cat.lookup("gemini-4-neon-high").map(|p| p.input_per_mtok),
            Some(2.50)
        );
        assert_eq!(
            cat.lookup("gemini-4-hydrogen-tiered-high")
                .map(|p| p.input_per_mtok),
            Some(1.00)
        );
        assert_eq!(
            cat.lookup("gemini-pro-orchestrator-neon")
                .map(|p| p.output_per_mtok),
            Some(15.00)
        );
        assert_eq!(
            cat.lookup("gemini-3.1-flash").map(|p| p.input_per_mtok),
            Some(0.50)
        );
        assert_eq!(
            cat.lookup("MODEL_PLACEHOLDER_M37")
                .map(|p| p.display_name.as_str()),
            Some("Gemini 3.1 Pro")
        );

        let raw = r#"{"catalog":{"models":{"custom-x":{"display_name":"Custom X","input_per_1m":1.5,"output_per_1m":6.0,"cache_read_per_1m":0.15,"cache_write_per_1m":0.2}}}}"#;
        assert_eq!(cat.merge_token_monitor_cache_json(raw), 1);
        let merged = cat.lookup("custom-x").unwrap();
        assert!((merged.input_per_mtok - 1.5).abs() < 1e-9);
        assert!((merged.cache_write_per_mtok - 0.2).abs() < 1e-9);
    }
}
