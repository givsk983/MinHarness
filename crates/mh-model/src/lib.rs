use anyhow::{anyhow, Context, Result};
use async_trait::async_trait;
use reqwest::Client;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};
use std::time::Duration;
use tokio::time::sleep;
use tokio_util::sync::CancellationToken;
use tracing::{debug, warn};

fn default_reasoning_effort() -> String {
    "high".to_string()
}

fn default_provider_dialect() -> String {
    "auto".to_string()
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
enum ThinkingLevel {
    Off,
    Low,
    High,
    Max,
}

impl ThinkingLevel {
    fn parse(raw: &str) -> Self {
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

    pub fn approx_len(&self) -> usize {
        match self {
            MessageContent::Text(s) => s.len(),
            MessageContent::Parts(parts) => parts
                .iter()
                .map(|p| match p {
                    ContentPart::Text { text } => text.len(),
                    ContentPart::ImageUrl { .. } => 2000, // visual token budget estimate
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

    async fn chat(
        &self,
        messages: &[ChatMessage],
        tools: &[ToolDefinition],
    ) -> Result<ModelResponse>;

    /// Streaming chat with optional incremental delta callback and retry notifications.
    /// Default implementation delegates to `chat()`.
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
fn pooled_http_client(timeout_secs: u64) -> Result<Client> {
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

pub struct OpenAiCompatProvider {
    cfg: ModelConfig,
    dialect: ProviderDialect,
    endpoint: String,
    http: Client,
}

impl OpenAiCompatProvider {
    pub fn new(cfg: ModelConfig) -> Result<Self> {
        let trimmed = cfg.base_url.trim_end_matches('/');
        let endpoint = if trimmed.ends_with("/chat/completions") {
            trimmed.to_string()
        } else if trimmed.ends_with("/v1") {
            format!("{}/chat/completions", trimmed)
        } else {
            format!("{}/v1/chat/completions", trimmed)
        };

        let dialect = ProviderDialect::resolve(&cfg.provider_dialect, &cfg.base_url, &cfg.model);
        let http = pooled_http_client(cfg.timeout_secs)?;

        Ok(Self {
            cfg,
            dialect,
            endpoint,
            http,
        })
    }

    pub fn dialect(&self) -> ProviderDialect {
        self.dialect
    }
}

#[derive(Serialize)]
struct ThinkingParam {
    #[serde(rename = "type")]
    kind: &'static str,
}

#[derive(Serialize)]
struct StreamOptions {
    include_usage: bool,
}

#[derive(Serialize)]
struct ChatCompletionRequest<'a> {
    model: &'a str,
    messages: Vec<ChatMessage>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    tools: Vec<ToolDefinition>,
    #[serde(skip_serializing_if = "Option::is_none")]
    tool_choice: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    thinking: Option<ThinkingParam>,
    #[serde(skip_serializing_if = "Option::is_none")]
    reasoning_effort: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    temperature: Option<f32>,
    max_tokens: u32,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    stream: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    stream_options: Option<StreamOptions>,
}

impl OpenAiCompatProvider {
    fn prepare_messages(&self, messages: &[ChatMessage]) -> Vec<ChatMessage> {
        if self.dialect == ProviderDialect::DeepSeek {
            // DeepSeek protocol: keep reasoning_content for tool turns within the latest user turn,
            // strip reasoning_content from older completed turns to avoid wasted tokens / 400 errors.
            let last_user_idx = messages
                .iter()
                .rposition(|m| m.role == "user")
                .unwrap_or(0);
            messages
                .iter()
                .enumerate()
                .map(|(i, m)| {
                    if i < last_user_idx && m.reasoning_content.is_some() {
                        let mut cloned = m.clone();
                        cloned.reasoning_content = None;
                        cloned
                    } else {
                        m.clone()
                    }
                })
                .collect()
        } else {
            // Non-DeepSeek OpenAI-compatible APIs reject unknown `reasoning_content` request fields.
            messages
                .iter()
                .map(|m| {
                    if m.reasoning_content.is_some() {
                        let mut cloned = m.clone();
                        cloned.reasoning_content = None;
                        cloned
                    } else {
                        m.clone()
                    }
                })
                .collect()
        }
    }

    fn build_request<'a>(
        &'a self,
        messages: &[ChatMessage],
        tools: &[ToolDefinition],
        stream: bool,
    ) -> ChatCompletionRequest<'a> {
        let model_lower = self.cfg.model.to_ascii_lowercase();
        let is_legacy_reasoner = model_lower.contains("reasoner");
        let level = ThinkingLevel::parse(&self.cfg.reasoning_effort);

        let (thinking, reasoning_effort, temperature, effective_max_tokens) = match self.dialect {
            ProviderDialect::DeepSeek => match level {
                ThinkingLevel::Off if !is_legacy_reasoner => (
                    Some(ThinkingParam { kind: "disabled" }),
                    None,
                    Some(self.cfg.temperature),
                    self.cfg.max_tokens.max(1024),
                ),
                ThinkingLevel::Low => (
                    Some(ThinkingParam { kind: "enabled" }),
                    Some("low"),
                    None,
                    self.cfg.max_tokens.max(4096),
                ),
                ThinkingLevel::Max => (
                    Some(ThinkingParam { kind: "enabled" }),
                    Some("max"),
                    None,
                    self.cfg.max_tokens.max(16384),
                ),
                _ => (
                    Some(ThinkingParam { kind: "enabled" }),
                    Some("high"),
                    None,
                    self.cfg.max_tokens.max(8192),
                ),
            },
            ProviderDialect::OpenAi => {
                let is_reasoning_family = model_lower.starts_with("o1")
                    || model_lower.starts_with("o3")
                    || model_lower.starts_with("o4")
                    || model_lower.starts_with("gpt-5")
                    || model_lower.contains("reasoner")
                    || model_lower.contains("thinking");
                let eff = match level {
                    ThinkingLevel::Off => None,
                    ThinkingLevel::Low => Some("low"),
                    ThinkingLevel::High => Some("high"),
                    ThinkingLevel::Max => Some("high"),
                };
                (
                    None,
                    if is_reasoning_family { eff } else { None },
                    if is_reasoning_family && eff.is_some() {
                        None
                    } else {
                        Some(self.cfg.temperature)
                    },
                    if is_reasoning_family && eff.is_some() {
                        self.cfg.max_tokens.max(8192)
                    } else {
                        self.cfg.max_tokens
                    },
                )
            }
            ProviderDialect::Generic => (None, None, Some(self.cfg.temperature), self.cfg.max_tokens),
        };

        ChatCompletionRequest {
            model: &self.cfg.model,
            messages: self.prepare_messages(messages),
            tools: tools.to_vec(),
            tool_choice: if tools.is_empty() { None } else { Some("auto") },
            thinking,
            reasoning_effort,
            temperature,
            max_tokens: effective_max_tokens,
            stream,
            stream_options: if stream {
                Some(StreamOptions {
                    include_usage: true,
                })
            } else {
                None
            },
        }
    }

    async fn send_once(
        &self,
        messages: &[ChatMessage],
        tools: &[ToolDefinition],
        stream: bool,
        on_delta: Option<&DeltaSink>,
        cancel: &CancellationToken,
    ) -> std::result::Result<ModelResponse, AttemptError> {
        let req_body = self.build_request(messages, tools, stream);

        debug!(
            endpoint = %self.endpoint,
            model = %self.cfg.model,
            dialect = ?self.dialect,
            effort = %self.cfg.reasoning_effort,
            stream,
            msg_count = messages.len(),
            "sending chat completion request"
        );

        let resp = tokio::select! {
            _ = cancel.cancelled() => {
                return Err(AttemptError::Fatal(anyhow!("cancelled while sending model request")));
            }
            r = self
                .http
                .post(&self.endpoint)
                .bearer_auth(&self.cfg.api_key)
                .json(&req_body)
                .send() => {
                r.map_err(|e| AttemptError::Retryable {
                    reason: format!("HTTP request to {} failed: {}", self.endpoint, e),
                    retry_after_ms: None,
                })?
            }
        };

        let status = resp.status();
        let retry_after_ms = resp
            .headers()
            .get("retry-after")
            .and_then(|v| v.to_str().ok())
            .and_then(|s| s.trim().parse::<u64>().ok())
            .map(|secs| secs.min(30) * 1000);

        let content_type = resp
            .headers()
            .get(reqwest::header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("")
            .to_ascii_lowercase();

        if !status.is_success() {
            let body_text = resp.text().await.unwrap_or_default();
            let err_msg = format!(
                "model API error (HTTP {}): {}",
                status.as_u16(),
                truncate_error(&body_text)
            );
            let is_retryable = matches!(status.as_u16(), 408 | 429 | 500 | 502 | 503 | 504);
            return if is_retryable {
                Err(AttemptError::Retryable {
                    reason: err_msg,
                    retry_after_ms,
                })
            } else {
                Err(AttemptError::Fatal(anyhow!(err_msg)))
            };
        }

        if stream && content_type.contains("text/event-stream") {
            return parse_sse_response(resp, on_delta, cancel).await;
        }

        // Standard JSON response (non-streaming or provider ignored stream=true)
        let body_text = tokio::select! {
            _ = cancel.cancelled() => {
                return Err(AttemptError::Fatal(anyhow!("cancelled while reading model response")));
            }
            t = resp.text() => {
                t.map_err(|e| AttemptError::Retryable {
                    reason: format!("failed to read response body: {}", e),
                    retry_after_ms: None,
                })?
            }
        };

        parse_json_completion(&body_text).map_err(AttemptError::Fatal)
    }
}

enum AttemptError {
    Retryable {
        reason: String,
        retry_after_ms: Option<u64>,
    },
    Fatal(anyhow::Error),
}

#[derive(Deserialize)]
struct ChatCompletionResponse {
    choices: Vec<Choice>,
    #[serde(default)]
    usage: Option<RawUsage>,
}

#[derive(Deserialize)]
struct Choice {
    message: RawMessage,
}

#[derive(Deserialize)]
struct RawMessage {
    #[serde(default)]
    content: Option<String>,
    #[serde(default)]
    reasoning_content: Option<String>,
    #[serde(default)]
    tool_calls: Option<Vec<ToolCall>>,
}

#[derive(Deserialize)]
struct RawUsage {
    #[serde(default)]
    prompt_tokens: u64,
    #[serde(default)]
    completion_tokens: u64,
    #[serde(default)]
    total_tokens: u64,
    #[serde(default)]
    prompt_cache_hit_tokens: Option<u64>,
    #[serde(default)]
    prompt_cache_miss_tokens: Option<u64>,
    #[serde(default)]
    prompt_tokens_details: Option<PromptTokensDetails>,
}

#[derive(Deserialize)]
struct PromptTokensDetails {
    #[serde(default)]
    cached_tokens: u64,
}

fn convert_usage(u: RawUsage) -> TokenUsage {
    let cache_hit = u
        .prompt_cache_hit_tokens
        .or_else(|| u.prompt_tokens_details.map(|d| d.cached_tokens))
        .unwrap_or(0);
    let cache_miss = u
        .prompt_cache_miss_tokens
        .unwrap_or_else(|| u.prompt_tokens.saturating_sub(cache_hit));
    TokenUsage {
        prompt_tokens: u.prompt_tokens,
        completion_tokens: u.completion_tokens,
        total_tokens: u.total_tokens,
        prompt_cache_hit_tokens: cache_hit,
        prompt_cache_miss_tokens: cache_miss,
    }
}

fn parse_json_completion(body_text: &str) -> Result<ModelResponse> {
    let parsed: ChatCompletionResponse = serde_json::from_str(body_text).with_context(|| {
        format!(
            "failed to decode model response JSON: {}",
            truncate_error(body_text)
        )
    })?;

    let choice = parsed
        .choices
        .into_iter()
        .next()
        .ok_or_else(|| anyhow!("model returned empty choices array"))?;

    let usage = parsed.usage.map(convert_usage).unwrap_or_default();

    Ok(ModelResponse {
        content: choice.message.content,
        reasoning_content: choice.message.reasoning_content,
        tool_calls: choice.message.tool_calls.unwrap_or_default(),
        usage,
    })
}

#[derive(Deserialize)]
struct StreamChunk {
    #[serde(default)]
    choices: Vec<StreamChoice>,
    #[serde(default)]
    usage: Option<RawUsage>,
}

#[derive(Deserialize)]
struct StreamChoice {
    #[serde(default)]
    delta: StreamDeltaMsg,
}

#[derive(Default, Deserialize)]
struct StreamDeltaMsg {
    #[serde(default)]
    content: Option<String>,
    #[serde(default)]
    reasoning_content: Option<String>,
    #[serde(default)]
    tool_calls: Option<Vec<StreamToolCallDelta>>,
}

#[derive(Deserialize)]
struct StreamToolCallDelta {
    #[serde(default)]
    index: usize,
    #[serde(default)]
    id: Option<String>,
    #[serde(rename = "type", default)]
    kind: Option<String>,
    #[serde(default)]
    function: Option<StreamFunctionDelta>,
}

#[derive(Deserialize)]
struct StreamFunctionDelta {
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    arguments: Option<String>,
}

async fn parse_sse_response(
    mut resp: reqwest::Response,
    on_delta: Option<&DeltaSink>,
    cancel: &CancellationToken,
) -> std::result::Result<ModelResponse, AttemptError> {
    let mut content = String::new();
    let mut reasoning = String::new();
    let mut tool_calls_map: Vec<ToolCall> = Vec::new();
    let mut usage = TokenUsage::default();
    let mut buf = Vec::<u8>::with_capacity(4096);

    loop {
        let chunk_opt = tokio::select! {
            _ = cancel.cancelled() => {
                return Err(AttemptError::Fatal(anyhow!("cancelled while streaming model response")));
            }
            c = resp.chunk() => {
                c.map_err(|e| AttemptError::Retryable {
                    reason: format!("stream read interrupted: {}", e),
                    retry_after_ms: None,
                })?
            }
        };

        let Some(chunk) = chunk_opt else {
            break;
        };
        buf.extend_from_slice(&chunk);

        while let Some(pos) = buf.iter().position(|&b| b == b'\n') {
            let line_bytes: Vec<u8> = buf.drain(..=pos).collect();
            let line = String::from_utf8_lossy(&line_bytes);
            let trimmed = line.trim();
            if trimmed.is_empty() || trimmed.starts_with(':') {
                continue;
            }
            let Some(data) = trimmed.strip_prefix("data:").map(str::trim) else {
                continue;
            };
            if data == "[DONE]" {
                continue;
            }
            if let Ok(parsed) = serde_json::from_str::<StreamChunk>(data) {
                if let Some(u) = parsed.usage {
                    usage = convert_usage(u);
                }
                if let Some(ch) = parsed.choices.into_iter().next() {
                    let mut r_delta = None;
                    let mut c_delta = None;
                    if let Some(r) = ch.delta.reasoning_content {
                        if !r.is_empty() {
                            reasoning.push_str(&r);
                            r_delta = Some(r);
                        }
                    }
                    if let Some(c) = ch.delta.content {
                        if !c.is_empty() {
                            content.push_str(&c);
                            c_delta = Some(c);
                        }
                    }
                    if (r_delta.is_some() || c_delta.is_some()) && on_delta.is_some() {
                        if let Some(cb) = on_delta {
                            cb(StreamDelta {
                                reasoning_delta: r_delta,
                                content_delta: c_delta,
                            });
                        }
                    }
                    if let Some(tcs) = ch.delta.tool_calls {
                        for tc in tcs {
                            while tool_calls_map.len() <= tc.index {
                                tool_calls_map.push(ToolCall {
                                    id: String::new(),
                                    kind: "function".to_string(),
                                    function: FunctionCall {
                                        name: String::new(),
                                        arguments: String::new(),
                                    },
                                });
                            }
                            let slot = &mut tool_calls_map[tc.index];
                            if let Some(id) = tc.id {
                                if !id.is_empty() {
                                    slot.id = id;
                                }
                            }
                            if let Some(k) = tc.kind {
                                if !k.is_empty() {
                                    slot.kind = k;
                                }
                            }
                            if let Some(f) = tc.function {
                                if let Some(n) = f.name {
                                    slot.function.name.push_str(&n);
                                }
                                if let Some(a) = f.arguments {
                                    slot.function.arguments.push_str(&a);
                                }
                            }
                        }
                    }
                }
            }
        }
    }

    // Filter out any completely empty placeholder slots
    tool_calls_map.retain(|tc| !tc.function.name.is_empty());

    Ok(ModelResponse {
        content: if content.is_empty() {
            None
        } else {
            Some(content)
        },
        reasoning_content: if reasoning.is_empty() {
            None
        } else {
            Some(reasoning)
        },
        tool_calls: tool_calls_map,
        usage,
    })
}

#[async_trait]
impl ModelProvider for OpenAiCompatProvider {
    fn model_name(&self) -> &str {
        &self.cfg.model
    }

    async fn chat(
        &self,
        messages: &[ChatMessage],
        tools: &[ToolDefinition],
    ) -> Result<ModelResponse> {
        let cancel = CancellationToken::new();
        self.chat_stream(messages, tools, None, None, &cancel).await
    }

    async fn chat_stream(
        &self,
        messages: &[ChatMessage],
        tools: &[ToolDefinition],
        on_delta: Option<&DeltaSink>,
        on_retry: Option<&RetrySink>,
        cancel: &CancellationToken,
    ) -> Result<ModelResponse> {
        if self.cfg.api_key.trim().is_empty() {
            return Err(anyhow!(
                "API key is empty. Set DEEPSEEK_API_KEY (or MH_API_KEY) or configure api_key in minharness.toml"
            ));
        }

        let want_stream = on_delta.is_some();
        const MAX_ATTEMPTS: u32 = 3;
        let backoff_ms = [1200u64, 3000, 6000];

        for attempt in 1..=MAX_ATTEMPTS {
            match self
                .send_once(messages, tools, want_stream, on_delta, cancel)
                .await
            {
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_deepseek_endpoint_urls() {
        let p1 = OpenAiCompatProvider::new(ModelConfig {
            base_url: "https://api.deepseek.com".into(),
            ..Default::default()
        })
        .unwrap();
        assert_eq!(p1.endpoint, "https://api.deepseek.com/v1/chat/completions");

        let p2 = OpenAiCompatProvider::new(ModelConfig {
            base_url: "https://api.deepseek.com/v1/".into(),
            ..Default::default()
        })
        .unwrap();
        assert_eq!(p2.endpoint, "https://api.deepseek.com/v1/chat/completions");
    }

    #[test]
    fn truncates_multibyte_utf8_errors_without_panicking() {
        // 200 Chinese chars = 600 UTF-8 bytes; byte 500 falls inside a 3-byte char!
        let chinese_err = "错误".repeat(150);
        let truncated = truncate_error(&chinese_err);
        assert!(truncated.ends_with("..."));
        assert!(truncated.len() <= 503);
    }

    #[test]
    fn serializes_deepseek_thinking_depth_and_openai_reasoning_correctly() {
        let msgs = vec![
            ChatMessage::user("turn 1"),
            ChatMessage::assistant(Some("ok".into()), Some("old thought".into()), None),
            ChatMessage::user("turn 2"),
            ChatMessage::assistant(None, Some("active thought".into()), None),
        ];

        // DeepSeek: strips reasoning_content from older user turns, keeps latest turn's reasoning_content
        let p_ds = OpenAiCompatProvider::new(ModelConfig {
            model: "deepseek-flash".into(),
            reasoning_effort: "low".into(),
            ..Default::default()
        })
        .unwrap();
        let req_ds = p_ds.build_request(&msgs, &[], false);
        assert!(req_ds.messages[1].reasoning_content.is_none());
        assert_eq!(
            req_ds.messages[3].reasoning_content.as_deref(),
            Some("active thought")
        );
        let v_ds = serde_json::to_value(&req_ds).unwrap();
        assert_eq!(v_ds["thinking"]["type"], "enabled");
        assert_eq!(v_ds["reasoning_effort"], "low");

        // OpenAI o3/gpt-5: sets reasoning_effort without DeepSeek `thinking`, strips all reasoning_content
        let p_oai = OpenAiCompatProvider::new(ModelConfig {
            base_url: "https://api.openai.com/v1".into(),
            model: "o3-mini".into(),
            reasoning_effort: "high".into(),
            ..Default::default()
        })
        .unwrap();
        let req_oai = p_oai.build_request(&msgs, &[], true);
        assert!(req_oai.messages[3].reasoning_content.is_none());
        let v_oai = serde_json::to_value(&req_oai).unwrap();
        assert!(v_oai.get("thinking").is_none());
        assert_eq!(v_oai["reasoning_effort"], "high");
        assert_eq!(v_oai["stream"], true);
    }

    #[test]
    fn serializes_multimodal_user_message() {
        let msg = ChatMessage::user_with_image("look", "image/jpeg", "AAAA");
        let v = serde_json::to_value(&msg).unwrap();
        assert_eq!(v["role"], "user");
        assert_eq!(v["content"][0]["type"], "text");
        assert_eq!(v["content"][1]["type"], "image_url");
        assert_eq!(v["content"][1]["image_url"]["url"], "data:image/jpeg;base64,AAAA");
    }
}
