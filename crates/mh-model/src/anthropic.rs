use crate::types::{
    parse_data_url, parse_retry_after_ms, pooled_http_client, run_with_retry,
    sanitize_tool_call_history, truncate_error, AttemptError, ChatMessage, ContentPart, DeltaSink,
    FunctionCall, MessageContent, ModelConfig, ModelProvider, ModelResponse, ProviderKind,
    RetrySink, StreamDelta, ThinkingLevel, TokenUsage, ToolCall, ToolDefinition,
};
use anyhow::{anyhow, Context, Result};
use async_trait::async_trait;
use reqwest::Client;
use serde_json::{json, Value};
use std::collections::HashMap;
use tokio_util::sync::CancellationToken;
use tracing::debug;

const ANTHROPIC_VERSION: &str = "2023-06-01";

fn uses_adaptive_thinking(model: &str) -> bool {
    let lower = model.trim().to_ascii_lowercase();
    let base = lower.rsplit('/').next().unwrap_or(&lower);
    base.contains("fable")
        || base.contains("-5-")
        || base.contains("-5.")
        || base.contains("-6-")
        || base.contains("-6.")
        || base.contains("-4-7")
        || base.contains("-4.7")
        || base.contains("-4-8")
        || base.contains("-4.8")
        || base.contains("-4-9")
        || base.contains("-4.9")
        || base.ends_with("claude-5")
        || base.ends_with("-opus-5")
        || base.ends_with("-sonnet-5")
        || base.ends_with("-haiku-5")
        || base.ends_with("claude-6")
        || base.ends_with("-opus-6")
        || base.ends_with("-sonnet-6")
        || base.ends_with("-haiku-6")
}

/// Native Anthropic Messages API (`/v1/messages`) provider for Claude models (and compatible relays).
pub struct AnthropicProvider {
    cfg: ModelConfig,
    endpoint: String,
    http: Client,
}

impl AnthropicProvider {
    pub fn new(cfg: ModelConfig) -> Result<Self> {
        let trimmed = cfg.base_url.trim().trim_end_matches('/');
        let endpoint = if trimmed.is_empty() {
            "https://api.anthropic.com/v1/messages".to_string()
        } else if trimmed.ends_with("/messages") {
            trimmed.to_string()
        } else if trimmed.ends_with("/v1") {
            format!("{}/messages", trimmed)
        } else {
            format!("{}/v1/messages", trimmed)
        };
        let http = pooled_http_client(cfg.timeout_secs)?;
        Ok(Self {
            cfg,
            endpoint,
            http,
        })
    }

    pub fn endpoint(&self) -> &str {
        &self.endpoint
    }

    pub(crate) fn build_request_json(
        &self,
        messages: &[ChatMessage],
        tools: &[ToolDefinition],
        stream: bool,
    ) -> Value {
        let sanitized = sanitize_tool_call_history(messages);
        let mut system_parts = Vec::new();
        let mut out_messages: Vec<(String, Vec<Value>)> = Vec::new();

        let push_blocks = |out: &mut Vec<(String, Vec<Value>)>, role: &str, blocks: Vec<Value>| {
            if blocks.is_empty() {
                return;
            }
            if let Some((last_role, last_blocks)) = out.last_mut() {
                if last_role == role {
                    last_blocks.extend(blocks);
                    return;
                }
            }
            out.push((role.to_string(), blocks));
        };

        for msg in &sanitized {
            match msg.role.as_str() {
                "system" => {
                    if let Some(c) = &msg.content {
                        let t = c.combined_text();
                        if !t.trim().is_empty() {
                            system_parts.push(t);
                        }
                    }
                }
                "user" => {
                    let blocks = match &msg.content {
                        Some(MessageContent::Text(t)) => vec![json!({ "type": "text", "text": t })],
                        Some(MessageContent::Parts(parts)) => parts
                            .iter()
                            .filter_map(|p| match p {
                                ContentPart::Text { text } => {
                                    Some(json!({ "type": "text", "text": text }))
                                }
                                ContentPart::ImageUrl { image_url } => {
                                    if let Some((mime, data)) = parse_data_url(&image_url.url) {
                                        Some(json!({
                                            "type": "image",
                                            "source": {
                                                "type": "base64",
                                                "media_type": mime,
                                                "data": data
                                            }
                                        }))
                                    } else {
                                        Some(json!({
                                            "type": "image",
                                            "source": {
                                                "type": "url",
                                                "url": image_url.url
                                            }
                                        }))
                                    }
                                }
                            })
                            .collect(),
                        None => vec![],
                    };
                    push_blocks(&mut out_messages, "user", blocks);
                }
                "assistant" => {
                    let mut blocks = Vec::new();
                    if let Some(c) = &msg.content {
                        let text = c.combined_text();
                        if !text.is_empty() {
                            blocks.push(json!({ "type": "text", "text": text }));
                        }
                    }
                    if let Some(tcs) = &msg.tool_calls {
                        for (idx, tc) in tcs.iter().enumerate() {
                            let id = if tc.id.trim().is_empty() {
                                format!("toolu_{}", idx)
                            } else {
                                tc.id.clone()
                            };
                            let input_val: Value =
                                serde_json::from_str(&tc.function.arguments).unwrap_or_else(|_| json!({}));
                            blocks.push(json!({
                                "type": "tool_use",
                                "id": id,
                                "name": tc.function.name,
                                "input": input_val
                            }));
                        }
                    }
                    push_blocks(&mut out_messages, "assistant", blocks);
                }
                "tool" => {
                    let tool_use_id = msg
                        .tool_call_id
                        .clone()
                        .unwrap_or_else(|| "toolu_0".to_string());
                    let content = msg
                        .content
                        .as_ref()
                        .map(|c| c.combined_text())
                        .unwrap_or_default();
                    push_blocks(
                        &mut out_messages,
                        "user",
                        vec![json!({
                            "type": "tool_result",
                            "tool_use_id": tool_use_id,
                            "content": content
                        })],
                    );
                }
                _ => {}
            }
        }

        let anthropic_messages: Vec<Value> = out_messages
            .into_iter()
            .map(|(role, content)| {
                json!({
                    "role": role,
                    "content": content
                })
            })
            .collect();

        let anthropic_tools: Vec<Value> = tools
            .iter()
            .map(|t| {
                json!({
                    "name": t.function.name,
                    "description": t.function.description,
                    "input_schema": t.function.parameters
                })
            })
            .collect();

        let level = ThinkingLevel::parse(&self.cfg.reasoning_effort);
        if uses_adaptive_thinking(&self.cfg.model) {
            let (effort, min_tokens, enable_adaptive) = match level {
                ThinkingLevel::Off => ("low", 4096u32, false),
                ThinkingLevel::Low => ("low", 4096u32, true),
                ThinkingLevel::High => ("high", 8192u32, true),
                ThinkingLevel::Max => ("max", 16384u32, true),
            };
            let effective_max_tokens = self.cfg.max_tokens.max(min_tokens);
            let mut body = json!({
                "model": self.cfg.model,
                "max_tokens": effective_max_tokens,
                "messages": anthropic_messages,
                "stream": stream,
                "output_config": {
                    "effort": effort
                }
            });
            if !system_parts.is_empty() {
                body["system"] = json!(system_parts.join("\n\n"));
            }
            if !anthropic_tools.is_empty() {
                body["tools"] = Value::Array(anthropic_tools);
            }
            if enable_adaptive {
                body["thinking"] = json!({
                    "type": "adaptive"
                });
            }
            body
        } else {
            let thinking_budget = match level {
                ThinkingLevel::Off => None,
                ThinkingLevel::Low => Some(2048u32),
                ThinkingLevel::High => Some(6144u32),
                ThinkingLevel::Max => Some(12288u32),
            };

            let effective_max_tokens = match thinking_budget {
                Some(budget) => self.cfg.max_tokens.max(budget + 4096),
                None => self.cfg.max_tokens.max(1024),
            };

            let mut body = json!({
                "model": self.cfg.model,
                "max_tokens": effective_max_tokens,
                "messages": anthropic_messages,
                "stream": stream,
            });

            if !system_parts.is_empty() {
                body["system"] = json!(system_parts.join("\n\n"));
            }
            if !anthropic_tools.is_empty() {
                body["tools"] = Value::Array(anthropic_tools);
            }
            if let Some(budget) = thinking_budget {
                body["thinking"] = json!({
                    "type": "enabled",
                    "budget_tokens": budget
                });
            } else {
                body["temperature"] = json!(self.cfg.temperature);
            }

            body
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
        let req_body = self.build_request_json(messages, tools, stream);

        debug!(
            endpoint = %self.endpoint,
            model = %self.cfg.model,
            stream,
            msg_count = messages.len(),
            "sending Anthropic Messages request"
        );

        let mut builder = self
            .http
            .post(&self.endpoint)
            .header("x-api-key", self.cfg.api_key.trim())
            .header("anthropic-version", ANTHROPIC_VERSION)
            .json(&req_body);

        for (k, v) in &self.cfg.extra_headers {
            if !k.trim().is_empty() && !v.trim().is_empty() {
                builder = builder.header(k.trim(), v.trim());
            }
        }

        let resp = tokio::select! {
            _ = cancel.cancelled() => {
                return Err(AttemptError::Fatal(anyhow!("cancelled while sending Anthropic request")));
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
                "Anthropic API error (HTTP {}): {}",
                status.as_u16(),
                truncate_error(&body_text)
            );
            let is_retryable = matches!(status.as_u16(), 408 | 429 | 500 | 502 | 503 | 504 | 529);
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
            return parse_anthropic_sse(resp, on_delta, cancel).await;
        }

        let body_text = tokio::select! {
            _ = cancel.cancelled() => {
                return Err(AttemptError::Fatal(anyhow!("cancelled while reading Anthropic body")));
            }
            t = resp.text() => {
                t.map_err(|e| AttemptError::Retryable {
                    reason: format!("failed to read Anthropic response: {}", e),
                    retry_after_ms: None,
                })?
            }
        };

        parse_anthropic_json(&body_text).map_err(AttemptError::Fatal)
    }
}

pub(crate) fn parse_anthropic_json(body_text: &str) -> Result<ModelResponse> {
    let v: Value = serde_json::from_str(body_text).with_context(|| {
        format!(
            "failed to parse Anthropic response JSON: {}",
            truncate_error(body_text)
        )
    })?;

    let mut content = String::new();
    let mut reasoning = String::new();
    let mut tool_calls = Vec::new();

    if let Some(blocks) = v.get("content").and_then(|c| c.as_array()) {
        for block in blocks {
            match block.get("type").and_then(|t| t.as_str()).unwrap_or("") {
                "text" => {
                    if let Some(t) = block.get("text").and_then(|s| s.as_str()) {
                        content.push_str(t);
                    }
                }
                "thinking" => {
                    if let Some(t) = block.get("thinking").and_then(|s| s.as_str()) {
                        reasoning.push_str(t);
                    }
                }
                "tool_use" => {
                    let id = block
                        .get("id")
                        .and_then(|s| s.as_str())
                        .unwrap_or("toolu_0")
                        .to_string();
                    let name = block
                        .get("name")
                        .and_then(|s| s.as_str())
                        .unwrap_or("")
                        .to_string();
                    let arguments = block
                        .get("input")
                        .map(|i| serde_json::to_string(i).unwrap_or_else(|_| "{}".to_string()))
                        .unwrap_or_else(|| "{}".to_string());
                    if !name.is_empty() {
                        tool_calls.push(ToolCall {
                            id,
                            kind: "function".to_string(),
                            function: FunctionCall { name, arguments },
                        });
                    }
                }
                _ => {}
            }
        }
    }

    let mut usage = TokenUsage::default();
    if let Some(u) = v.get("usage") {
        let input = u.get("input_tokens").and_then(|n| n.as_u64()).unwrap_or(0);
        let cache_read = u
            .get("cache_read_input_tokens")
            .and_then(|n| n.as_u64())
            .unwrap_or(0);
        let cache_create = u
            .get("cache_creation_input_tokens")
            .and_then(|n| n.as_u64())
            .unwrap_or(0);
        let output = u.get("output_tokens").and_then(|n| n.as_u64()).unwrap_or(0);
        let total_in = input + cache_read + cache_create;
        usage = TokenUsage {
            prompt_tokens: total_in,
            completion_tokens: output,
            total_tokens: total_in + output,
            prompt_cache_hit_tokens: cache_read,
            prompt_cache_miss_tokens: total_in.saturating_sub(cache_read),
        };
    }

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
        tool_calls,
        usage,
    })
}

async fn parse_anthropic_sse(
    mut resp: reqwest::Response,
    on_delta: Option<&DeltaSink>,
    cancel: &CancellationToken,
) -> std::result::Result<ModelResponse, AttemptError> {
    let mut content = String::new();
    let mut reasoning = String::new();
    let mut tool_calls_by_idx: HashMap<usize, ToolCall> = HashMap::new();
    let mut usage = TokenUsage::default();
    let mut buf = Vec::<u8>::with_capacity(4096);

    loop {
        let chunk_opt = tokio::select! {
            _ = cancel.cancelled() => {
                return Err(AttemptError::Fatal(anyhow!("cancelled while streaming Anthropic response")));
            }
            c = resp.chunk() => {
                c.map_err(|e| AttemptError::Retryable {
                    reason: format!("Anthropic SSE stream interrupted: {}", e),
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
            if trimmed.is_empty() || trimmed.starts_with(':') || trimmed.starts_with("event:") {
                continue;
            }
            let Some(data) = trimmed.strip_prefix("data:").map(str::trim) else {
                continue;
            };
            let Ok(v) = serde_json::from_str::<Value>(data) else {
                continue;
            };
            match v.get("type").and_then(|t| t.as_str()).unwrap_or("") {
                "message_start" => {
                    if let Some(u) = v.get("message").and_then(|m| m.get("usage")) {
                        let input = u.get("input_tokens").and_then(|n| n.as_u64()).unwrap_or(0);
                        let cache_read = u
                            .get("cache_read_input_tokens")
                            .and_then(|n| n.as_u64())
                            .unwrap_or(0);
                        let cache_create = u
                            .get("cache_creation_input_tokens")
                            .and_then(|n| n.as_u64())
                            .unwrap_or(0);
                        usage.prompt_tokens = input + cache_read + cache_create;
                        usage.prompt_cache_hit_tokens = cache_read;
                        usage.prompt_cache_miss_tokens =
                            usage.prompt_tokens.saturating_sub(cache_read);
                    }
                }
                "content_block_start" => {
                    let idx = v.get("index").and_then(|n| n.as_u64()).unwrap_or(0) as usize;
                    if let Some(cb) = v.get("content_block") {
                        if cb.get("type").and_then(|t| t.as_str()) == Some("tool_use") {
                            let id = cb
                                .get("id")
                                .and_then(|s| s.as_str())
                                .unwrap_or("toolu_0")
                                .to_string();
                            let name = cb
                                .get("name")
                                .and_then(|s| s.as_str())
                                .unwrap_or("")
                                .to_string();
                            tool_calls_by_idx.insert(
                                idx,
                                ToolCall {
                                    id,
                                    kind: "function".to_string(),
                                    function: FunctionCall {
                                        name,
                                        arguments: String::new(),
                                    },
                                },
                            );
                        }
                    }
                }
                "content_block_delta" => {
                    let idx = v.get("index").and_then(|n| n.as_u64()).unwrap_or(0) as usize;
                    if let Some(delta) = v.get("delta") {
                        match delta.get("type").and_then(|t| t.as_str()).unwrap_or("") {
                            "text_delta" => {
                                if let Some(t) = delta.get("text").and_then(|s| s.as_str()) {
                                    if !t.is_empty() {
                                        content.push_str(t);
                                        if let Some(cb) = on_delta {
                                            cb(StreamDelta {
                                                reasoning_delta: None,
                                                content_delta: Some(t.to_string()),
                                            });
                                        }
                                    }
                                }
                            }
                            "thinking_delta" => {
                                if let Some(t) = delta.get("thinking").and_then(|s| s.as_str()) {
                                    if !t.is_empty() {
                                        reasoning.push_str(t);
                                        if let Some(cb) = on_delta {
                                            cb(StreamDelta {
                                                reasoning_delta: Some(t.to_string()),
                                                content_delta: None,
                                            });
                                        }
                                    }
                                }
                            }
                            "input_json_delta" => {
                                if let Some(pj) = delta.get("partial_json").and_then(|s| s.as_str()) {
                                    if let Some(tc) = tool_calls_by_idx.get_mut(&idx) {
                                        tc.function.arguments.push_str(pj);
                                    }
                                }
                            }
                            _ => {}
                        }
                    }
                }
                "message_delta" => {
                    if let Some(u) = v.get("usage") {
                        if let Some(out) = u.get("output_tokens").and_then(|n| n.as_u64()) {
                            usage.completion_tokens = out;
                            usage.total_tokens = usage.prompt_tokens + usage.completion_tokens;
                        }
                    }
                }
                "error" => {
                    return Err(AttemptError::Fatal(anyhow!(
                        "Anthropic SSE error: {}",
                        truncate_error(data)
                    )));
                }
                _ => {}
            }
        }
    }

    let mut ordered: Vec<(usize, ToolCall)> = tool_calls_by_idx.into_iter().collect();
    ordered.sort_by_key(|(idx, _)| *idx);
    let tool_calls: Vec<ToolCall> = ordered
        .into_iter()
        .map(|(_, mut tc)| {
            if tc.function.arguments.trim().is_empty() {
                tc.function.arguments = "{}".to_string();
            }
            tc
        })
        .filter(|tc| !tc.function.name.is_empty())
        .collect();

    if usage.total_tokens == 0 {
        usage.total_tokens = usage.prompt_tokens + usage.completion_tokens;
    }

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
        tool_calls,
        usage,
    })
}

#[async_trait]
impl ModelProvider for AnthropicProvider {
    fn model_name(&self) -> &str {
        &self.cfg.model
    }

    fn provider_kind(&self) -> ProviderKind {
        ProviderKind::Anthropic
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
        if self.cfg.api_key.trim().is_empty() && !self.cfg.api_key_optional {
            return Err(anyhow!(
                "Anthropic API key is empty. Set ANTHROPIC_API_KEY or configure api_key in AI Provider Settings."
            ));
        }
        let want_stream = on_delta.is_some();
        run_with_retry(on_retry, cancel, |_| {
            self.send_once(messages, tools, want_stream, on_delta, cancel)
        })
        .await
    }
}
