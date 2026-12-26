pub mod crypto;
pub mod feishu;
mod inbox;
pub mod matrix;
pub mod router;
pub mod telegram;
pub mod webhook;
pub mod ws_client;

#[cfg(test)]
mod tests;

use crate::web::WebState;
use anyhow::{anyhow, Context, Result};
use async_trait::async_trait;
use chrono::Utc;
use mh_core::events::HarnessEvent;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use tokio::sync::{broadcast, Mutex, RwLock};
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ChannelKind {
    Telegram,
    Feishu,
    Matrix,
    Webhook,
}

impl ChannelKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Telegram => "telegram",
            Self::Feishu => "feishu",
            Self::Matrix => "matrix",
            Self::Webhook => "webhook",
        }
    }
}

fn default_true() -> bool {
    true
}

fn default_policy_mode() -> String {
    "safe_gui".to_string()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ChannelConfig {
    pub id: String,
    pub kind: ChannelKind,
    #[serde(default)]
    pub name: String,
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default)]
    pub allowed_chat_ids: Vec<String>,
    #[serde(default)]
    pub allowed_user_ids: Vec<String>,
    #[serde(default)]
    pub default_profile: String,
    #[serde(default = "default_policy_mode")]
    pub default_policy_mode: String,
    #[serde(default)]
    pub virtual_display: bool,
    #[serde(default = "default_true")]
    pub send_screenshots: bool,
    #[serde(default = "default_true")]
    pub proactive_reports: bool,
    #[serde(default)]
    pub report_chat_ids: Vec<String>,

    // Telegram
    #[serde(default)]
    pub telegram_bot_token: String,
    #[serde(default)]
    pub telegram_api_base: String,

    // Feishu / Lark
    #[serde(default)]
    pub feishu_app_id: String,
    #[serde(default)]
    pub feishu_app_secret: String,
    #[serde(default)]
    pub feishu_api_base: String,

    // Matrix
    #[serde(default)]
    pub matrix_homeserver_url: String,
    #[serde(default)]
    pub matrix_access_token: String,
    #[serde(default)]
    pub matrix_user_id: String,

    // Webhook
    #[serde(default)]
    pub webhook_inbound_bearer_token: String,
    #[serde(default)]
    pub webhook_hmac_secret: String,
    #[serde(default)]
    pub webhook_outbound_url: String,
    #[serde(default)]
    pub webhook_outbound_bearer_token: String,
    #[serde(default)]
    pub webhook_allow_private_outbound: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct ChannelConfigView {
    pub id: String,
    pub kind: ChannelKind,
    pub name: String,
    pub enabled: bool,
    pub allowed_chat_ids: Vec<String>,
    pub allowed_user_ids: Vec<String>,
    pub default_profile: String,
    pub default_policy_mode: String,
    pub virtual_display: bool,
    pub send_screenshots: bool,
    pub proactive_reports: bool,
    pub report_chat_ids: Vec<String>,

    pub has_telegram_bot_token: bool,
    pub telegram_bot_token_preview: String,
    pub telegram_api_base: String,

    pub feishu_app_id: String,
    pub has_feishu_app_secret: bool,
    pub feishu_app_secret_preview: String,
    pub feishu_api_base: String,

    pub matrix_homeserver_url: String,
    pub has_matrix_access_token: bool,
    pub matrix_access_token_preview: String,
    pub matrix_user_id: String,

    pub has_webhook_inbound_bearer_token: bool,
    pub webhook_inbound_bearer_token_preview: String,
    pub has_webhook_hmac_secret: bool,
    pub webhook_hmac_secret_preview: String,
    pub webhook_outbound_url: String,
    pub has_webhook_outbound_bearer_token: bool,
    pub webhook_outbound_bearer_token_preview: String,
    pub webhook_allow_private_outbound: bool,
}

#[derive(Debug, Clone, Serialize, Default)]
pub struct ChannelRuntimeState {
    pub status: String,
    pub last_error: Option<String>,
    pub last_uncertain_inbound_id: Option<String>,
    pub last_inbound_at: Option<String>,
    pub last_outbound_at: Option<String>,
    pub inbound_count: u64,
    pub outbound_count: u64,
    pub active_bindings: usize,
}

#[derive(Debug, Clone, Serialize)]
pub struct ChannelStatusView {
    #[serde(flatten)]
    pub config: ChannelConfigView,
    pub runtime: ChannelRuntimeState,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ChannelBinding {
    pub channel_id: String,
    pub chat_id: String,
    pub session_id: String,
    pub updated_at: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct ChannelTestReport {
    pub ok: bool,
    pub channel_id: String,
    pub kind: ChannelKind,
    pub summary: String,
    pub error: Option<String>,
}

#[derive(Debug, Clone)]
pub struct OutboundPhoto {
    pub bytes: Vec<u8>,
    pub filename: String,
    pub mime: String,
    pub caption: Option<String>,
}

#[derive(Debug, Clone)]
pub struct ApprovalPrompt {
    pub request_id: String,
    pub step: u32,
    pub kind: String,
    pub reason: String,
    pub risk: Option<String>,
    pub options: Vec<String>,
    pub scope_key: Option<String>,
}

#[async_trait]
pub trait ChannelAdapter: Send + Sync {
    fn kind(&self) -> ChannelKind;
    async fn test_connection(&self) -> ChannelTestReport;
    async fn send_text(&self, chat_id: &str, text: &str) -> Result<()>;
    async fn send_photo(&self, chat_id: &str, photo: OutboundPhoto) -> Result<()>;
    async fn send_approval(&self, chat_id: &str, prompt: &ApprovalPrompt) -> Result<()>;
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
        let sid_line = session_id
            .map(|s| format!("\n• 会话：`{}`", short_id(s)))
            .unwrap_or_default();
        let text = format!(
            "📣 主动调度/前哨汇报 [{}]\n• 任务：{} (`{}`)\n• 触发：{}\n• 状态：{}{} \n• 摘要：{}",
            status, job_name, job_id, trigger_source, status, sid_line, summary
        );
        self.send_text(chat_id, &text).await
    }
    async fn run_inbound_loop(&self, state: Arc<WebState>, cancel: CancellationToken);
}

pub fn build_adapter(
    cfg: ChannelConfig,
    transport: Arc<dyn ws_client::ChannelTransport>,
) -> Arc<dyn ChannelAdapter> {
    match cfg.kind {
        ChannelKind::Telegram => Arc::new(telegram::TelegramAdapter::new(cfg, transport)),
        ChannelKind::Feishu => Arc::new(feishu::FeishuAdapter::new(cfg, transport)),
        ChannelKind::Matrix => Arc::new(matrix::MatrixAdapter::new(cfg, transport)),
        ChannelKind::Webhook => Arc::new(webhook::WebhookAdapter::new(cfg, transport)),
    }
}

pub fn short_id(id: &str) -> &str {
    if id.len() > 8 {
        &id[..8]
    } else {
        id
    }
}

fn mask_secret(secret: &str) -> (bool, String) {
    let t = secret.trim();
    if t.is_empty() {
        return (false, String::new());
    }
    let chars: Vec<char> = t.chars().collect();
    if chars.len() <= 6 {
        return (true, "***".to_string());
    }
    let prefix: String = chars[..3].iter().collect();
    let suffix: String = chars[chars.len() - 3..].iter().collect();
    (true, format!("{}***{}", prefix, suffix))
}

pub fn to_channel_view(c: &ChannelConfig) -> ChannelConfigView {
    let (has_tg, prev_tg) = mask_secret(&c.telegram_bot_token);
    let (has_fs, prev_fs) = mask_secret(&c.feishu_app_secret);
    let (has_mx, prev_mx) = mask_secret(&c.matrix_access_token);
    let (has_wb_in, prev_wb_in) = mask_secret(&c.webhook_inbound_bearer_token);
    let (has_wb_hmac, prev_wb_hmac) = mask_secret(&c.webhook_hmac_secret);
    let (has_wb_out, prev_wb_out) = mask_secret(&c.webhook_outbound_bearer_token);
    ChannelConfigView {
        id: c.id.clone(),
        kind: c.kind,
        name: c.name.clone(),
        enabled: c.enabled,
        allowed_chat_ids: c.allowed_chat_ids.clone(),
        allowed_user_ids: c.allowed_user_ids.clone(),
        default_profile: c.default_profile.clone(),
        default_policy_mode: c.default_policy_mode.clone(),
        virtual_display: c.virtual_display,
        send_screenshots: c.send_screenshots,
        proactive_reports: c.proactive_reports,
        report_chat_ids: c.report_chat_ids.clone(),
        has_telegram_bot_token: has_tg,
        telegram_bot_token_preview: prev_tg,
        telegram_api_base: c.telegram_api_base.clone(),
        feishu_app_id: c.feishu_app_id.clone(),
        has_feishu_app_secret: has_fs,
        feishu_app_secret_preview: prev_fs,
        feishu_api_base: c.feishu_api_base.clone(),
        matrix_homeserver_url: c.matrix_homeserver_url.clone(),
        has_matrix_access_token: has_mx,
        matrix_access_token_preview: prev_mx,
        matrix_user_id: c.matrix_user_id.clone(),
        has_webhook_inbound_bearer_token: has_wb_in,
        webhook_inbound_bearer_token_preview: prev_wb_in,
        has_webhook_hmac_secret: has_wb_hmac,
        webhook_hmac_secret_preview: prev_wb_hmac,
        webhook_outbound_url: c.webhook_outbound_url.clone(),
        has_webhook_outbound_bearer_token: has_wb_out,
        webhook_outbound_bearer_token_preview: prev_wb_out,
        webhook_allow_private_outbound: c.webhook_allow_private_outbound,
    }
}

fn clean_id_list(list: Vec<String>, field_name: &str) -> Result<Vec<String>> {
    let mut out = Vec::new();
    for raw in list {
        let t = raw.trim();
        if t.is_empty() {
            continue;
        }
        if t == "*" {
            return Err(anyhow!(
                "wildcard '*' is forbidden in {} (explicit allowlist IDs required)",
                field_name
            ));
        }
        if !out.iter().any(|x| x == t) {
            out.push(t.to_string());
        }
    }
    Ok(out)
}

fn binding_key(channel_id: &str, chat_id: &str) -> String {
    format!("{}\n{}", channel_id.trim(), chat_id.trim())
}

struct ChannelStore {
    dir: PathBuf,
    lock: Mutex<()>,
    inbox: inbox::Inbox,
}

impl ChannelStore {
    fn new(dir: PathBuf) -> Self {
        Self {
            inbox: inbox::Inbox::new(dir.clone()),
            dir,
            lock: Mutex::new(()),
        }
    }

    async fn read_json_vec<T: serde::de::DeserializeOwned>(&self, name: &str) -> Result<Vec<T>> {
        let path = self.dir.join(name);
        if !path.exists() {
            return Ok(Vec::new());
        }
        let bytes = tokio::fs::read(&path)
            .await
            .with_context(|| format!("failed to read {}", path.display()))?;
        if bytes.is_empty() {
            return Ok(Vec::new());
        }
        serde_json::from_slice(&bytes)
            .with_context(|| format!("failed to parse {}", path.display()))
    }

    async fn read_cursors_map(&self) -> Result<HashMap<String, String>> {
        let path = self.dir.join("cursors.json");
        match tokio::fs::read(&path).await {
            Ok(bytes) => serde_json::from_slice(&bytes).context("invalid legacy channel cursors"),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(HashMap::new()),
            Err(err) => Err(err.into()),
        }
    }

    async fn write_atomic_json<T: Serialize + ?Sized>(&self, name: &str, val: &T) -> Result<()> {
        tokio::fs::create_dir_all(&self.dir).await?;
        let path = self.dir.join(name);
        let tmp = self.dir.join(format!("{}.tmp", name));
        let data = serde_json::to_vec_pretty(val)?;
        tokio::fs::write(&tmp, data).await?;
        tokio::fs::rename(&tmp, &path).await?;
        Ok(())
    }

    async fn list_channels(&self) -> Result<Vec<ChannelConfig>> {
        let _g = self.lock.lock().await;
        self.read_json_vec("channels.json").await
    }

    async fn get_channel(&self, id: &str) -> Result<Option<ChannelConfig>> {
        let list = self.list_channels().await?;
        Ok(list.into_iter().find(|c| c.id == id.trim()))
    }

    async fn upsert_channel(&self, mut cfg: ChannelConfig) -> Result<ChannelConfig> {
        cfg.id = cfg.id.trim().to_string();
        if cfg.id.len() < 2
            || cfg.id.len() > 48
            || !cfg
                .id
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'))
        {
            return Err(anyhow!(
                "invalid channel id '{}' (2..48 chars, [a-zA-Z0-9_-])",
                cfg.id
            ));
        }
        cfg.name = if cfg.name.trim().is_empty() {
            cfg.id.clone()
        } else {
            cfg.name.trim().to_string()
        };
        cfg.allowed_chat_ids = clean_id_list(cfg.allowed_chat_ids, "allowed_chat_ids")?;
        cfg.allowed_user_ids = clean_id_list(cfg.allowed_user_ids, "allowed_user_ids")?;
        cfg.report_chat_ids = clean_id_list(cfg.report_chat_ids, "report_chat_ids")?;
        cfg.default_profile = cfg.default_profile.trim().to_string();
        cfg.default_policy_mode = match cfg.default_policy_mode.trim().to_ascii_lowercase().as_str()
        {
            "observe_only" => "observe_only".to_string(),
            "full_auto" => "full_auto".to_string(),
            _ => "safe_gui".to_string(),
        };

        let _g = self.lock.lock().await;
        let mut all: Vec<ChannelConfig> = self.read_json_vec("channels.json").await?;
        if let Some(prev) = all.iter().find(|c| c.id == cfg.id) {
            if cfg.telegram_bot_token.trim().is_empty() && !prev.telegram_bot_token.is_empty() {
                cfg.telegram_bot_token = prev.telegram_bot_token.clone();
            }
            if cfg.feishu_app_secret.trim().is_empty() && !prev.feishu_app_secret.is_empty() {
                cfg.feishu_app_secret = prev.feishu_app_secret.clone();
            }
            if cfg.matrix_access_token.trim().is_empty() && !prev.matrix_access_token.is_empty() {
                cfg.matrix_access_token = prev.matrix_access_token.clone();
            }
            if cfg.webhook_inbound_bearer_token.trim().is_empty()
                && !prev.webhook_inbound_bearer_token.is_empty()
            {
                cfg.webhook_inbound_bearer_token = prev.webhook_inbound_bearer_token.clone();
            }
            if cfg.webhook_hmac_secret.trim().is_empty() && !prev.webhook_hmac_secret.is_empty() {
                cfg.webhook_hmac_secret = prev.webhook_hmac_secret.clone();
            }
            if cfg.webhook_outbound_bearer_token.trim().is_empty()
                && !prev.webhook_outbound_bearer_token.is_empty()
            {
                cfg.webhook_outbound_bearer_token = prev.webhook_outbound_bearer_token.clone();
            }
        }

        validate_channel_fields(&mut cfg)?;

        if let Some(slot) = all.iter_mut().find(|c| c.id == cfg.id) {
            *slot = cfg.clone();
        } else {
            all.push(cfg.clone());
        }
        self.write_atomic_json("channels.json", &all).await?;
        Ok(cfg)
    }

    async fn delete_channel(&self, id: &str) -> Result<bool> {
        let _g = self.lock.lock().await;
        let mut all: Vec<ChannelConfig> = self.read_json_vec("channels.json").await?;
        let before = all.len();
        all.retain(|c| c.id != id.trim());
        if all.len() != before {
            self.write_atomic_json("channels.json", &all).await?;
            let mut bindings: Vec<ChannelBinding> = self.read_json_vec("bindings.json").await?;
            bindings.retain(|b| b.channel_id != id.trim());
            self.write_atomic_json("bindings.json", &bindings).await?;
            let mut cursors = self.read_cursors_map().await?;
            cursors.remove(id.trim());
            self.write_atomic_json("cursors.json", &cursors).await?;
            Ok(true)
        } else {
            Ok(false)
        }
    }

    async fn list_bindings(&self) -> Result<Vec<ChannelBinding>> {
        let _g = self.lock.lock().await;
        self.read_json_vec("bindings.json").await
    }

    async fn set_binding(&self, channel_id: &str, chat_id: &str, session_id: &str) -> Result<()> {
        let _g = self.lock.lock().await;
        let mut all: Vec<ChannelBinding> = self.read_json_vec("bindings.json").await?;
        let now = Utc::now().to_rfc3339();
        if let Some(slot) = all
            .iter_mut()
            .find(|b| b.channel_id == channel_id && b.chat_id == chat_id)
        {
            slot.session_id = session_id.to_string();
            slot.updated_at = now;
        } else {
            all.push(ChannelBinding {
                channel_id: channel_id.to_string(),
                chat_id: chat_id.to_string(),
                session_id: session_id.to_string(),
                updated_at: now,
            });
        }
        self.write_atomic_json("bindings.json", &all).await
    }

    async fn clear_binding(&self, channel_id: &str, chat_id: &str) -> Result<bool> {
        let _g = self.lock.lock().await;
        let mut all: Vec<ChannelBinding> = self.read_json_vec("bindings.json").await?;
        let before = all.len();
        all.retain(|b| !(b.channel_id == channel_id && b.chat_id == chat_id));
        if all.len() != before {
            self.write_atomic_json("bindings.json", &all).await?;
            Ok(true)
        } else {
            Ok(false)
        }
    }

    async fn get_cursor(&self, channel_id: &str) -> Result<Option<String>> {
        let _g = self.lock.lock().await;
        let map = self.read_cursors_map().await?;
        Ok(map.get(channel_id).cloned())
    }
}

fn validate_http_base(raw: &str, default_val: &str, label: &str) -> Result<String> {
    let trimmed = raw.trim().trim_end_matches('/');
    if trimmed.is_empty() {
        return Ok(default_val.to_string());
    }
    if !(trimmed.starts_with("http://") || trimmed.starts_with("https://")) {
        return Err(anyhow!("{} must start with http:// or https://", label));
    }
    Ok(trimmed.to_string())
}

fn validate_channel_fields(cfg: &mut ChannelConfig) -> Result<()> {
    match cfg.kind {
        ChannelKind::Telegram => {
            cfg.telegram_bot_token = cfg.telegram_bot_token.trim().to_string();
            cfg.telegram_api_base = validate_http_base(
                &cfg.telegram_api_base,
                "https://api.telegram.org",
                "telegram_api_base",
            )?;
            if cfg.enabled && cfg.telegram_bot_token.is_empty() {
                return Err(anyhow!(
                    "telegram_bot_token is required when channel is enabled"
                ));
            }
        }
        ChannelKind::Feishu => {
            cfg.feishu_app_id = cfg.feishu_app_id.trim().to_string();
            cfg.feishu_app_secret = cfg.feishu_app_secret.trim().to_string();
            cfg.feishu_api_base = validate_http_base(
                &cfg.feishu_api_base,
                "https://open.feishu.cn",
                "feishu_api_base",
            )?;
            if cfg.enabled && (cfg.feishu_app_id.is_empty() || cfg.feishu_app_secret.is_empty()) {
                return Err(anyhow!(
                    "feishu_app_id and feishu_app_secret are required when channel is enabled"
                ));
            }
        }
        ChannelKind::Matrix => {
            cfg.matrix_homeserver_url = validate_http_base(
                &cfg.matrix_homeserver_url,
                "https://matrix.org",
                "matrix_homeserver_url",
            )?;
            cfg.matrix_access_token = cfg.matrix_access_token.trim().to_string();
            cfg.matrix_user_id = cfg.matrix_user_id.trim().to_string();
            if cfg.enabled && cfg.matrix_access_token.is_empty() {
                return Err(anyhow!(
                    "matrix_access_token is required when channel is enabled"
                ));
            }
        }
        ChannelKind::Webhook => {
            cfg.webhook_inbound_bearer_token = cfg.webhook_inbound_bearer_token.trim().to_string();
            cfg.webhook_hmac_secret = cfg.webhook_hmac_secret.trim().to_string();
            cfg.webhook_outbound_bearer_token =
                cfg.webhook_outbound_bearer_token.trim().to_string();
            cfg.webhook_outbound_url = cfg.webhook_outbound_url.trim().to_string();
            if !cfg.webhook_outbound_url.is_empty() {
                cfg.webhook_outbound_url = webhook::validate_webhook_outbound_url(
                    &cfg.webhook_outbound_url,
                    cfg.webhook_allow_private_outbound,
                )
                .map_err(|e| anyhow!(e))?;
            }
            if cfg.enabled
                && cfg.webhook_outbound_url.is_empty()
                && cfg.webhook_inbound_bearer_token.is_empty()
                && cfg.webhook_hmac_secret.is_empty()
            {
                return Err(anyhow!(
                    "webhook channel requires webhook_hmac_secret, webhook_inbound_bearer_token, or webhook_outbound_url"
                ));
            }
        }
    }
    Ok(())
}

#[derive(Clone)]
struct SessionRoute {
    channel_id: String,
    chat_id: String,
    latest_screenshot: Option<(u32, String)>,
    last_sent_screenshot_step: Option<u32>,
}

struct WorkerHandle {
    kind: ChannelKind,
    cancel: CancellationToken,
    join: JoinHandle<()>,
}

pub struct ChannelManager {
    store: ChannelStore,
    transport: RwLock<Arc<dyn ws_client::ChannelTransport>>,
    channels_cache: RwLock<HashMap<String, ChannelConfig>>,
    bindings_cache: RwLock<HashMap<String, String>>,
    runtime: RwLock<HashMap<String, ChannelRuntimeState>>,
    workers: Mutex<HashMap<String, WorkerHandle>>,
    worker_lifecycle: Mutex<()>,
    session_routes: RwLock<HashMap<String, SessionRoute>>,
    latest_screenshots: RwLock<HashMap<String, (u32, String)>>,
    root_cancel: RwLock<CancellationToken>,
    caches_loaded: AtomicBool,
    cache_load_lock: Mutex<()>,
    bridge_started: AtomicBool,
}

impl ChannelManager {
    pub fn new(dir: PathBuf) -> Self {
        Self {
            store: ChannelStore::new(dir),
            transport: RwLock::new(Arc::new(ws_client::ReqwestChannelTransport::new())),
            channels_cache: RwLock::new(HashMap::new()),
            bindings_cache: RwLock::new(HashMap::new()),
            runtime: RwLock::new(HashMap::new()),
            workers: Mutex::new(HashMap::new()),
            worker_lifecycle: Mutex::new(()),
            session_routes: RwLock::new(HashMap::new()),
            latest_screenshots: RwLock::new(HashMap::new()),
            root_cancel: RwLock::new(CancellationToken::new()),
            caches_loaded: AtomicBool::new(false),
            cache_load_lock: Mutex::new(()),
            bridge_started: AtomicBool::new(false),
        }
    }

    pub async fn current_transport(&self) -> Arc<dyn ws_client::ChannelTransport> {
        self.transport.read().await.clone()
    }

    #[cfg(test)]
    pub async fn set_transport(&self, transport: Arc<dyn ws_client::ChannelTransport>) {
        *self.transport.write().await = transport;
    }

    async fn ensure_caches_loaded(&self) {
        if self.caches_loaded.load(Ordering::Acquire) {
            return;
        }
        let _g = self.cache_load_lock.lock().await;
        if self.caches_loaded.load(Ordering::Acquire) {
            return;
        }
        if let Ok(list) = self.store.list_channels().await {
            let mut map = self.channels_cache.write().await;
            for c in list {
                map.insert(c.id.clone(), c);
            }
        }
        if let Ok(bindings) = self.store.list_bindings().await {
            let mut map = self.bindings_cache.write().await;
            for b in bindings {
                map.insert(binding_key(&b.channel_id, &b.chat_id), b.session_id);
            }
        }
        self.caches_loaded.store(true, Ordering::Release);
    }

    pub async fn start_all(self: &Arc<Self>, state: Arc<WebState>, cancel: CancellationToken) {
        let _lifecycle = self.worker_lifecycle.lock().await;
        *self.root_cancel.write().await = cancel.clone();
        self.ensure_caches_loaded().await;
        if !self.bridge_started.swap(true, Ordering::SeqCst) {
            let mgr = self.clone();
            let st = state.clone();
            let c_tok = cancel.clone();
            tokio::spawn(async move {
                mgr.run_event_bridge(st, c_tok).await;
            });
        }
        let channels: Vec<ChannelConfig> = self
            .channels_cache
            .read()
            .await
            .values()
            .filter(|c| c.enabled)
            .cloned()
            .collect();
        for ch in channels {
            let _ = self
                .start_worker_for(state.clone(), ch, cancel.clone())
                .await;
        }
    }

    async fn start_worker_for(
        &self,
        state: Arc<WebState>,
        cfg: ChannelConfig,
        parent_cancel: CancellationToken,
    ) -> Result<()> {
        self.stop_worker(&cfg.id).await;
        {
            let mut rt = self.runtime.write().await;
            let entry = rt.entry(cfg.id.clone()).or_default();
            entry.status = if cfg.kind == ChannelKind::Webhook {
                "running".to_string()
            } else {
                "starting".to_string()
            };
            entry.last_error = None;
        }
        let adapter = build_adapter(cfg.clone(), self.current_transport().await);
        let kind = adapter.kind();
        let kind_label = kind.as_str();
        let child_cancel = parent_cancel.child_token();
        let c_run = child_cancel.clone();
        let ch_id = cfg.id.clone();
        tracing::info!(channel_id = %ch_id, kind = kind_label, "starting remote channel worker");
        let join = tokio::spawn(async move {
            adapter.run_inbound_loop(state, c_run).await;
        });
        self.workers.lock().await.insert(
            ch_id,
            WorkerHandle {
                kind,
                cancel: child_cancel,
                join,
            },
        );
        Ok(())
    }

    async fn stop_worker(&self, id: &str) {
        let existing = self.workers.lock().await.remove(id);
        if let Some(mut h) = existing {
            h.cancel.cancel();
            let stopped =
                tokio::time::timeout(std::time::Duration::from_secs(2), &mut h.join).await;
            if stopped.is_err() && matches!(h.kind, ChannelKind::Telegram | ChannelKind::Matrix) {
                // A replacement poller must see the old dispatch finish or recover its receipt.
                h.join.abort();
                let _ = h.join.await;
            }
        }
        let mut rt = self.runtime.write().await;
        if let Some(entry) = rt.get_mut(id) {
            entry.status = "stopped".to_string();
        }
    }

    pub async fn upsert_channel(
        self: &Arc<Self>,
        state: Arc<WebState>,
        cfg: ChannelConfig,
    ) -> Result<ChannelConfigView> {
        let _lifecycle = self.worker_lifecycle.lock().await;
        self.ensure_caches_loaded().await;
        let saved = self.store.upsert_channel(cfg).await?;
        self.channels_cache
            .write()
            .await
            .insert(saved.id.clone(), saved.clone());
        if saved.enabled {
            let parent_cancel = self.root_cancel.read().await.clone();
            let _ = self
                .start_worker_for(state, saved.clone(), parent_cancel)
                .await;
        } else {
            self.stop_worker(&saved.id).await;
        }
        Ok(to_channel_view(&saved))
    }

    pub async fn delete_channel(&self, id: &str) -> Result<bool> {
        let _lifecycle = self.worker_lifecycle.lock().await;
        self.ensure_caches_loaded().await;
        self.stop_worker(id).await;
        let deleted = self.store.delete_channel(id).await?;
        self.channels_cache.write().await.remove(id);
        self.runtime.write().await.remove(id);
        let prefix = format!("{}\n", id.trim());
        self.bindings_cache
            .write()
            .await
            .retain(|k, _| !k.starts_with(&prefix));
        self.store.inbox.delete_channel(id.trim()).await?;
        Ok(deleted)
    }

    pub async fn start_channel(self: &Arc<Self>, state: Arc<WebState>, id: &str) -> Result<()> {
        let _lifecycle = self.worker_lifecycle.lock().await;
        self.ensure_caches_loaded().await;
        let mut cfg = self
            .get_channel_raw(id)
            .await
            .ok_or_else(|| anyhow!("channel '{}' not found", id))?;
        if !cfg.enabled {
            cfg.enabled = true;
            cfg = self.store.upsert_channel(cfg).await?;
            self.channels_cache
                .write()
                .await
                .insert(cfg.id.clone(), cfg.clone());
        }
        let parent_cancel = self.root_cancel.read().await.clone();
        self.start_worker_for(state, cfg, parent_cancel).await
    }

    pub async fn stop_channel(&self, id: &str) -> Result<()> {
        let _lifecycle = self.worker_lifecycle.lock().await;
        self.ensure_caches_loaded().await;
        let mut cfg = self
            .get_channel_raw(id)
            .await
            .ok_or_else(|| anyhow!("channel '{}' not found", id))?;
        if cfg.enabled {
            cfg.enabled = false;
            cfg = self.store.upsert_channel(cfg).await?;
            self.channels_cache
                .write()
                .await
                .insert(cfg.id.clone(), cfg);
        }
        self.stop_worker(id).await;
        Ok(())
    }

    pub async fn test_channel(&self, id: &str) -> Result<ChannelTestReport> {
        self.ensure_caches_loaded().await;
        let cfg = self
            .get_channel_raw(id)
            .await
            .ok_or_else(|| anyhow!("channel '{}' not found", id))?;
        let adapter = build_adapter(cfg, self.current_transport().await);
        Ok(adapter.test_connection().await)
    }

    pub async fn list_status(&self) -> Result<Vec<ChannelStatusView>> {
        self.ensure_caches_loaded().await;
        let mut channels: Vec<ChannelConfig> =
            self.channels_cache.read().await.values().cloned().collect();
        channels.sort_by(|a, b| a.id.cmp(&b.id));
        let rt_map = self.runtime.read().await;
        let bindings = self.bindings_cache.read().await;

        let mut out = Vec::with_capacity(channels.len());
        for c in channels {
            let prefix = format!("{}\n", c.id);
            let bind_cnt = bindings.keys().filter(|k| k.starts_with(&prefix)).count();
            let mut rt = rt_map.get(&c.id).cloned().unwrap_or_default();
            if rt.status.is_empty() {
                rt.status = "stopped".to_string();
            }
            rt.active_bindings = bind_cnt;
            out.push(ChannelStatusView {
                config: to_channel_view(&c),
                runtime: rt,
            });
        }
        Ok(out)
    }

    pub async fn counts(&self) -> (usize, usize) {
        self.ensure_caches_loaded().await;
        let total = self.channels_cache.read().await.len();
        let running = self
            .runtime
            .read()
            .await
            .values()
            .filter(|r| r.status == "running")
            .count();
        (total, running)
    }

    pub async fn get_channel_raw(&self, id: &str) -> Option<ChannelConfig> {
        self.ensure_caches_loaded().await;
        if let Some(c) = self.channels_cache.read().await.get(id.trim()).cloned() {
            return Some(c);
        }
        self.store.get_channel(id).await.ok().flatten()
    }

    pub async fn find_default_webhook_channel_id(&self) -> Option<String> {
        self.ensure_caches_loaded().await;
        let cache = self.channels_cache.read().await;
        if cache
            .get("webhook")
            .is_some_and(|c| c.kind == ChannelKind::Webhook)
        {
            return Some("webhook".to_string());
        }
        let mut enabled_hooks: Vec<&ChannelConfig> = cache
            .values()
            .filter(|c| c.kind == ChannelKind::Webhook && c.enabled)
            .collect();
        if enabled_hooks.len() == 1 {
            return Some(enabled_hooks.remove(0).id.clone());
        }
        let mut any_hooks: Vec<&ChannelConfig> = cache
            .values()
            .filter(|c| c.kind == ChannelKind::Webhook)
            .collect();
        if any_hooks.len() == 1 {
            return Some(any_hooks.remove(0).id.clone());
        }
        None
    }

    pub async fn get_binding(&self, channel_id: &str, chat_id: &str) -> Option<String> {
        self.ensure_caches_loaded().await;
        self.bindings_cache
            .read()
            .await
            .get(&binding_key(channel_id, chat_id))
            .cloned()
    }

    pub async fn set_binding(
        &self,
        channel_id: &str,
        chat_id: &str,
        session_id: &str,
    ) -> Result<()> {
        self.ensure_caches_loaded().await;
        self.store
            .set_binding(channel_id, chat_id, session_id)
            .await?;
        self.bindings_cache
            .write()
            .await
            .insert(binding_key(channel_id, chat_id), session_id.to_string());
        Ok(())
    }

    pub async fn list_bindings(&self) -> Result<Vec<ChannelBinding>> {
        self.store.list_bindings().await
    }

    pub async fn clear_binding(&self, channel_id: &str, chat_id: &str) -> Result<bool> {
        self.ensure_caches_loaded().await;
        self.bindings_cache
            .write()
            .await
            .remove(&binding_key(channel_id, chat_id));
        self.store.clear_binding(channel_id, chat_id).await
    }

    pub async fn set_runtime_running(&self, channel_id: &str) {
        let mut rt = self.runtime.write().await;
        let entry = rt.entry(channel_id.to_string()).or_default();
        entry.status = "running".to_string();
        entry.last_error = None;
    }

    pub async fn set_runtime_error(&self, channel_id: &str, err: String) {
        let mut rt = self.runtime.write().await;
        let entry = rt.entry(channel_id.to_string()).or_default();
        entry.status = "error".to_string();
        entry.last_error = Some(err);
    }

    pub async fn mark_inbound(&self, channel_id: &str) {
        let mut rt = self.runtime.write().await;
        let entry = rt.entry(channel_id.to_string()).or_default();
        entry.inbound_count += 1;
        entry.last_inbound_at = Some(Utc::now().to_rfc3339());
    }

    pub async fn mark_outbound(&self, channel_id: &str) {
        let mut rt = self.runtime.write().await;
        let entry = rt.entry(channel_id.to_string()).or_default();
        entry.outbound_count += 1;
        entry.last_outbound_at = Some(Utc::now().to_rfc3339());
    }

    pub async fn register_session_route(&self, session_id: &str, channel_id: &str, chat_id: &str) {
        let mut routes = self.session_routes.write().await;
        routes
            .entry(session_id.to_string())
            .and_modify(|r| {
                r.channel_id = channel_id.to_string();
                r.chat_id = chat_id.to_string();
            })
            .or_insert_with(|| SessionRoute {
                channel_id: channel_id.to_string(),
                chat_id: chat_id.to_string(),
                latest_screenshot: None,
                last_sent_screenshot_step: None,
            });
    }

    pub async fn unregister_session_route(&self, session_id: &str) {
        self.session_routes.write().await.remove(session_id);
    }

    async fn run_event_bridge(self: Arc<Self>, state: Arc<WebState>, cancel: CancellationToken) {
        let mut rx = state.events_tx.subscribe();
        loop {
            tokio::select! {
                _ = cancel.cancelled() => break,
                res = rx.recv() => {
                    match res {
                        Ok(ev) => {
                            self.handle_harness_event(&state, ev).await;
                        }
                        Err(broadcast::error::RecvError::Lagged(_)) => continue,
                        Err(broadcast::error::RecvError::Closed) => break,
                    }
                }
            }
        }
    }

    pub(crate) async fn handle_harness_event(
        &self,
        state: &Arc<WebState>,
        ev: mh_core::events::TimestampedEvent,
    ) {
        let sid = ev.session_id;
        match ev.event {
            HarnessEvent::StepObserved {
                step,
                screenshot_file: Some(file),
                ..
            } => {
                {
                    let mut snaps = self.latest_screenshots.write().await;
                    if snaps.len() >= 64 {
                        if let Some(k) = snaps.keys().next().cloned() {
                            snaps.remove(&k);
                        }
                    }
                    snaps.insert(sid.clone(), (step, file.clone()));
                }
                if let Some(route) = self.session_routes.write().await.get_mut(&sid) {
                    route.latest_screenshot = Some((step, file));
                }
            }
            HarnessEvent::ApprovalRequested {
                request_id,
                step,
                kind,
                action: _,
                reason,
                risk,
                options,
                scope_key,
            } => {
                let (channel_id, chat_id, screenshot_to_send) = {
                    let mut routes = self.session_routes.write().await;
                    let Some(route) = routes.get_mut(&sid) else {
                        return;
                    };
                    let snap = route
                        .latest_screenshot
                        .clone()
                        .filter(|(s, _)| route.last_sent_screenshot_step != Some(*s));
                    if let Some((s, _)) = snap {
                        route.last_sent_screenshot_step = Some(s);
                    }
                    (route.channel_id.clone(), route.chat_id.clone(), snap)
                };
                let Some(cfg) = self.get_channel_raw(&channel_id).await else {
                    return;
                };
                if !cfg.enabled {
                    return;
                }
                let adapter = build_adapter(cfg.clone(), self.current_transport().await);
                let prompt = ApprovalPrompt {
                    request_id,
                    step,
                    kind,
                    reason,
                    risk: risk.map(|r| format!("{:?}", r)),
                    options,
                    scope_key,
                };
                let st_clone = state.clone();
                let ch_clone = channel_id.clone();
                tokio::spawn(async move {
                    if cfg.send_screenshots {
                        if let Some((s, file)) = screenshot_to_send {
                            if let Ok((bytes, mime)) =
                                st_clone.store.read_screenshot(&sid, &file).await
                            {
                                if adapter
                                    .send_photo(
                                        &chat_id,
                                        OutboundPhoto {
                                            bytes,
                                            filename: file,
                                            mime: mime.to_string(),
                                            caption: Some(format!("📸 审批前画面 (Step {})", s)),
                                        },
                                    )
                                    .await
                                    .is_ok()
                                {
                                    st_clone.channels.mark_outbound(&ch_clone).await;
                                }
                            }
                        }
                    }
                    if adapter.send_approval(&chat_id, &prompt).await.is_ok() {
                        st_clone.channels.mark_outbound(&ch_clone).await;
                    }
                });
            }
            HarnessEvent::SessionFinished {
                status,
                summary,
                total_steps,
                total_prompt_tokens,
                total_cache_hit_tokens,
                total_completion_tokens,
                ..
            } => {
                let route_opt = self.session_routes.write().await.remove(&sid);
                let Some(route) = route_opt else {
                    return;
                };
                let Some(cfg) = self.get_channel_raw(&route.channel_id).await else {
                    return;
                };
                if !cfg.enabled {
                    return;
                }
                let screenshot_to_send = route
                    .latest_screenshot
                    .filter(|(s, _)| route.last_sent_screenshot_step != Some(*s));
                let text = format!(
                    "🏁 任务结束 [{:?}]\n• 会话：`{}` · 步数：{}\n• Token：prompt={} (cache={}), completion={}\n• 摘要：{}",
                    status,
                    short_id(&sid),
                    total_steps,
                    total_prompt_tokens,
                    total_cache_hit_tokens,
                    total_completion_tokens,
                    summary
                );
                let adapter = build_adapter(cfg.clone(), self.current_transport().await);
                let st_clone = state.clone();
                let ch_id = route.channel_id;
                let chat_id = route.chat_id;
                tokio::spawn(async move {
                    if adapter.send_text(&chat_id, &text).await.is_ok() {
                        st_clone.channels.mark_outbound(&ch_id).await;
                    }
                    if cfg.send_screenshots {
                        if let Some((s, file)) = screenshot_to_send {
                            if let Ok((bytes, mime)) =
                                st_clone.store.read_screenshot(&sid, &file).await
                            {
                                if adapter
                                    .send_photo(
                                        &chat_id,
                                        OutboundPhoto {
                                            bytes,
                                            filename: file,
                                            mime: mime.to_string(),
                                            caption: Some(format!("🖼️ 终态截屏 (Step {})", s)),
                                        },
                                    )
                                    .await
                                    .is_ok()
                                {
                                    st_clone.channels.mark_outbound(&ch_id).await;
                                }
                            }
                        }
                    }
                });
            }
            _ => {}
        }
    }

    async fn send_steer_outcome(
        &self,
        channel_id: &str,
        chat_id: &str,
        user_id: &str,
        session_id: &str,
        steer_id: &str,
        applied: bool,
    ) {
        let Some(cfg) = self.get_channel_raw(channel_id).await else {
            return;
        };
        if !cfg.enabled || router::authorize_inbound(&cfg, chat_id, user_id).is_err() {
            return;
        }
        let adapter = build_adapter(cfg, self.current_transport().await);
        let outcome = if applied {
            "已应用"
        } else {
            "未送达，模型未确认收到"
        };
        let reply = format!(
            "💬 插话 `{}`{}。会话 `{}`。",
            short_id(steer_id),
            outcome,
            short_id(session_id),
        );
        if adapter.send_text(chat_id, &reply).await.is_ok() {
            self.mark_outbound(channel_id).await;
        }
    }

    pub async fn dispatch_proactive_report(
        &self,
        state: &Arc<WebState>,
        job_id: &str,
        job_name: &str,
        trigger_source: &str,
        status: &str,
        summary: &str,
        session_id: Option<&str>,
    ) {
        self.ensure_caches_loaded().await;
        let targets: Vec<ChannelConfig> = self
            .channels_cache
            .read()
            .await
            .values()
            .filter(|c| c.enabled && c.proactive_reports)
            .cloned()
            .collect();
        if targets.is_empty() {
            return;
        }

        let mut latest_snap: Option<(u32, String)> = None;
        if let Some(sid) = session_id {
            latest_snap = self.latest_screenshots.read().await.get(sid).cloned();
            if latest_snap.is_none() {
                if let Ok(events) = state.store.load_events(sid).await {
                    for ev in events.into_iter().rev() {
                        if let HarnessEvent::StepObserved {
                            step,
                            screenshot_file: Some(f),
                            ..
                        } = ev.event
                        {
                            latest_snap = Some((step, f));
                            break;
                        }
                    }
                }
            }
        }

        for ch in targets {
            let chat_ids = if !ch.report_chat_ids.is_empty() {
                ch.report_chat_ids.clone()
            } else if !ch.allowed_chat_ids.is_empty() {
                ch.allowed_chat_ids.clone()
            } else if ch.kind == ChannelKind::Webhook && !ch.webhook_outbound_url.trim().is_empty()
            {
                vec!["proactive".to_string()]
            } else {
                continue;
            };

            let adapter = build_adapter(ch.clone(), self.current_transport().await);
            for chat_id in chat_ids {
                if adapter
                    .send_proactive_report(
                        &chat_id,
                        job_id,
                        job_name,
                        trigger_source,
                        status,
                        summary,
                        session_id,
                    )
                    .await
                    .is_ok()
                {
                    self.mark_outbound(&ch.id).await;
                }
                if ch.send_screenshots {
                    if let (Some(sid), Some((step, ref file))) = (session_id, &latest_snap) {
                        if let Ok((bytes, mime)) = state.store.read_screenshot(sid, file).await {
                            if adapter
                                .send_photo(
                                    &chat_id,
                                    OutboundPhoto {
                                        bytes,
                                        filename: file.clone(),
                                        mime: mime.to_string(),
                                        caption: Some(format!(
                                            "📸 定时/前哨任务「{}」画面 (Step {})",
                                            job_name, step
                                        )),
                                    },
                                )
                                .await
                                .is_ok()
                            {
                                self.mark_outbound(&ch.id).await;
                            }
                        }
                    }
                }
            }
        }
    }
}
