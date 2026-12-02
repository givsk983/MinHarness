use crate::types::{
    parse_data_url, parse_retry_after_ms, pooled_http_client, run_with_retry,
    sanitize_tool_call_history, truncate_error, AttemptError, ChatMessage, ContentPart, DeltaSink,
    FunctionCall, MessageContent, ModelConfig, ModelProvider, ModelResponse, ProviderKind,
    RetrySink, StreamDelta, ThinkingLevel, TokenUsage, ToolCall, ToolDefinition,
};
use anyhow::{anyhow, Context, Result};
use async_trait::async_trait;
use reqwest::Client;
use serde_json::{json, Map, Value};
use std::collections::HashMap;
use tokio_util::sync::CancellationToken;
use tracing::debug;

/// Native Google Gemini API (`generateContent` / `streamGenerateContent?alt=sse`) provider.
pub struct GeminiProvider {
    cfg: ModelConfig,
    base_url: String,
    http: Client,
}

impl GeminiProvider {
    pub fn new(cfg: ModelConfig) -> Result<Self> {
        let trimmed = cfg.base_url.trim().trim_end_matches('/');
        let base_url = if trimmed.is_empty() {
            "https://generativelanguage.googleapis.com".to_string()
        } else {
            trimmed.to_string()
        };
        let http = pooled_http_client(cfg.timeout_secs)?;
        Ok(Self {
            cfg,
            base_url,
            http,
        })
    }

    pub fn endpoint(&self, stream: bool) -> String {
        let model_clean = self.cfg.model.trim().trim_start_matches("models/");
        let prefix = if self.base_url.ends_with("/v1beta") || self.base_url.ends_with("/v1") {
            self.base_url.clone()
        } else {
            format!("{}/v1beta", self.base_url)
        };
        if stream {
            format!(
                "{}/models/{}:streamGenerateContent?alt=sse",
                prefix, model_clean
            )
        } else {
            format!("{}/models/{}:generateContent", prefix, model_clean)
        }
    }

    pub(crate) fn build_request_json(
        &self,
        messages: &[ChatMessage],
        tools: &[ToolDefinition],
    ) -> Value {
        let sanitized = sanitize_tool_call_history(messages);
        let mut system_parts = Vec::new();
        let mut call_id_to_name: HashMap<String, String> = HashMap::new();
        for msg in &sanitized {
            if let Some(tcs) = &msg.tool_calls {
                for tc in tcs {
                    call_id_to_name.insert(tc.id.clone(), tc.function.name.clone());
                }
            }
        }

        let mut contents: Vec<(String, Vec<Value>)> = Vec::new();
        let push_parts = |out: &mut Vec<(String, Vec<Value>)>, role: &str, parts: Vec<Value>| {
            if parts.is_empty() {
                return;
            }
            if let Some((last_role, last_parts)) = out.last_mut() {
                if last_role == role {
                    last_parts.extend(parts);
                    return;
                }
            }
            out.push((role.to_string(), parts));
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
                    let parts = match &msg.content {
                        Some(MessageContent::Text(t)) => vec![json!({ "text": t })],
                        Some(MessageContent::Parts(ps)) => ps
                            .iter()
                            .filter_map(|p| match p {
                                ContentPart::Text { text } => Some(json!({ "text": text })),
                                ContentPart::ImageUrl { image_url } => {
                                    parse_data_url(&image_url.url).map(|(mime, data)| {
                                        json!({
                                            "inlineData": {
                                                "mimeType": mime,
                                                "data": data
                                            }
                                        })
                                    })
                                }
                            })
                            .collect(),
                        None => vec![],
                    };
                    push_parts(&mut contents, "user", parts);
                }
                "assistant" => {
                    let mut parts = Vec::new();
                    if let Some(c) = &msg.content {
                        let t = c.combined_text();
                        if !t.is_empty() {
                            parts.push(json!({ "text": t }));
                        }
                    }
                    if let Some(tcs) = &msg.tool_calls {
                        for tc in tcs {
                            let args_val: Value =
                                serde_json::from_str(&tc.function.arguments).unwrap_or_else(|_| json!({}));
                            parts.push(json!({
                                "functionCall": {
                                    "name": tc.function.name,
                                    "args": args_val
                                }
                            }));
                        }
                    }
                    push_parts(&mut contents, "model", parts);
                }
                "tool" => {
                    let name = msg
                        .tool_call_id
                        .as_deref()
                        .and_then(|id| call_id_to_name.get(id))
                        .cloned()
                        .unwrap_or_else(|| "tool".to_string());
                    let text = msg
                        .content
                        .as_ref()
                        .map(|c| c.combined_text())
                        .unwrap_or_default();
                    push_parts(
                        &mut contents,
                        "user",
                        vec![json!({
                            "functionResponse": {
                                "name": name,
                                "response": { "result": text }
                            }
                        })],
                    );
                }
                _ => {}
            }
        }

        let contents_json: Vec<Value> = contents
            .into_iter()
            .map(|(role, parts)| {
                json!({
                    "role": role,
                    "parts": parts
                })
            })
            .collect();

        let mut gen_cfg = json!({
            "temperature": self.cfg.temperature,
            "maxOutputTokens": self.cfg.max_tokens.max(1024),
        });

        let model_lower = self.cfg.model.to_ascii_lowercase();
        let base_model = model_lower.rsplit('/').next().unwrap_or(&model_lower);
        let level = ThinkingLevel::parse(&self.cfg.reasoning_effort);
        if base_model.contains("gemini-4") {
            match level {
                ThinkingLevel::Off => {
                    gen_cfg["thinkingConfig"] = json!({
                        "thinkingLevel": "minimal",
                        "includeThoughts": false
                    });
                }
                ThinkingLevel::Low => {
                    gen_cfg["thinkingConfig"] = json!({
                        "thinkingLevel": "low",
                        "includeThoughts": true
                    });
                    gen_cfg["maxOutputTokens"] = json!(self.cfg.max_tokens.max(8192));
                }
                ThinkingLevel::High => {
                    gen_cfg["thinkingConfig"] = json!({
                        "thinkingLevel": "high",
                        "includeThoughts": true
                    });
                    gen_cfg["maxOutputTokens"] = json!(self.cfg.max_tokens.max(12288));
                }
                ThinkingLevel::Max => {
                    gen_cfg["thinkingConfig"] = json!({
                        "thinkingLevel": "xhigh",
                        "includeThoughts": true
                    });
                    gen_cfg["maxOutputTokens"] = json!(self.cfg.max_tokens.max(16384));
                }
            }
        } else if base_model.contains("gemini-3") {
            match level {
                ThinkingLevel::Off => {
                    let lvl = if base_model.contains("pro") {
                        "low"
                    } else {
                        "minimal"
                    };
                    gen_cfg["thinkingConfig"] = json!({
                        "thinkingLevel": lvl,
                        "includeThoughts": false
                    });
                }
                ThinkingLevel::Low => {
                    gen_cfg["thinkingConfig"] = json!({
                        "thinkingLevel": "low",
                        "includeThoughts": true
                    });
                    gen_cfg["maxOutputTokens"] = json!(self.cfg.max_tokens.max(8192));
                }
                ThinkingLevel::High | ThinkingLevel::Max => {
                    gen_cfg["thinkingConfig"] = json!({
                        "thinkingLevel": "high",
                        "includeThoughts": true
                    });
                    gen_cfg["maxOutputTokens"] = json!(self.cfg.max_tokens.max(12288));
                }
            }
        } else if base_model.contains("2.5") || base_model.contains("thinking") {
            let budget = match level {
                ThinkingLevel::Off => 0,
                ThinkingLevel::Low => 1024,
                ThinkingLevel::High => 4096,
                ThinkingLevel::Max => 12288,
            };
            if budget > 0 {
                gen_cfg["thinkingConfig"] = json!({
                    "includeThoughts": true,
                    "thinkingBudget": budget
                });
                gen_cfg["maxOutputTokens"] = json!(self.cfg.max_tokens.max(budget + 4096));
            } else if !base_model.contains("2.5-pro") {
                gen_cfg["thinkingConfig"] = json!({
                    "thinkingBudget": 0
                });
            }
        }

        let mut body = json!({
            "contents": contents_json,
            "generationConfig": gen_cfg,
        });

        if !system_parts.is_empty() {
            body["systemInstruction"] = json!({
                "parts": [{ "text": system_parts.join("\n\n") }]
            });
        }

        if !tools.is_empty() {
            let decls: Vec<Value> = tools
                .iter()
                .map(|t| {
                    let clean_params = sanitize_gemini_schema(&t.function.parameters);
                    let mut d = json!({
                        "name": t.function.name,
                        "description": t.function.description,
                    });
                    if clean_params
                        .get("properties")
                        .and_then(|p| p.as_object())
                        .map(|m| !m.is_empty())
                        .unwrap_or(false)
                    {
                        d["parameters"] = clean_params;
                    }
                    d
                })
                .collect();
            body["tools"] = json!([{ "functionDeclarations": decls }]);
        }

        body
    }

    async fn send_once(
        &self,
        messages: &[ChatMessage],
        tools: &[ToolDefinition],
        stream: bool,
        on_delta: Option<&DeltaSink>,
        cancel: &CancellationToken,
    ) -> std::result::Result<ModelResponse, AttemptError> {
        let endpoint = self.endpoint(stream);
        let req_body = self.build_request_json(messages, tools);

        debug!(
            endpoint = %endpoint,
            model = %self.cfg.model,
            stream,
            msg_count = messages.len(),
            "sending Gemini request"
        );

        let mut builder = self
            .http
            .post(&endpoint)
            .header("x-goog-api-key", self.cfg.api_key.trim())
            .json(&req_body);

        for (k, v) in &self.cfg.extra_headers {
            if !k.trim().is_empty() && !v.trim().is_empty() {
                builder = builder.header(k.trim(), v.trim());
            }
        }

        let resp = tokio::select! {
            _ = cancel.cancelled() => {
                return Err(AttemptError::Fatal(anyhow!("cancelled while sending Gemini request")));
            }
            r = builder.send() => {
                r.map_err(|e| AttemptError::Retryable {
                    reason: format!("HTTP request to {} failed: {}", endpoint, e),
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
                "Gemini API error (HTTP {}): {}",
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
            return parse_gemini_sse(resp, on_delta, cancel).await;
        }

        let body_text = tokio::select! {
            _ = cancel.cancelled() => {
                return Err(AttemptError::Fatal(anyhow!("cancelled while reading Gemini body")));
            }
            t = resp.text() => {
                t.map_err(|e| AttemptError::Retryable {
                    reason: format!("failed to read Gemini response: {}", e),
                    retry_after_ms: None,
                })?
            }
        };

        parse_gemini_json(&body_text).map_err(AttemptError::Fatal)
    }
}

/// Recursively strips JSON Schema fields rejected by Gemini's OpenAPI subset (`default`, `$schema`, `additionalProperties`, etc.).
pub(crate) fn sanitize_gemini_schema(schema: &Value) -> Value {
    match schema {
        Value::Object(map) => {
            let mut out = Map::new();
            for (k, v) in map {
                if matches!(
                    k.as_str(),
                    "default"
                        | "$schema"
                        | "additionalProperties"
                        | "minimum"
                        | "maximum"
                        | "exclusiveMinimum"
                        | "exclusiveMaximum"
                        | "minLength"
                        | "maxLength"
                        | "title"
                ) {
                    continue;
                }
                if k == "properties" {
                    if let Some(props) = v.as_object() {
                        let mut clean_props = Map::new();
                        for (pk, pv) in props {
                            clean_props.insert(pk.clone(), sanitize_gemini_schema(pv));
                        }
                        out.insert(k.clone(), Value::Object(clean_props));
                        continue;
                    }
                }
                out.insert(k.clone(), sanitize_gemini_schema(v));
            }
            Value::Object(out)
        }
        Value::Array(arr) => Value::Array(arr.iter().map(sanitize_gemini_schema).collect()),
        other => other.clone(),
    }
}

fn consume_gemini_chunk(
    v: &Value,
    content: &mut String,
    reasoning: &mut String,
    tool_calls: &mut Vec<ToolCall>,
    usage: &mut TokenUsage,
    on_delta: Option<&DeltaSink>,
) {
    if let Some(um) = v.get("usageMetadata") {
        let prompt = um
            .get("promptTokenCount")
            .and_then(|n| n.as_u64())
            .unwrap_or(usage.prompt_tokens);
        let comp = um
            .get("candidatesTokenCount")
            .and_then(|n| n.as_u64())
            .unwrap_or(usage.completion_tokens);
        let thoughts = um
            .get("thoughtsTokenCount")
            .and_then(|n| n.as_u64())
            .unwrap_or(0);
        let cached = um
            .get("cachedContentTokenCount")
            .and_then(|n| n.as_u64())
            .unwrap_or(usage.prompt_cache_hit_tokens);
        let total = um
            .get("totalTokenCount")
            .and_then(|n| n.as_u64())
            .unwrap_or(prompt + comp + thoughts);
        *usage = TokenUsage {
            prompt_tokens: prompt,
            completion_tokens: comp + thoughts,
            total_tokens: total,
            prompt_cache_hit_tokens: cached,
            prompt_cache_miss_tokens: prompt.saturating_sub(cached),
        };
    }

    if let Some(parts) = v
        .get("candidates")
        .and_then(|c| c.as_array())
        .and_then(|arr| arr.first())
        .and_then(|cand| cand.get("content"))
        .and_then(|c| c.get("parts"))
        .and_then(|p| p.as_array())
    {
        for part in parts {
            let is_thought = part.get("thought").and_then(|b| b.as_bool()).unwrap_or(false);
            if let Some(txt) = part.get("text").and_then(|s| s.as_str()) {
                if !txt.is_empty() {
                    if is_thought {
                        reasoning.push_str(txt);
                        if let Some(cb) = on_delta {
                            cb(StreamDelta {
                                reasoning_delta: Some(txt.to_string()),
                                content_delta: None,
                            });
                        }
                    } else {
                        content.push_str(txt);
                        if let Some(cb) = on_delta {
                            cb(StreamDelta {
                                reasoning_delta: None,
                                content_delta: Some(txt.to_string()),
                            });
                        }
                    }
                }
            }
            if let Some(fc) = part.get("functionCall") {
                let name = fc
                    .get("name")
                    .and_then(|s| s.as_str())
                    .unwrap_or("")
                    .to_string();
                let id = fc
                    .get("id")
                    .and_then(|s| s.as_str())
                    .map(String::from)
                    .unwrap_or_else(|| format!("call_gemini_{}", tool_calls.len() + 1));
                let arguments = fc
                    .get("args")
                    .map(|a| serde_json::to_string(a).unwrap_or_else(|_| "{}".to_string()))
                    .unwrap_or_else(|| "{}".to_string());
                if !name.is_empty() {
                    tool_calls.push(ToolCall {
                        id,
                        kind: "function".to_string(),
                        function: FunctionCall { name, arguments },
                    });
                }
            }
        }
    }
}

pub(crate) fn parse_gemini_json(body_text: &str) -> Result<ModelResponse> {
    let v: Value = serde_json::from_str(body_text).with_context(|| {
        format!(
            "failed to parse Gemini JSON: {}",
            truncate_error(body_text)
        )
    })?;
    let mut content = String::new();
    let mut reasoning = String::new();
    let mut tool_calls = Vec::new();
    let mut usage = TokenUsage::default();
    consume_gemini_chunk(&v, &mut content, &mut reasoning, &mut tool_calls, &mut usage, None);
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

async fn parse_gemini_sse(
    mut resp: reqwest::Response,
    on_delta: Option<&DeltaSink>,
    cancel: &CancellationToken,
) -> std::result::Result<ModelResponse, AttemptError> {
    let mut content = String::new();
    let mut reasoning = String::new();
    let mut tool_calls = Vec::new();
    let mut usage = TokenUsage::default();
    let mut buf = Vec::<u8>::with_capacity(4096);

    loop {
        let chunk_opt = tokio::select! {
            _ = cancel.cancelled() => {
                return Err(AttemptError::Fatal(anyhow!("cancelled while streaming Gemini response")));
            }
            c = resp.chunk() => {
                c.map_err(|e| AttemptError::Retryable {
                    reason: format!("Gemini SSE stream interrupted: {}", e),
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
            if let Ok(v) = serde_json::from_str::<Value>(data) {
                consume_gemini_chunk(
                    &v,
                    &mut content,
                    &mut reasoning,
                    &mut tool_calls,
                    &mut usage,
                    on_delta,
                );
            }
        }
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
impl ModelProvider for GeminiProvider {
    fn model_name(&self) -> &str {
        &self.cfg.model
    }

    fn provider_kind(&self) -> ProviderKind {
        ProviderKind::Gemini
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
                "Gemini API key is empty. Set GEMINI_API_KEY (or GOOGLE_API_KEY) or configure api_key in AI Provider Settings."
            ));
        }
        let want_stream = on_delta.is_some();
        run_with_retry(on_retry, cancel, |_| {
            self.send_once(messages, tools, want_stream, on_delta, cancel)
        })
        .await
    }
}
