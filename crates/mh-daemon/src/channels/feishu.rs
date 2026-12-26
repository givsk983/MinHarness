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
use futures_util::{SinkExt, StreamExt};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::sync::Mutex;
use tokio_tungstenite::tungstenite::Message as WsMessage;
use tokio_util::sync::CancellationToken;

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Pbbp2Header {
    pub key: String,
    pub value: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Pbbp2Frame {
    pub seq_id: u64,
    pub log_id: u64,
    pub service: i32,
    pub method: i32,
    pub headers: Vec<Pbbp2Header>,
    pub payload_encoding: String,
    pub payload_type: String,
    pub payload: Vec<u8>,
    pub log_id_new: String,
}

impl Pbbp2Frame {
    pub fn header(&self, key: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|h| h.key == key)
            .map(|h| h.value.as_str())
    }
}

fn encode_varint(mut v: u64, out: &mut Vec<u8>) {
    loop {
        let byte = (v & 0x7f) as u8;
        v >>= 7;
        if v == 0 {
            out.push(byte);
            break;
        } else {
            out.push(byte | 0x80);
        }
    }
}

fn decode_varint(buf: &[u8], pos: &mut usize) -> Result<u64> {
    let mut val = 0u64;
    let mut shift = 0u32;
    while *pos < buf.len() {
        let b = buf[*pos];
        *pos += 1;
        val |= ((b & 0x7f) as u64) << shift;
        if (b & 0x80) == 0 {
            return Ok(val);
        }
        shift += 7;
        if shift >= 64 {
            return Err(anyhow!("protobuf varint overflow"));
        }
    }
    Err(anyhow!("unexpected EOF decoding protobuf varint"))
}

fn encode_bytes_field(field_num: u32, data: &[u8], out: &mut Vec<u8>) {
    if data.is_empty() {
        return;
    }
    encode_varint(((field_num as u64) << 3) | 2, out);
    encode_varint(data.len() as u64, out);
    out.extend_from_slice(data);
}

fn encode_header(h: &Pbbp2Header) -> Vec<u8> {
    let mut out = Vec::with_capacity(h.key.len() + h.value.len() + 8);
    encode_bytes_field(1, h.key.as_bytes(), &mut out);
    encode_bytes_field(2, h.value.as_bytes(), &mut out);
    out
}

pub fn encode_pbbp2_frame(f: &Pbbp2Frame) -> Vec<u8> {
    let mut out = Vec::with_capacity(64 + f.payload.len());
    if f.seq_id != 0 {
        encode_varint((1 << 3) | 0, &mut out);
        encode_varint(f.seq_id, &mut out);
    }
    if f.log_id != 0 {
        encode_varint((2 << 3) | 0, &mut out);
        encode_varint(f.log_id, &mut out);
    }
    if f.service != 0 {
        encode_varint((3 << 3) | 0, &mut out);
        encode_varint(f.service as i64 as u64, &mut out);
    }
    if f.method != 0 {
        encode_varint((4 << 3) | 0, &mut out);
        encode_varint(f.method as i64 as u64, &mut out);
    }
    for h in &f.headers {
        let hb = encode_header(h);
        encode_varint((5 << 3) | 2, &mut out);
        encode_varint(hb.len() as u64, &mut out);
        out.extend_from_slice(&hb);
    }
    encode_bytes_field(6, f.payload_encoding.as_bytes(), &mut out);
    encode_bytes_field(7, f.payload_type.as_bytes(), &mut out);
    encode_bytes_field(8, &f.payload, &mut out);
    encode_bytes_field(9, f.log_id_new.as_bytes(), &mut out);
    out
}

fn read_length_delimited<'a>(buf: &'a [u8], pos: &mut usize) -> Result<&'a [u8]> {
    let len = decode_varint(buf, pos)? as usize;
    if *pos + len > buf.len() {
        return Err(anyhow!("protobuf length-delimited field truncated"));
    }
    let slice = &buf[*pos..*pos + len];
    *pos += len;
    Ok(slice)
}

fn skip_unknown_field(buf: &[u8], pos: &mut usize, wire_type: u64) -> Result<()> {
    match wire_type {
        0 => {
            decode_varint(buf, pos)?;
        }
        1 => {
            if *pos + 8 > buf.len() {
                return Err(anyhow!("truncated 64-bit protobuf field"));
            }
            *pos += 8;
        }
        2 => {
            read_length_delimited(buf, pos)?;
        }
        5 => {
            if *pos + 4 > buf.len() {
                return Err(anyhow!("truncated 32-bit protobuf field"));
            }
            *pos += 4;
        }
        _ => return Err(anyhow!("unsupported protobuf wire type {}", wire_type)),
    }
    Ok(())
}

fn decode_header(buf: &[u8]) -> Result<Pbbp2Header> {
    let mut pos = 0usize;
    let mut h = Pbbp2Header::default();
    while pos < buf.len() {
        let tag = decode_varint(buf, &mut pos)?;
        let field = tag >> 3;
        let wt = tag & 0x07;
        match (field, wt) {
            (1, 2) => {
                h.key = String::from_utf8_lossy(read_length_delimited(buf, &mut pos)?).into_owned()
            }
            (2, 2) => {
                h.value =
                    String::from_utf8_lossy(read_length_delimited(buf, &mut pos)?).into_owned()
            }
            _ => skip_unknown_field(buf, &mut pos, wt)?,
        }
    }
    Ok(h)
}

pub fn decode_pbbp2_frame(buf: &[u8]) -> Result<Pbbp2Frame> {
    let mut pos = 0usize;
    let mut frame = Pbbp2Frame::default();
    while pos < buf.len() {
        let tag = decode_varint(buf, &mut pos)?;
        let field = tag >> 3;
        let wt = tag & 0x07;
        match (field, wt) {
            (1, 0) => frame.seq_id = decode_varint(buf, &mut pos)?,
            (2, 0) => frame.log_id = decode_varint(buf, &mut pos)?,
            (3, 0) => frame.service = decode_varint(buf, &mut pos)? as i32,
            (4, 0) => frame.method = decode_varint(buf, &mut pos)? as i32,
            (5, 2) => frame
                .headers
                .push(decode_header(read_length_delimited(buf, &mut pos)?)?),
            (6, 2) => {
                frame.payload_encoding =
                    String::from_utf8_lossy(read_length_delimited(buf, &mut pos)?).into_owned()
            }
            (7, 2) => {
                frame.payload_type =
                    String::from_utf8_lossy(read_length_delimited(buf, &mut pos)?).into_owned()
            }
            (8, 2) => frame.payload = read_length_delimited(buf, &mut pos)?.to_vec(),
            (9, 2) => {
                frame.log_id_new =
                    String::from_utf8_lossy(read_length_delimited(buf, &mut pos)?).into_owned()
            }
            _ => skip_unknown_field(buf, &mut pos, wt)?,
        }
    }
    Ok(frame)
}

struct ChunkEntry {
    parts: Vec<Option<Vec<u8>>>,
}

#[derive(Default)]
struct ChunkAssembler {
    pending: HashMap<String, ChunkEntry>,
    order: VecDeque<String>,
}

impl ChunkAssembler {
    fn feed(&mut self, msg_id: &str, sum: usize, seq: usize, part: Vec<u8>) -> Option<Vec<u8>> {
        if sum <= 1 || msg_id.is_empty() {
            return Some(part);
        }
        if seq >= sum || sum > 64 {
            return None;
        }
        if !self.pending.contains_key(msg_id) {
            if self.order.len() >= 64 {
                if let Some(old) = self.order.pop_front() {
                    self.pending.remove(&old);
                }
            }
            self.order.push_back(msg_id.to_string());
            self.pending.insert(
                msg_id.to_string(),
                ChunkEntry {
                    parts: vec![None; sum],
                },
            );
        }
        let entry = self.pending.get_mut(msg_id)?;
        if entry.parts.len() != sum {
            return None;
        }
        entry.parts[seq] = Some(part);
        if entry.parts.iter().all(Option::is_some) {
            let done = self.pending.remove(msg_id)?;
            let mut joined = Vec::new();
            for p in done.parts.into_iter().flatten() {
                joined.extend_from_slice(&p);
            }
            Some(joined)
        } else {
            None
        }
    }
}

#[derive(Default)]
struct BoundedDedup {
    set: HashSet<String>,
    queue: VecDeque<String>,
}

impl BoundedDedup {
    fn check_and_insert(&mut self, id: &str) -> bool {
        if id.is_empty() {
            return true;
        }
        if self.set.contains(id) {
            return false;
        }
        if self.queue.len() >= 256 {
            if let Some(old) = self.queue.pop_front() {
                self.set.remove(&old);
            }
        }
        self.set.insert(id.to_string());
        self.queue.push_back(id.to_string());
        true
    }
}

pub struct FeishuAdapter {
    cfg: ChannelConfig,
    transport: Arc<dyn ChannelTransport>,
    token_cache: Mutex<Option<(String, Instant)>>,
}

impl FeishuAdapter {
    pub fn new(cfg: ChannelConfig, transport: Arc<dyn ChannelTransport>) -> Self {
        Self {
            cfg,
            transport,
            token_cache: Mutex::new(None),
        }
    }

    fn api_root(&self) -> &str {
        let base = self.cfg.feishu_api_base.trim().trim_end_matches('/');
        if base.is_empty() {
            "https://open.feishu.cn"
        } else {
            base
        }
    }

    async fn get_tenant_access_token(&self) -> Result<String> {
        {
            let guard = self.token_cache.lock().await;
            if let Some((tok, expires_at)) = guard.as_ref() {
                if Instant::now() + Duration::from_secs(120) < *expires_at {
                    return Ok(tok.clone());
                }
            }
        }

        let url = format!(
            "{}/open-apis/auth/v3/tenant_access_token/internal",
            self.api_root()
        );
        let resp = self
            .transport
            .http(HttpReq::post_json(
                url,
                &json!({
                    "app_id": self.cfg.feishu_app_id.trim(),
                    "app_secret": self.cfg.feishu_app_secret.trim(),
                }),
            ))
            .await
            .context("Feishu tenant_access_token request failed")?;
        let val: Value = resp
            .json()
            .with_context(|| format!("Feishu token response non-JSON (HTTP {})", resp.status))?;
        if !resp.is_success() || val.get("code").and_then(Value::as_i64).unwrap_or(-1) != 0 {
            let msg = val
                .get("msg")
                .and_then(Value::as_str)
                .unwrap_or("token request rejected");
            return Err(anyhow!(
                "Feishu auth failed (HTTP {}): {}",
                resp.status,
                msg
            ));
        }
        let tok = val
            .get("tenant_access_token")
            .and_then(Value::as_str)
            .ok_or_else(|| anyhow!("Feishu response missing tenant_access_token"))?
            .to_string();
        let expire_secs = val.get("expire").and_then(Value::as_u64).unwrap_or(7200);
        let expires_at = Instant::now() + Duration::from_secs(expire_secs.max(300));
        *self.token_cache.lock().await = Some((tok.clone(), expires_at));
        Ok(tok)
    }

    async fn negotiate_ws_endpoint(&self) -> Result<(String, i32, u64)> {
        let url = format!("{}/callback/ws/endpoint", self.api_root());
        let resp = self
            .transport
            .http(
                HttpReq::post_json(
                    url,
                    &json!({
                        "AppID": self.cfg.feishu_app_id.trim(),
                        "AppSecret": self.cfg.feishu_app_secret.trim(),
                    }),
                )
                .with_header("locale", "zh"),
            )
            .await
            .context("Feishu WS endpoint negotiation failed")?;
        let val: Value = resp
            .json()
            .with_context(|| format!("Feishu WS endpoint non-JSON (HTTP {})", resp.status))?;
        if !resp.is_success() || val.get("code").and_then(Value::as_i64).unwrap_or(-1) != 0 {
            let msg = val
                .get("msg")
                .and_then(Value::as_str)
                .unwrap_or("ws endpoint negotiation error");
            return Err(anyhow!("Feishu WS endpoint error: {}", msg));
        }
        let ws_url = val
            .pointer("/data/URL")
            .and_then(Value::as_str)
            .ok_or_else(|| anyhow!("Feishu WS endpoint missing data.URL"))?
            .to_string();
        let ping_secs = val
            .pointer("/data/ClientConfig/PingInterval")
            .and_then(Value::as_u64)
            .unwrap_or(120)
            .clamp(10, 600);
        let service_id = url::Url::parse(&ws_url)
            .ok()
            .and_then(|u| {
                u.query_pairs()
                    .find(|(k, _)| k == "service_id")
                    .and_then(|(_, v)| v.parse::<i32>().ok())
            })
            .unwrap_or(0);
        Ok((ws_url, service_id, ping_secs))
    }

    async fn send_im_message(&self, chat_id: &str, msg_type: &str, content: Value) -> Result<()> {
        let tok = self.get_tenant_access_token().await?;
        let url = format!(
            "{}/open-apis/im/v1/messages?receive_id_type=chat_id",
            self.api_root()
        );
        let content_str = serde_json::to_string(&content)?;
        let resp = self
            .transport
            .http(
                HttpReq::post_json(
                    url,
                    &json!({
                        "receive_id": chat_id,
                        "msg_type": msg_type,
                        "content": content_str,
                        "uuid": uuid::Uuid::new_v4().to_string(),
                    }),
                )
                .with_bearer(&tok),
            )
            .await
            .context("Feishu send message failed")?;
        let val: Value = resp
            .json()
            .with_context(|| format!("Feishu send message non-JSON (HTTP {})", resp.status))?;
        if !resp.is_success() || val.get("code").and_then(Value::as_i64).unwrap_or(-1) != 0 {
            let msg = val
                .get("msg")
                .and_then(Value::as_str)
                .unwrap_or("send message rejected");
            return Err(anyhow!(
                "Feishu send message failed (HTTP {}): {}",
                resp.status,
                msg
            ));
        }
        Ok(())
    }

    async fn upload_image(&self, photo: &OutboundPhoto) -> Result<String> {
        let tok = self.get_tenant_access_token().await?;
        let url = format!("{}/open-apis/im/v1/images", self.api_root());
        let (ct, body) = build_multipart_image_body(
            &[("image_type", "message")],
            "image",
            &photo.filename,
            &photo.mime,
            &photo.bytes,
        );
        let resp = self
            .transport
            .http(HttpReq::post_raw(url, ct, body).with_bearer(&tok))
            .await
            .context("Feishu image upload failed")?;
        let val: Value = resp
            .json()
            .with_context(|| format!("Feishu image upload non-JSON (HTTP {})", resp.status))?;
        if !resp.is_success() || val.get("code").and_then(Value::as_i64).unwrap_or(-1) != 0 {
            let msg = val
                .get("msg")
                .and_then(Value::as_str)
                .unwrap_or("image upload failed");
            return Err(anyhow!("Feishu image upload failed: {}", msg));
        }
        val.pointer("/data/image_key")
            .and_then(Value::as_str)
            .map(str::to_string)
            .ok_or_else(|| anyhow!("Feishu image upload missing data.image_key"))
    }
}

#[async_trait]
impl ChannelAdapter for FeishuAdapter {
    fn kind(&self) -> ChannelKind {
        ChannelKind::Feishu
    }

    async fn test_connection(&self) -> ChannelTestReport {
        if self.cfg.feishu_app_id.trim().is_empty() || self.cfg.feishu_app_secret.trim().is_empty()
        {
            return ChannelTestReport {
                ok: false,
                channel_id: self.cfg.id.clone(),
                kind: ChannelKind::Feishu,
                summary: "飞书 App ID / App Secret 未配置".to_string(),
                error: Some("feishu_app_id or feishu_app_secret is empty".to_string()),
            };
        }
        match self.get_tenant_access_token().await {
            Ok(_) => ChannelTestReport {
                ok: true,
                channel_id: self.cfg.id.clone(),
                kind: ChannelKind::Feishu,
                summary: format!(
                    "飞书凭证校验通过（AppID: {}，已获取 tenant_access_token）",
                    self.cfg.feishu_app_id.trim()
                ),
                error: None,
            },
            Err(err) => ChannelTestReport {
                ok: false,
                channel_id: self.cfg.id.clone(),
                kind: ChannelKind::Feishu,
                summary: format!("飞书鉴权失败: {}", err),
                error: Some(err.to_string()),
            },
        }
    }

    async fn send_text(&self, chat_id: &str, text: &str) -> Result<()> {
        for chunk in split_text_chunks(text, 4000) {
            let card = json!({
                "config": { "wide_screen_mode": true },
                "elements": [
                    { "tag": "markdown", "content": chunk }
                ]
            });
            self.send_im_message(chat_id, "interactive", card).await?;
        }
        Ok(())
    }

    async fn send_photo(&self, chat_id: &str, photo: OutboundPhoto) -> Result<()> {
        let image_key = self.upload_image(&photo).await?;
        self.send_im_message(chat_id, "image", json!({ "image_key": image_key }))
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
        let mut md_lines = vec![
            format!("**请求 ID**：`{}`", prompt.request_id),
            format!("**步骤**：Step {}", prompt.step),
            format!("**原因**：{}", prompt.reason),
        ];
        if let Some(ref risk) = prompt.risk {
            md_lines.push(format!("**风险等级**：{}", risk));
        }
        if !prompt.options.is_empty() {
            md_lines.push(format!("**可选项**：{}", prompt.options.join(" | ")));
        }
        md_lines.push(format!(
            "也可直接回复 `/approve {}` 或 `/reject {}`",
            prompt.request_id, prompt.request_id
        ));

        let mut actions = vec![
            json!({
                "tag": "button",
                "text": { "tag": "plain_text", "content": "✅ 批准" },
                "type": "primary",
                "value": { "mh_action": "approve", "request_id": prompt.request_id }
            }),
            json!({
                "tag": "button",
                "text": { "tag": "plain_text", "content": "❌ 拒绝" },
                "type": "danger",
                "value": { "mh_action": "reject", "request_id": prompt.request_id }
            }),
        ];
        if prompt.scope_key.is_some() {
            actions.push(json!({
                "tag": "button",
                "text": { "tag": "plain_text", "content": "🔓 本会话放行" },
                "type": "default",
                "value": { "mh_action": "approve_session", "request_id": prompt.request_id }
            }));
        }

        let card = json!({
            "config": { "wide_screen_mode": true },
            "header": {
                "template": "orange",
                "title": {
                    "tag": "plain_text",
                    "content": format!("🔐 MinHarness 审批请求 [{}]", prompt.kind)
                }
            },
            "elements": [
                { "tag": "markdown", "content": md_lines.join("\n") },
                { "tag": "action", "actions": actions }
            ]
        });
        self.send_im_message(chat_id, "interactive", card).await
    }

    async fn run_inbound_loop(&self, state: Arc<WebState>, cancel: CancellationToken) {
        let mut backoff_secs = 1u64;
        let dedup = Arc::new(Mutex::new(BoundedDedup::default()));

        loop {
            if cancel.is_cancelled() {
                break;
            }
            let conn_res = tokio::select! {
                _ = cancel.cancelled() => break,
                res = self.run_single_ws_session(state.clone(), cancel.clone(), dedup.clone()) => res,
            };
            match conn_res {
                Ok(()) => break,
                Err(err) => {
                    tracing::warn!(channel_id = %self.cfg.id, error = %err, "Feishu WS loop disconnected");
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

impl FeishuAdapter {
    async fn run_single_ws_session(
        &self,
        state: Arc<WebState>,
        cancel: CancellationToken,
        dedup: Arc<Mutex<BoundedDedup>>,
    ) -> Result<()> {
        let (ws_url, service_id, initial_ping_secs) = self.negotiate_ws_endpoint().await?;
        let ws = self.transport.connect_ws(&ws_url).await?;
        let (mut write, mut read) = ws.split();
        state.channels.set_runtime_running(&self.cfg.id).await;

        let mut ping_secs = initial_ping_secs;
        let mut ping_interval = tokio::time::interval(Duration::from_secs(ping_secs));
        ping_interval.tick().await;
        let mut assembler = ChunkAssembler::default();

        loop {
            tokio::select! {
                _ = cancel.cancelled() => {
                    let _ = write.close().await;
                    return Ok(());
                }
                _ = ping_interval.tick() => {
                    let ping_frame = Pbbp2Frame {
                        seq_id: 0,
                        log_id: 0,
                        service: service_id,
                        method: 0,
                        headers: vec![Pbbp2Header {
                            key: "type".to_string(),
                            value: "ping".to_string(),
                        }],
                        ..Default::default()
                    };
                    write
                        .send(WsMessage::Binary(encode_pbbp2_frame(&ping_frame)))
                        .await
                        .context("Feishu WS ping send failed")?;
                }
                maybe_msg = read.next() => {
                    let msg = match maybe_msg {
                        Some(Ok(m)) => m,
                        Some(Err(e)) => return Err(anyhow!("Feishu WS read error: {}", e)),
                        None => return Err(anyhow!("Feishu WS stream closed")),
                    };
                    match msg {
                        WsMessage::Binary(bytes) => {
                            let started = Instant::now();
                            let frame = decode_pbbp2_frame(&bytes)?;
                            if frame.method == 0 {
                                if frame.header("type") == Some("ping") {
                                    let pong = Pbbp2Frame {
                                        seq_id: frame.seq_id,
                                        log_id: frame.log_id,
                                        service: frame.service,
                                        method: 0,
                                        headers: vec![Pbbp2Header {
                                            key: "type".to_string(),
                                            value: "pong".to_string(),
                                        }],
                                        log_id_new: frame.log_id_new.clone(),
                                        ..Default::default()
                                    };
                                    let _ = write
                                        .send(WsMessage::Binary(encode_pbbp2_frame(&pong)))
                                        .await;
                                } else if frame.header("type") == Some("pong")
                                    && !frame.payload.is_empty()
                                {
                                    if let Ok(v) = serde_json::from_slice::<Value>(&frame.payload) {
                                        if let Some(p) = v.get("PingInterval").and_then(Value::as_u64) {
                                            let clamped = p.clamp(10, 600);
                                            if clamped != ping_secs {
                                                ping_secs = clamped;
                                                ping_interval = tokio::time::interval(Duration::from_secs(ping_secs));
                                                ping_interval.tick().await;
                                            }
                                        }
                                    }
                                }
                                continue;
                            }

                            if frame.method == 1 {
                                let msg_id = frame.header("message_id").unwrap_or("").to_string();
                                let sum = frame
                                    .header("sum")
                                    .and_then(|s| s.parse::<usize>().ok())
                                    .unwrap_or(1);
                                let seq = frame
                                    .header("seq")
                                    .and_then(|s| s.parse::<usize>().ok())
                                    .unwrap_or(0);
                                let msg_type = frame.header("type").unwrap_or("event").to_string();

                                // Always ACK immediately (< 3s Feishu SLA)
                                let mut ack_headers = frame.headers.clone();
                                ack_headers.push(Pbbp2Header {
                                    key: "biz_rt".to_string(),
                                    value: started.elapsed().as_millis().to_string(),
                                });
                                let ack = Pbbp2Frame {
                                    seq_id: frame.seq_id,
                                    log_id: frame.log_id,
                                    service: frame.service,
                                    method: 1,
                                    headers: ack_headers,
                                    payload_encoding: String::new(),
                                    payload_type: String::new(),
                                    payload: br#"{"code":200}"#.to_vec(),
                                    log_id_new: frame.log_id_new.clone(),
                                };
                                write
                                    .send(WsMessage::Binary(encode_pbbp2_frame(&ack)))
                                    .await
                                    .context("Feishu WS ack send failed")?;

                                if let Some(full_payload) = assembler.feed(&msg_id, sum, seq, frame.payload) {
                                    let st = state.clone();
                                    let cfg = self.cfg.clone();
                                    let tr = self.transport.clone();
                                    let dedup_ref = dedup.clone();
                                    tokio::spawn(async move {
                                        let adapter = FeishuAdapter::new(cfg, tr);
                                        adapter
                                            .dispatch_ws_payload(&st, &dedup_ref, &msg_type, &full_payload)
                                            .await;
                                    });
                                }
                            }
                        }
                        WsMessage::Ping(p) => {
                            let _ = write.send(WsMessage::Pong(p)).await;
                        }
                        WsMessage::Close(_) => {
                            return Err(anyhow!("Feishu WS closed by server"));
                        }
                        _ => {}
                    }
                }
            }
        }
    }

    async fn dispatch_ws_payload(
        &self,
        state: &Arc<WebState>,
        dedup: &Mutex<BoundedDedup>,
        msg_type: &str,
        payload: &[u8],
    ) {
        let Ok(val) = serde_json::from_slice::<Value>(payload) else {
            return;
        };
        if msg_type == "card" {
            if let Some(cb) = parse_feishu_card_callback(&self.cfg.id, &val) {
                let dedup_key = val
                    .pointer("/header/event_id")
                    .or_else(|| val.get("token"))
                    .and_then(Value::as_str)
                    .unwrap_or("");
                if !dedup_key.is_empty() && !dedup.lock().await.check_and_insert(dedup_key) {
                    return;
                }
                let chat_id = cb.chat_id.clone();
                let res = route_inbound_callback(state, cb).await;
                if res.authorized {
                    if let Some(reply) = res.reply_text {
                        let _ = self.send_text(&chat_id, &reply).await;
                        state.channels.mark_outbound(&self.cfg.id).await;
                    }
                }
            }
            return;
        }

        if let Some((dedup_id, inbound)) = parse_feishu_event_message(&self.cfg.id, &val) {
            if !dedup.lock().await.check_and_insert(&dedup_id) {
                return;
            }
            let chat_id = inbound.chat_id.clone();
            let res = route_inbound_message(state, inbound).await;
            if res.authorized {
                if let Some(reply) = res.reply_text {
                    let _ = self.send_text(&chat_id, &reply).await;
                    state.channels.mark_outbound(&self.cfg.id).await;
                }
            }
        }
    }
}

pub fn parse_feishu_event_message(
    channel_id: &str,
    val: &Value,
) -> Option<(String, InboundMessage)> {
    let event_type = val
        .pointer("/header/event_type")
        .and_then(Value::as_str)
        .unwrap_or("");
    if event_type != "im.message.receive_v1" {
        return None;
    }
    if val
        .pointer("/event/sender/sender_type")
        .and_then(Value::as_str)
        == Some("app")
    {
        return None;
    }
    let chat_id = val
        .pointer("/event/message/chat_id")
        .and_then(Value::as_str)?
        .trim()
        .to_string();
    let user_id = val
        .pointer("/event/sender/sender_id/open_id")
        .or_else(|| val.pointer("/event/sender/sender_id/user_id"))
        .or_else(|| val.pointer("/event/sender/sender_id/union_id"))
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_string();
    let message_id = val
        .pointer("/event/message/message_id")
        .and_then(Value::as_str)
        .map(str::to_string);
    let event_id = val
        .pointer("/header/event_id")
        .and_then(Value::as_str)
        .unwrap_or("");
    let dedup_id = message_id
        .clone()
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| event_id.to_string());

    let msg_type = val
        .pointer("/event/message/message_type")
        .and_then(Value::as_str)
        .unwrap_or("");
    if msg_type != "text" {
        return None;
    }
    let content_raw = val
        .pointer("/event/message/content")
        .and_then(Value::as_str)
        .unwrap_or("");
    let content_json: Value = serde_json::from_str(content_raw).ok()?;
    let raw_text = content_json
        .get("text")
        .and_then(Value::as_str)
        .unwrap_or("");
    let text = strip_feishu_mentions(raw_text);
    if text.is_empty() {
        return None;
    }

    Some((
        dedup_id,
        InboundMessage {
            channel_id: channel_id.to_string(),
            chat_id,
            user_id,
            text,
            message_id,
        },
    ))
}

pub fn parse_feishu_card_callback(channel_id: &str, val: &Value) -> Option<InboundCallback> {
    let action_val = val
        .pointer("/event/action/value")
        .or_else(|| val.pointer("/action/value"))?;
    let act = action_val
        .get("mh_action")
        .and_then(Value::as_str)
        .unwrap_or("");
    let request_id = action_val
        .get("request_id")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())?
        .to_string();
    let (approved, allow_session_scope) = match act {
        "approve" => (true, false),
        "approve_session" => (true, true),
        "reject" => (false, false),
        _ => return None,
    };

    let chat_id = val
        .pointer("/event/context/open_chat_id")
        .or_else(|| val.get("open_chat_id"))
        .and_then(Value::as_str)?
        .trim()
        .to_string();
    let user_id = val
        .pointer("/event/operator/open_id")
        .or_else(|| val.pointer("/event/operator/user_id"))
        .or_else(|| val.get("open_id"))
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_string();

    Some(InboundCallback {
        channel_id: channel_id.to_string(),
        chat_id,
        user_id,
        callback_id: val.get("token").and_then(Value::as_str).map(str::to_string),
        request_id,
        approved,
        allow_session_scope,
        note: None,
    })
}

pub fn strip_feishu_mentions(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut rest = raw;
    while let Some(idx) = rest.find("@_user_") {
        out.push_str(&rest[..idx]);
        let after = &rest[idx + 7..];
        let digits = after.bytes().take_while(|b| b.is_ascii_digit()).count();
        if digits > 0 {
            rest = after[digits..].trim_start_matches(' ');
        } else {
            out.push_str("@_user_");
            rest = after;
        }
    }
    out.push_str(rest);
    out.trim().to_string()
}
