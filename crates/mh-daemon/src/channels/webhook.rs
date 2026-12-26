use super::crypto::{constant_time_eq, sign_webhook_payload, verify_webhook_signature};
use super::ws_client::{ChannelTransport, HttpReq};
use super::{
    ApprovalPrompt, ChannelAdapter, ChannelConfig, ChannelKind, ChannelTestReport, OutboundPhoto,
};
use crate::web::WebState;
use anyhow::{anyhow, Context, Result};
use async_trait::async_trait;
use axum::http::{header, HeaderMap, StatusCode};
use base64::Engine;
use serde::Deserialize;
use serde_json::{json, Value};
use std::sync::Arc;
use tokio_util::sync::CancellationToken;

#[cfg(not(test))]
use std::net::IpAddr;

pub fn validate_webhook_outbound_url(raw_url: &str, allow_private: bool) -> Result<String, String> {
    let trimmed = raw_url.trim();
    if trimmed.is_empty() {
        return Err("webhook outbound URL cannot be empty".to_string());
    }
    if trimmed.chars().any(|c| c.is_control() || c.is_whitespace()) {
        return Err("webhook URL contains invalid whitespace or control characters".to_string());
    }
    let parsed = url::Url::parse(trimmed).map_err(|e| format!("invalid webhook URL: {}", e))?;
    let scheme = parsed.scheme();
    if scheme != "http" && scheme != "https" {
        return Err(format!(
            "webhook URL must be http:// or https:// (got '{}')",
            scheme
        ));
    }
    if !parsed.username().is_empty() || parsed.password().is_some() {
        return Err("webhook URL must not contain embedded credentials".to_string());
    }
    let host = parsed
        .host_str()
        .ok_or_else(|| "webhook URL missing host".to_string())?;
    let host_clean = host
        .trim_start_matches('[')
        .trim_end_matches(']')
        .to_ascii_lowercase();

    #[cfg(not(test))]
    {
        if host_clean == "localhost"
            || host_clean == "ip6-localhost"
            || host_clean == "ip6-loopback"
        {
            return Err(format!("webhook outbound blocked loopback host '{}'", host));
        }
        if let Ok(ip) = host_clean.parse::<IpAddr>() {
            if ip.is_loopback() || ip.is_unspecified() {
                return Err(format!(
                    "webhook outbound blocked loopback/unspecified IP '{}'",
                    ip
                ));
            }
        }
    }
    #[cfg(test)]
    let _ = host_clean;

    if !allow_private {
        #[cfg(not(test))]
        mh_policy::validate_outbound_url(trimmed)?;
        #[cfg(test)]
        {
            let is_loopback = host_clean == "localhost"
                || host_clean == "mock.test"
                || host_clean
                    .parse::<std::net::IpAddr>()
                    .is_ok_and(|ip| ip.is_loopback());
            if !is_loopback {
                mh_policy::validate_outbound_url(trimmed)?;
            }
        }
    }
    Ok(trimmed.to_string())
}

pub fn authenticate_inbound_request(
    cfg: &ChannelConfig,
    headers: &HeaderMap,
    raw_body: &[u8],
    now_unix_secs: i64,
) -> Result<(), (StatusCode, String)> {
    let secret = cfg.webhook_hmac_secret.trim();
    let bearer = cfg.webhook_inbound_bearer_token.trim();
    if secret.is_empty() && bearer.is_empty() {
        return Err((
            StatusCode::FORBIDDEN,
            "webhook channel has no inbound HMAC secret or bearer token configured (default-deny)"
                .to_string(),
        ));
    }

    if !bearer.is_empty() {
        let supplied = extract_bearer_or_token(headers).unwrap_or_default();
        if !constant_time_eq(supplied.as_bytes(), bearer.as_bytes()) {
            return Err((
                StatusCode::UNAUTHORIZED,
                "invalid webhook inbound bearer token".to_string(),
            ));
        }
    }

    if !secret.is_empty() {
        let sig = headers
            .get("x-minharness-signature")
            .or_else(|| headers.get("x-hub-signature-256"))
            .or_else(|| headers.get("x-signature-256"))
            .and_then(|v| v.to_str().ok());
        let ts = headers
            .get("x-minharness-timestamp")
            .and_then(|v| v.to_str().ok());
        verify_webhook_signature(secret, raw_body, ts, sig, now_unix_secs)
            .map_err(|e| (StatusCode::UNAUTHORIZED, e))?;
    }

    Ok(())
}

fn extract_bearer_or_token(headers: &HeaderMap) -> Option<&str> {
    if let Some(auth) = headers
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
    {
        if let Some(tok) = auth
            .strip_prefix("Bearer ")
            .or_else(|| auth.strip_prefix("bearer "))
        {
            let t = tok.trim();
            if !t.is_empty() {
                return Some(t);
            }
        }
    }
    headers
        .get("x-minharness-token")
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
        .filter(|s| !s.is_empty())
}

#[derive(Debug, Deserialize)]
pub struct WebhookInboundJson {
    pub chat_id: String,
    pub user_id: String,
    #[serde(default)]
    pub text: Option<String>,
    #[serde(default)]
    pub message_id: Option<String>,
    #[serde(default)]
    pub action: Option<String>,
    #[serde(default)]
    pub request_id: Option<String>,
    #[serde(default)]
    pub note: Option<String>,
}

pub enum WebhookInboundPayload {
    Message {
        chat_id: String,
        user_id: String,
        text: String,
        message_id: Option<String>,
    },
    Callback {
        chat_id: String,
        user_id: String,
        request_id: String,
        approved: bool,
        allow_session_scope: bool,
        note: Option<String>,
    },
}

pub fn parse_webhook_inbound(raw_body: &[u8]) -> Result<WebhookInboundPayload, String> {
    let parsed: WebhookInboundJson = serde_json::from_slice(raw_body)
        .map_err(|e| format!("invalid webhook JSON body: {}", e))?;
    let chat_id = parsed.chat_id.trim().to_string();
    let user_id = parsed.user_id.trim().to_string();
    if chat_id.is_empty() || user_id.is_empty() {
        return Err("webhook payload requires non-empty chat_id and user_id".to_string());
    }

    if let Some(action_raw) = parsed
        .action
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        let req_id = parsed
            .request_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| "webhook approval action requires request_id".to_string())?
            .to_string();
        let (approved, allow_session_scope) = match action_raw.to_ascii_lowercase().as_str() {
            "approve" => (true, false),
            "approve_session" => (true, true),
            "reject" => (false, false),
            other => return Err(format!("unsupported webhook action '{}'", other)),
        };
        return Ok(WebhookInboundPayload::Callback {
            chat_id,
            user_id,
            request_id: req_id,
            approved,
            allow_session_scope,
            note: parsed.note,
        });
    }

    let text = parsed
        .text
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| "webhook payload requires non-empty text or action".to_string())?
        .to_string();

    Ok(WebhookInboundPayload::Message {
        chat_id,
        user_id,
        text,
        message_id: parsed.message_id,
    })
}

pub struct WebhookAdapter {
    cfg: ChannelConfig,
    transport: Arc<dyn ChannelTransport>,
}

impl WebhookAdapter {
    pub fn new(cfg: ChannelConfig, transport: Arc<dyn ChannelTransport>) -> Self {
        Self { cfg, transport }
    }

    async fn post_outbound(&self, body: Value) -> Result<()> {
        let raw_url = self.cfg.webhook_outbound_url.trim();
        if raw_url.is_empty() {
            return Ok(());
        }
        let valid_url =
            validate_webhook_outbound_url(raw_url, self.cfg.webhook_allow_private_outbound)
                .map_err(|e| anyhow!(e))?;
        let payload = serde_json::to_vec(&body)?;
        let ts = chrono::Utc::now().timestamp();

        let mut req = HttpReq::post_raw(
            valid_url,
            "application/json; charset=utf-8",
            payload.clone(),
        )
        .with_timeout(20);
        if !self.cfg.webhook_outbound_bearer_token.trim().is_empty() {
            req = req.with_bearer(self.cfg.webhook_outbound_bearer_token.trim());
        }
        if !self.cfg.webhook_hmac_secret.trim().is_empty() {
            let sig = sign_webhook_payload(self.cfg.webhook_hmac_secret.trim(), &payload, Some(ts));
            req = req
                .with_header("X-MinHarness-Timestamp", ts.to_string())
                .with_header("X-MinHarness-Signature", sig);
        }
        let resp = self
            .transport
            .http(req)
            .await
            .context("Webhook outbound POST failed")?;
        if !resp.is_success() {
            return Err(anyhow!(
                "Webhook outbound POST returned HTTP {}: {}",
                resp.status,
                resp.text()
            ));
        }
        Ok(())
    }
}

#[async_trait]
impl ChannelAdapter for WebhookAdapter {
    fn kind(&self) -> ChannelKind {
        ChannelKind::Webhook
    }

    async fn test_connection(&self) -> ChannelTestReport {
        let out_url = self.cfg.webhook_outbound_url.trim();
        if out_url.is_empty() {
            let has_in_auth = !self.cfg.webhook_hmac_secret.trim().is_empty()
                || !self.cfg.webhook_inbound_bearer_token.trim().is_empty();
            let has_allow =
                !self.cfg.allowed_chat_ids.is_empty() || !self.cfg.allowed_user_ids.is_empty();
            if has_in_auth && has_allow {
                return ChannelTestReport {
                    ok: true,
                    channel_id: self.cfg.id.clone(),
                    kind: ChannelKind::Webhook,
                    summary: "Webhook 入站配置就绪（已启用鉴权与白名单；未配出站回调 URL）"
                        .to_string(),
                    error: None,
                };
            }
            return ChannelTestReport {
                ok: false,
                channel_id: self.cfg.id.clone(),
                kind: ChannelKind::Webhook,
                summary: "Webhook 未配置出站 URL，且入站鉴权或白名单尚未完整".to_string(),
                error: Some("missing outbound URL or inbound auth/allowlist".to_string()),
            };
        }

        let ping = json!({
            "event": "test",
            "channel_id": self.cfg.id,
            "ts": chrono::Utc::now().to_rfc3339(),
            "message": "MinHarness Webhook connectivity test",
        });
        match self.post_outbound(ping).await {
            Ok(()) => ChannelTestReport {
                ok: true,
                channel_id: self.cfg.id.clone(),
                kind: ChannelKind::Webhook,
                summary: format!("Webhook 出站回调连通性测试成功 -> {}", out_url),
                error: None,
            },
            Err(err) => ChannelTestReport {
                ok: false,
                channel_id: self.cfg.id.clone(),
                kind: ChannelKind::Webhook,
                summary: format!("Webhook 测试失败: {}", err),
                error: Some(err.to_string()),
            },
        }
    }

    async fn send_text(&self, chat_id: &str, text: &str) -> Result<()> {
        self.post_outbound(json!({
            "event": "message",
            "channel_id": self.cfg.id,
            "chat_id": chat_id,
            "text": text,
            "ts": chrono::Utc::now().to_rfc3339(),
        }))
        .await
    }

    async fn send_photo(&self, chat_id: &str, photo: OutboundPhoto) -> Result<()> {
        let b64 = base64::engine::general_purpose::STANDARD.encode(&photo.bytes);
        self.post_outbound(json!({
            "event": "photo",
            "channel_id": self.cfg.id,
            "chat_id": chat_id,
            "filename": photo.filename,
            "mime": photo.mime,
            "caption": photo.caption,
            "image_base64": b64,
            "ts": chrono::Utc::now().to_rfc3339(),
        }))
        .await
    }

    async fn send_approval(&self, chat_id: &str, prompt: &ApprovalPrompt) -> Result<()> {
        self.post_outbound(json!({
            "event": "approval_requested",
            "channel_id": self.cfg.id,
            "chat_id": chat_id,
            "request_id": prompt.request_id,
            "step": prompt.step,
            "kind": prompt.kind,
            "reason": prompt.reason,
            "risk": prompt.risk,
            "options": prompt.options,
            "scope_key": prompt.scope_key,
            "ts": chrono::Utc::now().to_rfc3339(),
        }))
        .await
    }

    async fn send_proactive_report(
        &self,
        chat_id: &str,
        job_id: &str,
        job_name: &str,
        trigger_source: &str,
        status: &str,
        summary: &str,
        session_id: Option<&str>,
    ) -> Result<()> {
        self.post_outbound(json!({
            "event": "proactive_report",
            "channel_id": self.cfg.id,
            "chat_id": chat_id,
            "job_id": job_id,
            "job_name": job_name,
            "trigger_source": trigger_source,
            "status": status,
            "session_id": session_id,
            "summary": summary,
            "ts": chrono::Utc::now().to_rfc3339(),
        }))
        .await
    }

    async fn run_inbound_loop(&self, state: Arc<WebState>, cancel: CancellationToken) {
        state.channels.set_runtime_running(&self.cfg.id).await;
        cancel.cancelled().await;
    }
}
