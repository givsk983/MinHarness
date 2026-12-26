use crate::events::HarnessEvent;
use crate::trajectory::{SessionMeta, TrajectoryStore};
use anyhow::{anyhow, Result};
use chrono::{DateTime, Datelike, Duration, FixedOffset, NaiveDate, TimeZone, Utc};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};

const DEFAULT_USD_TO_CNY: f64 = 7.25;
const MAX_TOP_SESSIONS: usize = 10;
const MAX_TASK_PREVIEW_CHARS: usize = 80;

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum AnalyticsWindow {
    Today,
    #[serde(rename = "7d")]
    Days7,
    #[default]
    #[serde(rename = "30d")]
    Days30,
    All,
}

impl AnalyticsWindow {
    pub fn parse(raw: Option<&str>) -> Self {
        match raw.unwrap_or("30d").trim().to_ascii_lowercase().as_str() {
            "today" | "1d" | "day" => Self::Today,
            "7d" | "week" | "7" => Self::Days7,
            "all" | "lifetime" | "total" => Self::All,
            _ => Self::Days30,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Today => "today",
            Self::Days7 => "7d",
            Self::Days30 => "30d",
            Self::All => "all",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ModelRate {
    pub pattern: String,
    pub input_per_1m: f64,
    #[serde(default)]
    pub cache_hit_per_1m: f64,
    pub output_per_1m: f64,
    #[serde(default)]
    pub note: String,
}

impl ModelRate {
    pub fn validate_and_normalize(mut self) -> Result<Self> {
        self.pattern = self.pattern.trim().to_string();
        if self.pattern.is_empty() {
            return Err(anyhow!("model rate pattern cannot be empty"));
        }
        if self.pattern.len() > 120 {
            return Err(anyhow!("model rate pattern is too long (max 120 chars)"));
        }
        for (name, val) in [
            ("input_per_1m", self.input_per_1m),
            ("cache_hit_per_1m", self.cache_hit_per_1m),
            ("output_per_1m", self.output_per_1m),
        ] {
            if !val.is_finite() || val < 0.0 || val > 10_000.0 {
                return Err(anyhow!(
                    "{} must be a finite number in [0, 10000], got {}",
                    name,
                    val
                ));
            }
        }
        self.note = self.note.trim().to_string();
        Ok(self)
    }
}

fn default_currency() -> String {
    "USD".to_string()
}

fn default_usd_to_cny() -> f64 {
    DEFAULT_USD_TO_CNY
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct PricingConfig {
    #[serde(default = "default_currency")]
    pub currency: String,
    #[serde(default = "default_usd_to_cny")]
    pub usd_to_cny: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub monthly_budget_usd: Option<f64>,
    #[serde(default)]
    pub custom_rates: Vec<ModelRate>,
}

impl Default for PricingConfig {
    fn default() -> Self {
        Self {
            currency: default_currency(),
            usd_to_cny: DEFAULT_USD_TO_CNY,
            monthly_budget_usd: None,
            custom_rates: Vec::new(),
        }
    }
}

impl PricingConfig {
    pub fn validate_and_normalize(mut self) -> Result<Self> {
        let cur = self.currency.trim().to_ascii_uppercase();
        self.currency = match cur.as_str() {
            "" | "USD" => "USD".to_string(),
            "CNY" | "RMB" => "CNY".to_string(),
            other => {
                return Err(anyhow!(
                    "unsupported currency '{}' (expected USD or CNY)",
                    other
                ));
            }
        };
        if !self.usd_to_cny.is_finite() || self.usd_to_cny < 0.01 || self.usd_to_cny > 1000.0 {
            return Err(anyhow!(
                "usd_to_cny must be a finite number in [0.01, 1000.0], got {}",
                self.usd_to_cny
            ));
        }
        if let Some(budget) = self.monthly_budget_usd {
            if !budget.is_finite() || budget < 0.0 {
                return Err(anyhow!(
                    "monthly_budget_usd must be finite and non-negative, got {}",
                    budget
                ));
            }
            if budget == 0.0 {
                self.monthly_budget_usd = None;
            }
        }
        let mut deduped: Vec<ModelRate> = Vec::with_capacity(self.custom_rates.len());
        for raw in self.custom_rates {
            let norm = raw.validate_and_normalize()?;
            if let Some(existing) = deduped
                .iter_mut()
                .find(|r| r.pattern.eq_ignore_ascii_case(&norm.pattern))
            {
                *existing = norm;
            } else {
                deduped.push(norm);
            }
        }
        self.custom_rates = deduped;
        Ok(self)
    }
}

#[derive(Debug, Clone)]
pub struct PricingStore {
    path: PathBuf,
}

impl PricingStore {
    pub fn new(path: impl Into<PathBuf>) -> Self {
        Self { path: path.into() }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn load(&self) -> PricingConfig {
        let Ok(bytes) = std::fs::read(&self.path) else {
            return PricingConfig::default();
        };
        serde_json::from_slice::<PricingConfig>(&bytes)
            .ok()
            .and_then(|c| c.validate_and_normalize().ok())
            .unwrap_or_default()
    }

    pub fn save(&self, cfg: &PricingConfig) -> Result<PricingConfig> {
        let normalized = cfg.clone().validate_and_normalize()?;
        if let Some(parent) = self.path.parent() {
            if !parent.as_os_str().is_empty() {
                std::fs::create_dir_all(parent)?;
            }
        }
        let tmp_path = self.path.with_extension("json.tmp");
        let bytes = serde_json::to_vec_pretty(&normalized)?;
        std::fs::write(&tmp_path, bytes)?;
        std::fs::rename(&tmp_path, &self.path)?;
        Ok(normalized)
    }

    pub fn upsert_rate(&self, rate: ModelRate) -> Result<PricingConfig> {
        let norm = rate.validate_and_normalize()?;
        let mut cfg = self.load();
        if let Some(existing) = cfg
            .custom_rates
            .iter_mut()
            .find(|r| r.pattern.eq_ignore_ascii_case(&norm.pattern))
        {
            *existing = norm;
        } else {
            cfg.custom_rates.push(norm);
        }
        self.save(&cfg)
    }

    pub fn delete_rate(&self, pattern: &str) -> Result<(PricingConfig, bool)> {
        let target = pattern.trim();
        let mut cfg = self.load();
        let before = cfg.custom_rates.len();
        cfg.custom_rates
            .retain(|r| !r.pattern.eq_ignore_ascii_case(target));
        let deleted = cfg.custom_rates.len() < before;
        let saved = if deleted { self.save(&cfg)? } else { cfg };
        Ok((saved, deleted))
    }
}

fn rate(
    pattern: &str,
    input_per_1m: f64,
    cache_hit_per_1m: f64,
    output_per_1m: f64,
    note: &str,
) -> ModelRate {
    ModelRate {
        pattern: pattern.to_string(),
        input_per_1m,
        cache_hit_per_1m,
        output_per_1m,
        note: note.to_string(),
    }
}

/// Built-in reference USD pricing per 1M tokens for default providers and common aliases.
pub fn builtin_model_rates() -> Vec<ModelRate> {
    vec![
        // DeepSeek
        rate("deepseek-flash", 0.28, 0.028, 0.42, "DeepSeek Flash"),
        rate("deepseek-chat", 0.28, 0.028, 0.42, "DeepSeek Chat"),
        rate("deepseek-v4-pro", 0.55, 0.14, 2.19, "DeepSeek V4 Pro"),
        rate("deepseek-reasoner", 0.55, 0.14, 2.19, "DeepSeek Reasoner"),
        // OpenAI / Codex
        rate("gpt-6.2-astra", 1.25, 0.125, 10.0, "OpenAI Codex / GPT-6.2"),
        rate(
            "gpt-6.1-sol",
            1.25,
            0.125,
            10.0,
            "OpenAI Codex / GPT-6.1 Sol",
        ),
        rate("gpt-5.3-codex", 1.25, 0.125, 10.0, "OpenAI GPT-5.3 Codex"),
        rate("gpt-5-codex", 1.25, 0.125, 10.0, "OpenAI GPT-5 Codex"),
        rate("gpt-5", 1.25, 0.125, 10.0, "OpenAI GPT-5"),
        rate("gpt-6.1-terra", 0.40, 0.10, 1.60, "OpenAI GPT-6.1 Terra"),
        rate("gpt-6-luna", 0.40, 0.10, 1.60, "OpenAI GPT-6 Luna"),
        rate("gpt-4.1-mini", 0.40, 0.10, 1.60, "OpenAI GPT-4.1 Mini"),
        rate("gpt-4o-mini", 0.40, 0.10, 1.60, "OpenAI GPT-4o Mini"),
        rate("gpt-4.1", 2.00, 0.50, 8.00, "OpenAI GPT-4.1"),
        rate("gpt-4o", 2.00, 0.50, 8.00, "OpenAI GPT-4o"),
        // Anthropic Claude
        rate("claude-opus", 15.00, 1.50, 75.00, "Claude Opus"),
        rate("claude-sonnet", 3.00, 0.30, 15.00, "Claude Sonnet"),
        rate("claude-fable", 3.00, 0.30, 15.00, "Claude Fable"),
        rate("claude-haiku", 0.80, 0.08, 4.00, "Claude Haiku"),
        // Google Gemini
        rate("gemini-4-neon", 1.25, 0.3125, 10.00, "Gemini 4 Neon"),
        rate("gemini-4-carbon", 1.25, 0.3125, 10.00, "Gemini 4 Carbon"),
        rate("gemini-2.5-pro", 1.25, 0.3125, 10.00, "Gemini 2.5 Pro"),
        rate("gemini-4-hydrogen", 0.15, 0.0375, 0.60, "Gemini 4 Hydrogen"),
        rate("gemini-4-argon", 0.15, 0.0375, 0.60, "Gemini 4 Argon"),
        rate("gemini-3.8-flash", 0.15, 0.0375, 0.60, "Gemini 3.8 Flash"),
        rate("gemini-2.5-flash", 0.15, 0.0375, 0.60, "Gemini 2.5 Flash"),
        rate("gemini-2.0-flash", 0.15, 0.0375, 0.60, "Gemini 2.0 Flash"),
        // Local free endpoints
        rate("ollama:", 0.0, 0.0, 0.0, "local_free"),
        rate("local:", 0.0, 0.0, 0.0, "local_free"),
        rate("llama", 0.0, 0.0, 0.0, "local_free"),
        rate("mistral", 0.0, 0.0, 0.0, "local_free"),
        rate("qwen2.5-local", 0.0, 0.0, 0.0, "local_free"),
    ]
}

fn match_rate_in_list(
    full_lower: &str,
    bare_lower: &str,
    rates: &[ModelRate],
) -> Option<ModelRate> {
    // 1. Exact match on full model identifier or bare suffix after ':' or '/'
    if let Some(found) = rates.iter().find(|r| {
        let p = r.pattern.to_ascii_lowercase();
        p == full_lower || (!bare_lower.is_empty() && p == bare_lower)
    }) {
        return Some(found.clone());
    }
    // 2. Longest substring match against full identifier (or bare suffix)
    rates
        .iter()
        .filter_map(|r| {
            let p = r.pattern.to_ascii_lowercase();
            if p.is_empty() {
                return None;
            }
            if full_lower.contains(&p) || (!bare_lower.is_empty() && bare_lower.contains(&p)) {
                Some((p.len(), r.clone()))
            } else {
                None
            }
        })
        .max_by_key(|(len, _)| *len)
        .map(|(_, r)| r)
}

/// Resolve pricing rate for a model string.
/// Precedence: custom exact > custom longest substring > builtin exact > builtin longest substring > unpriced.
pub fn resolve_model_rate(
    model: &str,
    pricing: &PricingConfig,
) -> (&'static str, Option<ModelRate>) {
    let full_lower = model.trim().to_ascii_lowercase();
    if full_lower.is_empty() {
        return ("unpriced", None);
    }
    let bare_lower = full_lower
        .rsplit([':', '/'])
        .next()
        .unwrap_or(&full_lower)
        .to_string();

    if let Some(custom) = match_rate_in_list(&full_lower, &bare_lower, &pricing.custom_rates) {
        return ("custom", Some(custom));
    }

    let builtins = builtin_model_rates();
    if let Some(b) = match_rate_in_list(&full_lower, &bare_lower, &builtins) {
        let source = if b.note == "local_free" {
            "local_free"
        } else {
            "builtin"
        };
        return (source, Some(b));
    }

    ("unpriced", None)
}

/// Resolve pricing rate taking execution role into account: any call executed under the
/// `local_fallback` role is unconditionally priced at `0` (`local_free`) so local models are
/// never mischarged or flagged as unpriced even when their alias is custom.
pub fn resolve_usage_rate(
    model: &str,
    role: &str,
    pricing: &PricingConfig,
) -> (&'static str, Option<ModelRate>) {
    if role == "local_fallback" {
        let label = if model.trim().is_empty() {
            "local_fallback"
        } else {
            model.trim()
        };
        return ("local_free", Some(rate(label, 0.0, 0.0, 0.0, "local_free")));
    }
    resolve_model_rate(model, pricing)
}

fn compute_cost_and_savings(
    rate: Option<&ModelRate>,
    prompt_tokens: u64,
    cache_hit_tokens: u64,
    completion_tokens: u64,
) -> (f64, f64) {
    let Some(r) = rate else {
        return (0.0, 0.0);
    };
    let hit = cache_hit_tokens.min(prompt_tokens);
    let miss = prompt_tokens.saturating_sub(hit);
    let cost_usd = (miss as f64 * r.input_per_1m
        + hit as f64 * r.cache_hit_per_1m
        + completion_tokens as f64 * r.output_per_1m)
        / 1_000_000.0;
    let saved_usd = (hit as f64 * (r.input_per_1m - r.cache_hit_per_1m).max(0.0)) / 1_000_000.0;
    (cost_usd, saved_usd)
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SchedulerUsageInput {
    #[serde(default)]
    pub session_id: Option<String>,
    pub trigger_source: String,
    pub status: String,
    pub started_at: DateTime<Utc>,
    pub tokens_used: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct SchedulerUsageSummary {
    pub total_runs: usize,
    pub completed_runs: usize,
    pub failed_runs: usize,
    pub skipped_runs: usize,
    pub total_tokens: u64,
    #[serde(default)]
    pub by_trigger: BTreeMap<String, usize>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct AnalyticsOverview {
    pub total_sessions: usize,
    pub completed_sessions: usize,
    pub failed_sessions: usize,
    pub cancelled_sessions: usize,
    pub total_steps: u64,
    pub total_model_calls: usize,
    pub total_prompt_tokens: u64,
    pub total_cache_hit_tokens: u64,
    pub total_completion_tokens: u64,
    pub total_tokens: u64,
    pub cache_hit_percent: f64,
    pub estimated_cost_usd: f64,
    pub cache_saved_usd: f64,
    pub month_to_date_cost_usd: f64,
    pub avg_model_latency_ms: u64,
    pub p95_model_latency_ms: u64,
    pub observations: usize,
    pub zero_observe_sessions: usize,
    pub avg_capture_ms: u64,
    pub actions_total: usize,
    pub actions_ok: usize,
    pub actions_failed: usize,
    pub action_success_percent: f64,
    pub completion_percent: f64,
    pub stuck_warnings: usize,
    pub compactions: usize,
    pub spilled_outputs: usize,
    pub user_steered: usize,
    pub skill_activations: usize,
    pub unpriced_model_calls: usize,
    pub scheduled_sessions: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DailyUsageBucket {
    pub date: String,
    pub sessions: usize,
    pub model_calls: usize,
    pub prompt_tokens: u64,
    pub cache_hit_tokens: u64,
    pub completion_tokens: u64,
    pub total_tokens: u64,
    pub estimated_cost_usd: f64,
    pub cache_saved_usd: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ModelUsageBreakdown {
    pub model: String,
    pub rate_source: String,
    pub model_calls: usize,
    pub prompt_tokens: u64,
    pub cache_hit_tokens: u64,
    pub completion_tokens: u64,
    pub total_tokens: u64,
    pub cache_hit_percent: f64,
    pub avg_latency_ms: u64,
    pub estimated_cost_usd: f64,
    pub cache_saved_usd: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RoleUsageBreakdown {
    pub role: String,
    pub model_calls: usize,
    pub call_share_percent: f64,
    pub total_tokens: u64,
    pub avg_latency_ms: u64,
    pub estimated_cost_usd: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProfileUsageBreakdown {
    pub profile: String,
    pub sessions: usize,
    pub completed_sessions: usize,
    pub total_tokens: u64,
    pub estimated_cost_usd: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TopSessionCost {
    pub session_id: String,
    pub task: String,
    pub model: String,
    pub profile: String,
    pub status: String,
    pub updated_at: DateTime<Utc>,
    pub total_steps: u32,
    pub model_calls: usize,
    pub total_tokens: u64,
    pub cache_hit_percent: f64,
    pub estimated_cost_usd: f64,
    pub observations: usize,
    pub scheduled: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AnalyticsReport {
    pub window: String,
    pub tz_offset_mins: i32,
    pub generated_at: DateTime<Utc>,
    pub overview: AnalyticsOverview,
    pub daily: Vec<DailyUsageBucket>,
    pub by_model: Vec<ModelUsageBreakdown>,
    pub by_role: Vec<RoleUsageBreakdown>,
    pub by_profile: Vec<ProfileUsageBreakdown>,
    pub top_sessions: Vec<TopSessionCost>,
    pub scheduler: SchedulerUsageSummary,
}

#[derive(Default)]
struct ModelAcc {
    rate_source: &'static str,
    model_calls: usize,
    prompt_tokens: u64,
    cache_hit_tokens: u64,
    completion_tokens: u64,
    latency_sum: u64,
    estimated_cost_usd: f64,
    cache_saved_usd: f64,
}

#[derive(Default)]
struct RoleAcc {
    model_calls: usize,
    total_tokens: u64,
    latency_sum: u64,
    estimated_cost_usd: f64,
}

#[derive(Default)]
struct DailyAcc {
    sessions: HashSet<String>,
    model_calls: usize,
    prompt_tokens: u64,
    cache_hit_tokens: u64,
    completion_tokens: u64,
    estimated_cost_usd: f64,
    cache_saved_usd: f64,
}

#[derive(Default)]
struct SessionWinAcc {
    has_events: bool,
    model_calls: usize,
    prompt_tokens: u64,
    cache_hit_tokens: u64,
    completion_tokens: u64,
    estimated_cost_usd: f64,
    observations: usize,
}

fn local_day_start_utc(date: NaiveDate, offset: FixedOffset) -> DateTime<Utc> {
    let naive = date.and_hms_opt(0, 0, 0).expect("valid midnight");
    offset
        .from_local_datetime(&naive)
        .earliest()
        .unwrap_or_else(|| Utc.from_utc_datetime(&naive).into())
        .with_timezone(&Utc)
}

fn truncate_chars(text: &str, max_chars: usize) -> String {
    let mut chars = text.chars();
    let truncated: String = chars.by_ref().take(max_chars).collect();
    if chars.next().is_some() {
        format!("{}…", truncated)
    } else {
        truncated
    }
}

fn pct(part: u64, total: u64) -> f64 {
    if total == 0 {
        0.0
    } else {
        (part as f64 / total as f64) * 100.0
    }
}

fn status_as_str(status: crate::events::SessionStatus) -> &'static str {
    match status {
        crate::events::SessionStatus::Running => "running",
        crate::events::SessionStatus::Completed => "completed",
        crate::events::SessionStatus::Failed => "failed",
        crate::events::SessionStatus::Cancelled => "cancelled",
        crate::events::SessionStatus::MaxStepsReached => "max_steps_reached",
    }
}

fn role_sort_key(role: &str) -> (u8, &str) {
    let rank = match role {
        "planner" => 0,
        "executor" => 1,
        "vision" => 2,
        "primary" => 3,
        "local_fallback" => 4,
        _ => 5,
    };
    (rank, role)
}

fn apply_model_usage(
    ts: DateTime<Utc>,
    model: &str,
    role: &str,
    prompt_tokens: u64,
    raw_cache_hit_tokens: u64,
    completion_tokens: u64,
    latency_ms: u64,
    session_id: &str,
    pricing: &PricingConfig,
    offset: FixedOffset,
    rate_cache: &mut HashMap<String, (&'static str, Option<ModelRate>)>,
    overview: &mut AnalyticsOverview,
    latencies: &mut Vec<u64>,
    daily: &mut BTreeMap<String, DailyAcc>,
    by_model: &mut HashMap<String, ModelAcc>,
    by_role: &mut HashMap<String, RoleAcc>,
    sess_acc: &mut SessionWinAcc,
    count_latency: bool,
) {
    let clean_model = model.trim();
    let model_key = if clean_model.is_empty() {
        "unknown"
    } else {
        clean_model
    };
    let cache_key = if role == "local_fallback" {
        format!("local_fallback|{}", model_key)
    } else {
        format!("std|{}", model_key)
    };
    let (rate_source, resolved_rate) = rate_cache
        .entry(cache_key)
        .or_insert_with(|| resolve_usage_rate(model_key, role, pricing))
        .clone();

    let hit = raw_cache_hit_tokens.min(prompt_tokens);
    let (cost_usd, saved_usd) = compute_cost_and_savings(
        resolved_rate.as_ref(),
        prompt_tokens,
        hit,
        completion_tokens,
    );
    let tokens = prompt_tokens.saturating_add(completion_tokens);

    overview.total_model_calls += 1;
    overview.total_prompt_tokens = overview.total_prompt_tokens.saturating_add(prompt_tokens);
    overview.total_cache_hit_tokens = overview.total_cache_hit_tokens.saturating_add(hit);
    overview.total_completion_tokens = overview
        .total_completion_tokens
        .saturating_add(completion_tokens);
    overview.estimated_cost_usd += cost_usd;
    overview.cache_saved_usd += saved_usd;
    if rate_source == "unpriced" {
        overview.unpriced_model_calls += 1;
    }
    if count_latency {
        latencies.push(latency_ms);
    }

    let date_key = ts
        .with_timezone(&offset)
        .date_naive()
        .format("%Y-%m-%d")
        .to_string();
    let d_entry = daily.entry(date_key).or_default();
    d_entry.sessions.insert(session_id.to_string());
    d_entry.model_calls += 1;
    d_entry.prompt_tokens = d_entry.prompt_tokens.saturating_add(prompt_tokens);
    d_entry.cache_hit_tokens = d_entry.cache_hit_tokens.saturating_add(hit);
    d_entry.completion_tokens = d_entry.completion_tokens.saturating_add(completion_tokens);
    d_entry.estimated_cost_usd += cost_usd;
    d_entry.cache_saved_usd += saved_usd;

    let m_entry = by_model.entry(model_key.to_string()).or_default();
    m_entry.rate_source = rate_source;
    m_entry.model_calls += 1;
    m_entry.prompt_tokens = m_entry.prompt_tokens.saturating_add(prompt_tokens);
    m_entry.cache_hit_tokens = m_entry.cache_hit_tokens.saturating_add(hit);
    m_entry.completion_tokens = m_entry.completion_tokens.saturating_add(completion_tokens);
    m_entry.latency_sum = m_entry.latency_sum.saturating_add(latency_ms);
    m_entry.estimated_cost_usd += cost_usd;
    m_entry.cache_saved_usd += saved_usd;

    let r_entry = by_role.entry(role.to_string()).or_default();
    r_entry.model_calls += 1;
    r_entry.total_tokens = r_entry.total_tokens.saturating_add(tokens);
    r_entry.latency_sum = r_entry.latency_sum.saturating_add(latency_ms);
    r_entry.estimated_cost_usd += cost_usd;

    sess_acc.has_events = true;
    sess_acc.model_calls += 1;
    sess_acc.prompt_tokens = sess_acc.prompt_tokens.saturating_add(prompt_tokens);
    sess_acc.cache_hit_tokens = sess_acc.cache_hit_tokens.saturating_add(hit);
    sess_acc.completion_tokens = sess_acc.completion_tokens.saturating_add(completion_tokens);
    sess_acc.estimated_cost_usd += cost_usd;
}

/// Compute an aggregated cost, token, and efficiency analytics report across stored trajectories.
pub async fn compute_analytics_report(
    store: &TrajectoryStore,
    pricing: &PricingConfig,
    window: AnalyticsWindow,
    tz_offset_mins: Option<i32>,
    scheduler_runs: &[SchedulerUsageInput],
    now: DateTime<Utc>,
) -> Result<AnalyticsReport> {
    let clamped_tz = tz_offset_mins.unwrap_or(0).clamp(-720, 840);
    let offset = FixedOffset::east_opt(clamped_tz * 60)
        .unwrap_or_else(|| FixedOffset::east_opt(0).expect("UTC offset"));
    let local_today = now.with_timezone(&offset).date_naive();

    let window_start_utc: Option<DateTime<Utc>> = match window {
        AnalyticsWindow::Today => Some(local_day_start_utc(local_today, offset)),
        AnalyticsWindow::Days7 => {
            Some(local_day_start_utc(local_today - Duration::days(6), offset))
        }
        AnalyticsWindow::Days30 => Some(local_day_start_utc(
            local_today - Duration::days(29),
            offset,
        )),
        AnalyticsWindow::All => None,
    };

    let month_first =
        NaiveDate::from_ymd_opt(local_today.year(), local_today.month(), 1).unwrap_or(local_today);
    let month_start_utc = local_day_start_utc(month_first, offset);

    let min_needed_utc: Option<DateTime<Utc>> = window_start_utc.map(|w| w.min(month_start_utc));

    let scheduled_sids: HashSet<&str> = scheduler_runs
        .iter()
        .filter_map(|r| {
            r.session_id
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
        })
        .collect();

    let mut overview = AnalyticsOverview::default();
    let mut daily: BTreeMap<String, DailyAcc> = BTreeMap::new();
    match window {
        AnalyticsWindow::Today => {
            daily
                .entry(local_today.format("%Y-%m-%d").to_string())
                .or_default();
        }
        AnalyticsWindow::Days7 => {
            for i in (0..7).rev() {
                let d = local_today - Duration::days(i);
                daily.entry(d.format("%Y-%m-%d").to_string()).or_default();
            }
        }
        AnalyticsWindow::Days30 => {
            for i in (0..30).rev() {
                let d = local_today - Duration::days(i);
                daily.entry(d.format("%Y-%m-%d").to_string()).or_default();
            }
        }
        AnalyticsWindow::All => {}
    }

    let mut by_model: HashMap<String, ModelAcc> = HashMap::new();
    let mut by_role: HashMap<String, RoleAcc> = HashMap::new();
    let mut by_profile: HashMap<String, (usize, usize, u64, f64)> = HashMap::new();
    let mut latencies: Vec<u64> = Vec::new();
    let mut capture_ms_sum: u64 = 0;
    let mut top_candidates: Vec<TopSessionCost> = Vec::new();
    let mut rate_cache: HashMap<String, (&'static str, Option<ModelRate>)> = HashMap::new();

    let sessions: Vec<SessionMeta> = store.list_sessions().await?;
    for meta in sessions {
        if let Some(min_ts) = min_needed_utc {
            if meta.updated_at < min_ts {
                continue;
            }
        }

        let events = store
            .load_events(&meta.session_id)
            .await
            .unwrap_or_default();
        let has_model_events = events
            .iter()
            .any(|ev| matches!(ev.event, HarnessEvent::ModelResponded { .. }));

        let mut sess_acc = SessionWinAcc::default();

        if has_model_events {
            for ev in &events {
                let in_mtd = ev.ts >= month_start_utc;
                let in_window = window_start_utc.map_or(true, |s| ev.ts >= s);

                match &ev.event {
                    HarnessEvent::ModelResponded {
                        usage,
                        latency_ms,
                        model,
                        model_role,
                        ..
                    } => {
                        let resolved_model = model
                            .as_deref()
                            .map(str::trim)
                            .filter(|s| !s.is_empty())
                            .unwrap_or(meta.model.as_str());
                        let role_name = model_role.map(|r| r.as_str()).unwrap_or("primary");
                        if in_mtd {
                            let mtd_key = if role_name == "local_fallback" {
                                format!("local_fallback|{}", resolved_model)
                            } else {
                                format!("std|{}", resolved_model)
                            };
                            let (_, resolved_rate) = rate_cache
                                .entry(mtd_key)
                                .or_insert_with(|| {
                                    resolve_usage_rate(resolved_model, role_name, pricing)
                                })
                                .clone();
                            let (mtd_cost, _) = compute_cost_and_savings(
                                resolved_rate.as_ref(),
                                usage.prompt_tokens,
                                usage.prompt_cache_hit_tokens,
                                usage.completion_tokens,
                            );
                            overview.month_to_date_cost_usd += mtd_cost;
                        }
                        if in_window {
                            apply_model_usage(
                                ev.ts,
                                resolved_model,
                                role_name,
                                usage.prompt_tokens,
                                usage.prompt_cache_hit_tokens,
                                usage.completion_tokens,
                                *latency_ms,
                                &meta.session_id,
                                pricing,
                                offset,
                                &mut rate_cache,
                                &mut overview,
                                &mut latencies,
                                &mut daily,
                                &mut by_model,
                                &mut by_role,
                                &mut sess_acc,
                                true,
                            );
                        }
                    }
                    HarnessEvent::StepObserved { capture_ms, .. } if in_window => {
                        sess_acc.has_events = true;
                        sess_acc.observations += 1;
                        overview.observations += 1;
                        capture_ms_sum = capture_ms_sum.saturating_add(*capture_ms);
                    }
                    HarnessEvent::ActionExecuted { ok, .. } if in_window => {
                        sess_acc.has_events = true;
                        overview.actions_total += 1;
                        if *ok {
                            overview.actions_ok += 1;
                        } else {
                            overview.actions_failed += 1;
                        }
                    }
                    HarnessEvent::StuckWarning { .. } if in_window => {
                        sess_acc.has_events = true;
                        overview.stuck_warnings += 1;
                    }
                    HarnessEvent::ContextCompacted { .. } if in_window => {
                        sess_acc.has_events = true;
                        overview.compactions += 1;
                    }
                    HarnessEvent::OutputSpilled { .. } if in_window => {
                        sess_acc.has_events = true;
                        overview.spilled_outputs += 1;
                    }
                    HarnessEvent::UserSteered { .. } if in_window => {
                        sess_acc.has_events = true;
                        overview.user_steered += 1;
                    }
                    HarnessEvent::SkillActivated { .. } if in_window => {
                        sess_acc.has_events = true;
                        overview.skill_activations += 1;
                    }
                    _ => {}
                }
            }
        } else {
            // Legacy/synthetic session without ModelResponded events in events.jsonl.
            if meta
                .total_prompt_tokens
                .saturating_add(meta.total_completion_tokens)
                > 0
            {
                if meta.updated_at >= month_start_utc {
                    let (_, resolved_rate) = rate_cache
                        .entry(format!("std|{}", meta.model))
                        .or_insert_with(|| resolve_usage_rate(&meta.model, "primary", pricing))
                        .clone();
                    let (mtd_cost, _) = compute_cost_and_savings(
                        resolved_rate.as_ref(),
                        meta.total_prompt_tokens,
                        meta.total_cache_hit_tokens,
                        meta.total_completion_tokens,
                    );
                    overview.month_to_date_cost_usd += mtd_cost;
                }
                if window_start_utc.map_or(true, |s| meta.updated_at >= s) {
                    apply_model_usage(
                        meta.updated_at,
                        &meta.model,
                        "primary",
                        meta.total_prompt_tokens,
                        meta.total_cache_hit_tokens,
                        meta.total_completion_tokens,
                        0,
                        &meta.session_id,
                        pricing,
                        offset,
                        &mut rate_cache,
                        &mut overview,
                        &mut latencies,
                        &mut daily,
                        &mut by_model,
                        &mut by_role,
                        &mut sess_acc,
                        false,
                    );
                }
            }
            for ev in &events {
                if !window_start_utc.map_or(true, |s| ev.ts >= s) {
                    continue;
                }
                match &ev.event {
                    HarnessEvent::StepObserved { capture_ms, .. } => {
                        sess_acc.has_events = true;
                        sess_acc.observations += 1;
                        overview.observations += 1;
                        capture_ms_sum = capture_ms_sum.saturating_add(*capture_ms);
                    }
                    HarnessEvent::ActionExecuted { ok, .. } => {
                        sess_acc.has_events = true;
                        overview.actions_total += 1;
                        if *ok {
                            overview.actions_ok += 1;
                        } else {
                            overview.actions_failed += 1;
                        }
                    }
                    _ => {}
                }
            }
        }

        let session_in_window =
            sess_acc.has_events || window_start_utc.map_or(true, |s| meta.updated_at >= s);
        if !session_in_window {
            continue;
        }

        overview.total_sessions += 1;
        overview.total_steps = overview.total_steps.saturating_add(meta.total_steps as u64);
        match meta.status {
            crate::events::SessionStatus::Completed => overview.completed_sessions += 1,
            crate::events::SessionStatus::Failed => overview.failed_sessions += 1,
            crate::events::SessionStatus::Cancelled => overview.cancelled_sessions += 1,
            _ => {}
        }
        if sess_acc.observations == 0 {
            overview.zero_observe_sessions += 1;
        }
        let is_scheduled = scheduled_sids.contains(meta.session_id.as_str());
        if is_scheduled {
            overview.scheduled_sessions += 1;
        }

        let sess_total_tokens = sess_acc
            .prompt_tokens
            .saturating_add(sess_acc.completion_tokens);
        let prof_entry = by_profile
            .entry(meta.profile.as_str().to_string())
            .or_insert((0, 0, 0, 0.0));
        prof_entry.0 += 1;
        if meta.status == crate::events::SessionStatus::Completed {
            prof_entry.1 += 1;
        }
        prof_entry.2 = prof_entry.2.saturating_add(sess_total_tokens);
        prof_entry.3 += sess_acc.estimated_cost_usd;

        top_candidates.push(TopSessionCost {
            session_id: meta.session_id,
            task: truncate_chars(&meta.task, MAX_TASK_PREVIEW_CHARS),
            model: meta.model,
            profile: meta.profile.as_str().to_string(),
            status: status_as_str(meta.status).to_string(),
            updated_at: meta.updated_at,
            total_steps: meta.total_steps,
            model_calls: sess_acc.model_calls,
            total_tokens: sess_total_tokens,
            cache_hit_percent: pct(sess_acc.cache_hit_tokens, sess_acc.prompt_tokens),
            estimated_cost_usd: sess_acc.estimated_cost_usd,
            observations: sess_acc.observations,
            scheduled: is_scheduled,
        });
    }

    overview.total_tokens = overview
        .total_prompt_tokens
        .saturating_add(overview.total_completion_tokens);
    overview.cache_hit_percent = pct(
        overview.total_cache_hit_tokens,
        overview.total_prompt_tokens,
    );
    overview.avg_capture_ms = if overview.observations > 0 {
        capture_ms_sum / overview.observations as u64
    } else {
        0
    };
    overview.action_success_percent =
        pct(overview.actions_ok as u64, overview.actions_total as u64);
    overview.completion_percent = pct(
        overview.completed_sessions as u64,
        overview.total_sessions as u64,
    );

    if !latencies.is_empty() {
        let sum: u64 = latencies.iter().copied().sum();
        overview.avg_model_latency_ms = sum / latencies.len() as u64;
        latencies.sort_unstable();
        let p95_idx = ((latencies.len() - 1) * 95) / 100;
        overview.p95_model_latency_ms = latencies[p95_idx];
    }

    let daily_out: Vec<DailyUsageBucket> = daily
        .into_iter()
        .map(|(date, acc)| DailyUsageBucket {
            date,
            sessions: acc.sessions.len(),
            model_calls: acc.model_calls,
            prompt_tokens: acc.prompt_tokens,
            cache_hit_tokens: acc.cache_hit_tokens,
            completion_tokens: acc.completion_tokens,
            total_tokens: acc.prompt_tokens.saturating_add(acc.completion_tokens),
            estimated_cost_usd: acc.estimated_cost_usd,
            cache_saved_usd: acc.cache_saved_usd,
        })
        .collect();

    let mut by_model_out: Vec<ModelUsageBreakdown> = by_model
        .into_iter()
        .map(|(model, acc)| {
            let total_tokens = acc.prompt_tokens.saturating_add(acc.completion_tokens);
            ModelUsageBreakdown {
                model,
                rate_source: acc.rate_source.to_string(),
                model_calls: acc.model_calls,
                prompt_tokens: acc.prompt_tokens,
                cache_hit_tokens: acc.cache_hit_tokens,
                completion_tokens: acc.completion_tokens,
                total_tokens,
                cache_hit_percent: pct(acc.cache_hit_tokens, acc.prompt_tokens),
                avg_latency_ms: if acc.model_calls > 0 {
                    acc.latency_sum / acc.model_calls as u64
                } else {
                    0
                },
                estimated_cost_usd: acc.estimated_cost_usd,
                cache_saved_usd: acc.cache_saved_usd,
            }
        })
        .collect();
    by_model_out.sort_by(|a, b| {
        b.estimated_cost_usd
            .partial_cmp(&a.estimated_cost_usd)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| b.total_tokens.cmp(&a.total_tokens))
            .then_with(|| a.model.cmp(&b.model))
    });

    let total_calls_u64 = overview.total_model_calls as u64;
    let mut by_role_out: Vec<RoleUsageBreakdown> = by_role
        .into_iter()
        .map(|(role, acc)| RoleUsageBreakdown {
            role,
            model_calls: acc.model_calls,
            call_share_percent: pct(acc.model_calls as u64, total_calls_u64),
            total_tokens: acc.total_tokens,
            avg_latency_ms: if acc.model_calls > 0 {
                acc.latency_sum / acc.model_calls as u64
            } else {
                0
            },
            estimated_cost_usd: acc.estimated_cost_usd,
        })
        .collect();
    by_role_out.sort_by(|a, b| role_sort_key(&a.role).cmp(&role_sort_key(&b.role)));

    let mut by_profile_out: Vec<ProfileUsageBreakdown> = by_profile
        .into_iter()
        .map(
            |(profile, (sessions, completed_sessions, total_tokens, estimated_cost_usd))| {
                ProfileUsageBreakdown {
                    profile,
                    sessions,
                    completed_sessions,
                    total_tokens,
                    estimated_cost_usd,
                }
            },
        )
        .collect();
    by_profile_out.sort_by(|a, b| {
        b.total_tokens
            .cmp(&a.total_tokens)
            .then_with(|| b.sessions.cmp(&a.sessions))
    });

    top_candidates.sort_by(|a, b| {
        b.estimated_cost_usd
            .partial_cmp(&a.estimated_cost_usd)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| b.total_tokens.cmp(&a.total_tokens))
            .then_with(|| b.updated_at.cmp(&a.updated_at))
    });
    top_candidates.truncate(MAX_TOP_SESSIONS);

    let mut scheduler = SchedulerUsageSummary::default();
    for run in scheduler_runs {
        if !window_start_utc.map_or(true, |s| run.started_at >= s) {
            continue;
        }
        scheduler.total_runs += 1;
        scheduler.total_tokens = scheduler.total_tokens.saturating_add(run.tokens_used);
        let st = run.status.trim().to_ascii_lowercase();
        if st == "completed" {
            scheduler.completed_runs += 1;
        } else if st == "failed" {
            scheduler.failed_runs += 1;
        } else if st.starts_with("skipped") {
            scheduler.skipped_runs += 1;
        }
        let trig = if run.trigger_source.trim().is_empty() {
            "unknown"
        } else {
            run.trigger_source.trim()
        };
        *scheduler.by_trigger.entry(trig.to_string()).or_insert(0) += 1;
    }

    Ok(AnalyticsReport {
        window: window.as_str().to_string(),
        tz_offset_mins: clamped_tz,
        generated_at: now,
        overview,
        daily: daily_out,
        by_model: by_model_out,
        by_role: by_role_out,
        by_profile: by_profile_out,
        top_sessions: top_candidates,
        scheduler,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent::ModelRole;
    use crate::events::SessionStatus;
    use crate::profile::HarnessProfile;
    use mh_android::GuiAction;
    use mh_model::TokenUsage;
    use uuid::Uuid;

    fn approx_eq(a: f64, b: f64) {
        assert!((a - b).abs() < 1e-6, "expected {} ≈ {}", a, b);
    }

    #[test]
    fn resolves_custom_builtin_local_free_and_unpriced_precedence() {
        let mut pricing = PricingConfig::default();
        pricing
            .custom_rates
            .push(rate("claude-sonnet", 4.0, 0.4, 20.0, "relay"));
        pricing.custom_rates.push(rate(
            "anthropic/claude-sonnet-5.5",
            2.5,
            0.25,
            12.5,
            "exact",
        ));

        // Exact custom beats substring custom and builtin
        let (src, r) = resolve_model_rate("anthropic/claude-sonnet-5.5", &pricing);
        assert_eq!(src, "custom");
        approx_eq(r.unwrap().input_per_1m, 2.5);

        // Longest substring custom beats builtin
        let (src, r) = resolve_model_rate("openrouter:claude-sonnet-4-5", &pricing);
        assert_eq!(src, "custom");
        approx_eq(r.unwrap().input_per_1m, 4.0);

        // Builtin resolves provider-prefixed model
        let (src, r) = resolve_model_rate("deepseek:deepseek-flash", &pricing);
        assert_eq!(src, "builtin");
        let r = r.unwrap();
        approx_eq(r.input_per_1m, 0.28);
        approx_eq(r.cache_hit_per_1m, 0.028);

        // Local free endpoint
        let (src, r) = resolve_model_rate("ollama:qwen3-8b", &pricing);
        assert_eq!(src, "local_free");
        approx_eq(r.unwrap().output_per_1m, 0.0);

        // Unknown model is unpriced
        let (src, r) = resolve_model_rate("mystery-llm-99b", &pricing);
        assert_eq!(src, "unpriced");
        assert!(r.is_none());

        // Cache savings math with clamping
        let flash = resolve_model_rate("deepseek-flash", &pricing).1.unwrap();
        let (cost, saved) = compute_cost_and_savings(Some(&flash), 1_000_000, 1_500_000, 500_000);
        // Clamped hit = 1M, miss = 0, out = 0.5M
        approx_eq(cost, 0.028 + 0.21);
        approx_eq(saved, 0.28 - 0.028);
    }

    #[test]
    fn pricing_store_validates_persists_upserts_and_deletes() {
        let tmp = std::env::temp_dir().join(format!("mh_pricing_{}", Uuid::new_v4()));
        let store = PricingStore::new(tmp.join("pricing.json"));
        let def = store.load();
        assert_eq!(def.currency, "USD");
        assert!(def.custom_rates.is_empty());

        // Rejects invalid inputs
        assert!(store.upsert_rate(rate("  ", 1.0, 0.1, 2.0, "")).is_err());
        assert!(store.upsert_rate(rate("bad", -0.1, 0.0, 1.0, "")).is_err());
        assert!(store
            .upsert_rate(rate("nan", f64::NAN, 0.0, 1.0, ""))
            .is_err());
        let mut bad_cfg = def.clone();
        bad_cfg.currency = "EUR".into();
        assert!(store.save(&bad_cfg).is_err());

        // Upsert case-insensitive dedup + budget clearing with 0
        let mut ok_cfg = def;
        ok_cfg.currency = "cny".into();
        ok_cfg.monthly_budget_usd = Some(0.0);
        store.save(&ok_cfg).unwrap();
        let loaded = store.load();
        assert_eq!(loaded.currency, "CNY");
        assert!(loaded.monthly_budget_usd.is_none());

        store
            .upsert_rate(rate("My-Model", 1.0, 0.2, 3.0, "v1"))
            .unwrap();
        let updated = store
            .upsert_rate(rate("my-model", 2.0, 0.5, 6.0, "v2"))
            .unwrap();
        assert_eq!(updated.custom_rates.len(), 1);
        approx_eq(updated.custom_rates[0].input_per_1m, 2.0);

        let (after_del, deleted) = store.delete_rate("MY-MODEL").unwrap();
        assert!(deleted);
        assert!(after_del.custom_rates.is_empty());

        let _ = std::fs::remove_dir_all(tmp);
    }

    #[tokio::test]
    async fn aggregates_heterogeneous_events_windows_tz_and_scheduler() {
        let tmp = std::env::temp_dir().join(format!("mh_analytics_{}", Uuid::new_v4()));
        let store = TrajectoryStore::new(&tmp);

        // Current time: 2026-12-25 02:00 UTC == 2026-12-25 10:00 UTC+8
        let now = DateTime::parse_from_rfc3339("2026-12-25T02:00:00Z")
            .unwrap()
            .with_timezone(&Utc);
        // Event 1: 2026-12-24 17:00 UTC == 2026-12-25 01:00 UTC+8 (today in UTC+8!)
        let ts_today_local = DateTime::parse_from_rfc3339("2026-12-24T17:00:00Z")
            .unwrap()
            .with_timezone(&Utc);
        // Event 2: 2026-12-24 15:00 UTC == 2026-12-24 23:00 UTC+8 (yesterday in UTC+8!)
        let ts_yday_local = DateTime::parse_from_rfc3339("2026-12-24T15:00:00Z")
            .unwrap()
            .with_timezone(&Utc);
        // Event 3: 2026-11-28 05:00 UTC (outside Dec MTD & 7d, inside 30d & all)
        let ts_prev_month = DateTime::parse_from_rfc3339("2026-11-28T05:00:00Z")
            .unwrap()
            .with_timezone(&Utc);

        let sid1 = "sess_hetero";
        store
            .init_session(&SessionMeta {
                session_id: sid1.into(),
                task: "非常长的中文任务描述用于测试UTF8安全截断不会发生panic".repeat(3),
                model: "deepseek-flash".into(),
                status: SessionStatus::Completed,
                summary: "ok".into(),
                created_at: ts_yday_local,
                updated_at: ts_today_local,
                turns: 2,
                total_steps: 4,
                total_prompt_tokens: 0,
                total_cache_hit_tokens: 0,
                total_completion_tokens: 0,
                profile: HarnessProfile::Full,
                parent_session_id: None,
                forked_from_step: None,
                role_call_counts: BTreeMap::new(),
                model_call_counts: BTreeMap::new(),
            })
            .await
            .unwrap();

        let make_ev = |ts, event| crate::events::TimestampedEvent {
            ts,
            session_id: sid1.into(),
            event,
        };
        store
            .append_event(&make_ev(
                ts_yday_local,
                HarnessEvent::ModelResponded {
                    step: 1,
                    content: None,
                    reasoning: None,
                    tool_calls: vec![],
                    usage: TokenUsage {
                        prompt_tokens: 100_000,
                        completion_tokens: 10_000,
                        total_tokens: 110_000,
                        prompt_cache_hit_tokens: 120_000, // deliberately > prompt_tokens to test clamping
                        prompt_cache_miss_tokens: 0,
                    },
                    latency_ms: 2500,
                    model: Some("deepseek-v4-pro".into()),
                    model_role: Some(ModelRole::Planner),
                    route_reason: None,
                },
            ))
            .await
            .unwrap();
        store
            .append_event(&make_ev(
                ts_today_local,
                HarnessEvent::ModelResponded {
                    step: 2,
                    content: None,
                    reasoning: None,
                    tool_calls: vec![],
                    usage: TokenUsage {
                        prompt_tokens: 200_000,
                        completion_tokens: 50_000,
                        total_tokens: 250_000,
                        prompt_cache_hit_tokens: 150_000,
                        prompt_cache_miss_tokens: 50_000,
                    },
                    latency_ms: 500,
                    model: Some("deepseek-flash".into()),
                    model_role: Some(ModelRole::Executor),
                    route_reason: None,
                },
            ))
            .await
            .unwrap();
        store
            .append_event(&make_ev(
                ts_today_local,
                HarnessEvent::StepObserved {
                    step: 2,
                    foreground_package: "com.android.settings".into(),
                    foreground_activity: ".Settings".into(),
                    node_count: 10,
                    state_hash: "h".into(),
                    capture_ms: 180,
                    ui_text: "ui".into(),
                    screenshot_file: None,
                },
            ))
            .await
            .unwrap();
        store
            .append_event(&make_ev(
                ts_today_local,
                HarnessEvent::ActionExecuted {
                    step: 2,
                    action: GuiAction::Wait { seconds: 1.0 },
                    ok: true,
                    output: "ok".into(),
                    duration_ms: 100,
                },
            ))
            .await
            .unwrap();
        store
            .append_event(&make_ev(
                ts_today_local,
                HarnessEvent::ActionExecuted {
                    step: 3,
                    action: GuiAction::Wait { seconds: 1.0 },
                    ok: false,
                    output: "err".into(),
                    duration_ms: 100,
                },
            ))
            .await
            .unwrap();

        // Session 2: legacy meta-only session from previous month (assistant, zero observations)
        let sid2 = "sess_legacy_prev_month";
        store
            .init_session(&SessionMeta {
                session_id: sid2.into(),
                task: "上月免抓屏问答".into(),
                model: "deepseek-flash".into(),
                status: SessionStatus::Completed,
                summary: "ok".into(),
                created_at: ts_prev_month,
                updated_at: ts_prev_month,
                turns: 1,
                total_steps: 1,
                total_prompt_tokens: 100_000,
                total_cache_hit_tokens: 0,
                total_completion_tokens: 10_000,
                profile: HarnessProfile::Assistant,
                parent_session_id: None,
                forked_from_step: None,
                role_call_counts: BTreeMap::new(),
                model_call_counts: BTreeMap::new(),
            })
            .await
            .unwrap();

        let sched_runs = vec![
            SchedulerUsageInput {
                session_id: Some(sid1.into()),
                trigger_source: "cron".into(),
                status: "completed".into(),
                started_at: ts_today_local,
                tokens_used: 360_000,
            },
            SchedulerUsageInput {
                session_id: None,
                trigger_source: "notification".into(),
                status: "skipped_quiet_hours".into(),
                started_at: ts_today_local,
                tokens_used: 0,
            },
        ];

        let pricing = PricingConfig::default();

        // 1. Today window in UTC+8 (includes only ts_today_local!)
        let rep_today = compute_analytics_report(
            &store,
            &pricing,
            AnalyticsWindow::Today,
            Some(480),
            &sched_runs,
            now,
        )
        .await
        .unwrap();
        assert_eq!(rep_today.overview.total_model_calls, 1);
        assert_eq!(rep_today.overview.total_prompt_tokens, 200_000);
        assert_eq!(rep_today.overview.total_cache_hit_tokens, 150_000);
        approx_eq(rep_today.overview.cache_hit_percent, 75.0);
        assert_eq!(rep_today.overview.observations, 1);
        assert_eq!(rep_today.overview.avg_capture_ms, 180);
        assert_eq!(rep_today.overview.actions_total, 2);
        approx_eq(rep_today.overview.action_success_percent, 50.0);
        assert_eq!(rep_today.overview.scheduled_sessions, 1);
        assert_eq!(rep_today.scheduler.skipped_runs, 1);
        assert_eq!(rep_today.scheduler.completed_runs, 1);
        assert_eq!(rep_today.daily.len(), 1);
        assert_eq!(rep_today.daily[0].date, "2026-12-25");

        // MTD cost includes BOTH Dec 24 (planner) and Dec 25 (executor), NOT Nov 28
        let expected_planner = (100_000.0 * 0.14 + 10_000.0 * 2.19) / 1_000_000.0;
        let expected_exec = (50_000.0 * 0.28 + 150_000.0 * 0.028 + 50_000.0 * 0.42) / 1_000_000.0;
        approx_eq(
            rep_today.overview.month_to_date_cost_usd,
            expected_planner + expected_exec,
        );

        // 2. 7d window includes both events of sess_hetero, not sess_legacy_prev_month
        let rep_7d = compute_analytics_report(
            &store,
            &pricing,
            AnalyticsWindow::Days7,
            Some(480),
            &sched_runs,
            now,
        )
        .await
        .unwrap();
        assert_eq!(rep_7d.daily.len(), 7);
        assert_eq!(rep_7d.overview.total_sessions, 1);
        assert_eq!(rep_7d.overview.total_model_calls, 2);
        assert_eq!(rep_7d.overview.avg_model_latency_ms, 1500);
        assert_eq!(rep_7d.overview.p95_model_latency_ms, 500); // idx ((2-1)*95)/100 == 0
        assert_eq!(rep_7d.by_role.len(), 2);
        assert_eq!(rep_7d.by_role[0].role, "planner");
        assert_eq!(rep_7d.by_role[1].role, "executor");
        assert_eq!(rep_7d.by_model.len(), 2);
        approx_eq(
            rep_7d.overview.estimated_cost_usd,
            expected_planner + expected_exec,
        );
        // UTF-8 safe truncation check
        assert_eq!(
            rep_7d.top_sessions[0].task.chars().count(),
            MAX_TASK_PREVIEW_CHARS + 1
        );

        // 3. 30d window includes sess_legacy_prev_month as zero-observe session
        let rep_30d = compute_analytics_report(
            &store,
            &pricing,
            AnalyticsWindow::Days30,
            Some(480),
            &sched_runs,
            now,
        )
        .await
        .unwrap();
        assert_eq!(rep_30d.daily.len(), 30);
        assert_eq!(rep_30d.overview.total_sessions, 2);
        assert_eq!(rep_30d.overview.zero_observe_sessions, 1);
        let expected_legacy = (100_000.0 * 0.28 + 10_000.0 * 0.42) / 1_000_000.0;
        approx_eq(
            rep_30d.overview.estimated_cost_usd,
            expected_planner + expected_exec + expected_legacy,
        );
        // MTD must still exclude Nov 28!
        approx_eq(
            rep_30d.overview.month_to_date_cost_usd,
            expected_planner + expected_exec,
        );

        let _ = std::fs::remove_dir_all(tmp);
    }

    #[tokio::test]
    async fn local_fallback_role_always_costs_zero_even_for_custom_or_cloud_like_names() {
        let mut pricing = PricingConfig::default();
        pricing
            .custom_rates
            .push(rate("gpt-5-custom", 5.0, 1.0, 15.0, "cloud"));
        let (src, r) = resolve_usage_rate("gpt-5-custom", "local_fallback", &pricing);
        assert_eq!(src, "local_free");
        approx_eq(r.as_ref().unwrap().input_per_1m, 0.0);
        approx_eq(r.as_ref().unwrap().output_per_1m, 0.0);

        let (src2, r2) = resolve_usage_rate("my-offline-gguf-q4", "local_fallback", &pricing);
        assert_eq!(src2, "local_free");
        approx_eq(r2.as_ref().unwrap().input_per_1m, 0.0);

        let tmp = std::env::temp_dir().join(format!("mh_analytics_local_{}", Uuid::new_v4()));
        let store = TrajectoryStore::new(&tmp);
        let now = Utc::now();
        let sid = "sess_local_zero";
        store
            .init_session(&SessionMeta {
                session_id: sid.into(),
                task: "local fallback run".into(),
                model: "deepseek-flash".into(),
                status: SessionStatus::Completed,
                summary: "ok".into(),
                created_at: now,
                updated_at: now,
                turns: 1,
                total_steps: 2,
                total_prompt_tokens: 0,
                total_cache_hit_tokens: 0,
                total_completion_tokens: 0,
                profile: HarnessProfile::Assistant,
                parent_session_id: None,
                forked_from_step: None,
                role_call_counts: BTreeMap::new(),
                model_call_counts: BTreeMap::new(),
            })
            .await
            .unwrap();
        store
            .append_event(&crate::events::TimestampedEvent {
                ts: now,
                session_id: sid.into(),
                event: HarnessEvent::ModelResponded {
                    step: 1,
                    content: Some("done".into()),
                    reasoning: None,
                    tool_calls: vec![],
                    usage: TokenUsage {
                        prompt_tokens: 50_000,
                        completion_tokens: 10_000,
                        total_tokens: 60_000,
                        prompt_cache_hit_tokens: 20_000,
                        prompt_cache_miss_tokens: 30_000,
                    },
                    latency_ms: 420,
                    model: Some("gpt-5-custom".into()),
                    model_role: Some(ModelRole::LocalFallback),
                    route_reason: Some("cloud_unavailable_fallback".into()),
                },
            })
            .await
            .unwrap();
        let rep =
            compute_analytics_report(&store, &pricing, AnalyticsWindow::Today, Some(0), &[], now)
                .await
                .unwrap();
        approx_eq(rep.overview.estimated_cost_usd, 0.0);
        approx_eq(rep.overview.month_to_date_cost_usd, 0.0);
        approx_eq(rep.overview.cache_saved_usd, 0.0);
        assert_eq!(rep.overview.unpriced_model_calls, 0);
        assert_eq!(rep.by_model[0].rate_source, "local_free");
        assert_eq!(rep.by_role[0].role, "local_fallback");
        let _ = std::fs::remove_dir_all(tmp);
    }
}
