use crate::discovery::{
    detect_local_codex_auth_path, extract_chatgpt_account_id_from_jwt, parse_codex_auth_json,
};
use crate::types::{
    parse_retry_after_ms, pooled_http_client, run_with_retry, sanitize_tool_call_history,
    truncate_error, AttemptError, ChatMessage, ContentPart, DeltaSink, FunctionCall,
    MessageContent, ModelConfig, ModelProvider, ModelResponse, ProviderKind, RetrySink,
    StreamDelta, ThinkingLevel, TokenUsage, ToolCall, ToolDefinition,
};
use anyhow::{anyhow, Context, Result};
use async_trait::async_trait;
use reqwest::Client;
use serde::Deserialize;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::path::PathBuf;
use tokio::sync::RwLock;
use tokio_util::sync::CancellationToken;
use tracing::{debug, info, warn};

const CODEX_OAUTH_CLIENT_ID: &str = "app_EMoamEEZ73f0CkXaXp7hrann";
const CODEX_OAUTH_TOKEN_URL: &str = "https://auth.openai.com/oauth/token";

#[derive(Debug, Clone, Default)]
struct CodexCredentials {
    access_token: String,
    refresh_token: Option<String>,
    account_id: Option<String>,
    auth_file_path: Option<PathBuf>,
}

/// Provider implementing both:
/// 1. OpenAI Responses API (`/v1/responses`) — required for `gpt-5.3-codex`, `gpt-5-codex`, `codex-mini-latest`, etc.
/// 2. Codex CLI / ChatGPT OAuth Backend (`https://chatgpt.com/backend-api/codex/responses`) with `~/.codex/auth.json` loading and automatic token refresh!
pub struct OpenAiResponsesProvider {
    cfg: ModelConfig,
    is_codex_oauth: bool,
    endpoint: String,
    http: Client,
    creds: RwLock<CodexCredentials>,
}

impl OpenAiResponsesProvider {
    pub fn new(cfg: ModelConfig) -> Result<Self> {
        let is_codex_oauth = cfg.provider_kind == ProviderKind::CodexOauth
            || cfg.base_url.to_ascii_lowercase().contains("chatgpt.com/backend-api");
        let endpoint = normalize_responses_endpoint(&cfg.base_url, is_codex_oauth);
        let http = pooled_http_client(cfg.timeout_secs)?;
        let initial_creds = resolve_initial_credentials(&cfg, is_codex_oauth);

        Ok(Self {
            cfg,
            is_codex_oauth,
            endpoint,
            http,
            creds: RwLock::new(initial_creds),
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
        let mut input_items: Vec<Value> = Vec::new();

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
                    let content_arr = match &msg.content {
                        Some(MessageContent::Text(t)) => vec![json!({
                            "type": "input_text",
                            "text": t
                        })],
                        Some(MessageContent::Parts(parts)) => parts
                            .iter()
                            .map(|p| match p {
                                ContentPart::Text { text } => json!({
                                    "type": "input_text",
                                    "text": text
                                }),
                                ContentPart::ImageUrl { image_url } => json!({
                                    "type": "input_image",
                                    "image_url": image_url.url
                                }),
                            })
                            .collect(),
                        None => vec![],
                    };
                    if !content_arr.is_empty() {
                        input_items.push(json!({
                            "type": "message",
                            "role": "user",
                            "content": content_arr
                        }));
                    }
                }
                "assistant" => {
                    if let Some(c) = &msg.content {
                        let text = c.combined_text();
                        if !text.is_empty() {
                            input_items.push(json!({
                                "type": "message",
                                "role": "assistant",
                                "content": [{
                                    "type": "output_text",
                                    "text": text
                                }]
                            }));
                        }
                    }
                    if let Some(tcs) = &msg.tool_calls {
                        for tc in tcs {
                            let call_id = if tc.id.trim().is_empty() {
                                format!("call_{}", input_items.len())
                            } else {
                                tc.id.clone()
                            };
                            input_items.push(json!({
                                "type": "function_call",
                                "call_id": call_id,
                                "name": tc.function.name,
                                "arguments": tc.function.arguments
                            }));
                        }
                    }
                }
                "tool" => {
                    let call_id = msg
                        .tool_call_id
                        .clone()
                        .unwrap_or_else(|| "call_0".to_string());
                    let output = msg
                        .content
                        .as_ref()
                        .map(|c| c.combined_text())
                        .unwrap_or_default();
                    input_items.push(json!({
                        "type": "function_call_output",
                        "call_id": call_id,
                        "output": output
                    }));
                }
                _ => {}
            }
        }

        let flat_tools: Vec<Value> = tools
            .iter()
            .map(|t| {
                json!({
                    "type": "function",
                    "name": t.function.name,
                    "description": t.function.description,
                    "parameters": t.function.parameters,
                })
            })
            .collect();

        let instructions = if system_parts.is_empty() {
            "You are a helpful AI assistant.".to_string()
        } else {
            system_parts.join("\n\n")
        };

        let mut body = json!({
            "model": self.cfg.model,
            "instructions": instructions,
            "input": input_items,
            "store": false,
            "stream": stream,
        });

        if !flat_tools.is_empty() {
            body["tools"] = Value::Array(flat_tools);
            body["tool_choice"] = json!("auto");
        }

        let level = ThinkingLevel::parse(&self.cfg.reasoning_effort);
        let reasoning_eff = match level {
            ThinkingLevel::Off => None,
            ThinkingLevel::Low => Some("low"),
            ThinkingLevel::High => Some("medium"),
            ThinkingLevel::Max => Some("high"),
        };
        if let Some(eff) = reasoning_eff {
            body["reasoning"] = json!({
                "effort": eff,
                "summary": "auto"
            });
        }

        if !self.is_codex_oauth {
            let max_out = match level {
                ThinkingLevel::Max => self.cfg.max_tokens.max(16384),
                ThinkingLevel::High => self.cfg.max_tokens.max(8192),
                _ => self.cfg.max_tokens.max(2048),
            };
            body["max_output_tokens"] = json!(max_out);
            if reasoning_eff.is_none()
                && !crate::types::is_openai_reasoning_family(&self.cfg.model)
            {
                body["temperature"] = json!(self.cfg.temperature);
            }
        }

        body
    }

    async fn try_refresh_oauth_token(&self) -> Result<bool> {
        let (refresh_tok, auth_file) = {
            let guard = self.creds.read().await;
            (guard.refresh_token.clone(), guard.auth_file_path.clone())
        };
        let Some(rt) = refresh_tok.filter(|s| !s.trim().is_empty()) else {
            return Ok(false);
        };

        info!("refreshing expired Codex OAuth access token");
        let resp = self
            .http
            .post(CODEX_OAUTH_TOKEN_URL)
            .form(&[
                ("grant_type", "refresh_token"),
                ("refresh_token", rt.as_str()),
                ("client_id", CODEX_OAUTH_CLIENT_ID),
            ])
            .send()
            .await
            .context("Codex OAuth token refresh HTTP request failed")?;

        if !resp.status().is_success() {
            let text = resp.text().await.unwrap_or_default();
            warn!(body = %truncate_error(&text), "Codex OAuth token refresh rejected");
            return Ok(false);
        }

        #[derive(Deserialize)]
        struct RefreshResp {
            access_token: String,
            #[serde(default)]
            refresh_token: Option<String>,
        }

        let parsed: RefreshResp = resp
            .json()
            .await
            .context("failed to parse Codex OAuth refresh response")?;
        if parsed.access_token.trim().is_empty() {
            return Ok(false);
        }

        let acct = extract_chatgpt_account_id_from_jwt(&parsed.access_token);
        {
            let mut guard = self.creds.write().await;
            guard.access_token = parsed.access_token.clone();
            if let Some(new_rt) = parsed.refresh_token.filter(|s| !s.trim().is_empty()) {
                guard.refresh_token = Some(new_rt);
            }
            if acct.is_some() {
                guard.account_id = acct;
            }
        }

        // Best-effort persist updated access_token back to auth_file if present and writable
        if let Some(path) = auth_file {
            if let Ok(raw) = tokio::fs::read_to_string(&path).await {
                if let Ok(mut v) = serde_json::from_str::<Value>(&raw) {
                    let guard = self.creds.read().await;
                    if let Some(tokens) = v.get_mut("tokens").and_then(|t| t.as_object_mut()) {
                        tokens.insert(
                            "access_token".to_string(),
                            Value::String(guard.access_token.clone()),
                        );
                        if let Some(ref rt_new) = guard.refresh_token {
                            tokens.insert(
                                "refresh_token".to_string(),
                                Value::String(rt_new.clone()),
                            );
                        }
                        if let Ok(serialized) = serde_json::to_string_pretty(&v) {
                            let _ = tokio::fs::write(&path, serialized).await;
                        }
                    }
                }
            }
        }

        Ok(true)
    }

    async fn send_once(
        &self,
        messages: &[ChatMessage],
        tools: &[ToolDefinition],
        stream: bool,
        on_delta: Option<&DeltaSink>,
        cancel: &CancellationToken,
        allow_oauth_refresh: bool,
    ) -> std::result::Result<ModelResponse, AttemptError> {
        let effective_stream = stream || self.is_codex_oauth;
        let req_body = self.build_request_json(messages, tools, effective_stream);

        let (token, account_id) = {
            let guard = self.creds.read().await;
            (guard.access_token.clone(), guard.account_id.clone())
        };

        debug!(
            endpoint = %self.endpoint,
            model = %self.cfg.model,
            codex_oauth = self.is_codex_oauth,
            stream = effective_stream,
            msg_count = messages.len(),
            "sending OpenAI Responses / Codex request"
        );

        let mut builder = self.http.post(&self.endpoint).json(&req_body);
        if !token.trim().is_empty() {
            builder = builder.bearer_auth(token.trim());
        }
        if self.is_codex_oauth {
            builder = builder
                .header("OpenAI-Beta", "responses=experimental")
                .header("originator", "codex_cli_rs");
            if let Some(acct) = account_id.as_deref().filter(|s| !s.trim().is_empty()) {
                builder = builder.header("chatgpt-account-id", acct.trim());
            }
        }
        for (k, v) in &self.cfg.extra_headers {
            if !k.trim().is_empty() && !v.trim().is_empty() {
                builder = builder.header(k.trim(), v.trim());
            }
        }

        let resp = tokio::select! {
            _ = cancel.cancelled() => {
                return Err(AttemptError::Fatal(anyhow!("cancelled while sending Responses API request")));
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

        if status.as_u16() == 401 && self.is_codex_oauth && allow_oauth_refresh {
            if let Ok(true) = self.try_refresh_oauth_token().await {
                return Box::pin(self.send_once(messages, tools, stream, on_delta, cancel, false))
                    .await;
            }
        }

        if !status.is_success() {
            let body_text = resp.text().await.unwrap_or_default();
            let err_msg = format!(
                "Responses/Codex API error (HTTP {}): {}",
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

        if effective_stream && content_type.contains("text/event-stream") {
            return parse_responses_sse(resp, on_delta, cancel).await;
        }

        let body_text = tokio::select! {
            _ = cancel.cancelled() => {
                return Err(AttemptError::Fatal(anyhow!("cancelled while reading Responses API body")));
            }
            t = resp.text() => {
                t.map_err(|e| AttemptError::Retryable {
                    reason: format!("failed to read Responses API body: {}", e),
                    retry_after_ms: None,
                })?
            }
        };

        parse_responses_json(&body_text).map_err(AttemptError::Fatal)
    }
}

pub(crate) fn normalize_responses_endpoint(base_url: &str, is_codex_oauth: bool) -> String {
    let trimmed = base_url.trim().trim_end_matches('/');
    if trimmed.is_empty() {
        return if is_codex_oauth {
            "https://chatgpt.com/backend-api/codex/responses".to_string()
        } else {
            "https://api.openai.com/v1/responses".to_string()
        };
    }
    if trimmed.ends_with("/responses") {
        trimmed.to_string()
    } else if trimmed.ends_with("/v1") || trimmed.ends_with("/codex") || is_codex_oauth {
        format!("{}/responses", trimmed)
    } else {
        format!("{}/v1/responses", trimmed)
    }
}

fn resolve_initial_credentials(cfg: &ModelConfig, is_codex_oauth: bool) -> CodexCredentials {
    let mut creds = CodexCredentials {
        access_token: cfg.api_key.trim().to_string(),
        refresh_token: cfg.refresh_token.clone().filter(|s| !s.trim().is_empty()),
        account_id: cfg.account_id.clone().filter(|s| !s.trim().is_empty()),
        auth_file_path: cfg
            .auth_file
            .as_deref()
            .filter(|s| !s.trim().is_empty())
            .map(PathBuf::from),
    };

    if is_codex_oauth && creds.access_token.is_empty() {
        let candidate_path = creds
            .auth_file_path
            .clone()
            .or_else(detect_local_codex_auth_path);
        if let Some(path) = candidate_path {
            if let Ok(raw) = std::fs::read_to_string(&path) {
                if let Ok(imported) = parse_codex_auth_json(&raw) {
                    creds.access_token = imported.access_token;
                    if creds.refresh_token.is_none() {
                        creds.refresh_token = imported.refresh_token;
                    }
                    if creds.account_id.is_none() {
                        creds.account_id = imported.account_id;
                    }
                    creds.auth_file_path = Some(path);
                }
            }
        }
    }

    if is_codex_oauth && creds.account_id.is_none() && !creds.access_token.is_empty() {
        creds.account_id = extract_chatgpt_account_id_from_jwt(&creds.access_token);
    }

    creds
}

fn parse_usage_val(u: &Value) -> TokenUsage {
    let input = u.get("input_tokens").and_then(|v| v.as_u64()).unwrap_or(0);
    let output = u.get("output_tokens").and_then(|v| v.as_u64()).unwrap_or(0);
    let total = u
        .get("total_tokens")
        .and_then(|v| v.as_u64())
        .unwrap_or(input + output);
    let cached = u
        .get("input_tokens_details")
        .and_then(|d| d.get("cached_tokens"))
        .and_then(|v| v.as_u64())
        .unwrap_or(0);
    TokenUsage {
        prompt_tokens: input,
        completion_tokens: output,
        total_tokens: total,
        prompt_cache_hit_tokens: cached,
        prompt_cache_miss_tokens: input.saturating_sub(cached),
    }
}

pub(crate) fn parse_responses_json(body_text: &str) -> Result<ModelResponse> {
    let v: Value = serde_json::from_str(body_text).with_context(|| {
        format!(
            "failed to parse Responses API JSON: {}",
            truncate_error(body_text)
        )
    })?;
    extract_response_object(&v)
}

fn extract_response_object(v: &Value) -> Result<ModelResponse> {
    if let Some(err) = v.get("error").filter(|e| !e.is_null()) {
        return Err(anyhow!("Responses API returned error: {}", err));
    }

    let mut content = String::new();
    let mut reasoning = String::new();
    let mut tool_calls = Vec::new();

    if let Some(output_arr) = v.get("output").and_then(|o| o.as_array()) {
        for item in output_arr {
            let kind = item.get("type").and_then(|t| t.as_str()).unwrap_or("");
            match kind {
                "message" => {
                    if let Some(parts) = item.get("content").and_then(|c| c.as_array()) {
                        for p in parts {
                            let pt = p.get("type").and_then(|t| t.as_str()).unwrap_or("");
                            if pt == "output_text" || pt == "text" {
                                if let Some(txt) = p.get("text").and_then(|t| t.as_str()) {
                                    content.push_str(txt);
                                }
                            }
                        }
                    }
                }
                "reasoning" => {
                    if let Some(summaries) = item.get("summary").and_then(|s| s.as_array()) {
                        for s in summaries {
                            if let Some(txt) = s.get("text").and_then(|t| t.as_str()) {
                                if !reasoning.is_empty() {
                                    reasoning.push('\n');
                                }
                                reasoning.push_str(txt);
                            }
                        }
                    }
                }
                "function_call" => {
                    let call_id = item
                        .get("call_id")
                        .or_else(|| item.get("id"))
                        .and_then(|s| s.as_str())
                        .unwrap_or("call_0")
                        .to_string();
                    let name = item
                        .get("name")
                        .and_then(|s| s.as_str())
                        .unwrap_or("")
                        .to_string();
                    let arguments = item
                        .get("arguments")
                        .and_then(|s| s.as_str())
                        .unwrap_or("{}")
                        .to_string();
                    if !name.is_empty() {
                        tool_calls.push(ToolCall {
                            id: call_id,
                            kind: "function".to_string(),
                            function: FunctionCall { name, arguments },
                        });
                    }
                }
                _ => {}
            }
        }
    }

    let usage = v.get("usage").map(parse_usage_val).unwrap_or_default();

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

async fn parse_responses_sse(
    mut resp: reqwest::Response,
    on_delta: Option<&DeltaSink>,
    cancel: &CancellationToken,
) -> std::result::Result<ModelResponse, AttemptError> {
    let mut content = String::new();
    let mut reasoning = String::new();
    let mut calls_by_idx: HashMap<usize, ToolCall> = HashMap::new();
    let mut item_id_to_idx: HashMap<String, usize> = HashMap::new();
    let mut usage = TokenUsage::default();
    let mut completed_fallback: Option<ModelResponse> = None;
    let mut buf = Vec::<u8>::with_capacity(4096);

    loop {
        let chunk_opt = tokio::select! {
            _ = cancel.cancelled() => {
                return Err(AttemptError::Fatal(anyhow!("cancelled while streaming Responses API")));
            }
            c = resp.chunk() => {
                c.map_err(|e| AttemptError::Retryable {
                    reason: format!("Responses SSE stream interrupted: {}", e),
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
            if data == "[DONE]" {
                continue;
            }
            let Ok(v) = serde_json::from_str::<Value>(data) else {
                continue;
            };
            let ev_type = v.get("type").and_then(|t| t.as_str()).unwrap_or("");
            match ev_type {
                "response.output_text.delta" => {
                    if let Some(d) = v.get("delta").and_then(|x| x.as_str()) {
                        if !d.is_empty() {
                            content.push_str(d);
                            if let Some(cb) = on_delta {
                                cb(StreamDelta {
                                    reasoning_delta: None,
                                    content_delta: Some(d.to_string()),
                                });
                            }
                        }
                    }
                }
                "response.reasoning_summary_text.delta" | "response.reasoning_text.delta" => {
                    if let Some(d) = v.get("delta").and_then(|x| x.as_str()) {
                        if !d.is_empty() {
                            reasoning.push_str(d);
                            if let Some(cb) = on_delta {
                                cb(StreamDelta {
                                    reasoning_delta: Some(d.to_string()),
                                    content_delta: None,
                                });
                            }
                        }
                    }
                }
                "response.output_item.added" => {
                    if let Some(item) = v.get("item") {
                        if item.get("type").and_then(|t| t.as_str()) == Some("function_call") {
                            let idx = v
                                .get("output_index")
                                .and_then(|n| n.as_u64())
                                .map(|n| n as usize)
                                .unwrap_or(calls_by_idx.len());
                            let call_id = item
                                .get("call_id")
                                .or_else(|| item.get("id"))
                                .and_then(|s| s.as_str())
                                .unwrap_or("")
                                .to_string();
                            let name = item
                                .get("name")
                                .and_then(|s| s.as_str())
                                .unwrap_or("")
                                .to_string();
                            if let Some(item_id) = item.get("id").and_then(|s| s.as_str()) {
                                item_id_to_idx.insert(item_id.to_string(), idx);
                            }
                            calls_by_idx.insert(
                                idx,
                                ToolCall {
                                    id: call_id,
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
                "response.function_call_arguments.delta" => {
                    if let Some(d) = v.get("delta").and_then(|x| x.as_str()) {
                        let idx = v
                            .get("output_index")
                            .and_then(|n| n.as_u64())
                            .map(|n| n as usize)
                            .or_else(|| {
                                v.get("item_id")
                                    .and_then(|s| s.as_str())
                                    .and_then(|id| item_id_to_idx.get(id).copied())
                            })
                            .unwrap_or(0);
                        let entry = calls_by_idx.entry(idx).or_insert_with(|| ToolCall {
                            id: String::new(),
                            kind: "function".to_string(),
                            function: FunctionCall {
                                name: String::new(),
                                arguments: String::new(),
                            },
                        });
                        entry.function.arguments.push_str(d);
                    }
                }
                "response.output_item.done" => {
                    if let Some(item) = v.get("item") {
                        if item.get("type").and_then(|t| t.as_str()) == Some("function_call") {
                            let idx = v
                                .get("output_index")
                                .and_then(|n| n.as_u64())
                                .map(|n| n as usize)
                                .unwrap_or(calls_by_idx.len());
                            let call_id = item
                                .get("call_id")
                                .or_else(|| item.get("id"))
                                .and_then(|s| s.as_str())
                                .unwrap_or("")
                                .to_string();
                            let name = item
                                .get("name")
                                .and_then(|s| s.as_str())
                                .unwrap_or("")
                                .to_string();
                            let args = item
                                .get("arguments")
                                .and_then(|s| s.as_str())
                                .unwrap_or("")
                                .to_string();
                            let entry = calls_by_idx.entry(idx).or_insert_with(|| ToolCall {
                                id: call_id.clone(),
                                kind: "function".to_string(),
                                function: FunctionCall {
                                    name: name.clone(),
                                    arguments: String::new(),
                                },
                            });
                            if !call_id.is_empty() {
                                entry.id = call_id;
                            }
                            if !name.is_empty() {
                                entry.function.name = name;
                            }
                            if !args.is_empty() {
                                entry.function.arguments = args;
                            }
                        }
                    }
                }
                "response.completed" | "response.incomplete" => {
                    if let Some(resp_obj) = v.get("response") {
                        if let Some(u) = resp_obj.get("usage") {
                            usage = parse_usage_val(u);
                        }
                        if let Ok(parsed) = extract_response_object(resp_obj) {
                            completed_fallback = Some(parsed);
                        }
                    }
                }
                "response.failed" => {
                    let msg = v
                        .get("response")
                        .and_then(|r| r.get("error"))
                        .map(|e| e.to_string())
                        .unwrap_or_else(|| data.to_string());
                    return Err(AttemptError::Fatal(anyhow!(
                        "Codex/Responses stream failed: {}",
                        truncate_error(&msg)
                    )));
                }
                "error" => {
                    let msg = v
                        .get("message")
                        .and_then(|m| m.as_str())
                        .map(String::from)
                        .unwrap_or_else(|| data.to_string());
                    return Err(AttemptError::Fatal(anyhow!(
                        "Codex/Responses stream error: {}",
                        truncate_error(&msg)
                    )));
                }
                _ => {}
            }
        }
    }

    let mut ordered_calls: Vec<(usize, ToolCall)> = calls_by_idx.into_iter().collect();
    ordered_calls.sort_by_key(|(idx, _)| *idx);
    let mut tool_calls: Vec<ToolCall> = ordered_calls
        .into_iter()
        .map(|(_, tc)| tc)
        .filter(|tc| !tc.function.name.is_empty())
        .collect();

    if let Some(fb) = completed_fallback {
        if content.is_empty() {
            if let Some(c) = fb.content {
                content = c;
            }
        }
        if reasoning.is_empty() {
            if let Some(r) = fb.reasoning_content {
                reasoning = r;
            }
        }
        if tool_calls.is_empty() {
            tool_calls = fb.tool_calls;
        }
        if usage.total_tokens == 0 && fb.usage.total_tokens > 0 {
            usage = fb.usage;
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
impl ModelProvider for OpenAiResponsesProvider {
    fn model_name(&self) -> &str {
        &self.cfg.model
    }

    fn provider_kind(&self) -> ProviderKind {
        if self.is_codex_oauth {
            ProviderKind::CodexOauth
        } else {
            ProviderKind::OpenAiResponses
        }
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
        let has_token = {
            let guard = self.creds.read().await;
            !guard.access_token.trim().is_empty() || guard.refresh_token.is_some()
        };
        if !has_token && !self.cfg.api_key_optional {
            if self.is_codex_oauth {
                return Err(anyhow!(
                    "Codex OAuth token is missing. Run `codex login` locally or import `~/.codex/auth.json` in AI Provider Settings."
                ));
            }
            return Err(anyhow!(
                "OpenAI / Codex API key is empty. Set OPENAI_API_KEY or configure api_key in AI Provider Settings."
            ));
        }

        // If we only have a refresh_token without an access_token, refresh upfront
        let need_upfront_refresh = {
            let guard = self.creds.read().await;
            self.is_codex_oauth && guard.access_token.trim().is_empty() && guard.refresh_token.is_some()
        };
        if need_upfront_refresh {
            let _ = self.try_refresh_oauth_token().await;
        }

        let want_stream = on_delta.is_some();
        run_with_retry(on_retry, cancel, |_| {
            self.send_once(messages, tools, want_stream, on_delta, cancel, true)
        })
        .await
    }
}
