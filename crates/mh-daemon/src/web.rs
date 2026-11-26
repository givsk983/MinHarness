use crate::config::AppConfig;
use axum::{
    extract::{
        ws::{Message, WebSocket, WebSocketUpgrade},
        Path, Request, State,
    },
    http::{header, StatusCode},
    middleware::{self, Next},
    response::{
        sse::{Event, KeepAlive, Sse},
        Html, IntoResponse, Response,
    },
    routing::{delete, get, post},
    Json, Router,
};
use futures_util::{stream, SinkExt, Stream, StreamExt};
use mh_android::{DeviceBackend, KillSwitchHub};
use mh_core::{
    events::{HarnessEvent, TimestampedEvent},
    AgentRunner, ApprovalBroker, ApprovalOutcome, RunOptions, SaveSkillInput, SkillCultivator,
    SkillMeta, SkillStore, TrajectoryStore,
};
use mh_model::{
    build_provider, detect_local_codex_auth_path, fetch_provider_models, load_codex_auth_from_path,
    parse_codex_auth_json, ProviderKind, ProviderProfile,
};
use mh_policy::{PolicyConfig, PolicyEngine, PolicyMode};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::convert::Infallible;
use std::path::{Path as StdPath, PathBuf};
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::{broadcast, Mutex, RwLock};
use tokio_util::sync::CancellationToken;
use tracing::{error, info, warn};

const INDEX_HTML: &str = include_str!("../web/index.html");

struct ActiveTask {
    task: String,
    session_id: Arc<RwLock<Option<String>>>,
    cancel: CancellationToken,
}

pub struct WebState {
    pub cfg: RwLock<AppConfig>,
    pub config_path: PathBuf,
    pub auth_token: String,
    pub device: Arc<dyn DeviceBackend>,
    pub store: TrajectoryStore,
    pub skills: SkillStore,
    pub approvals: Arc<ApprovalBroker>,
    pub killswitch: Arc<KillSwitchHub>,
    pub events_tx: broadcast::Sender<TimestampedEvent>,
    pub daemon_pid: u32,
    pub daemon_binary: String,
    pub daemon_binary_size: u64,
    pub daemon_binary_mtime_ms: u64,
    last_session_id: RwLock<Option<String>>,
    active_task: Mutex<Option<ActiveTask>>,
}

fn capture_binary_identity() -> (u32, String, u64, u64) {
    let pid = std::process::id();
    let exe_path = std::env::current_exe().ok();
    let binary_str = exe_path
        .as_ref()
        .map(|p| p.display().to_string())
        .unwrap_or_default();
    let (size, mtime_ms) = exe_path
        .as_ref()
        .and_then(|p| std::fs::metadata(p).ok())
        .map(|m| {
            let sz = m.len();
            let mt = m
                .modified()
                .ok()
                .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                .map(|d| d.as_millis() as u64)
                .unwrap_or(0);
            (sz, mt)
        })
        .unwrap_or((0, 0));
    (pid, binary_str, size, mtime_ms)
}

impl WebState {
    pub fn new(
        cfg: AppConfig,
        config_path: PathBuf,
        auth_token: String,
        device: Arc<dyn DeviceBackend>,
        store: TrajectoryStore,
        skills: SkillStore,
    ) -> Arc<Self> {
        let killswitch = KillSwitchHub::start(cfg.policy.enable_volume_killswitch);
        let (events_tx, _) = broadcast::channel(512);
        let (daemon_pid, daemon_binary, daemon_binary_size, daemon_binary_mtime_ms) =
            capture_binary_identity();
        Arc::new(Self {
            cfg: RwLock::new(cfg),
            config_path,
            auth_token,
            device,
            store,
            skills,
            approvals: Arc::new(ApprovalBroker::new()),
            killswitch,
            events_tx,
            daemon_pid,
            daemon_binary,
            daemon_binary_size,
            daemon_binary_mtime_ms,
            last_session_id: RwLock::new(None),
            active_task: Mutex::new(None),
        })
    }

    async fn persist_config(&self, cfg: &AppConfig) -> Result<(), String> {
        let toml_text = toml::to_string_pretty(cfg).map_err(|e| e.to_string())?;
        if let Some(parent) = self.config_path.parent() {
            if !parent.as_os_str().is_empty() {
                let _ = tokio::fs::create_dir_all(parent).await;
            }
        }
        tokio::fs::write(&self.config_path, toml_text)
            .await
            .map_err(|e| format!("failed to save config: {}", e))
    }
}

pub fn router(state: Arc<WebState>) -> Router {
    let protected = Router::new()
        .route("/api/device", get(device_handler))
        .route("/api/observe", get(observe_handler))
        .route("/api/status", get(status_handler))
        .route("/api/config", get(get_config_handler).post(update_config_handler))
        // Multi-AI Provider management & instant model switching
        .route(
            "/api/providers",
            get(list_providers_handler).post(upsert_provider_handler),
        )
        .route("/api/providers/active", post(switch_provider_handler))
        .route("/api/providers/codex/import", post(import_codex_auth_handler))
        .route("/api/providers/:id", delete(delete_provider_handler))
        .route("/api/providers/:id/models", post(fetch_provider_models_handler))
        // Skill Workshop & Cultivation APIs
        .route("/api/skills", get(list_skills_handler).post(save_skill_handler))
        .route("/api/skills/cultivate", post(cultivate_skill_handler))
        .route("/api/skills/import", post(import_skill_md_handler))
        .route(
            "/api/skills/:id",
            get(get_skill_handler).delete(delete_skill_handler),
        )
        .route("/api/skills/:id/toggle", post(toggle_skill_handler))
        .route("/api/skills/:id/lesson", post(add_skill_lesson_handler))
        .route("/api/skills/:id/rollback", post(rollback_skill_handler))
        .route("/api/skills/:id/export", get(export_skill_md_handler))
        // Task execution, SSE, WS, approvals & trajectories
        .route("/api/events", get(sse_handler))
        .route("/api/tasks", post(start_task_handler))
        .route("/api/tasks/stop", post(stop_task_handler))
        .route("/api/approvals/:id", post(resolve_approval_handler))
        .route("/api/sessions", get(list_sessions_handler))
        .route("/api/sessions/prune", post(prune_sessions_handler))
        .route(
            "/api/sessions/:id",
            get(get_session_handler).delete(delete_session_handler),
        )
        .route("/api/sessions/:id/audit", get(audit_session_handler))
        .route(
            "/api/sessions/:id/screenshots/:file",
            get(get_screenshot_handler),
        )
        .route("/ws", get(ws_handler))
        .route_layer(middleware::from_fn_with_state(state.clone(), auth_middleware));

    Router::new()
        .route("/", get(index_handler))
        .route("/api/health", get(health_handler))
        .merge(protected)
        .with_state(state)
}

async fn auth_middleware(
    State(st): State<Arc<WebState>>,
    req: Request,
    next: Next,
) -> Response {
    if let Some(origin) = req
        .headers()
        .get(header::ORIGIN)
        .and_then(|v| v.to_str().ok())
    {
        if !is_allowed_local_origin(origin) {
            warn!(origin = %origin, "rejected cross-origin request to MinHarness daemon");
            return (
                StatusCode::FORBIDDEN,
                Json(serde_json::json!({ "ok": false, "error": "forbidden origin" })),
            )
                .into_response();
        }
    }

    if !st.auth_token.is_empty() {
        let supplied = extract_request_token(&req);
        let valid = supplied
            .as_deref()
            .map(|t| constant_time_eq(t.as_bytes(), st.auth_token.as_bytes()))
            .unwrap_or(false);
        if !valid {
            return (
                StatusCode::UNAUTHORIZED,
                Json(serde_json::json!({
                    "ok": false,
                    "error": "unauthorized: missing or invalid MinHarness auth token"
                })),
            )
                .into_response();
        }
    }

    next.run(req).await
}

fn is_allowed_local_origin(origin: &str) -> bool {
    let lower = origin.trim().to_ascii_lowercase();
    lower.starts_with("http://127.0.0.1")
        || lower.starts_with("http://localhost")
        || lower.starts_with("https://127.0.0.1")
        || lower.starts_with("https://localhost")
        || lower.starts_with("http://[::1]")
}

fn extract_request_token(req: &Request) -> Option<String> {
    if let Some(auth) = req
        .headers()
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
    {
        if let Some(tok) = auth
            .strip_prefix("Bearer ")
            .or_else(|| auth.strip_prefix("bearer "))
        {
            let t = tok.trim();
            if !t.is_empty() {
                return Some(t.to_string());
            }
        }
    }
    if let Some(hdr) = req
        .headers()
        .get("x-minharness-token")
        .and_then(|v| v.to_str().ok())
    {
        let t = hdr.trim();
        if !t.is_empty() {
            return Some(t.to_string());
        }
    }
    if let Some(query) = req.uri().query() {
        for pair in query.split('&') {
            if let Some((k, v)) = pair.split_once('=') {
                if k == "token" && !v.is_empty() {
                    return Some(v.to_string());
                }
            }
        }
    }
    None
}

fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (&x, &y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

async fn index_handler() -> Html<&'static str> {
    Html(INDEX_HTML)
}

async fn health_handler() -> impl IntoResponse {
    Json(serde_json::json!({ "ok": true, "service": "MinHarness", "auth_required": true }))
}

async fn device_handler(State(st): State<Arc<WebState>>) -> impl IntoResponse {
    match st.device.device_info().await {
        Ok(info) => (
            StatusCode::OK,
            Json(serde_json::json!({ "ok": true, "device": info })),
        ),
        Err(err) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(serde_json::json!({ "ok": false, "error": err.to_string() })),
        ),
    }
}

async fn observe_handler(State(st): State<Arc<WebState>>) -> impl IntoResponse {
    match st.device.observe(true).await {
        Ok(snap) => {
            use base64::Engine as _;
            let screenshot_b64 = snap
                .screenshot_png
                .as_ref()
                .map(|b| base64::engine::general_purpose::STANDARD.encode(b));
            let screenshot_mime = snap.screenshot_mime_type().to_string();
            let ui_text = snap.to_llm_text();
            (
                StatusCode::OK,
                Json(serde_json::json!({
                    "ok": true,
                    "foreground_package": snap.foreground_package,
                    "foreground_activity": snap.foreground_activity,
                    "screen": snap.screen,
                    "rotation": snap.rotation,
                    "screen_on": snap.screen_on,
                    "screen_locked": snap.screen_locked,
                    "keyboard_visible": snap.keyboard_visible,
                    "node_count": snap.nodes.len(),
                    "capture_ms": snap.capture_ms,
                    "state_hash": snap.state_hash,
                    "ui_text": ui_text,
                    "screenshot_b64": screenshot_b64,
                    "screenshot_mime": screenshot_mime,
                })),
            )
        }
        Err(err) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(serde_json::json!({ "ok": false, "error": err.to_string() })),
        ),
    }
}

#[derive(Serialize)]
struct StatusResp {
    running: bool,
    active_task: Option<String>,
    active_session_id: Option<String>,
    last_session_id: Option<String>,
    daemon_pid: u32,
    daemon_binary: String,
    daemon_binary_size: u64,
    daemon_binary_mtime_ms: u64,
    active_provider: String,
    active_provider_name: String,
    provider_kind: String,
    model: String,
    reasoning_effort: String,
    provider_dialect: String,
    mode: PolicyMode,
    has_api_key: bool,
    enable_vision: bool,
    enable_skills: bool,
    skills_count: usize,
    codex_auth_detected: bool,
    pending_approvals: Vec<mh_core::PendingApproval>,
}

async fn status_handler(State(st): State<Arc<WebState>>) -> impl IntoResponse {
    let guard = st.active_task.lock().await;
    let active_session_id = if let Some(ref a) = *guard {
        a.session_id.read().await.clone()
    } else {
        None
    };
    let active_task = guard.as_ref().map(|a| a.task.clone());
    let running = guard.is_some();
    drop(guard);

    let last_session_id = active_session_id
        .clone()
        .or_else(|| st.last_session_id.try_read().ok().and_then(|g| g.clone()));
    let live_binary = std::env::current_exe()
        .ok()
        .map(|p| p.display().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| st.daemon_binary.clone());

    let pending = st.approvals.list_pending().await;
    let skills_count = st.skills.list_skills().await.map(|v| v.len()).unwrap_or(0);
    let cfg = st.cfg.read().await;
    let active_p = cfg.active_provider();
    let has_cred = active_p
        .map(|p| p.has_credentials())
        .unwrap_or_else(|| !cfg.model.api_key.trim().is_empty());

    Json(StatusResp {
        running,
        active_task,
        active_session_id,
        last_session_id,
        daemon_pid: st.daemon_pid,
        daemon_binary: live_binary,
        daemon_binary_size: st.daemon_binary_size,
        daemon_binary_mtime_ms: st.daemon_binary_mtime_ms,
        active_provider: cfg.model.active_provider.clone(),
        active_provider_name: active_p
            .map(|p| p.name.clone())
            .unwrap_or_else(|| cfg.model.active_provider.clone()),
        provider_kind: active_p
            .map(|p| p.kind.as_str().to_string())
            .unwrap_or_else(|| "openai_chat".to_string()),
        model: cfg.model.model.clone(),
        reasoning_effort: mh_model::normalize_reasoning_effort(&cfg.model.reasoning_effort)
            .to_string(),
        provider_dialect: mh_model::normalize_provider_dialect(&cfg.model.provider_dialect)
            .to_string(),
        mode: cfg.policy.mode,
        has_api_key: has_cred,
        enable_vision: cfg.agent.enable_vision,
        enable_skills: cfg.agent.enable_skills,
        skills_count,
        codex_auth_detected: detect_local_codex_auth_path().is_some(),
        pending_approvals: pending,
    })
}

#[derive(Serialize)]
struct ConfigView {
    active_provider: String,
    provider_kind: String,
    base_url: String,
    model: String,
    reasoning_effort: String,
    provider_dialect: String,
    has_api_key: bool,
    api_key_preview: String,
    mode: PolicyMode,
    max_steps: u32,
    settle_delay_ms: u64,
    include_shell_tool: bool,
    enable_vision: bool,
    enable_streaming: bool,
    enable_skills: bool,
    capture_screenshots: bool,
    enable_dex_bridge: bool,
    github_proxy: String,
    enable_volume_killswitch: bool,
    full_auto_protect_payments: bool,
    max_sessions: usize,
}

async fn get_config_handler(State(st): State<Arc<WebState>>) -> impl IntoResponse {
    let cfg = st.cfg.read().await;
    let active_p = cfg.active_provider();
    let has_cred = active_p
        .map(|p| p.has_credentials())
        .unwrap_or_else(|| !cfg.model.api_key.trim().is_empty());
    let preview = active_p
        .map(|p| p.masked_key_preview())
        .unwrap_or_default();

    Json(serde_json::json!({
        "ok": true,
        "config": ConfigView {
            active_provider: cfg.model.active_provider.clone(),
            provider_kind: active_p.map(|p| p.kind.as_str().to_string()).unwrap_or_else(|| "openai_chat".to_string()),
            base_url: cfg.model.base_url.clone(),
            model: cfg.model.model.clone(),
            reasoning_effort: mh_model::normalize_reasoning_effort(&cfg.model.reasoning_effort).to_string(),
            provider_dialect: mh_model::normalize_provider_dialect(&cfg.model.provider_dialect).to_string(),
            has_api_key: has_cred,
            api_key_preview: preview,
            mode: cfg.policy.mode,
            max_steps: cfg.agent.max_steps,
            settle_delay_ms: cfg.agent.settle_delay_ms,
            include_shell_tool: cfg.agent.include_shell_tool,
            enable_vision: cfg.agent.enable_vision,
            enable_streaming: cfg.agent.enable_streaming,
            enable_skills: cfg.agent.enable_skills,
            capture_screenshots: cfg.device.capture_screenshots,
            enable_dex_bridge: cfg.device.enable_dex_bridge,
            github_proxy: cfg.device.github_proxy.clone(),
            enable_volume_killswitch: cfg.policy.enable_volume_killswitch,
            full_auto_protect_payments: cfg.policy.full_auto_protect_payments,
            max_sessions: cfg.agent.max_sessions,
        }
    }))
}

#[derive(Deserialize)]
struct UpdateConfigReq {
    active_provider: Option<String>,
    base_url: Option<String>,
    model: Option<String>,
    reasoning_effort: Option<String>,
    provider_dialect: Option<String>,
    api_key: Option<String>,
    mode: Option<PolicyMode>,
    max_steps: Option<u32>,
    settle_delay_ms: Option<u64>,
    include_shell_tool: Option<bool>,
    enable_vision: Option<bool>,
    enable_streaming: Option<bool>,
    enable_skills: Option<bool>,
    capture_screenshots: Option<bool>,
    github_proxy: Option<String>,
    enable_volume_killswitch: Option<bool>,
    full_auto_protect_payments: Option<bool>,
    max_sessions: Option<usize>,
}

async fn update_config_handler(
    State(st): State<Arc<WebState>>,
    Json(req): Json<UpdateConfigReq>,
) -> impl IntoResponse {
    let mut cfg = st.cfg.write().await;
    if let Some(pid) = req.active_provider.filter(|s| !s.trim().is_empty()) {
        let _ = cfg.select_provider(&pid, req.model.as_deref());
    }
    if let Some(u) = req.base_url.filter(|s| !s.trim().is_empty()) {
        let trimmed = u.trim().to_string();
        cfg.model.base_url = trimmed.clone();
        if let Some(p) = cfg.active_provider_mut() {
            p.base_url = trimmed;
        }
    }
    if let Some(m) = req.model.filter(|s| !s.trim().is_empty()) {
        let trimmed = m.trim().to_string();
        cfg.model.model = trimmed.clone();
        if let Some(p) = cfg.active_provider_mut() {
            p.default_model = trimmed.clone();
            if !p.models.iter().any(|x| x == &trimmed) {
                p.models.insert(0, trimmed);
            }
        }
    }
    if let Some(re) = req.reasoning_effort.filter(|s| !s.trim().is_empty()) {
        cfg.model.reasoning_effort = mh_model::normalize_reasoning_effort(&re).to_string();
    }
    if let Some(pd) = req.provider_dialect.filter(|s| !s.trim().is_empty()) {
        let norm = mh_model::normalize_provider_dialect(&pd).to_string();
        cfg.model.provider_dialect = norm.clone();
        if let Some(p) = cfg.active_provider_mut() {
            p.dialect = norm;
        }
    }
    if let Some(k) = req.api_key.filter(|s| !s.trim().is_empty()) {
        let trimmed = k.trim().to_string();
        cfg.model.api_key = trimmed.clone();
        if let Some(p) = cfg.active_provider_mut() {
            p.api_key = trimmed;
        }
    }
    if let Some(mode) = req.mode {
        cfg.policy.mode = mode;
    }
    if let Some(ms) = req.max_steps {
        cfg.agent.max_steps = ms.clamp(1, 100);
    }
    if let Some(sd) = req.settle_delay_ms {
        cfg.agent.settle_delay_ms = sd.clamp(0, 5000);
    }
    if let Some(sh) = req.include_shell_tool {
        cfg.agent.include_shell_tool = sh;
    }
    if let Some(ev) = req.enable_vision {
        cfg.agent.enable_vision = ev;
    }
    if let Some(es) = req.enable_streaming {
        cfg.agent.enable_streaming = es;
    }
    if let Some(esk) = req.enable_skills {
        cfg.agent.enable_skills = esk;
    }
    if let Some(cs) = req.capture_screenshots {
        cfg.device.capture_screenshots = cs;
    }
    if let Some(gp) = req.github_proxy {
        cfg.device.github_proxy = gp.trim().to_string();
        st.device
            .update_runtime_config(if cfg.device.github_proxy.is_empty() {
                None
            } else {
                Some(cfg.device.github_proxy.clone())
            })
            .await;
    }
    if let Some(ks) = req.enable_volume_killswitch {
        cfg.policy.enable_volume_killswitch = ks;
        st.killswitch.set_enabled(ks);
    }
    if let Some(fp) = req.full_auto_protect_payments {
        cfg.policy.full_auto_protect_payments = fp;
    }
    if let Some(max_s) = req.max_sessions {
        cfg.agent.max_sessions = max_s.min(500);
    }

    match st.persist_config(&cfg).await {
        Ok(()) => (StatusCode::OK, Json(serde_json::json!({ "ok": true }))),
        Err(err) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(serde_json::json!({ "ok": false, "error": err })),
        ),
    }
}

// === Multi-AI Provider Management Handlers ===

#[derive(Serialize)]
struct ProviderView {
    id: String,
    name: String,
    kind: String,
    kind_label: String,
    dialect: String,
    base_url: String,
    default_model: String,
    models: Vec<String>,
    vision_supported: bool,
    enabled: bool,
    api_key_optional: bool,
    has_credentials: bool,
    api_key_preview: String,
    auth_file: String,
    account_id: String,
    has_refresh_token: bool,
    active: bool,
}

fn to_provider_view(p: &ProviderProfile, active_id: &str) -> ProviderView {
    ProviderView {
        id: p.id.clone(),
        name: p.name.clone(),
        kind: p.kind.as_str().to_string(),
        kind_label: p.kind.display_name().to_string(),
        dialect: p.dialect.clone(),
        base_url: p.base_url.clone(),
        default_model: p.default_model.clone(),
        models: p.models.clone(),
        vision_supported: p.vision_supported,
        enabled: p.enabled,
        api_key_optional: p.api_key_optional,
        has_credentials: p.has_credentials(),
        api_key_preview: p.masked_key_preview(),
        auth_file: p.auth_file.clone(),
        account_id: p.account_id.clone(),
        has_refresh_token: !p.refresh_token.trim().is_empty(),
        active: p.id == active_id,
    }
}

async fn list_providers_handler(State(st): State<Arc<WebState>>) -> impl IntoResponse {
    let cfg = st.cfg.read().await;
    let views: Vec<ProviderView> = cfg
        .providers
        .iter()
        .map(|p| to_provider_view(p, &cfg.model.active_provider))
        .collect();
    let codex_path = detect_local_codex_auth_path().map(|p| p.display().to_string());
    Json(serde_json::json!({
        "ok": true,
        "active_provider": cfg.model.active_provider,
        "active_model": cfg.model.model,
        "reasoning_effort": mh_model::normalize_reasoning_effort(&cfg.model.reasoning_effort),
        "codex_auth_path": codex_path,
        "providers": views,
    }))
}

#[derive(Deserialize)]
struct UpsertProviderReq {
    id: String,
    name: String,
    #[serde(default)]
    kind: Option<String>,
    #[serde(default)]
    dialect: Option<String>,
    base_url: String,
    #[serde(default)]
    api_key: Option<String>,
    #[serde(default)]
    auth_file: Option<String>,
    #[serde(default)]
    refresh_token: Option<String>,
    #[serde(default)]
    account_id: Option<String>,
    #[serde(default)]
    api_key_optional: Option<bool>,
    default_model: String,
    #[serde(default)]
    models: Vec<String>,
    #[serde(default)]
    vision_supported: Option<bool>,
    #[serde(default)]
    enabled: Option<bool>,
    #[serde(default)]
    set_active: bool,
}

async fn upsert_provider_handler(
    State(st): State<Arc<WebState>>,
    Json(req): Json<UpsertProviderReq>,
) -> impl IntoResponse {
    let clean_id: String = req
        .id
        .trim()
        .to_ascii_lowercase()
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'))
        .take(40)
        .collect();
    if clean_id.is_empty() {
        return (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({ "ok": false, "error": "provider id is required (ASCII letters/digits/-/_)" })),
        );
    }
    let name = req.name.trim().to_string();
    let base_url = req.base_url.trim().to_string();
    let default_model = req.default_model.trim().to_string();
    if name.is_empty() || base_url.is_empty() || default_model.is_empty() {
        return (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({ "ok": false, "error": "name, base_url, and default_model are required" })),
        );
    }

    let mut models: Vec<String> = req
        .models
        .into_iter()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .collect();
    if !models.iter().any(|m| m == &default_model) {
        models.insert(0, default_model.clone());
    }

    let mut cfg = st.cfg.write().await;
    if let Some(existing) = cfg.providers.iter_mut().find(|p| p.id == clean_id) {
        existing.name = name;
        if let Some(k) = req.kind.as_deref() {
            existing.kind = ProviderKind::parse(k);
        }
        if let Some(d) = req.dialect.as_deref() {
            existing.dialect = mh_model::normalize_provider_dialect(d).to_string();
        }
        existing.base_url = base_url;
        if let Some(key) = req.api_key.filter(|s| !s.trim().is_empty()) {
            existing.api_key = key.trim().to_string();
        }
        if let Some(af) = req.auth_file {
            existing.auth_file = af.trim().to_string();
        }
        if let Some(rt) = req.refresh_token.filter(|s| !s.trim().is_empty()) {
            existing.refresh_token = rt.trim().to_string();
        }
        if let Some(acct) = req.account_id {
            existing.account_id = acct.trim().to_string();
        }
        if let Some(opt) = req.api_key_optional {
            existing.api_key_optional = opt;
        }
        existing.default_model = default_model.clone();
        existing.models = models;
        if let Some(v) = req.vision_supported {
            existing.vision_supported = v;
        }
        if let Some(en) = req.enabled {
            existing.enabled = en;
        }
    } else {
        cfg.providers.push(ProviderProfile {
            id: clean_id.clone(),
            name,
            kind: req
                .kind
                .as_deref()
                .map(ProviderKind::parse)
                .unwrap_or(ProviderKind::OpenAiChat),
            dialect: req
                .dialect
                .as_deref()
                .map(mh_model::normalize_provider_dialect)
                .unwrap_or("auto")
                .to_string(),
            base_url,
            api_key: req.api_key.unwrap_or_default().trim().to_string(),
            auth_file: req.auth_file.unwrap_or_default().trim().to_string(),
            refresh_token: req.refresh_token.unwrap_or_default().trim().to_string(),
            account_id: req.account_id.unwrap_or_default().trim().to_string(),
            api_key_optional: req.api_key_optional.unwrap_or(false),
            default_model: default_model.clone(),
            models,
            vision_supported: req.vision_supported.unwrap_or(false),
            enabled: req.enabled.unwrap_or(true),
            extra_headers: HashMap::new(),
        });
    }

    if req.set_active || cfg.model.active_provider == clean_id {
        let _ = cfg.select_provider(&clean_id, Some(&default_model));
    }

    match st.persist_config(&cfg).await {
        Ok(()) => {
            let active_id = cfg.model.active_provider.clone();
            let view = cfg
                .providers
                .iter()
                .find(|p| p.id == clean_id)
                .map(|p| to_provider_view(p, &active_id));
            (
                StatusCode::OK,
                Json(serde_json::json!({ "ok": true, "provider": view })),
            )
        }
        Err(err) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(serde_json::json!({ "ok": false, "error": err })),
        ),
    }
}

async fn delete_provider_handler(
    State(st): State<Arc<WebState>>,
    Path(id): Path<String>,
) -> impl IntoResponse {
    let mut cfg = st.cfg.write().await;
    if cfg.providers.len() <= 1 {
        return (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({ "ok": false, "error": "cannot delete the last remaining provider" })),
        );
    }
    let before = cfg.providers.len();
    cfg.providers.retain(|p| p.id != id);
    if cfg.providers.len() == before {
        return (
            StatusCode::NOT_FOUND,
            Json(serde_json::json!({ "ok": false, "error": "provider not found" })),
        );
    }
    if cfg.model.active_provider == id {
        if let Some(first_id) = cfg.providers.first().map(|p| p.id.clone()) {
            let _ = cfg.select_provider(&first_id, None);
        }
    }
    match st.persist_config(&cfg).await {
        Ok(()) => (StatusCode::OK, Json(serde_json::json!({ "ok": true }))),
        Err(err) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(serde_json::json!({ "ok": false, "error": err })),
        ),
    }
}

#[derive(Deserialize)]
struct SwitchProviderReq {
    provider_id: String,
    model: Option<String>,
    reasoning_effort: Option<String>,
}

async fn switch_provider_handler(
    State(st): State<Arc<WebState>>,
    Json(req): Json<SwitchProviderReq>,
) -> impl IntoResponse {
    let mut cfg = st.cfg.write().await;
    if let Err(err) = cfg.select_provider(&req.provider_id, req.model.as_deref()) {
        return (
            StatusCode::NOT_FOUND,
            Json(serde_json::json!({ "ok": false, "error": err.to_string() })),
        );
    }
    if let Some(re) = req.reasoning_effort.filter(|s| !s.trim().is_empty()) {
        cfg.model.reasoning_effort = mh_model::normalize_reasoning_effort(&re).to_string();
    }
    let active_id = cfg.model.active_provider.clone();
    let active_model = cfg.model.model.clone();
    let eff = cfg.model.reasoning_effort.clone();
    match st.persist_config(&cfg).await {
        Ok(()) => (
            StatusCode::OK,
            Json(serde_json::json!({
                "ok": true,
                "active_provider": active_id,
                "model": active_model,
                "reasoning_effort": eff,
            })),
        ),
        Err(err) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(serde_json::json!({ "ok": false, "error": err })),
        ),
    }
}

#[derive(Deserialize, Default)]
struct ImportCodexReq {
    raw_json: Option<String>,
    auth_path: Option<String>,
    provider_id: Option<String>,
    #[serde(default)]
    set_active: bool,
}

async fn import_codex_auth_handler(
    State(st): State<Arc<WebState>>,
    Json(req): Json<ImportCodexReq>,
) -> impl IntoResponse {
    let (imported, path_opt) = if let Some(raw) = req.raw_json.filter(|s| !s.trim().is_empty()) {
        match parse_codex_auth_json(&raw) {
            Ok(imp) => (imp, None),
            Err(err) => {
                return (
                    StatusCode::BAD_REQUEST,
                    Json(serde_json::json!({ "ok": false, "error": err.to_string() })),
                );
            }
        }
    } else {
        let p = req
            .auth_path
            .as_deref()
            .filter(|s| !s.trim().is_empty())
            .map(StdPath::new);
        match load_codex_auth_from_path(p) {
            Ok((imp, pb)) => (imp, Some(pb)),
            Err(err) => {
                return (
                    StatusCode::NOT_FOUND,
                    Json(serde_json::json!({ "ok": false, "error": err.to_string() })),
                );
            }
        }
    };

    let target_pid = req
        .provider_id
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| "codex-oauth".to_string());

    let mut cfg = st.cfg.write().await;
    if let Some(p) = cfg.providers.iter_mut().find(|p| p.id == target_pid) {
        if !imported.access_token.is_empty() {
            p.api_key = imported.access_token.clone();
        }
        if let Some(ref rt) = imported.refresh_token {
            p.refresh_token = rt.clone();
        }
        if let Some(ref acct) = imported.account_id {
            p.account_id = acct.clone();
        }
        if let Some(ref pb) = path_opt {
            p.auth_file = pb.display().to_string();
        }
    }
    if let Some(ref api_key) = imported.openai_api_key {
        if let Some(p) = cfg.providers.iter_mut().find(|p| p.id == "codex") {
            if p.api_key.trim().is_empty() {
                p.api_key = api_key.clone();
            }
        }
    }
    if req.set_active {
        let _ = cfg.select_provider(&target_pid, None);
    }

    match st.persist_config(&cfg).await {
        Ok(()) => (
            StatusCode::OK,
            Json(serde_json::json!({
                "ok": true,
                "provider_id": target_pid,
                "source": imported.source_label,
                "account_id": imported.account_id,
                "has_refresh_token": imported.refresh_token.is_some(),
                "also_imported_api_key": imported.openai_api_key.is_some(),
            })),
        ),
        Err(err) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(serde_json::json!({ "ok": false, "error": err })),
        ),
    }
}

async fn fetch_provider_models_handler(
    State(st): State<Arc<WebState>>,
    Path(id): Path<String>,
) -> impl IntoResponse {
    let profile = {
        let cfg = st.cfg.read().await;
        cfg.providers.iter().find(|p| p.id == id).cloned()
    };
    let Some(profile) = profile else {
        return (
            StatusCode::NOT_FOUND,
            Json(serde_json::json!({ "ok": false, "error": "provider not found" })),
        );
    };

    match fetch_provider_models(&profile).await {
        Ok(models) => {
            if !models.is_empty() {
                let mut cfg = st.cfg.write().await;
                if let Some(p) = cfg.providers.iter_mut().find(|p| p.id == id) {
                    let mut merged = models.clone();
                    if !p.default_model.is_empty() && !merged.contains(&p.default_model) {
                        merged.insert(0, p.default_model.clone());
                    }
                    p.models = merged;
                }
                let _ = st.persist_config(&cfg).await;
            }
            (
                StatusCode::OK,
                Json(serde_json::json!({ "ok": true, "models": models })),
            )
        }
        Err(err) => (
            StatusCode::BAD_GATEWAY,
            Json(serde_json::json!({ "ok": false, "error": err.to_string() })),
        ),
    }
}

// === Skill Workshop & Self-Cultivation Handlers ===

#[derive(Serialize)]
struct SkillMetaView {
    #[serde(flatten)]
    meta: SkillMeta,
    level: u8,
    stage_label: String,
    success_rate: u32,
}

fn to_skill_meta_view(m: SkillMeta) -> SkillMetaView {
    let level = m.stage.level();
    let stage_label = m.stage.label_zh().to_string();
    let success_rate = m.success_rate_percent();
    SkillMetaView {
        meta: m,
        level,
        stage_label,
        success_rate,
    }
}

async fn list_skills_handler(State(st): State<Arc<WebState>>) -> impl IntoResponse {
    match st.skills.list_skills().await {
        Ok(list) => {
            let views: Vec<SkillMetaView> = list.into_iter().map(to_skill_meta_view).collect();
            (
                StatusCode::OK,
                Json(serde_json::json!({ "ok": true, "skills": views })),
            )
        }
        Err(err) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(serde_json::json!({ "ok": false, "error": err.to_string() })),
        ),
    }
}

async fn get_skill_handler(
    State(st): State<Arc<WebState>>,
    Path(id): Path<String>,
) -> impl IntoResponse {
    match st.skills.get_skill(&id).await {
        Ok(skill) => {
            let md = st.skills.export_skill_md(&skill.meta.id).await.unwrap_or_default();
            let view = to_skill_meta_view(skill.meta);
            (
                StatusCode::OK,
                Json(serde_json::json!({
                    "ok": true,
                    "skill": view,
                    "instructions": skill.instructions,
                    "skill_md": md
                })),
            )
        }
        Err(err) => (
            StatusCode::NOT_FOUND,
            Json(serde_json::json!({ "ok": false, "error": err.to_string() })),
        ),
    }
}

async fn save_skill_handler(
    State(st): State<Arc<WebState>>,
    Json(input): Json<SaveSkillInput>,
) -> impl IntoResponse {
    match st.skills.save_skill(input).await {
        Ok(saved) => {
            let ev = TrajectoryStore::make_event(
                "skill_workshop",
                HarnessEvent::SkillCultivated {
                    skill_id: saved.meta.id.clone(),
                    skill_name: saved.meta.name.clone(),
                    version: saved.meta.version,
                    action: if saved.meta.version == 1 {
                        "created".to_string()
                    } else {
                        "evolved".to_string()
                    },
                },
            );
            let _ = st.events_tx.send(ev);
            let view = to_skill_meta_view(saved.meta);
            (
                StatusCode::OK,
                Json(serde_json::json!({
                    "ok": true,
                    "skill": view,
                    "instructions": saved.instructions
                })),
            )
        }
        Err(err) => (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({ "ok": false, "error": err.to_string() })),
        ),
    }
}

async fn delete_skill_handler(
    State(st): State<Arc<WebState>>,
    Path(id): Path<String>,
) -> impl IntoResponse {
    match st.skills.delete_skill(&id).await {
        Ok(deleted) => (
            StatusCode::OK,
            Json(serde_json::json!({ "ok": true, "deleted": deleted })),
        ),
        Err(err) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(serde_json::json!({ "ok": false, "error": err.to_string() })),
        ),
    }
}

#[derive(Deserialize)]
struct ToggleSkillReq {
    enabled: bool,
}

async fn toggle_skill_handler(
    State(st): State<Arc<WebState>>,
    Path(id): Path<String>,
    Json(req): Json<ToggleSkillReq>,
) -> impl IntoResponse {
    match st.skills.set_enabled(&id, req.enabled).await {
        Ok(s) => (
            StatusCode::OK,
            Json(serde_json::json!({ "ok": true, "skill": to_skill_meta_view(s.meta) })),
        ),
        Err(err) => (
            StatusCode::NOT_FOUND,
            Json(serde_json::json!({ "ok": false, "error": err.to_string() })),
        ),
    }
}

#[derive(Deserialize)]
struct AddLessonReq {
    lesson: String,
    #[serde(default)]
    kind: Option<String>,
    #[serde(default)]
    session_id: Option<String>,
}

async fn add_skill_lesson_handler(
    State(st): State<Arc<WebState>>,
    Path(id): Path<String>,
    Json(req): Json<AddLessonReq>,
) -> impl IntoResponse {
    let kind = req.kind.as_deref().unwrap_or("user_feedback");
    match st
        .skills
        .add_lesson(&id, &req.lesson, kind, req.session_id)
        .await
    {
        Ok(s) => (
            StatusCode::OK,
            Json(serde_json::json!({
                "ok": true,
                "skill": to_skill_meta_view(s.meta),
                "instructions": s.instructions
            })),
        ),
        Err(err) => (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({ "ok": false, "error": err.to_string() })),
        ),
    }
}

#[derive(Deserialize)]
struct RollbackSkillReq {
    version: u32,
}

async fn rollback_skill_handler(
    State(st): State<Arc<WebState>>,
    Path(id): Path<String>,
    Json(req): Json<RollbackSkillReq>,
) -> impl IntoResponse {
    match st.skills.rollback_skill(&id, req.version).await {
        Ok(s) => (
            StatusCode::OK,
            Json(serde_json::json!({
                "ok": true,
                "skill": to_skill_meta_view(s.meta),
                "instructions": s.instructions
            })),
        ),
        Err(err) => (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({ "ok": false, "error": err.to_string() })),
        ),
    }
}

async fn export_skill_md_handler(
    State(st): State<Arc<WebState>>,
    Path(id): Path<String>,
) -> impl IntoResponse {
    match st.skills.export_skill_md(&id).await {
        Ok(md) => (
            StatusCode::OK,
            Json(serde_json::json!({ "ok": true, "skill_md": md })),
        ),
        Err(err) => (
            StatusCode::NOT_FOUND,
            Json(serde_json::json!({ "ok": false, "error": err.to_string() })),
        ),
    }
}

#[derive(Deserialize)]
struct ImportSkillMdReq {
    skill_md: String,
    id: Option<String>,
}

async fn import_skill_md_handler(
    State(st): State<Arc<WebState>>,
    Json(req): Json<ImportSkillMdReq>,
) -> impl IntoResponse {
    match st
        .skills
        .import_skill_md(&req.skill_md, req.id.as_deref())
        .await
    {
        Ok(s) => (
            StatusCode::OK,
            Json(serde_json::json!({
                "ok": true,
                "skill": to_skill_meta_view(s.meta),
                "instructions": s.instructions
            })),
        ),
        Err(err) => (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({ "ok": false, "error": err.to_string() })),
        ),
    }
}

#[derive(Deserialize)]
struct CultivateSkillReq {
    session_id: Option<String>,
    target_skill_id: Option<String>,
    goal: Option<String>,
    feedback: Option<String>,
    name_hint: Option<String>,
    provider_id: Option<String>,
    model: Option<String>,
}

async fn cultivate_skill_handler(
    State(st): State<Arc<WebState>>,
    Json(req): Json<CultivateSkillReq>,
) -> impl IntoResponse {
    let model_cfg = {
        let cfg = st.cfg.read().await;
        cfg.resolve_model_config(req.provider_id.as_deref(), req.model.as_deref(), None)
    };
    let model = match build_provider(model_cfg) {
        Ok(m) => m,
        Err(err) => {
            return (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(serde_json::json!({ "ok": false, "error": err.to_string() })),
            );
        }
    };

    let res = if let Some(sid) = req.session_id.as_deref().filter(|s| !s.trim().is_empty()) {
        SkillCultivator::cultivate_from_session(
            model,
            &st.store,
            &st.skills,
            sid,
            req.target_skill_id.as_deref(),
            req.feedback.as_deref().or(req.goal.as_deref()),
            req.name_hint.as_deref(),
        )
        .await
    } else if let Some(goal) = req
        .goal
        .as_deref()
        .or(req.feedback.as_deref())
        .filter(|s| !s.trim().is_empty())
    {
        SkillCultivator::cultivate_from_goal(
            model,
            &st.skills,
            goal,
            req.feedback
                .as_deref()
                .filter(|f| req.goal.as_deref() != Some(*f)),
            req.target_skill_id.as_deref(),
        )
        .await
    } else {
        return (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({ "ok": false, "error": "please provide session_id or goal/feedback" })),
        );
    };

    match res {
        Ok(skill) => {
            let ev = TrajectoryStore::make_event(
                req.session_id.as_deref().unwrap_or("skill_workshop"),
                HarnessEvent::SkillCultivated {
                    skill_id: skill.meta.id.clone(),
                    skill_name: skill.meta.name.clone(),
                    version: skill.meta.version,
                    action: if skill.meta.version == 1 {
                        "created".to_string()
                    } else {
                        "evolved".to_string()
                    },
                },
            );
            let _ = st.events_tx.send(ev);
            let view = to_skill_meta_view(skill.meta);
            (
                StatusCode::OK,
                Json(serde_json::json!({
                    "ok": true,
                    "skill": view,
                    "instructions": skill.instructions
                })),
            )
        }
        Err(err) => (
            StatusCode::BAD_GATEWAY,
            Json(serde_json::json!({ "ok": false, "error": err.to_string() })),
        ),
    }
}

// === SSE / Tasks / Approvals / Sessions ===

async fn sse_handler(
    State(st): State<Arc<WebState>>,
) -> Sse<impl Stream<Item = Result<Event, Infallible>>> {
    let rx = st.events_tx.subscribe();
    let stream = stream::unfold((rx, true), |(mut rx, send_hello)| async move {
        if send_hello {
            return Some((Ok(Event::default().comment("connected")), (rx, false)));
        }
        loop {
            match rx.recv().await {
                Ok(ev) => {
                    if let Ok(json) = serde_json::to_string(&ev) {
                        return Some((Ok(Event::default().data(json)), (rx, false)));
                    }
                }
                Err(broadcast::error::RecvError::Lagged(_)) => continue,
                Err(broadcast::error::RecvError::Closed) => return None,
            }
        }
    });
    Sse::new(stream).keep_alive(KeepAlive::new().interval(Duration::from_secs(10)))
}

#[derive(Deserialize)]
struct StartTaskReq {
    task: String,
    session_id: Option<String>,
    provider_id: Option<String>,
    model: Option<String>,
    reasoning_effort: Option<String>,
    mode: Option<PolicyMode>,
    max_steps: Option<u32>,
    enable_vision: Option<bool>,
    #[serde(default)]
    skill_ids: Vec<String>,
    practice_skill_id: Option<String>,
}

async fn start_task_handler(
    State(st): State<Arc<WebState>>,
    Json(req): Json<StartTaskReq>,
) -> impl IntoResponse {
    let task_text = req.task.trim().to_string();
    if task_text.is_empty() {
        return (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({ "ok": false, "error": "task cannot be empty" })),
        );
    }

    let mut active = st.active_task.lock().await;
    if active.is_some() {
        return (
            StatusCode::CONFLICT,
            Json(serde_json::json!({ "ok": false, "error": "a task is already running; stop it first" })),
        );
    }

    let cfg_snapshot = st.cfg.read().await.clone();
    let model_cfg = cfg_snapshot.resolve_model_config(
        req.provider_id.as_deref(),
        req.model.as_deref(),
        req.reasoning_effort.as_deref(),
    );
    let model = match build_provider(model_cfg) {
        Ok(m) => m,
        Err(err) => {
            return (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(serde_json::json!({ "ok": false, "error": err.to_string() })),
            );
        }
    };

    let mut policy_cfg: PolicyConfig = cfg_snapshot.to_policy_config();
    if let Some(mode) = req.mode {
        policy_cfg.mode = mode;
    }
    let policy = Arc::new(PolicyEngine::new(policy_cfg));

    let mut agent_cfg = cfg_snapshot.to_agent_config();
    if let Some(ms) = req.max_steps {
        agent_cfg.max_steps = ms.clamp(1, 100);
    }
    if let Some(ev) = req.enable_vision {
        agent_cfg.enable_vision = ev;
    }

    let cancel = CancellationToken::new();
    st.killswitch
        .set_enabled(cfg_snapshot.policy.enable_volume_killswitch);
    st.killswitch.bind_task(cancel.clone()).await;

    let continue_sid = req.session_id.filter(|s| !s.trim().is_empty());
    let tracked_sid = Arc::new(RwLock::new(continue_sid.clone()));
    if let Some(ref sid) = continue_sid {
        *st.last_session_id.write().await = Some(sid.clone());
    }

    {
        let mut rx = st.events_tx.subscribe();
        let sid_slot = tracked_sid.clone();
        let st_for_sid = st.clone();
        let track_cancel = cancel.clone();
        tokio::spawn(async move {
            loop {
                tokio::select! {
                    _ = track_cancel.cancelled() => break,
                    ev = rx.recv() => {
                        if let Ok(e) = ev {
                            if matches!(e.event, HarnessEvent::SessionStarted { .. } | HarnessEvent::TurnStarted { .. }) {
                                *sid_slot.write().await = Some(e.session_id.clone());
                                *st_for_sid.last_session_id.write().await = Some(e.session_id);
                                break;
                            }
                        } else {
                            break;
                        }
                    }
                }
            }
        });
    }

    *active = Some(ActiveTask {
        task: task_text.clone(),
        session_id: tracked_sid,
        cancel: cancel.clone(),
    });
    drop(active);

    let run_opts = RunOptions {
        continue_session_id: continue_sid.clone(),
        skill_ids: req.skill_ids,
        practice_skill_id: req.practice_skill_id.filter(|s| !s.trim().is_empty()),
    };

    let st_clone = st.clone();
    tokio::spawn(async move {
        let runner = AgentRunner::new(
            agent_cfg,
            st_clone.device.clone(),
            model,
            policy,
            st_clone.store.clone(),
            st_clone.approvals.clone(),
            st_clone.events_tx.clone(),
        )
        .with_skills(st_clone.skills.clone());
        info!(
            task = %task_text,
            continue_session = ?continue_sid,
            "starting agent task via api"
        );
        if let Err(err) = runner.run_with_options(&task_text, run_opts, cancel).await {
            error!(error = %err, "agent task errored");
        }
        st_clone.killswitch.clear_task().await;
        *st_clone.active_task.lock().await = None;
    });

    (StatusCode::ACCEPTED, Json(serde_json::json!({ "ok": true })))
}

async fn stop_task_handler(State(st): State<Arc<WebState>>) -> impl IntoResponse {
    let guard = st.active_task.lock().await;
    if let Some(active) = guard.as_ref() {
        active.cancel.cancel();
        (
            StatusCode::OK,
            Json(serde_json::json!({ "ok": true, "stopped": true })),
        )
    } else {
        (
            StatusCode::OK,
            Json(serde_json::json!({ "ok": true, "stopped": false })),
        )
    }
}

#[derive(Deserialize)]
struct ResolveApprovalReq {
    approved: bool,
    note: Option<String>,
}

async fn resolve_approval_handler(
    State(st): State<Arc<WebState>>,
    Path(id): Path<String>,
    Json(req): Json<ResolveApprovalReq>,
) -> impl IntoResponse {
    let ok = st
        .approvals
        .resolve(
            &id,
            ApprovalOutcome {
                approved: req.approved,
                note: req.note,
            },
        )
        .await;
    if ok {
        (StatusCode::OK, Json(serde_json::json!({ "ok": true })))
    } else {
        (
            StatusCode::NOT_FOUND,
            Json(serde_json::json!({ "ok": false, "error": "approval request not found or expired" })),
        )
    }
}

async fn list_sessions_handler(State(st): State<Arc<WebState>>) -> impl IntoResponse {
    match st.store.list_sessions().await {
        Ok(sessions) => (
            StatusCode::OK,
            Json(serde_json::json!({ "ok": true, "sessions": sessions })),
        ),
        Err(err) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(serde_json::json!({ "ok": false, "error": err.to_string() })),
        ),
    }
}

async fn get_session_handler(
    State(st): State<Arc<WebState>>,
    Path(id): Path<String>,
) -> impl IntoResponse {
    match st.store.load_events(&id).await {
        Ok(events) => (
            StatusCode::OK,
            Json(serde_json::json!({ "ok": true, "events": events })),
        ),
        Err(err) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(serde_json::json!({ "ok": false, "error": err.to_string() })),
        ),
    }
}

async fn delete_session_handler(
    State(st): State<Arc<WebState>>,
    Path(id): Path<String>,
) -> impl IntoResponse {
    match st.store.delete_session(&id).await {
        Ok(deleted) => (
            StatusCode::OK,
            Json(serde_json::json!({ "ok": true, "deleted": deleted })),
        ),
        Err(err) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(serde_json::json!({ "ok": false, "error": err.to_string() })),
        ),
    }
}

async fn audit_session_handler(
    State(st): State<Arc<WebState>>,
    Path(id): Path<String>,
) -> impl IntoResponse {
    match st.store.audit_session(&id).await {
        Ok(audit) => (
            StatusCode::OK,
            Json(serde_json::json!({ "ok": true, "audit": audit })),
        ),
        Err(err) => (
            StatusCode::NOT_FOUND,
            Json(serde_json::json!({ "ok": false, "error": err.to_string() })),
        ),
    }
}

#[derive(Deserialize, Default)]
struct PruneReq {
    max_sessions: Option<usize>,
    max_total_mb: Option<u64>,
}

async fn prune_sessions_handler(
    State(st): State<Arc<WebState>>,
    Json(req): Json<PruneReq>,
) -> impl IntoResponse {
    let cfg_max = st.cfg.read().await.agent.max_sessions;
    let max_s = req.max_sessions.unwrap_or(cfg_max);
    let max_bytes = req.max_total_mb.unwrap_or(512) * 1024 * 1024;
    match st.store.prune_sessions(max_s, max_bytes).await {
        Ok((deleted, freed_bytes)) => (
            StatusCode::OK,
            Json(serde_json::json!({
                "ok": true,
                "deleted": deleted,
                "freed_bytes": freed_bytes
            })),
        ),
        Err(err) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(serde_json::json!({ "ok": false, "error": err.to_string() })),
        ),
    }
}

async fn get_screenshot_handler(
    State(st): State<Arc<WebState>>,
    Path((id, file)): Path<(String, String)>,
) -> impl IntoResponse {
    match st.store.read_screenshot(&id, &file).await {
        Ok((bytes, mime)) => ([(header::CONTENT_TYPE, mime)], bytes).into_response(),
        Err(_) => StatusCode::NOT_FOUND.into_response(),
    }
}

async fn ws_handler(ws: WebSocketUpgrade, State(st): State<Arc<WebState>>) -> impl IntoResponse {
    ws.on_upgrade(move |socket| handle_ws(socket, st))
}

async fn handle_ws(socket: WebSocket, st: Arc<WebState>) {
    let (mut sender, mut receiver) = socket.split();
    let mut rx = st.events_tx.subscribe();

    let send_task = tokio::spawn(async move {
        loop {
            match rx.recv().await {
                Ok(ev) => {
                    if let Ok(text) = serde_json::to_string(&ev) {
                        if sender.send(Message::Text(text)).await.is_err() {
                            break;
                        }
                    }
                }
                Err(broadcast::error::RecvError::Lagged(_)) => continue,
                Err(broadcast::error::RecvError::Closed) => break,
            }
        }
    });

    while let Some(Ok(msg)) = receiver.next().await {
        if matches!(msg, Message::Close(_)) {
            break;
        }
    }
    send_task.abort();
}

#[cfg(test)]
mod tests {
    use super::*;
    use async_trait::async_trait;
    use axum::body::Body;
    use mh_android::{DeviceInfo, GuiAction, ScreenSize, UiSnapshot};
    use tower::ServiceExt;

    struct DummyDevice;

    #[async_trait]
    impl DeviceBackend for DummyDevice {
        async fn device_info(&self) -> anyhow::Result<DeviceInfo> {
            Ok(DeviceInfo {
                model: "Test".into(),
                android_version: "16".into(),
                sdk_int: 36,
                abi: "arm64-v8a".into(),
                screen: ScreenSize::default(),
                is_root_available: true,
                transport: "mock".into(),
                dex_bridge_active: false,
            })
        }
        async fn list_packages(&self) -> anyhow::Result<Vec<String>> {
            Ok(vec![])
        }
        async fn observe(&self, _capture_screenshot: bool) -> anyhow::Result<UiSnapshot> {
            Ok(UiSnapshot::empty_unavailable("test"))
        }
        async fn execute_action(
            &self,
            _action: &GuiAction,
            _snap: &UiSnapshot,
        ) -> anyhow::Result<String> {
            Ok("ok".into())
        }
        async fn run_shell(&self, _cmd: &str, _as_root: bool) -> anyhow::Result<String> {
            Ok(String::new())
        }
    }

    #[tokio::test]
    async fn enforces_bearer_token_and_provider_and_skill_endpoints() {
        let tmp = std::env::temp_dir().join(format!("mh_web_test_{}", uuid::Uuid::new_v4()));
        let state = WebState::new(
            AppConfig::default(),
            tmp.join("minharness.toml"),
            "secret_test_token_123".to_string(),
            Arc::new(DummyDevice),
            TrajectoryStore::new(&tmp),
            SkillStore::new(tmp.join("skills")),
        );
        let app = router(state);

        // 1. /api/health is public
        let r_health = app
            .clone()
            .oneshot(Request::builder().uri("/api/health").body(Body::empty()).unwrap())
            .await
            .unwrap();
        assert_eq!(r_health.status(), StatusCode::OK);

        // 2. /api/status without token -> 401 Unauthorized
        let r_unauth = app
            .clone()
            .oneshot(Request::builder().uri("/api/status").body(Body::empty()).unwrap())
            .await
            .unwrap();
        assert_eq!(r_unauth.status(), StatusCode::UNAUTHORIZED);

        // 2b. /api/status with Bearer token returns daemon binary identity & last_session_id
        let r_status = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/api/status")
                    .header(header::AUTHORIZATION, "Bearer secret_test_token_123")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(r_status.status(), StatusCode::OK);
        let status_bytes = axum::body::to_bytes(r_status.into_body(), 1024 * 64)
            .await
            .unwrap();
        let status_json: serde_json::Value = serde_json::from_slice(&status_bytes).unwrap();
        assert!(status_json["daemon_pid"].as_u64().unwrap_or(0) > 0);
        assert!(!status_json["daemon_binary"].as_str().unwrap_or("").is_empty());
        assert!(status_json.get("last_session_id").is_some());

        // 3. /api/providers with Bearer token -> 200 OK
        let r_prov = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/api/providers")
                    .header(header::AUTHORIZATION, "Bearer secret_test_token_123")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(r_prov.status(), StatusCode::OK);

        // 4. Switch active provider to codex -> 200 OK
        let r_switch = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/providers/active")
                    .header(header::AUTHORIZATION, "Bearer secret_test_token_123")
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from(
                        r#"{"provider_id":"codex","model":"gpt-5.3-codex"}"#,
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(r_switch.status(), StatusCode::OK);

        // 5. Create & list a cultivated skill -> 200 OK
        let r_skill = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/skills")
                    .header(header::AUTHORIZATION, "Bearer secret_test_token_123")
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from(
                        r#"{"id":"test-skill","name":"测试技能","description":"desc","instructions":"Step 1"}"#,
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(r_skill.status(), StatusCode::OK);

        // 6. Cross-origin request even WITH token -> 403 Forbidden
        let r_csrf = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/api/status")
                    .header(header::ORIGIN, "https://evil.example.com")
                    .header(header::AUTHORIZATION, "Bearer secret_test_token_123")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(r_csrf.status(), StatusCode::FORBIDDEN);

        let _ = std::fs::remove_dir_all(&tmp);
    }
}
