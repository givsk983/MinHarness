use super::router::{route_inbound_message, InboundMessage};
use super::ws_client::{
    html_escape, percent_encode_path_segment, split_text_chunks, ChannelTransport, HttpReq,
};
use super::{ApprovalPrompt, ChannelAdapter, ChannelConfig, ChannelKind, ChannelTestReport, OutboundPhoto};
use crate::web::WebState;
use anyhow::{anyhow, Context, Result};
use async_trait::async_trait;
use serde_json::{json, Value};
use std::sync::Arc;
use std::time::Duration;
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
            return Err(anyhow!("Matrix whoami failed (HTTP {}): {}", resp.status, err));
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
            return Err(anyhow!("Matrix /sync failed (HTTP {}): {}", resp.status, err));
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
        if let Some(cap) = photo.caption.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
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
        let mut bot_uid = self.cfg.matrix_user_id.trim().to_string();
        let mut since = state.channels.get_cursor(&self.cfg.id).await;
        let mut backoff_secs = 1u64;

        loop {
            if cancel.is_cancelled() {
                break;
            }
            if bot_uid.is_empty() {
                let who_res = tokio::select! {
                    _ = cancel.cancelled() => break,
                    res = self.whoami() => res,
                };
                match who_res {
                    Ok(uid) => bot_uid = uid,
                    Err(err) => {
                        state
                            .channels
                            .set_runtime_error(&self.cfg.id, err.to_string())
                            .await;
                        tokio::select! {
                            _ = cancel.cancelled() => break,
                            _ = tokio::time::sleep(Duration::from_secs(backoff_secs)) => {}
                        }
                        backoff_secs = (backoff_secs * 2).min(30);
                        continue;
                    }
                }
            }

            // Bootstrap initial cursor with timeout=0 so historical backlog is skipped.
            if since.is_none() {
                let boot_res = tokio::select! {
                    _ = cancel.cancelled() => break,
                    res = self.sync(None, 0) => res,
                };
                match boot_res {
                    Ok(val) => {
                        if let Some(nb) = val.get("next_batch").and_then(Value::as_str) {
                            since = Some(nb.to_string());
                            let _ = state.channels.set_cursor(&self.cfg.id, nb).await;
                        }
                        backoff_secs = 1;
                        state.channels.set_runtime_running(&self.cfg.id).await;
                    }
                    Err(err) => {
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
                continue;
            }

            let sync_res = tokio::select! {
                _ = cancel.cancelled() => break,
                res = self.sync(since.as_deref(), 25_000) => res,
            };
            match sync_res {
                Ok(val) => {
                    backoff_secs = 1;
                    state.channels.set_runtime_running(&self.cfg.id).await;
                    if let Some(nb) = val.get("next_batch").and_then(Value::as_str) {
                        since = Some(nb.to_string());
                        let _ = state.channels.set_cursor(&self.cfg.id, nb).await;
                    }
                    let msgs = extract_matrix_sync_messages(&self.cfg.id, &bot_uid, &val);
                    for m in msgs {
                        let room_id = m.chat_id.clone();
                        let ev_id = m.message_id.clone();
                        let res = route_inbound_message(&state, m).await;
                        if let Some(ref eid) = ev_id {
                            self.send_read_receipt(&room_id, eid).await;
                        }
                        if res.authorized {
                            if let Some(reply) = res.reply_text {
                                let _ = self.send_text(&room_id, &reply).await;
                                state.channels.mark_outbound(&self.cfg.id).await;
                            }
                        }
                    }
                }
                Err(err) => {
                    tracing::warn!(channel_id = %self.cfg.id, error = %err, "Matrix /sync error");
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
