use anyhow::{anyhow, Context, Result};
use async_trait::async_trait;
use reqwest::Client;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::HashMap;
use std::future::Future;
use std::sync::{Mutex, OnceLock};
use std::time::Duration;
use tokio::time::sleep;
use tokio_util::sync::CancellationToken;
use tracing::warn;

pub fn default_reasoning_effort() -> String {
    "high".to_string()
}

pub fn default_provider_dialect() -> String {
    "auto".to_string()
}

fn default_true() -> bool {
    true
}

/// Wire protocol / access method used to talk to an AI provider.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum ProviderKind {
    /// OpenAI Chat Completions (`/v1/chat/completions`): DeepSeek, OpenAI, OpenRouter, Ollama, Qwen, Moonshot, etc.
    #[default]
    OpenAiChat,
    /// OpenAI Responses API (`/v1/responses`): Codex (`gpt-6.1-sol`, `gpt-6.2-astra`, `gpt-5-codex`) & GPT-6/5 family.
    OpenAiResponses,
    /// Codex CLI / ChatGPT Subscription OAuth backend (`https://chatgpt.com/backend-api/codex/responses`).
    CodexOauth,
    /// Anthropic Messages API (`/v1/messages`): Claude 5.5 / Fable 5.2 / 4.x & compatible relays.
    Anthropic,
    /// Google Gemini Native API (`/v1beta/models/<model>:generateContent`).
    Gemini,
}

impl ProviderKind {
    pub fn parse(raw: &str) -> Self {
        match raw.trim().to_ascii_lowercase().as_str() {
            "openai_responses" | "responses" | "codex" | "codex_api" => Self::OpenAiResponses,
            "codex_oauth" | "chatgpt_codex" | "codex_cli" => Self::CodexOauth,
            "anthropic" | "claude" => Self::Anthropic,
            "gemini" | "google" | "google_gemini" => Self::Gemini,
            _ => Self::OpenAiChat,
        }
    }

    pub fn as_str(&self) -> &'static str {
        match self {
            Self::OpenAiChat => "openai_chat",
            Self::OpenAiResponses => "openai_responses",
            Self::CodexOauth => "codex_oauth",
            Self::Anthropic => "anthropic",
            Self::Gemini => "gemini",
        }
    }

    pub fn display_name(&self) -> &'static str {
        match self {
            Self::OpenAiChat => "OpenAI Chat 兼容",
            Self::OpenAiResponses => "OpenAI Responses / Codex API",
            Self::CodexOauth => "Codex OAuth (ChatGPT 订阅)",
            Self::Anthropic => "Anthropic Claude",
            Self::Gemini => "Google Gemini",
        }
    }
}

/// Named provider configuration profile supporting instant multi-provider & multi-model switching.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProviderProfile {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub kind: ProviderKind,
    #[serde(default = "default_provider_dialect")]
    pub dialect: String,
    pub base_url: String,
    #[serde(default)]
    pub api_key: String,
    /// Optional path to Codex CLI `auth.json` (used by `codex_oauth`).
    #[serde(default)]
    pub auth_file: String,
    /// Optional OAuth refresh token (used by `codex_oauth` for auto-renewal).
    #[serde(default)]
    pub refresh_token: String,
    /// Optional ChatGPT account ID header (used by `codex_oauth`).
    #[serde(default)]
    pub account_id: String,
    /// Allow calls without an API key (e.g. Ollama / LM Studio / local vLLM).
    #[serde(default)]
    pub api_key_optional: bool,
    pub default_model: String,
    #[serde(default)]
    pub models: Vec<String>,
    #[serde(default)]
    pub vision_supported: bool,
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default)]
    pub extra_headers: HashMap<String, String>,
}

impl ProviderProfile {
    pub fn has_credentials(&self) -> bool {
        if self.api_key_optional || is_local_url(&self.base_url) {
            return true;
        }
        if !self.api_key.trim().is_empty() {
            return true;
        }
        if self.kind == ProviderKind::CodexOauth {
            if !self.auth_file.trim().is_empty() && std::path::Path::new(&self.auth_file).exists() {
                return true;
            }
            if !self.refresh_token.trim().is_empty() {
                return true;
            }
            if crate::discovery::detect_local_codex_auth_path().is_some() {
                return true;
            }
        }
        false
    }

    pub fn masked_key_preview(&self) -> String {
        let key = self.api_key.trim();
        if key.len() > 10 {
            format!("{}...{}", &key[..6], &key[key.len() - 4..])
        } else if !key.is_empty() {
            "***".to_string()
        } else if self.kind == ProviderKind::CodexOauth {
            if !self.auth_file.trim().is_empty() {
                format!("auth.json ({})", self.auth_file)
            } else if let Some(p) = crate::discovery::detect_local_codex_auth_path() {
                format!("本机 Codex ({})", p.display())
            } else {
                String::new()
            }
        } else if self.api_key_optional || is_local_url(&self.base_url) {
            "本地免 Key".to_string()
        } else {
            String::new()
        }
    }

    pub fn to_model_config(
        &self,
        model_override: Option<&str>,
        reasoning_effort: &str,
        temperature: f32,
        max_tokens: u32,
        timeout_secs: u64,
    ) -> ModelConfig {
        let chosen_model = model_override
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or(&self.default_model)
            .to_string();
        ModelConfig {
            base_url: self.base_url.clone(),
            model: chosen_model,
            api_key: self.api_key.clone(),
            reasoning_effort: normalize_reasoning_effort(reasoning_effort).to_string(),
            provider_dialect: normalize_provider_dialect(&self.dialect).to_string(),
            provider_kind: self.kind,
            auth_file: if self.auth_file.trim().is_empty() {
                None
            } else {
                Some(self.auth_file.clone())
            },
            refresh_token: if self.refresh_token.trim().is_empty() {
                None
            } else {
                Some(self.refresh_token.clone())
            },
            account_id: if self.account_id.trim().is_empty() {
                None
            } else {
                Some(self.account_id.clone())
            },
            api_key_optional: self.api_key_optional || is_local_url(&self.base_url),
            extra_headers: self.extra_headers.clone(),
            temperature,
            max_tokens,
            timeout_secs,
        }
    }
}

/// Built-in curated provider profiles covering DeepSeek, Codex (Responses API & OAuth), OpenAI,
/// Anthropic Claude, Google Gemini, OpenRouter, and local Ollama.
pub fn default_provider_profiles() -> Vec<ProviderProfile> {
    vec![
        ProviderProfile {
            id: "deepseek".to_string(),
            name: "DeepSeek".to_string(),
            kind: ProviderKind::OpenAiChat,
            dialect: "deepseek".to_string(),
            base_url: "https://api.deepseek.com".to_string(),
            api_key: String::new(),
            auth_file: String::new(),
            refresh_token: String::new(),
            account_id: String::new(),
            api_key_optional: false,
            default_model: "deepseek-flash".to_string(),
            models: vec![
                "deepseek-flash".to_string(),
                "deepseek-v4-pro".to_string(),
            ],
            vision_supported: true,
            enabled: true,
            extra_headers: HashMap::new(),
        },
        ProviderProfile {
            id: "codex".to_string(),
            name: "OpenAI Codex (Responses API)".to_string(),
            kind: ProviderKind::OpenAiResponses,
            dialect: "openai".to_string(),
            base_url: "https://api.openai.com/v1".to_string(),
            api_key: String::new(),
            auth_file: String::new(),
            refresh_token: String::new(),
            account_id: String::new(),
            api_key_optional: false,
            default_model: "gpt-6.1-sol".to_string(),
            models: vec![
                "gpt-6.1-sol".to_string(),
                "gpt-6.2-astra".to_string(),
                "gpt-6.1-terra".to_string(),
                "gpt-6-luna".to_string(),
                "gpt-5-codex".to_string(),
                "gpt-5.3-codex".to_string(),
            ],
            vision_supported: true,
            enabled: true,
            extra_headers: HashMap::new(),
        },
        ProviderProfile {
            id: "codex-oauth".to_string(),
            name: "Codex CLI / ChatGPT OAuth".to_string(),
            kind: ProviderKind::CodexOauth,
            dialect: "openai".to_string(),
            base_url: "https://chatgpt.com/backend-api/codex".to_string(),
            api_key: String::new(),
            auth_file: String::new(),
            refresh_token: String::new(),
            account_id: String::new(),
            api_key_optional: false,
            default_model: "gpt-6.1-sol".to_string(),
            models: vec![
                "gpt-6.1-sol".to_string(),
                "gpt-6.2-astra".to_string(),
                "gpt-6.1-terra".to_string(),
                "gpt-6-luna".to_string(),
                "gpt-5.3-codex".to_string(),
            ],
            vision_supported: true,
            enabled: true,
            extra_headers: HashMap::new(),
        },
        ProviderProfile {
            id: "openai".to_string(),
            name: "OpenAI".to_string(),
            kind: ProviderKind::OpenAiChat,
            dialect: "openai".to_string(),
            base_url: "https://api.openai.com/v1".to_string(),
            api_key: String::new(),
            auth_file: String::new(),
            refresh_token: String::new(),
            account_id: String::new(),
            api_key_optional: false,
            default_model: "gpt-6.1-sol".to_string(),
            models: vec![
                "gpt-6.1-sol".to_string(),
                "gpt-6.2-astra".to_string(),
                "gpt-6.1-terra".to_string(),
                "gpt-6-luna".to_string(),
                "gpt-4.1".to_string(),
            ],
            vision_supported: true,
            enabled: true,
            extra_headers: HashMap::new(),
        },
        ProviderProfile {
            id: "anthropic".to_string(),
            name: "Claude (Anthropic)".to_string(),
            kind: ProviderKind::Anthropic,
            dialect: "generic".to_string(),
            base_url: "https://api.anthropic.com".to_string(),
            api_key: String::new(),
            auth_file: String::new(),
            refresh_token: String::new(),
            account_id: String::new(),
            api_key_optional: false,
            default_model: "claude-sonnet-5-5".to_string(),
            models: vec![
                "claude-sonnet-5-5".to_string(),
                "claude-opus-5-5".to_string(),
                "claude-fable-5-2".to_string(),
                "claude-haiku-5-5".to_string(),
                "claude-sonnet-4-5".to_string(),
            ],
            vision_supported: true,
            enabled: true,
            extra_headers: HashMap::new(),
        },
        ProviderProfile {
            id: "gemini".to_string(),
            name: "Google Gemini".to_string(),
            kind: ProviderKind::Gemini,
            dialect: "generic".to_string(),
            base_url: "https://generativelanguage.googleapis.com".to_string(),
            api_key: String::new(),
            auth_file: String::new(),
            refresh_token: String::new(),
            account_id: String::new(),
            api_key_optional: false,
            default_model: "gemini-4-hydrogen".to_string(),
            models: vec![
                "gemini-4-hydrogen".to_string(),
                "gemini-4-neon".to_string(),
                "gemini-4-carbon".to_string(),
                "gemini-4-argon".to_string(),
                "gemini-3.8-flash".to_string(),
            ],
            vision_supported: true,
            enabled: true,
            extra_headers: HashMap::new(),
        },
        ProviderProfile {
            id: "openrouter".to_string(),
            name: "OpenRouter".to_string(),
            kind: ProviderKind::OpenAiChat,
            dialect: "openai".to_string(),
            base_url: "https://openrouter.ai/api/v1".to_string(),
            api_key: String::new(),
            auth_file: String::new(),
            refresh_token: String::new(),
            account_id: String::new(),
            api_key_optional: false,
            default_model: "anthropic/claude-sonnet-5.5".to_string(),
            models: vec![
                "anthropic/claude-sonnet-5.5".to_string(),
                "openai/gpt-6.1-sol".to_string(),
                "google/gemini-4-hydrogen".to_string(),
                "deepseek/deepseek-flash".to_string(),
            ],
            vision_supported: true,
            enabled: true,
            extra_headers: HashMap::new(),
        },
        ProviderProfile {
            id: "ollama".to_string(),
            name: "Ollama (本地模型)".to_string(),
            kind: ProviderKind::OpenAiChat,
            dialect: "generic".to_string(),
            base_url: "http://127.0.0.1:11434/v1".to_string(),
            api_key: String::new(),
            auth_file: String::new(),
            refresh_token: String::new(),
            account_id: String::new(),
            api_key_optional: true,
            default_model: "qwen3:8b".to_string(),
            models: vec![
                "qwen3:8b".to_string(),
                "qwen2.5:7b".to_string(),
                "deepseek-r1:8b".to_string(),
                "llama3.2-vision".to_string(),
            ],
            vision_supported: false,
            enabled: true,
            extra_headers: HashMap::new(),
        },
    ]
}

/// Legacy v0.2.0 default `(default_model, models)` per built-in provider, used to smoothly upgrade
/// untouched config files without overwriting user-customized model lists.
pub fn legacy_default_provider_models(id: &str) -> Option<(&'static str, &'static [&'static str])> {
    match id {
        "deepseek" => Some((
            "deepseek-flash",
            &[
                "deepseek-flash",
                "deepseek-v4-pro",
                "deepseek-chat",
                "deepseek-reasoner",
            ],
        )),
        "codex" => Some((
            "gpt-5.3-codex",
            &[
                "gpt-5.3-codex",
                "gpt-5.2-codex",
                "gpt-5.1-codex",
                "gpt-5-codex",
                "codex-mini-latest",
                "gpt-5",
                "gpt-5-mini",
            ],
        )),
        "codex-oauth" => Some((
            "gpt-5.3-codex",
            &[
                "gpt-5.3-codex",
                "gpt-5.2-codex",
                "gpt-5.1-codex",
                "gpt-5.1-codex-mini",
                "gpt-5-codex",
            ],
        )),
        "openai" => Some((
            "gpt-4.1",
            &["gpt-4.1", "gpt-4.1-mini", "gpt-4o", "o3-mini", "o4-mini"],
        )),
        "anthropic" => Some((
            "claude-sonnet-4-5",
            &[
                "claude-sonnet-4-5",
                "claude-opus-4-1",
                "claude-haiku-4-5",
                "claude-3-7-sonnet-latest",
            ],
        )),
        "gemini" => Some((
            "gemini-2.5-flash",
            &[
                "gemini-2.5-flash",
                "gemini-2.5-pro",
                "gemini-3-flash-preview",
                "gemini-3-pro-preview",
            ],
        )),
        "openrouter" => Some((
            "openai/gpt-4.1",
            &[
                "openai/gpt-4.1",
                "anthropic/claude-sonnet-4.5",
                "google/gemini-2.5-pro",
                "deepseek/deepseek-r1",
            ],
        )),
        "ollama" => Some((
            "qwen2.5:7b",
            &["qwen2.5:7b", "qwen3:8b", "deepseek-r1:8b", "llama3.2-vision"],
        )),
        _ => None,
    }
}

/// Returns true if `models` is empty or matches the exact untouched v0.2.0 preset list for `id`.
pub fn is_legacy_default_model_list(id: &str, models: &[String]) -> bool {
    if models.is_empty() {
        return true;
    }
    let Some((_, legacy)) = legacy_default_provider_models(id) else {
        return false;
    };
    models.len() == legacy.len() && models.iter().all(|m| legacy.contains(&m.as_str()))
}

/// Returns true for OpenAI reasoning / GPT-5+ model families that use `max_completion_tokens`,
/// `reasoning_effort`, and reject custom `temperature` when reasoning is active.
pub fn is_openai_reasoning_family(model: &str) -> bool {
    let lower = model.trim().to_ascii_lowercase();
    let base = lower.rsplit('/').next().unwrap_or(&lower);
    base.starts_with("o1")
        || base.starts_with("o3")
        || base.starts_with("o4")
        || base.starts_with("gpt-5")
        || base.starts_with("gpt-6")
        || base.starts_with("gpt-7")
        || base.contains("codex")
        || base.contains("reasoner")
        || base.contains("thinking")
}

/// Strictly checks whether a URL targets the local device loopback interface only
/// (`127.0.0.0/8`, `::1`, or exact `localhost`). Rejects userinfo (`@`), port 0,
/// non-http(s) schemes, control/whitespace characters, LAN IPs (`10.x`, `192.168.x`),
/// link-local (`169.254.x`), unspecified (`0.0.0.0`), IPv4-mapped IPv6, and spoofed
/// domains like `localhost.evil.com` or `127.0.0.1.nip.io`.
pub fn is_strict_loopback_url(raw: &str) -> bool {
    let trimmed = raw.trim();
    if trimmed.is_empty()
        || trimmed.chars().any(|c| c.is_control() || c.is_whitespace())
        || trimmed.contains('\\')
        || trimmed.contains('?')
        || trimmed.contains('#')
    {
        return false;
    }
    let Ok(parsed) = reqwest::Url::parse(trimmed) else {
        return false;
    };
    if !matches!(parsed.scheme(), "http" | "https") {
        return false;
    }
    if !parsed.username().is_empty() || parsed.password().is_some() {
        return false;
    }
    let after_scheme = trimmed
        .split_once("://")
        .map(|(_, rest)| rest)
        .unwrap_or("");
    let authority_end = after_scheme
        .find(['/', '?', '#', '\\'])
        .unwrap_or(after_scheme.len());
    if after_scheme[..authority_end].contains('@') {
        return false;
    }
    if parsed.port() == Some(0) {
        return false;
    }
    let Some(host_raw) = parsed.host_str() else {
        return false;
    };
    if let Ok(v4) = host_raw.parse::<std::net::Ipv4Addr>() {
        return v4.is_loopback();
    }
    let v6_str = host_raw.trim_start_matches('[').trim_end_matches(']');
    if let Ok(v6) = v6_str.parse::<std::net::Ipv6Addr>() {
        return v6.is_loopback();
    }
    host_raw.trim_end_matches('.').eq_ignore_ascii_case("localhost")
}

pub fn is_local_url(url: &str) -> bool {
    let lower = url.trim().to_ascii_lowercase();
    lower.starts_with("http://127.0.0.1")
        || lower.starts_with("http://localhost")
        || lower.starts_with("http://[::1]")
        || lower.starts_with("http://10.")
        || lower.starts_with("http://192.168.")
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ModelConfig {
    pub base_url: String,
    pub model: String,
    pub api_key: String,
    #[serde(default = "default_reasoning_effort")]
    pub reasoning_effort: String,
    /// Protocol dialect: "auto" | "deepseek" | "openai" | "generic"
    #[serde(default = "default_provider_dialect")]
    pub provider_dialect: String,
    /// Wire protocol backend: "openai_chat" | "openai_responses" | "codex_oauth" | "anthropic" | "gemini"
    #[serde(default)]
    pub provider_kind: ProviderKind,
    #[serde(default)]
    pub auth_file: Option<String>,
    #[serde(default)]
    pub refresh_token: Option<String>,
    #[serde(default)]
    pub account_id: Option<String>,
    #[serde(default)]
    pub api_key_optional: bool,
    #[serde(default)]
    pub extra_headers: HashMap<String, String>,
    pub temperature: f32,
    pub max_tokens: u32,
    pub timeout_secs: u64,
}

impl Default for ModelConfig {
    fn default() -> Self {
        Self {
            base_url: "https://api.deepseek.com".to_string(),
            model: "deepseek-flash".to_string(),
            api_key: String::new(),
            reasoning_effort: default_reasoning_effort(),
            provider_dialect: default_provider_dialect(),
            provider_kind: ProviderKind::OpenAiChat,
            auth_file: None,
            refresh_token: None,
            account_id: None,
            api_key_optional: false,
            extra_headers: HashMap::new(),
            temperature: 0.1,
            max_tokens: 16384,
            timeout_secs: 120,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProviderDialect {
    DeepSeek,
    OpenAi,
    Generic,
}

impl ProviderDialect {
    pub fn resolve(raw: &str, base_url: &str, model: &str) -> Self {
        match raw.trim().to_ascii_lowercase().as_str() {
            "deepseek" => return Self::DeepSeek,
            "openai" => return Self::OpenAi,
            "generic" => return Self::Generic,
            _ => {}
        }
        let url_lower = base_url.to_ascii_lowercase();
        let model_lower = model.to_ascii_lowercase();
        if url_lower.contains("deepseek.com") || model_lower.starts_with("deepseek") {
            Self::DeepSeek
        } else if url_lower.contains("openai.com")
            || url_lower.contains("openrouter.ai")
            || model_lower.starts_with("gpt-")
            || model_lower.starts_with("o1")
            || model_lower.starts_with("o3")
            || model_lower.starts_with("o4")
            || model_lower.contains("codex")
            || model_lower.contains("gemini")
        {
            Self::OpenAi
        } else {
            Self::Generic
        }
    }

    pub fn normalize(raw: &str) -> &'static str {
        match raw.trim().to_ascii_lowercase().as_str() {
            "deepseek" => "deepseek",
            "openai" => "openai",
            "generic" => "generic",
            _ => "auto",
        }
    }
}

pub fn normalize_provider_dialect(raw: &str) -> &'static str {
    ProviderDialect::normalize(raw)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ThinkingLevel {
    Off,
    Low,
    High,
    Max,
}

impl ThinkingLevel {
    pub(crate) fn parse(raw: &str) -> Self {
        match raw.trim().to_ascii_lowercase().as_str() {
            "off" | "none" | "disabled" | "false" | "0" => Self::Off,
            "low" | "minimal" | "light" => Self::Low,
            "max" | "ultra" | "xhigh" => Self::Max,
            _ => Self::High,
        }
    }

    pub fn normalize(raw: &str) -> &'static str {
        match Self::parse(raw) {
            Self::Off => "off",
            Self::Low => "low",
            Self::High => "high",
            Self::Max => "max",
        }
    }
}

pub fn normalize_reasoning_effort(raw: &str) -> &'static str {
    ThinkingLevel::normalize(raw)
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ToolDefinition {
    #[serde(rename = "type")]
    pub kind: String,
    pub function: FunctionDefinition,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FunctionDefinition {
    pub name: String,
    pub description: String,
    pub parameters: Value,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ToolCall {
    pub id: String,
    #[serde(rename = "type")]
    pub kind: String,
    pub function: FunctionCall,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct FunctionCall {
    pub name: String,
    pub arguments: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ImageUrlPart {
    pub url: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ContentPart {
    Text { text: String },
    ImageUrl { image_url: ImageUrlPart },
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(untagged)]
pub enum MessageContent {
    Text(String),
    Parts(Vec<ContentPart>),
}

impl MessageContent {
    pub fn as_text(&self) -> Option<&str> {
        match self {
            MessageContent::Text(s) => Some(s.as_str()),
            MessageContent::Parts(parts) => parts.iter().find_map(|p| match p {
                ContentPart::Text { text } => Some(text.as_str()),
                _ => None,
            }),
        }
    }

    pub fn combined_text(&self) -> String {
        match self {
            MessageContent::Text(s) => s.clone(),
            MessageContent::Parts(parts) => parts
                .iter()
                .filter_map(|p| match p {
                    ContentPart::Text { text } => Some(text.as_str()),
                    _ => None,
                })
                .collect::<Vec<_>>()
                .join("\n"),
        }
    }

    pub fn approx_len(&self) -> usize {
        match self {
            MessageContent::Text(s) => s.len(),
            MessageContent::Parts(parts) => parts
                .iter()
                .map(|p| match p {
                    ContentPart::Text { text } => text.len(),
                    ContentPart::ImageUrl { .. } => 2000,
                })
                .sum(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ChatMessage {
    pub role: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub content: Option<MessageContent>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reasoning_content: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tool_calls: Option<Vec<ToolCall>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tool_call_id: Option<String>,
}

impl ChatMessage {
    pub fn system(content: impl Into<String>) -> Self {
        Self {
            role: "system".to_string(),
            content: Some(MessageContent::Text(content.into())),
            reasoning_content: None,
            tool_calls: None,
            tool_call_id: None,
        }
    }

    pub fn user(content: impl Into<String>) -> Self {
        Self {
            role: "user".to_string(),
            content: Some(MessageContent::Text(content.into())),
            reasoning_content: None,
            tool_calls: None,
            tool_call_id: None,
        }
    }

    pub fn user_with_image(
        text: impl Into<String>,
        mime_type: &str,
        image_base64: &str,
    ) -> Self {
        let data_url = format!("data:{};base64,{}", mime_type, image_base64);
        Self {
            role: "user".to_string(),
            content: Some(MessageContent::Parts(vec![
                ContentPart::Text { text: text.into() },
                ContentPart::ImageUrl {
                    image_url: ImageUrlPart {
                        url: data_url,
                        detail: Some("low".to_string()),
                    },
                },
            ])),
            reasoning_content: None,
            tool_calls: None,
            tool_call_id: None,
        }
    }

    pub fn assistant(
        content: Option<String>,
        reasoning_content: Option<String>,
        tool_calls: Option<Vec<ToolCall>>,
    ) -> Self {
        Self {
            role: "assistant".to_string(),
            content: content.map(MessageContent::Text),
            reasoning_content,
            tool_calls,
            tool_call_id: None,
        }
    }

    pub fn tool_result(tool_call_id: impl Into<String>, content: impl Into<String>) -> Self {
        Self {
            role: "tool".to_string(),
            content: Some(MessageContent::Text(content.into())),
            reasoning_content: None,
            tool_calls: None,
            tool_call_id: Some(tool_call_id.into()),
        }
    }

    pub fn approx_chars(&self) -> usize {
        self.content.as_ref().map(|c| c.approx_len()).unwrap_or(0)
            + self
                .reasoning_content
                .as_ref()
                .map(|r| r.len())
                .unwrap_or(0)
            + self
                .tool_calls
                .as_ref()
                .map(|tcs| {
                    tcs.iter()
                        .map(|t| t.function.name.len() + t.function.arguments.len() + 32)
                        .sum()
                })
                .unwrap_or(0)
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct TokenUsage {
    pub prompt_tokens: u64,
    pub completion_tokens: u64,
    pub total_tokens: u64,
    #[serde(default)]
    pub prompt_cache_hit_tokens: u64,
    #[serde(default)]
    pub prompt_cache_miss_tokens: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ModelResponse {
    pub content: Option<String>,
    pub reasoning_content: Option<String>,
    pub tool_calls: Vec<ToolCall>,
    pub usage: TokenUsage,
}

#[derive(Debug, Clone)]
pub struct StreamDelta {
    pub reasoning_delta: Option<String>,
    pub content_delta: Option<String>,
}

#[derive(Debug, Clone)]
pub struct RetryInfo {
    pub attempt: u32,
    pub reason: String,
    pub wait_ms: u64,
}

pub type DeltaSink = Box<dyn Fn(StreamDelta) + Send + Sync>;
pub type RetrySink = Box<dyn Fn(RetryInfo) + Send + Sync>;

#[async_trait]
pub trait ModelProvider: Send + Sync {
    fn model_name(&self) -> &str;

    fn provider_kind(&self) -> ProviderKind {
        ProviderKind::OpenAiChat
    }

    /// Returns true only when this provider strictly targets the device loopback interface
    /// and never sends prompts off-device. Defaults to `false` (fail-closed).
    fn is_local_endpoint(&self) -> bool {
        false
    }

    async fn chat(
        &self,
        messages: &[ChatMessage],
        tools: &[ToolDefinition],
    ) -> Result<ModelResponse>;

    /// Streaming chat with optional incremental delta callback and retry notifications.
    async fn chat_stream(
        &self,
        messages: &[ChatMessage],
        tools: &[ToolDefinition],
        _on_delta: Option<&DeltaSink>,
        _on_retry: Option<&RetrySink>,
        _cancel: &CancellationToken,
    ) -> Result<ModelResponse> {
        self.chat(messages, tools).await
    }
}

/// Shared pooled reqwest clients keyed by timeout so HTTP/2 + TLS sessions stay warm across tasks.
pub(crate) fn pooled_http_client(timeout_secs: u64) -> Result<Client> {
    static CLIENTS: OnceLock<Mutex<HashMap<u64, Client>>> = OnceLock::new();
    let map_lock = CLIENTS.get_or_init(|| Mutex::new(HashMap::new()));
    let key = timeout_secs.max(15);
    let mut map = map_lock.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(existing) = map.get(&key) {
        return Ok(existing.clone());
    }
    let client = Client::builder()
        .connect_timeout(Duration::from_secs(15))
        .timeout(Duration::from_secs(key))
        .pool_idle_timeout(Duration::from_secs(90))
        .build()
        .context("failed to build pooled reqwest rustls HTTP client")?;
    map.insert(key, client.clone());
    Ok(client)
}

/// Dedicated reqwest client for strict loopback local inference endpoints:
/// disables proxy env vars and HTTP redirects so loopback requests cannot escape off-device.
pub(crate) fn loopback_http_client(timeout_secs: u64) -> Result<Client> {
    let key = timeout_secs.max(5);
    Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .connect_timeout(Duration::from_secs(key.min(5)))
        .timeout(Duration::from_secs(key))
        .pool_idle_timeout(Duration::from_secs(60))
        .build()
        .context("failed to build loopback reqwest HTTP client")
}

pub(crate) enum AttemptError {
    Retryable {
        reason: String,
        retry_after_ms: Option<u64>,
    },
    Fatal(anyhow::Error),
}

pub(crate) async fn run_with_retry<F, Fut>(
    on_retry: Option<&RetrySink>,
    cancel: &CancellationToken,
    mut f: F,
) -> Result<ModelResponse>
where
    F: FnMut(u32) -> Fut,
    Fut: Future<Output = std::result::Result<ModelResponse, AttemptError>>,
{
    const MAX_ATTEMPTS: u32 = 3;
    let backoff_ms = [1200u64, 3000, 6000];

    for attempt in 1..=MAX_ATTEMPTS {
        match f(attempt).await {
            Ok(resp) => return Ok(resp),
            Err(AttemptError::Fatal(err)) => return Err(err),
            Err(AttemptError::Retryable {
                reason,
                retry_after_ms,
            }) => {
                if attempt >= MAX_ATTEMPTS {
                    return Err(anyhow!(
                        "model call failed after {} attempts: {}",
                        MAX_ATTEMPTS,
                        reason
                    ));
                }
                let wait_ms = retry_after_ms.unwrap_or(backoff_ms[(attempt - 1) as usize]);
                warn!(attempt, wait_ms, "transient model error; backing off");
                if let Some(cb) = on_retry {
                    cb(RetryInfo {
                        attempt,
                        reason: reason.clone(),
                        wait_ms,
                    });
                }
                tokio::select! {
                    _ = cancel.cancelled() => {
                        return Err(anyhow!("cancelled during retry backoff"));
                    }
                    _ = sleep(Duration::from_millis(wait_ms)) => {}
                }
            }
        }
    }

    unreachable!()
}

pub(crate) fn parse_retry_after_ms(headers: &reqwest::header::HeaderMap) -> Option<u64> {
    headers
        .get("retry-after")
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.trim().parse::<u64>().ok())
        .map(|secs| secs.min(30) * 1000)
}

/// Parse `data:<mime>;base64,<data>` into `(mime, base64_data)`.
pub(crate) fn parse_data_url(url: &str) -> Option<(&str, &str)> {
    let rest = url.strip_prefix("data:")?;
    let (meta, data) = rest.split_once(',')?;
    let mime = meta.strip_suffix(";base64").unwrap_or(meta).trim();
    if mime.is_empty() || data.is_empty() {
        return None;
    }
    Some((mime, data))
}

/// UTF-8 char-boundary safe truncation (prevents panic on multibyte Chinese error bodies!).
pub fn truncate_error(s: &str) -> String {
    if s.len() <= 500 {
        return s.to_string();
    }
    let mut end = 500;
    while end > 0 && !s.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}...", &s[..end])
}

/// Default synthetic result injected when repairing an interrupted or corrupted tool-call history.
pub const INTERRUPTED_TOOL_RESULT: &str =
    "Skipped: task was interrupted before this tool call completed.";

/// Repairs `messages` so that every `assistant` message containing `tool_calls` is immediately
/// followed by one matching `role: "tool"` message per `tool_call_id`, with no interleaved `user`
/// messages and no orphaned `tool` messages.
///
/// Valid histories are returned verbatim (preserving prompt prefix caches). Corrupted histories
/// (e.g., from legacy checkpoints interrupted mid-turn or interleaved visual fallback messages)
/// are repaired in-place so all wire protocols (OpenAI Chat, DeepSeek, Responses, Anthropic,
/// Gemini) accept the conversation without HTTP 400 errors.
pub fn sanitize_tool_call_history(messages: &[ChatMessage]) -> Vec<ChatMessage> {
    let mut out = Vec::with_capacity(messages.len());
    let mut i = 0usize;

    while i < messages.len() {
        let msg = &messages[i];

        if msg.role == "assistant" {
            let has_tool_calls = msg
                .tool_calls
                .as_ref()
                .map(|tcs| !tcs.is_empty())
                .unwrap_or(false);

            if has_tool_calls {
                let mut assistant_msg = msg.clone();
                let tcs = assistant_msg.tool_calls.as_ref().unwrap();
                let expected_ids: Vec<String> = tcs.iter().map(|tc| tc.id.clone()).collect();
                let expected_set: std::collections::HashSet<&str> =
                    expected_ids.iter().map(|s| s.as_str()).collect();

                let mut matched_tools: HashMap<String, ChatMessage> =
                    HashMap::with_capacity(expected_ids.len());
                let mut deferred_users: Vec<ChatMessage> = Vec::new();

                let mut j = i + 1;
                while j < messages.len() {
                    let next = &messages[j];
                    if next.role == "assistant" || next.role == "system" {
                        break;
                    }
                    if next.role == "tool" {
                        if let Some(ref tid) = next.tool_call_id {
                            if expected_set.contains(tid.as_str())
                                && !matched_tools.contains_key(tid)
                            {
                                matched_tools.insert(tid.clone(), next.clone());
                            }
                        }
                    } else {
                        deferred_users.push(next.clone());
                    }
                    j += 1;
                }

                // Normalize any empty `tool_calls` vec just in case (already checked non-empty).
                if assistant_msg.tool_calls.as_ref().is_some_and(|v| v.is_empty()) {
                    assistant_msg.tool_calls = None;
                }
                out.push(assistant_msg);

                let mut emitted_ids = std::collections::HashSet::with_capacity(expected_ids.len());
                for tid in &expected_ids {
                    if !emitted_ids.insert(tid.as_str()) {
                        continue;
                    }
                    if let Some(tool_msg) = matched_tools.remove(tid) {
                        out.push(tool_msg);
                    } else {
                        out.push(ChatMessage::tool_result(
                            tid.clone(),
                            INTERRUPTED_TOOL_RESULT,
                        ));
                    }
                }

                out.extend(deferred_users);
                i = j;
                continue;
            }

            let mut cloned = msg.clone();
            if cloned.tool_calls.as_ref().is_some_and(|v| v.is_empty()) {
                cloned.tool_calls = None;
            }
            out.push(cloned);
            i += 1;
            continue;
        }

        if msg.role == "tool" {
            // Orphaned tool message with no preceding `assistant(tool_calls)` — drop it.
            i += 1;
            continue;
        }

        out.push(msg.clone());
        i += 1;
    }

    out
}
