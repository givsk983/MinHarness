use super::inbox::Incoming;
use super::router::{authorize_inbound, route_inbound_message, InboundMessage};
use super::ws_client::{
    html_escape, percent_encode_path_segment, split_text_chunks, ChannelTransport, HttpReq,
};
use super::{
    ApprovalPrompt, ChannelAdapter, ChannelConfig, ChannelKind, ChannelTestReport, OutboundPhoto,
};
use crate::web::WebState;
use anyhow::{anyhow, Context, Result};
use async_trait::async_trait;
use serde_json::{json, Value};
use std::sync::Arc;
use tokio::sync::OnceCell;
use tokio_util::sync::CancellationToken;

pub struct MatrixAdapter {
    cfg: ChannelConfig,
    transport: Arc<dyn ChannelTransport>,
}

impl MatrixAdapter {
    pub fn new(cfg: ChannelConfig, transport: Arc<dyn ChannelTransport>) -> Self {
        Self { cfg, transport }
    }

    fn homeserver(&self) -> &str {
        let base = self.cfg.matrix_homeserver_url.trim().trim_end_matches('/');
        if base.is_empty() {
            "https://matrix.org"
        } else {
            base
        }
    }

    async fn whoami(&self) -> Result<String> {
        let url = format!("{}/_matrix/client/v3/account/whoami", self.homeserver());
        let resp = self
            .transport
            .http(HttpReq::get(url).with_bearer(self.cfg.matrix_access_token.trim()))
            .await
            .context("Matrix whoami request failed")?;
        let val: Value = resp
            .json()
            .with_context(|| format!("Matrix whoami non-JSON (HTTP {})", resp.status))?;
        if !resp.is_success() {
            let err = val
                .get("error")
                .and_then(Value::as_str)
                .unwrap_or("whoami rejected");
            return Err(anyhow!(
                "Matrix whoami failed (HTTP {}): {}",
                resp.status,
                err
            ));
        }
        val.get("user_id")
            .and_then(Value::as_str)
            .map(str::to_string)
            .ok_or_else(|| anyhow!("Matrix whoami response missing user_id"))
    }

    async fn sync(&self, since: Option<&str>, timeout_ms: u64) -> Result<Value> {
        let mut url = format!(
            "{}/_matrix/client/v3/sync?timeout={}",
            self.homeserver(),
            timeout_ms
        );
        if let Some(s) = since.map(str::trim).filter(|s| !s.is_empty()) {
            url.push_str("&since=");
            url.push_str(&percent_encode_path_segment(s));
        }
        let resp = self
            .transport
            .http(
                HttpReq::get(url)
                    .with_bearer(self.cfg.matrix_access_token.trim())
                    .with_timeout(45),
            )
            .await
            .context("Matrix /sync request failed")?;
        let val: Value = resp
            .json()
            .with_context(|| format!("Matrix /sync non-JSON (HTTP {})", resp.status))?;
        if !resp.is_success() {
            let err = val
                .get("error")
                .and_then(Value::as_str)
                .unwrap_or("sync error");
            return Err(anyhow!(
                "Matrix /sync failed (HTTP {}): {}",
                resp.status,
                err
            ));
        }
        Ok(val)
    }

    async fn send_room_event(&self, room_id: &str, body: Value) -> Result<()> {
        let enc_room = percent_encode_path_segment(room_id);
        let txn_id = percent_encode_path_segment(&uuid::Uuid::new_v4().to_string());
        let url = format!(
            "{}/_matrix/client/v3/rooms/{}/send/m.room.message/{}",
            self.homeserver(),
            enc_room,
            txn_id
        );
        let resp = self
            .transport
            .http(HttpReq::put_json(url, &body).with_bearer(self.cfg.matrix_access_token.trim()))
            .await
            .context("Matrix send message failed")?;
        if !resp.is_success() {
            return Err(anyhow!(
                "Matrix send failed (HTTP {}): {}",
                resp.status,
                resp.text()
            ));
        }
        Ok(())
    }

    async fn send_read_receipt(&self, room_id: &str, event_id: &str) {
        if event_id.trim().is_empty() {
            return;
        }
        let url = format!(
            "{}/_matrix/client/v3/rooms/{}/receipt/m.read/{}",
            self.homeserver(),
            percent_encode_path_segment(room_id),
            percent_encode_path_segment(event_id),
        );
        let _ = self
            .transport
            .http(
                HttpReq::post_json(url, &json!({}))
                    .with_bearer(self.cfg.matrix_access_token.trim()),
            )
            .await;
    }

    async fn upload_media(&self, photo: &OutboundPhoto) -> Result<String> {
        let url = format!(
            "{}/_matrix/media/v3/upload?filename={}",
            self.homeserver(),
            percent_encode_path_segment(&photo.filename),
        );
        let resp = self
            .transport
            .http(
                HttpReq::post_raw(url, &photo.mime, photo.bytes.clone())
                    .with_bearer(self.cfg.matrix_access_token.trim()),
            )
            .await
            .context("Matrix media upload failed")?;
        let val: Value = resp
            .json()
            .with_context(|| format!("Matrix media upload non-JSON (HTTP {})", resp.status))?;
        if !resp.is_success() {
            let err = val
                .get("error")
                .and_then(Value::as_str)
                .unwrap_or("upload error");
            return Err(anyhow!(
                "Matrix media upload failed (HTTP {}): {}",
                resp.status,
                err
            ));
        }
        val.get("content_uri")
            .and_then(Value::as_str)
            .map(str::to_string)
            .ok_or_else(|| anyhow!("Matrix media upload missing content_uri"))
    }
}

#[async_trait]
impl ChannelAdapter for MatrixAdapter {
    fn kind(&self) -> ChannelKind {
        ChannelKind::Matrix
    }

    async fn test_connection(&self) -> ChannelTestReport {
        if self.cfg.matrix_access_token.trim().is_empty() {
            return ChannelTestReport {
                ok: false,
                channel_id: self.cfg.id.clone(),
                kind: ChannelKind::Matrix,
                summary: "Matrix access_token 未配置".to_string(),
                error: Some("matrix_access_token is empty".to_string()),
            };
        }
        match self.whoami().await {
            Ok(uid) => ChannelTestReport {
                ok: true,
                channel_id: self.cfg.id.clone(),
                kind: ChannelKind::Matrix,
                summary: format!("已连接 Matrix Homeserver: {}", uid),
                error: None,
            },
            Err(err) => ChannelTestReport {
                ok: false,
                channel_id: self.cfg.id.clone(),
                kind: ChannelKind::Matrix,
                summary: format!("Matrix 校验失败: {}", err),
                error: Some(err.to_string()),
            },
        }
    }

    async fn send_text(&self, chat_id: &str, text: &str) -> Result<()> {
        for chunk in split_text_chunks(text, 4000) {
            self.send_room_event(
                chat_id,
                json!({
                    "msgtype": "m.text",
                    "body": chunk,
                    "format": "org.matrix.custom.html",
                    "formatted_body": html_escape(&chunk),
                }),
            )
            .await?;
        }
        Ok(())
    }

    async fn send_photo(&self, chat_id: &str, photo: OutboundPhoto) -> Result<()> {
        let mxc = self.upload_media(&photo).await?;
        self.send_room_event(
            chat_id,
            json!({
                "msgtype": "m.image",
                "body": photo.filename,
                "url": mxc,
                "info": {
                    "mimetype": photo.mime,
                    "size": photo.bytes.len(),
                }
            }),
        )
        .await?;
        if let Some(cap) = photo
            .caption
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            let _ = self.send_text(chat_id, cap).await;
        }
        Ok(())
    }

    async fn send_approval(&self, chat_id: &str, prompt: &ApprovalPrompt) -> Result<()> {
        let mut lines = vec![
            format!("🔐 需要人工审批 [{}]", prompt.kind),
            format!("• 请求 ID：{}", prompt.request_id),
            format!("• 步骤：Step {}", prompt.step),
            format!("• 原因：{}", prompt.reason),
        ];
        if let Some(ref risk) = prompt.risk {
            lines.push(format!("• 风险等级：{}", risk));
        }
        if !prompt.options.is_empty() {
            lines.push(format!("• 可选项：{}", prompt.options.join(" | ")));
        }
        lines.push(format!("批准：/approve {}", prompt.request_id));
        if prompt.scope_key.is_some() {
            lines.push(format!("本会话放行：/approve {} always", prompt.request_id));
        }
        lines.push(format!("拒绝：/reject {}", prompt.request_id));
        self.send_text(chat_id, &lines.join("\n")).await
    }

    async fn run_inbound_loop(&self, state: Arc<WebState>, cancel: CancellationToken) {
        let bot_user_id = OnceCell::new();
        state
            .channels
            .run_polling(
                &self.cfg.id,
                ChannelKind::Matrix,
                &cancel,
                |cursor| self.fetch_inbound(&bot_user_id, cursor),
                |message| self.handle_inbound(&state, message),
            )
            .await;
    }
}

impl MatrixAdapter {
    async fn fetch_inbound(
        &self,
        bot_user_id: &OnceCell<String>,
        cursor: Option<String>,
    ) -> Result<(Option<String>, Vec<Incoming<InboundMessage>>)> {
        let bot_user_id = bot_user_id
            .get_or_try_init(|| async {
                if self.cfg.matrix_user_id.trim().is_empty() {
                    self.whoami().await
                } else {
                    Ok(self.cfg.matrix_user_id.trim().to_owned())
                }
            })
            .await?;
        let timeout = if cursor.is_some() { 25_000 } else { 0 };
        let sync = self.sync(cursor.as_deref(), timeout).await?;
        let next = sync
            .get("next_batch")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .context("Matrix sync lacks next_batch")?;
        let mut incoming = Vec::new();
        // The first sync establishes the starting cursor and skips historical events.
        if cursor.is_some() {
            for msg in extract_matrix_sync_messages(&self.cfg.id, bot_user_id, &sync) {
                if authorize_inbound(&self.cfg, &msg.chat_id, &msg.user_id).is_err() {
                    continue;
                }
                let id = msg
                    .message_id
                    .as_ref()
                    .filter(|id| !id.is_empty())
                    .context("Matrix message lacks event_id")?
                    .clone();
                let persist = mh_policy::redact_record_text(&msg.text) == msg.text;
                incoming.push(Incoming {
                    id,
                    payload: msg,
                    persist,
                });
            }
        }
        let next =
            (cursor.as_deref() != Some(next) || !incoming.is_empty()).then(|| next.to_owned());
        Ok((next, incoming))
    }

    async fn handle_inbound(&self, state: &Arc<WebState>, message: InboundMessage) {
        let room_id = message.chat_id.clone();
        let event_id = message.message_id.clone();
        let res = route_inbound_message(state, message).await;
        if res.authorized {
            if let Some(id) = event_id {
                self.send_read_receipt(&room_id, &id).await;
            }
            if let Some(reply) = res.reply_text {
                if self.send_text(&room_id, &reply).await.is_ok() {
                    state.channels.mark_outbound(&self.cfg.id).await;
                }
            }
        }
    }
}

pub fn extract_matrix_sync_messages(
    channel_id: &str,
    bot_user_id: &str,
    sync_json: &Value,
) -> Vec<InboundMessage> {
    let mut out = Vec::new();
    let Some(rooms) = sync_json.pointer("/rooms/join").and_then(Value::as_object) else {
        return out;
    };
    for (room_id, room_val) in rooms {
        let Some(events) = room_val
            .pointer("/timeline/events")
            .and_then(Value::as_array)
        else {
            continue;
        };
        for ev in events {
            if ev.get("type").and_then(Value::as_str) != Some("m.room.message") {
                continue;
            }
            let sender = ev
                .get("sender")
                .and_then(Value::as_str)
                .unwrap_or("")
                .trim();
            if sender.is_empty() || (!bot_user_id.is_empty() && sender == bot_user_id) {
                continue;
            }
            if ev.pointer("/content/msgtype").and_then(Value::as_str) != Some("m.text") {
                continue;
            }
            let text = ev
                .pointer("/content/body")
                .and_then(Value::as_str)
                .unwrap_or("")
                .trim();
            if text.is_empty() {
                continue;
            }
            let event_id = ev
                .get("event_id")
                .and_then(Value::as_str)
                .map(str::to_string);
            out.push(InboundMessage {
                channel_id: channel_id.to_string(),
                chat_id: room_id.clone(),
                user_id: sender.to_string(),
                text: text.to_string(),
                message_id: event_id,
            });
        }
    }
    out
}
