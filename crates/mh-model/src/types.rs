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
    /// OpenAI Responses API (`/v1/responses`): Codex (`gpt-5.3-codex`, `gpt-5-codex`, `codex-mini-latest`) & GPT-5 family.
    OpenAiResponses,
    /// Codex CLI / ChatGPT Subscription OAuth backend (`https://chatgpt.com/backend-api/codex/responses`).
    CodexOauth,
    /// Anthropic Messages API (`/v1/messages`): Claude 4.5 / 4.1 / 3.7 / Haiku & compatible relays.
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
                "deepseek-chat".to_string(),
                "deepseek-reasoner".to_string(),
            ],
            vision_supported: false,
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
            default_model: "gpt-5.3-codex".to_string(),
            models: vec![
                "gpt-5.3-codex".to_string(),
                "gpt-5.2-codex".to_string(),
                "gpt-5.1-codex".to_string(),
                "gpt-5-codex".to_string(),
                "codex-mini-latest".to_string(),
                "gpt-5".to_string(),
                "gpt-5-mini".to_string(),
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
            default_model: "gpt-5.3-codex".to_string(),
            models: vec![
                "gpt-5.3-codex".to_string(),
                "gpt-5.2-codex".to_string(),
                "gpt-5.1-codex".to_string(),
                "gpt-5.1-codex-mini".to_string(),
                "gpt-5-codex".to_string(),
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
            default_model: "gpt-4.1".to_string(),
            models: vec![
                "gpt-4.1".to_string(),
                "gpt-4.1-mini".to_string(),
                "gpt-4o".to_string(),
                "o3-mini".to_string(),
                "o4-mini".to_string(),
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
            default_model: "claude-sonnet-4-5".to_string(),
            models: vec![
                "claude-sonnet-4-5".to_string(),
                "claude-opus-4-1".to_string(),
                "claude-haiku-4-5".to_string(),
                "claude-3-7-sonnet-latest".to_string(),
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
            default_model: "gemini-2.5-flash".to_string(),
            models: vec![
                "gemini-2.5-flash".to_string(),
                "gemini-2.5-pro".to_string(),
                "gemini-3-flash-preview".to_string(),
                "gemini-3-pro-preview".to_string(),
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
            default_model: "openai/gpt-4.1".to_string(),
            models: vec![
                "openai/gpt-4.1".to_string(),
                "anthropic/claude-sonnet-4.5".to_string(),
                "google/gemini-2.5-pro".to_string(),
                "deepseek/deepseek-r1".to_string(),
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
            default_model: "qwen2.5:7b".to_string(),
            models: vec![
                "qwen2.5:7b".to_string(),
                "qwen3:8b".to_string(),
                "deepseek-r1:8b".to_string(),
                "llama3.2-vision".to_string(),
            ],
            vision_supported: false,
            enabled: true,
            extra_headers: HashMap::new(),
        },
    ]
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
            max_tokens: 4096,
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

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ToolCall {
    pub id: String,
    #[serde(rename = "type")]
    pub kind: String,
    pub function: FunctionCall,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FunctionCall {
    pub name: String,
    pub arguments: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ImageUrlPart {
    pub url: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ContentPart {
    Text { text: String },
    ImageUrl { image_url: ImageUrlPart },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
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

#[derive(Debug, Clone, Serialize, Deserialize)]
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
                warn!(attempt, wait_ms, reason = %reason, "transient model error; backing off");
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
