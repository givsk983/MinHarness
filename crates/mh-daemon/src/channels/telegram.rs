use super::inbox::Incoming;
use super::router::{
    route_inbound_callback, route_inbound_message, InboundCallback, InboundMessage,
};
use super::ws_client::{build_multipart_image_body, split_text_chunks, ChannelTransport, HttpReq};
use super::{
    ApprovalPrompt, ChannelAdapter, ChannelConfig, ChannelKind, ChannelTestReport, OutboundPhoto,
};
use crate::web::WebState;
use anyhow::{anyhow, Context, Result};
use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::sync::Arc;
use tokio_util::sync::CancellationToken;

#[derive(Serialize, Deserialize)]
enum TelegramInbound {
    Message(InboundMessage),
    Callback(InboundCallback),
    CallbackNotice { id: String, authorized: bool },
}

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
        format!(
            "{}/bot{}/{}",
            root,
            self.cfg.telegram_bot_token.trim(),
            method
        )
    }

    async fn post_api(&self, method: &str, body: Value, timeout_secs: u64) -> Result<Value> {
        let resp = self
            .transport
            .http(HttpReq::post_json(self.api_url(method), &body).with_timeout(timeout_secs))
            .await
            .with_context(|| format!("Telegram {} request failed", method))?;
        let val: Value = resp.json().with_context(|| {
            format!(
                "Telegram {} returned non-JSON (HTTP {})",
                method, resp.status
            )
        })?;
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
        match self
            .transport
            .http(HttpReq::get(self.api_url("getMe")))
            .await
        {
            Ok(resp) => match resp.json::<Value>() {
                Ok(v)
                    if resp.is_success() && v.get("ok").and_then(Value::as_bool) == Some(true) =>
                {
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
        state
            .channels
            .run_polling(
                &self.cfg.id,
                ChannelKind::Telegram,
                &cancel,
                |cursor| self.fetch_inbound(cursor),
                |delivery| async {
                    match delivery {
                        TelegramInbound::Message(msg) => {
                            self.handle_message_update(&state, msg).await
                        }
                        TelegramInbound::Callback(cb) => {
                            self.handle_callback_update(&state, cb).await
                        }
                        TelegramInbound::CallbackNotice { id, authorized } => {
                            let text = if authorized {
                                "未知回调指令"
                            } else {
                                "未授权操作"
                            };
                            self.answer_callback_query(&id, text).await;
                        }
                    }
                },
            )
            .await;
    }
}

impl TelegramAdapter {
    async fn fetch_inbound(
        &self,
        cursor: Option<String>,
    ) -> Result<(Option<String>, Vec<Incoming<TelegramInbound>>)> {
        let offset = cursor
            .as_deref()
            .map(str::parse::<i64>)
            .transpose()
            .context("invalid Telegram update cursor")?;
        let mut updates = self
            .poll_updates(offset)
            .await?
            .into_iter()
            .map(|update| {
                let id = update
                    .get("update_id")
                    .and_then(Value::as_i64)
                    .context("Telegram update lacks update_id")?;
                Ok((id, update))
            })
            .collect::<Result<Vec<_>>>()?;
        updates.sort_by_key(|(id, _)| *id);
        let mut incoming = Vec::new();
        let mut next = None;
        for (id, update) in updates {
            if offset.is_some_and(|offset| id < offset) {
                continue;
            }
            next = Some(
                id.checked_add(1)
                    .context("Telegram update_id overflow")?
                    .to_string(),
            );
            if let Some((payload, persist)) = self.normalize_inbound(&update) {
                incoming.push(Incoming {
                    id: id.to_string(),
                    payload,
                    persist,
                });
            }
        }
        Ok((next, incoming))
    }

    fn normalize_inbound(&self, update: &Value) -> Option<(TelegramInbound, bool)> {
        if let Some(msg) = update.get("message") {
            if msg
                .pointer("/from/is_bot")
                .and_then(Value::as_bool)
                .unwrap_or(false)
            {
                return None;
            }
            let chat_id = json_id_to_string(msg.pointer("/chat/id"))?;
            let user_id = json_id_to_string(msg.pointer("/from/id")).unwrap_or_default();
            super::router::authorize_inbound(&self.cfg, &chat_id, &user_id).ok()?;
            let text = msg
                .get("text")
                .or_else(|| msg.get("caption"))?
                .as_str()?
                .trim();
            if text.is_empty() {
                return None;
            }
            let persist = mh_policy::redact_record_text(text) == text;
            return Some((
                TelegramInbound::Message(InboundMessage {
                    channel_id: self.cfg.id.clone(),
                    chat_id,
                    user_id,
                    text: text.to_string(),
                    message_id: json_id_to_string(msg.get("message_id")),
                }),
                persist,
            ));
        }
        let cb = update.get("callback_query")?;
        let chat_id = json_id_to_string(cb.pointer("/message/chat/id")).unwrap_or_default();
        let user_id = json_id_to_string(cb.pointer("/from/id")).unwrap_or_default();
        let callback_id = json_id_to_string(cb.get("id"));
        let data = cb.get("data").and_then(Value::as_str).unwrap_or_default();
        let Some((approved, allow_session_scope, request_id)) = parse_tg_callback_data(data) else {
            return callback_id.map(|id| {
                (
                    TelegramInbound::CallbackNotice {
                        id,
                        authorized: true,
                    },
                    true,
                )
            });
        };
        if super::router::authorize_inbound(&self.cfg, &chat_id, &user_id).is_err() {
            return callback_id.map(|id| {
                (
                    TelegramInbound::CallbackNotice {
                        id,
                        authorized: false,
                    },
                    true,
                )
            });
        }
        let persist = mh_policy::redact_record_text(&request_id) == request_id;
        Some((
            TelegramInbound::Callback(InboundCallback {
                channel_id: self.cfg.id.clone(),
                chat_id,
                user_id,
                callback_id,
                request_id,
                approved,
                allow_session_scope,
                note: None,
            }),
            persist,
        ))
    }

    async fn handle_message_update(&self, state: &Arc<WebState>, msg: InboundMessage) {
        let chat_id = msg.chat_id.clone();
        let res = route_inbound_message(state, msg).await;
        if res.authorized {
            if let Some(reply) = res.reply_text {
                let _ = self.send_text(&chat_id, &reply).await;
                state.channels.mark_outbound(&self.cfg.id).await;
            }
        }
    }

    async fn handle_callback_update(&self, state: &Arc<WebState>, cb: InboundCallback) {
        let cb_id = cb.callback_id.clone().unwrap_or_default();
        let chat_id = cb.chat_id.clone();
        let res = route_inbound_callback(state, cb).await;

        if !cb_id.is_empty() {
            let toast = if !res.authorized {
                "未授权操作"
            } else {
                res.reply_text.as_deref().unwrap_or("已处理")
            };
            self.answer_callback_query(&cb_id, toast).await;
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
