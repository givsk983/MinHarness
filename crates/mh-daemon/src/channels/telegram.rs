use super::router::{
    route_inbound_callback, route_inbound_message, InboundCallback, InboundMessage,
};
use super::ws_client::{
    build_multipart_image_body, split_text_chunks, ChannelTransport, HttpReq,
};
use super::{ApprovalPrompt, ChannelAdapter, ChannelConfig, ChannelKind, ChannelTestReport, OutboundPhoto};
use crate::web::WebState;
use anyhow::{anyhow, Context, Result};
use async_trait::async_trait;
use serde_json::{json, Value};
use std::sync::Arc;
use std::time::Duration;
use tokio_util::sync::CancellationToken;

pub struct TelegramAdapter {
    cfg: ChannelConfig,
    transport: Arc<dyn ChannelTransport>,
}

impl TelegramAdapter {
    pub fn new(cfg: ChannelConfig, transport: Arc<dyn ChannelTransport>) -> Self {
        Self { cfg, transport }
    }

    fn api_url(&self, method: &str) -> String {
        let base = self.cfg.telegram_api_base.trim().trim_end_matches('/');
        let root = if base.is_empty() {
            "https://api.telegram.org"
        } else {
            base
        };
        format!("{}/bot{}/{}", root, self.cfg.telegram_bot_token.trim(), method)
    }

    async fn post_api(&self, method: &str, body: Value, timeout_secs: u64) -> Result<Value> {
        let resp = self
            .transport
            .http(HttpReq::post_json(self.api_url(method), &body).with_timeout(timeout_secs))
            .await
            .with_context(|| format!("Telegram {} request failed", method))?;
        let val: Value = resp
            .json()
            .with_context(|| format!("Telegram {} returned non-JSON (HTTP {})", method, resp.status))?;
        if !resp.is_success() || !val.get("ok").and_then(Value::as_bool).unwrap_or(false) {
            let desc = val
                .get("description")
                .and_then(Value::as_str)
                .unwrap_or("unknown Telegram API error");
            return Err(anyhow!(
                "Telegram {} failed (HTTP {}): {}",
                method,
                resp.status,
                desc
            ));
        }
        Ok(val)
    }

    async fn answer_callback_query(&self, callback_id: &str, text: &str) {
        let short_text: String = text.chars().take(180).collect();
        let _ = self
            .post_api(
                "answerCallbackQuery",
                json!({
                    "callback_query_id": callback_id,
                    "text": short_text,
                    "show_alert": false,
                }),
                15,
            )
            .await;
    }

    async fn poll_updates(&self, offset: Option<i64>) -> Result<Vec<Value>> {
        let mut body = json!({
            "timeout": 25,
            "allowed_updates": ["message", "callback_query"]
        });
        if let Some(off) = offset {
            body["offset"] = json!(off);
        }
        let val = self.post_api("getUpdates", body, 45).await?;
        Ok(val
            .get("result")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default())
    }
}

#[async_trait]
impl ChannelAdapter for TelegramAdapter {
    fn kind(&self) -> ChannelKind {
        ChannelKind::Telegram
    }

    async fn test_connection(&self) -> ChannelTestReport {
        if self.cfg.telegram_bot_token.trim().is_empty() {
            return ChannelTestReport {
                ok: false,
                channel_id: self.cfg.id.clone(),
                kind: ChannelKind::Telegram,
                summary: "Telegram bot_token 未配置".to_string(),
                error: Some("telegram_bot_token is empty".to_string()),
            };
        }
        match self.transport.http(HttpReq::get(self.api_url("getMe"))).await {
            Ok(resp) => match resp.json::<Value>() {
                Ok(v) if resp.is_success() && v.get("ok").and_then(Value::as_bool) == Some(true) => {
                    let uname = v
                        .pointer("/result/username")
                        .and_then(Value::as_str)
                        .unwrap_or("bot");
                    let fname = v
                        .pointer("/result/first_name")
                        .and_then(Value::as_str)
                        .unwrap_or("Telegram Bot");
                    ChannelTestReport {
                        ok: true,
                        channel_id: self.cfg.id.clone(),
                        kind: ChannelKind::Telegram,
                        summary: format!("已连接 Telegram Bot: {} (@{})", fname, uname),
                        error: None,
                    }
                }
                Ok(v) => {
                    let desc = v
                        .get("description")
                        .and_then(Value::as_str)
                        .unwrap_or("getMe rejected");
                    ChannelTestReport {
                        ok: false,
                        channel_id: self.cfg.id.clone(),
                        kind: ChannelKind::Telegram,
                        summary: format!("Telegram 校验失败: {}", desc),
                        error: Some(desc.to_string()),
                    }
                }
                Err(err) => ChannelTestReport {
                    ok: false,
                    channel_id: self.cfg.id.clone(),
                    kind: ChannelKind::Telegram,
                    summary: "Telegram 响应解析失败".to_string(),
                    error: Some(err.to_string()),
                },
            },
            Err(err) => ChannelTestReport {
                ok: false,
                channel_id: self.cfg.id.clone(),
                kind: ChannelKind::Telegram,
                summary: "Telegram 网络连接失败".to_string(),
                error: Some(err.to_string()),
            },
        }
    }

    async fn send_text(&self, chat_id: &str, text: &str) -> Result<()> {
        for chunk in split_text_chunks(text, 4000) {
            self.post_api(
                "sendMessage",
                json!({
                    "chat_id": chat_id,
                    "text": chunk,
                }),
                20,
            )
            .await?;
        }
        Ok(())
    }

    async fn send_photo(&self, chat_id: &str, photo: OutboundPhoto) -> Result<()> {
        let cap: String = photo
            .caption
            .as_deref()
            .unwrap_or("")
            .chars()
            .take(1000)
            .collect();
        let mut fields = vec![("chat_id", chat_id)];
        if !cap.is_empty() {
            fields.push(("caption", cap.as_str()));
        }
        let (ct, body) = build_multipart_image_body(
            &fields,
            "photo",
            &photo.filename,
            &photo.mime,
            &photo.bytes,
        );
        let resp = self
            .transport
            .http(HttpReq::post_raw(self.api_url("sendPhoto"), ct, body))
            .await
            .context("Telegram sendPhoto failed")?;
        let val: Value = resp
            .json()
            .with_context(|| format!("Telegram sendPhoto non-JSON (HTTP {})", resp.status))?;
        if !resp.is_success() || !val.get("ok").and_then(Value::as_bool).unwrap_or(false) {
            let desc = val
                .get("description")
                .and_then(Value::as_str)
                .unwrap_or("sendPhoto error");
            return Err(anyhow!("Telegram sendPhoto failed: {}", desc));
        }
        Ok(())
    }

    async fn send_approval(&self, chat_id: &str, prompt: &ApprovalPrompt) -> Result<()> {
        let mut lines = vec![
            format!("🔐 需要人工审批 [{}]", prompt.kind),
            format!("• 请求 ID：`{}`", prompt.request_id),
            format!("• 步骤：Step {}", prompt.step),
            format!("• 原因：{}", prompt.reason),
        ];
        if let Some(ref risk) = prompt.risk {
            lines.push(format!("• 风险等级：{}", risk));
        }
        if !prompt.options.is_empty() {
            lines.push(format!("• 可选项：{}", prompt.options.join(" | ")));
        }
        lines.push(format!(
            "可点击下方按钮，或回复 `/approve {}` / `/reject {}`",
            prompt.request_id, prompt.request_id
        ));
        let text = lines.join("\n");

        let cb_approve = format!("mh:a:{}", prompt.request_id);
        let cb_reject = format!("mh:r:{}", prompt.request_id);
        let cb_scope = format!("mh:s:{}", prompt.request_id);

        let mut payload = json!({
            "chat_id": chat_id,
            "text": text,
        });
        if cb_approve.len() <= 64 && cb_reject.len() <= 64 {
            let mut rows = vec![json!([
                { "text": "✅ 批准", "callback_data": cb_approve },
                { "text": "❌ 拒绝", "callback_data": cb_reject },
            ])];
            if prompt.scope_key.is_some() && cb_scope.len() <= 64 {
                rows.push(json!([
                    { "text": "🔓 本会话同类放行", "callback_data": cb_scope }
                ]));
            }
            payload["reply_markup"] = json!({ "inline_keyboard": rows });
        }
        self.post_api("sendMessage", payload, 20).await?;
        Ok(())
    }

    async fn run_inbound_loop(&self, state: Arc<WebState>, cancel: CancellationToken) {
        let mut offset: Option<i64> = state
            .channels
            .get_cursor(&self.cfg.id)
            .await
            .and_then(|s| s.parse::<i64>().ok());
        let mut backoff_secs = 1u64;

        loop {
            if cancel.is_cancelled() {
                break;
            }
            let updates_res = tokio::select! {
                _ = cancel.cancelled() => break,
                res = self.poll_updates(offset) => res,
            };

            match updates_res {
                Ok(updates) => {
                    backoff_secs = 1;
                    state.channels.set_runtime_running(&self.cfg.id).await;
                    for upd in updates {
                        if let Some(uid) = upd.get("update_id").and_then(Value::as_i64) {
                            let next = uid + 1;
                            offset = Some(next);
                            let _ = state
                                .channels
                                .set_cursor(&self.cfg.id, &next.to_string())
                                .await;
                        }
                        if let Some(msg) = upd.get("message") {
                            self.handle_message_update(&state, msg).await;
                        } else if let Some(cb) = upd.get("callback_query") {
                            self.handle_callback_update(&state, cb).await;
                        }
                    }
                }
                Err(err) => {
                    tracing::warn!(channel_id = %self.cfg.id, error = %err, "Telegram getUpdates error");
                    state
                        .channels
                        .set_runtime_error(&self.cfg.id, err.to_string())
                        .await;
                    tokio::select! {
                        _ = cancel.cancelled() => break,
                        _ = tokio::time::sleep(Duration::from_secs(backoff_secs)) => {}
                    }
                    backoff_secs = (backoff_secs * 2).min(30);
                }
            }
        }
    }
}

impl TelegramAdapter {
    async fn handle_message_update(&self, state: &Arc<WebState>, msg: &Value) {
        if msg
            .pointer("/from/is_bot")
            .and_then(Value::as_bool)
            .unwrap_or(false)
        {
            return;
        }
        let Some(chat_id) = json_id_to_string(msg.pointer("/chat/id")) else {
            return;
        };
        let user_id = json_id_to_string(msg.pointer("/from/id")).unwrap_or_default();
        let text = msg
            .get("text")
            .or_else(|| msg.get("caption"))
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim()
            .to_string();
        if text.is_empty() {
            return;
        }
        let message_id = json_id_to_string(msg.get("message_id"));

        let res = route_inbound_message(
            state,
            InboundMessage {
                channel_id: self.cfg.id.clone(),
                chat_id: chat_id.clone(),
                user_id,
                text,
                message_id,
            },
        )
        .await;
        if res.authorized {
            if let Some(reply) = res.reply_text {
                let _ = self.send_text(&chat_id, &reply).await;
                state.channels.mark_outbound(&self.cfg.id).await;
            }
        }
    }

    async fn handle_callback_update(&self, state: &Arc<WebState>, cb: &Value) {
        let cb_id = cb.get("id").and_then(Value::as_str).unwrap_or("");
        let user_id = json_id_to_string(cb.pointer("/from/id")).unwrap_or_default();
        let chat_id = json_id_to_string(cb.pointer("/message/chat/id")).unwrap_or_default();
        let data = cb.get("data").and_then(Value::as_str).unwrap_or("");

        let Some((approved, allow_session_scope, request_id)) = parse_tg_callback_data(data) else {
            if !cb_id.is_empty() {
                self.answer_callback_query(cb_id, "未知回调指令").await;
            }
            return;
        };

        let res = route_inbound_callback(
            state,
            InboundCallback {
                channel_id: self.cfg.id.clone(),
                chat_id: chat_id.clone(),
                user_id,
                callback_id: (!cb_id.is_empty()).then(|| cb_id.to_string()),
                request_id,
                approved,
                allow_session_scope,
                note: None,
            },
        )
        .await;

        if !cb_id.is_empty() {
            let toast = if !res.authorized {
                "未授权操作"
            } else {
                res.reply_text.as_deref().unwrap_or("已处理")
            };
            self.answer_callback_query(cb_id, toast).await;
        }
        if res.authorized {
            if let Some(reply) = res.reply_text {
                if !chat_id.is_empty() {
                    let _ = self.send_text(&chat_id, &reply).await;
                    state.channels.mark_outbound(&self.cfg.id).await;
                }
            }
        }
    }
}

pub fn parse_tg_callback_data(data: &str) -> Option<(bool, bool, String)> {
    if let Some(id) = data.strip_prefix("mh:a:") {
        return (!id.trim().is_empty()).then(|| (true, false, id.trim().to_string()));
    }
    if let Some(id) = data.strip_prefix("mh:s:") {
        return (!id.trim().is_empty()).then(|| (true, true, id.trim().to_string()));
    }
    if let Some(id) = data.strip_prefix("mh:r:") {
        return (!id.trim().is_empty()).then(|| (false, false, id.trim().to_string()));
    }
    None
}

fn json_id_to_string(v: Option<&Value>) -> Option<String> {
    let val = v?;
    if let Some(s) = val.as_str() {
        let t = s.trim();
        if !t.is_empty() {
            return Some(t.to_string());
        }
    } else if let Some(n) = val.as_i64() {
        return Some(n.to_string());
    } else if let Some(n) = val.as_u64() {
        return Some(n.to_string());
    }
    None
}
