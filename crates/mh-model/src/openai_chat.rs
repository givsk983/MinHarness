use crate::types::{
    is_local_url, parse_retry_after_ms, pooled_http_client, run_with_retry, truncate_error,
    AttemptError, ChatMessage, DeltaSink, FunctionCall, ModelConfig, ModelProvider, ModelResponse,
    ProviderDialect, ProviderKind, RetrySink, StreamDelta, ThinkingLevel, TokenUsage, ToolCall,
    ToolDefinition,
};
use anyhow::{anyhow, Context, Result};
use async_trait::async_trait;
use reqwest::Client;
use serde::{Deserialize, Serialize};
use tokio_util::sync::CancellationToken;
use tracing::debug;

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

    pub fn endpoint(&self) -> &str {
        &self.endpoint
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
pub(crate) struct ChatCompletionRequest<'a> {
    model: &'a str,
    pub(crate) messages: Vec<ChatMessage>,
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
    #[serde(skip_serializing_if = "Option::is_none")]
    max_tokens: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    max_completion_tokens: Option<u32>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    stream: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    stream_options: Option<StreamOptions>,
}

impl OpenAiCompatProvider {
    fn prepare_messages(&self, messages: &[ChatMessage]) -> Vec<ChatMessage> {
        if self.dialect == ProviderDialect::DeepSeek {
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

    pub(crate) fn build_request<'a>(
        &'a self,
        messages: &[ChatMessage],
        tools: &[ToolDefinition],
        stream: bool,
    ) -> ChatCompletionRequest<'a> {
        let model_lower = self.cfg.model.to_ascii_lowercase();
        let is_legacy_reasoner = model_lower.contains("reasoner");
        let level = ThinkingLevel::parse(&self.cfg.reasoning_effort);

        let (thinking, reasoning_effort, temperature, max_tokens, max_completion_tokens) = match self.dialect {
            ProviderDialect::DeepSeek => match level {
                ThinkingLevel::Off if !is_legacy_reasoner => (
                    Some(ThinkingParam { kind: "disabled" }),
                    None,
                    Some(self.cfg.temperature),
                    Some(self.cfg.max_tokens.max(1024)),
                    None,
                ),
                ThinkingLevel::Low => (
                    Some(ThinkingParam { kind: "enabled" }),
                    Some("low"),
                    None,
                    Some(self.cfg.max_tokens.max(4096)),
                    None,
                ),
                ThinkingLevel::Max => (
                    Some(ThinkingParam { kind: "enabled" }),
                    Some("max"),
                    None,
                    Some(self.cfg.max_tokens.max(16384)),
                    None,
                ),
                _ => (
                    Some(ThinkingParam { kind: "enabled" }),
                    Some("high"),
                    None,
                    Some(self.cfg.max_tokens.max(8192)),
                    None,
                ),
            },
            ProviderDialect::OpenAi => {
                let is_reasoning_family = crate::types::is_openai_reasoning_family(&self.cfg.model);
                let eff = match level {
                    ThinkingLevel::Off => None,
                    ThinkingLevel::Low => Some("low"),
                    ThinkingLevel::High => Some("high"),
                    ThinkingLevel::Max => Some("high"),
                };
                if is_reasoning_family {
                    let max_comp = match level {
                        ThinkingLevel::Max => self.cfg.max_tokens.max(16384),
                        ThinkingLevel::High => self.cfg.max_tokens.max(8192),
                        ThinkingLevel::Low | ThinkingLevel::Off => self.cfg.max_tokens.max(4096),
                    };
                    (None, eff, None, None, Some(max_comp))
                } else {
                    (None, None, Some(self.cfg.temperature), Some(self.cfg.max_tokens), None)
                }
            }
            ProviderDialect::Generic => {
                (None, None, Some(self.cfg.temperature), Some(self.cfg.max_tokens), None)
            }
        };

        ChatCompletionRequest {
            model: &self.cfg.model,
            messages: self.prepare_messages(messages),
            tools: tools.to_vec(),
            tool_choice: if tools.is_empty() { None } else { Some("auto") },
            thinking,
            reasoning_effort,
            temperature,
            max_tokens,
            max_completion_tokens,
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

        let mut builder = self.http.post(&self.endpoint).json(&req_body);
        if !self.cfg.api_key.trim().is_empty() {
            builder = builder.bearer_auth(self.cfg.api_key.trim());
        }
        for (k, v) in &self.cfg.extra_headers {
            if !k.trim().is_empty() && !v.trim().is_empty() {
                builder = builder.header(k.trim(), v.trim());
            }
        }

        let resp = tokio::select! {
            _ = cancel.cancelled() => {
                return Err(AttemptError::Fatal(anyhow!("cancelled while sending model request")));
            }
            r = builder.send() => {
                r.map_err(|e| AttemptError::Retryable {
                    reason: format!("HTTP request to {} failed: {}", self.endpoint, e),
                    retry_after_ms: None,
                })?
            }
        };

        let status = resp.status();
        let retry_after_ms = parse_retry_after_ms(resp.headers());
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
    reasoning: Option<String>,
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
        reasoning_content: choice.message.reasoning_content.or(choice.message.reasoning),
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
    reasoning: Option<String>,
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
                    if let Some(r) = ch.delta.reasoning_content.or(ch.delta.reasoning) {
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

    fn provider_kind(&self) -> ProviderKind {
        ProviderKind::OpenAiChat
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
        let key_optional = self.cfg.api_key_optional || is_local_url(&self.cfg.base_url);
        if self.cfg.api_key.trim().is_empty() && !key_optional {
            return Err(anyhow!(
                "API key is empty for model '{}'. Configure api_key in providers / minharness.toml or set the corresponding env var.",
                self.cfg.model
            ));
        }

        let want_stream = on_delta.is_some();
        run_with_retry(on_retry, cancel, |_| {
            self.send_once(messages, tools, want_stream, on_delta, cancel)
        })
        .await
    }
}
