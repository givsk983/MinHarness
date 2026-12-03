use crate::config::AppConfig;
use axum::{
    body::Bytes,
    extract::{
        ws::{Message, WebSocket, WebSocketUpgrade},
        Path, Query, Request, State,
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
use mh_android::{
    dex_analyzer::ApkAnalyzeRequest, DeviceBackend, GuiAction, KillSwitchHub,
};
use mh_core::{
    compact_session_state,
    events::{HarnessEvent, TimestampedEvent},
    AgentRunner, ApprovalBroker, ApprovalOutcome, HarnessProfile, JobManager, McpClientStore,
    McpHttpTransport, McpServerConfig, MemoryCategory, MemoryStore, ModelFactory, RunOptions,
    SaveMemoryInput, SaveSkillInput, SkillCultivator, SkillMeta, SkillStore, TrajectoryStore,
};
use mh_model::{
    build_provider, default_provider_profiles, detect_local_codex_auth_path, fetch_provider_models,
    load_codex_auth_from_path, parse_codex_auth_json, ProviderKind, ProviderProfile,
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
    pub memory: MemoryStore,
    pub jobs: Arc<JobManager>,
    pub mcp_clients: McpClientStore,
    pub approvals: Arc<ApprovalBroker>,
    pub killswitch: Arc<KillSwitchHub>,
    pub events_tx: broadcast::Sender<TimestampedEvent>,
    pub daemon_pid: u32,
    pub daemon_binary: String,
    pub daemon_binary_size: u64,
    pub daemon_binary_mtime_ms: u64,
    pub running_bind: String,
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
        Self::new_with_transport(cfg, config_path, auth_token, device, store, skills, None)
    }

    #[cfg(test)]
    pub fn with_mcp_transport(
        cfg: AppConfig,
        config_path: PathBuf,
        auth_token: String,
        device: Arc<dyn DeviceBackend>,
        store: TrajectoryStore,
        skills: SkillStore,
        mcp_transport: Arc<dyn McpHttpTransport>,
    ) -> Arc<Self> {
        Self::new_with_transport(
            cfg,
            config_path,
            auth_token,
            device,
            store,
            skills,
            Some(mcp_transport),
        )
    }

    fn new_with_transport(
        cfg: AppConfig,
        config_path: PathBuf,
        auth_token: String,
        device: Arc<dyn DeviceBackend>,
        store: TrajectoryStore,
        skills: SkillStore,
        mcp_transport: Option<Arc<dyn McpHttpTransport>>,
    ) -> Arc<Self> {
        let killswitch = KillSwitchHub::start(cfg.policy.enable_volume_killswitch);
        let (events_tx, _) = broadcast::channel(512);
        let (daemon_pid, daemon_binary, daemon_binary_size, daemon_binary_mtime_ms) =
            capture_binary_identity();
        let running_bind = cfg.server.bind.clone();
        let mem_dir = if !cfg.agent.memory_dir.trim().is_empty() {
            PathBuf::from(cfg.agent.memory_dir.trim())
        } else {
            store.root_dir().join("memory")
        };
        let memory = MemoryStore::new(mem_dir);
        let mcp_dir = store.root_dir().join("mcp_clients");
        let mcp_clients = match mcp_transport {
            Some(transport) => McpClientStore::with_transport(mcp_dir, transport),
            None => McpClientStore::new(mcp_dir),
        };
        Arc::new(Self {
            cfg: RwLock::new(cfg),
            config_path,
            auth_token,
            device,
            store,
            skills,
            memory,
            jobs: Arc::new(JobManager::new()),
            mcp_clients,
            approvals: Arc::new(ApprovalBroker::new()),
            killswitch,
            events_tx,
            daemon_pid,
            daemon_binary,
            daemon_binary_size,
            daemon_binary_mtime_ms,
            running_bind,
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

pub(crate) fn build_model_factory(cfg: AppConfig) -> ModelFactory {
    Arc::new(move |spec: &str| {
        let trimmed = spec.trim();
        if trimmed.is_empty() {
            return build_provider(cfg.to_model_config());
        }
        if let Some((prov, mdl)) = trimmed.split_once(':') {
            let p_trim = prov.trim();
            if cfg
                .providers
                .iter()
                .any(|p| p.id.eq_ignore_ascii_case(p_trim))
            {
                return build_provider(cfg.resolve_model_config(
                    Some(p_trim),
                    Some(mdl.trim()),
                    None,
                ));
            }
        }
        build_provider(cfg.resolve_model_config(None, Some(trimmed), None))
    })
}

pub fn router(state: Arc<WebState>) -> Router {
    let protected = Router::new()
        .route("/api/device", get(device_handler))
        .route("/api/dev/status", get(dev_status_handler))
        .route(
            "/api/vdisplay",
            get(get_vdisplay_handler).post(control_vdisplay_handler),
        )
        .route("/api/vdisplay/screenshot", get(vdisplay_screenshot_handler))
        .route("/api/forensics", get(forensics_handler))
        .route("/api/kvm/status", get(kvm_status_handler))
        .route("/api/kvm/gadget", post(kvm_gadget_handler))
        .route("/api/kvm/iso", post(kvm_iso_handler))
        .route("/api/kvm/hid", post(kvm_hid_handler))
        .route("/api/kvm/camera", get(kvm_camera_handler))
        .route("/api/pilot/status", get(pilot_status_handler))
        .route("/api/pilot/analyze", post(pilot_analyze_handler))
        .route("/api/pilot/rules/:pkg", get(pilot_get_rules_handler))
        .route("/api/pilot/rules", post(pilot_manage_rules_handler))
        .route("/api/pilot/scripts", post(pilot_manage_scripts_handler))
        .route("/api/pilot/script", post(pilot_deploy_script_handler))
        .route("/api/pilot/cleanup", post(pilot_cleanup_handler))
        .route("/api/pilot/logs/:pkg", get(pilot_logs_handler))
        .route("/api/mcp/info", get(mcp_info_handler))
        .route("/mcp", post(crate::mcp::mcp_http_handler))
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
        .route(
            "/api/providers/:id/reset-models",
            post(reset_provider_models_handler),
        )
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
        // Persistent Device & App Notebook Memories
        .route(
            "/api/memories",
            get(list_memories_handler).post(save_memory_handler),
        )
        .route("/api/memories/:id", delete(delete_memory_handler))
        // Background jobs & external MCP client fleet
        .route("/api/jobs", get(list_jobs_handler))
        .route("/api/jobs/:id/cancel", post(cancel_job_handler))
        .route(
            "/api/mcp/clients",
            get(list_mcp_clients_handler).post(save_mcp_client_handler),
        )
        .route("/api/mcp/clients/:id", delete(delete_mcp_client_handler))
        .route("/api/mcp/clients/:id/probe", post(probe_mcp_client_handler))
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
            "/api/sessions/:id/checkpoints",
            get(list_session_checkpoints_handler),
        )
        .route("/api/sessions/:id/fork", post(fork_session_handler))
        .route("/api/sessions/:id/compact", post(compact_session_handler))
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
        let allow_lan = st.running_bind.starts_with("0.0.0.0:") || st.running_bind.starts_with("[::]:");
        if !is_allowed_local_origin(origin, allow_lan) {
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

fn is_allowed_local_origin(origin: &str, allow_lan: bool) -> bool {
    let lower = origin.trim().to_ascii_lowercase();
    if lower.starts_with("http://127.0.0.1")
        || lower.starts_with("http://localhost")
        || lower.starts_with("https://127.0.0.1")
        || lower.starts_with("https://localhost")
        || lower.starts_with("http://[::1]")
    {
        return true;
    }
    if allow_lan {
        if let Some(rest) = lower.strip_prefix("http://").or_else(|| lower.strip_prefix("https://")) {
            let host = rest.split([':', '/']).next().unwrap_or("");
            if let Ok(std::net::IpAddr::V4(v4)) = host.parse::<std::net::IpAddr>() {
                return v4.is_private() || v4.is_loopback();
            }
        }
    }
    false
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

async fn dev_status_handler(State(st): State<Arc<WebState>>) -> impl IntoResponse {
    match st.device.dev_sdk_status().await {
        Ok(val) => (StatusCode::OK, Json(val)),
        Err(err) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(serde_json::json!({ "ok": false, "ready": false, "xposed_ready": false, "error": err.to_string() })),
        ),
    }
}

async fn get_vdisplay_handler(State(st): State<Arc<WebState>>) -> impl IntoResponse {
    match st.device.virtual_display_status().await {
        Ok(val) => (StatusCode::OK, Json(val)),
        Err(err) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(serde_json::json!({ "ok": false, "error": err.to_string() })),
        ),
    }
}

#[derive(Deserialize)]
struct VDisplayControlReq {
    operation: String,
    width: Option<u32>,
    height: Option<u32>,
    dpi: Option<u32>,
}

async fn control_vdisplay_handler(
    State(st): State<Arc<WebState>>,
    Json(req): Json<VDisplayControlReq>,
) -> impl IntoResponse {
    match st
        .device
        .virtual_display_control(&req.operation, req.width, req.height, req.dpi)
        .await
    {
        Ok(val) => (StatusCode::OK, Json(val)),
        Err(err) => (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({ "ok": false, "error": err.to_string() })),
        ),
    }
}

async fn vdisplay_screenshot_handler(State(st): State<Arc<WebState>>) -> impl IntoResponse {
    match st.device.virtual_display_screenshot().await {
        Ok((bytes, mime)) => ([(header::CONTENT_TYPE, mime)], bytes).into_response(),
        Err(err) => (
            StatusCode::NOT_FOUND,
            Json(serde_json::json!({ "ok": false, "error": err.to_string() })),
        )
            .into_response(),
    }
}

#[derive(Deserialize, Default)]
struct ForensicsQuery {
    focus: Option<String>,
    package_name: Option<String>,
    sample_secs: Option<u32>,
}

async fn forensics_handler(
    State(st): State<Arc<WebState>>,
    Query(q): Query<ForensicsQuery>,
) -> impl IntoResponse {
    let focus = q.focus.as_deref().unwrap_or("all");
    let secs = q.sample_secs.unwrap_or(3).clamp(1, 8);
    match st
        .device
        .run_forensics(focus, q.package_name.as_deref(), secs)
        .await
    {
        Ok(report) => (
            StatusCode::OK,
            Json(serde_json::json!({
                "ok": true,
                "focus": focus,
                "sample_secs": secs,
                "report": report
            })),
        ),
        Err(err) => (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({ "ok": false, "error": err.to_string() })),
        ),
    }
}

async fn mcp_info_handler(State(st): State<Arc<WebState>>) -> impl IntoResponse {
    let cfg = st.cfg.read().await;
    let running_bind = st.running_bind.clone();
    let (host, port) = crate::config::parse_bind_host_port(&running_bind);
    let connect_host = if host == "0.0.0.0" || host == "::" {
        "127.0.0.1".to_string()
    } else if host.contains(':') {
        format!("[{}]", host)
    } else {
        host
    };
    let endpoint = format!("http://{}:{}/mcp", connect_host, port);
    let tools_count = crate::mcp::mcp_tool_definitions().len();
    let snippet = serde_json::json!({
        "mcpServers": {
            "minharness-android": {
                "url": endpoint,
                "headers": {
                    "Authorization": format!("Bearer {}", st.auth_token)
                }
            }
        }
    });
    Json(serde_json::json!({
        "ok": true,
        "protocol_version": "2024-11-05",
        "endpoint": endpoint,
        "bind": running_bind,
        "port": port,
        "configured_bind": cfg.server.bind,
        "auth_token": st.auth_token,
        "tools_count": tools_count,
        "adb_forward_cmd": format!("adb forward tcp:{} tcp:{}", port, port),
        "stdio_cmd": "minharness --transport adb mcp",
        "client_config": snippet
    }))
}

// === L3 Physical AI KVM & LSPilot HTTP APIs ===

async fn kvm_status_handler(State(st): State<Arc<WebState>>) -> impl IntoResponse {
    match st.device.kvm_status().await {
        Ok(val) => (StatusCode::OK, Json(val)),
        Err(err) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(serde_json::json!({ "ok": false, "error": err.to_string() })),
        ),
    }
}

#[derive(Deserialize)]
struct KvmGadgetReq {
    profile: String,
    #[serde(default)]
    keep_adb: bool,
    mouse_mode: Option<String>,
    iso_path: Option<String>,
    #[serde(default = "default_true_bool")]
    cdrom: bool,
    #[serde(default = "default_true_bool")]
    read_only: bool,
}

fn default_true_bool() -> bool {
    true
}

async fn kvm_gadget_handler(
    State(st): State<Arc<WebState>>,
    Json(req): Json<KvmGadgetReq>,
) -> impl IntoResponse {
    match st
        .device
        .kvm_control_gadget(
            &req.profile,
            req.keep_adb,
            req.mouse_mode.as_deref(),
            req.iso_path.as_deref(),
            req.cdrom,
            req.read_only,
        )
        .await
    {
        Ok(out) => (
            StatusCode::OK,
            Json(serde_json::json!({ "ok": true, "output": out })),
        ),
        Err(err) => (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({ "ok": false, "error": err.to_string() })),
        ),
    }
}

#[derive(Deserialize)]
struct KvmIsoReq {
    operation: String,
    path: Option<String>,
    #[serde(default = "default_true_bool")]
    cdrom: bool,
    #[serde(default = "default_true_bool")]
    read_only: bool,
    size_mb: Option<u32>,
}

async fn kvm_iso_handler(
    State(st): State<Arc<WebState>>,
    Json(req): Json<KvmIsoReq>,
) -> impl IntoResponse {
    match st
        .device
        .kvm_control_iso(
            &req.operation,
            req.path.as_deref(),
            req.cdrom,
            req.read_only,
            req.size_mb,
        )
        .await
    {
        Ok(out) => (
            StatusCode::OK,
            Json(serde_json::json!({ "ok": true, "output": out })),
        ),
        Err(err) => (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({ "ok": false, "error": err.to_string() })),
        ),
    }
}

#[derive(Deserialize)]
struct KvmHidReq {
    kind: String,
    keys: Option<String>,
    repeat: Option<u32>,
    interval_ms: Option<u64>,
    hold_ms: Option<u64>,
    text: Option<String>,
    #[serde(default)]
    press_enter: bool,
    char_delay_ms: Option<u64>,
    operation: Option<String>,
    dx: Option<i16>,
    dy: Option<i16>,
    x: Option<u16>,
    y: Option<u16>,
    wheel: Option<i8>,
    button: Option<String>,
}

async fn kvm_hid_handler(
    State(st): State<Arc<WebState>>,
    Json(req): Json<KvmHidReq>,
) -> impl IntoResponse {
    let action = match req.kind.trim().to_ascii_lowercase().as_str() {
        "key" => GuiAction::KvmHidKey {
            keys: req.keys.unwrap_or_default(),
            repeat: req.repeat,
            interval_ms: req.interval_ms,
            hold_ms: req.hold_ms,
        },
        "type" => GuiAction::KvmHidType {
            text: req.text.unwrap_or_default(),
            press_enter: req.press_enter,
            char_delay_ms: req.char_delay_ms,
        },
        "mouse" => GuiAction::KvmHidMouse {
            operation: req.operation.unwrap_or_else(|| "click".to_string()),
            dx: req.dx,
            dy: req.dy,
            x: req.x,
            y: req.y,
            wheel: req.wheel,
            button: req.button,
            repeat: req.repeat,
            interval_ms: req.interval_ms,
        },
        other => {
            return (
                StatusCode::BAD_REQUEST,
                Json(serde_json::json!({ "ok": false, "error": format!("unknown hid kind '{}'", other) })),
            );
        }
    };
    match st.device.kvm_send_hid(&action).await {
        Ok(out) => (
            StatusCode::OK,
            Json(serde_json::json!({ "ok": true, "output": out })),
        ),
        Err(err) => (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({ "ok": false, "error": err.to_string() })),
        ),
    }
}

#[derive(Deserialize, Default)]
struct KvmCameraQuery {
    lens: Option<String>,
    quality: Option<u8>,
}

async fn kvm_camera_handler(
    State(st): State<Arc<WebState>>,
    Query(q): Query<KvmCameraQuery>,
) -> impl IntoResponse {
    let lens = q.lens.as_deref().unwrap_or("back");
    let quality = q.quality.unwrap_or(82).clamp(50, 95);
    match st.device.capture_camera_frame(lens, quality).await {
        Ok((bytes, mime, _w, _h)) => ([(header::CONTENT_TYPE, mime)], bytes).into_response(),
        Err(err) => (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({ "ok": false, "error": err.to_string() })),
        )
            .into_response(),
    }
}

async fn pilot_status_handler(State(st): State<Arc<WebState>>) -> impl IntoResponse {
    match st.device.pilot_status().await {
        Ok(val) => (StatusCode::OK, Json(val)),
        Err(err) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(serde_json::json!({ "ok": false, "error": err.to_string() })),
        ),
    }
}

#[derive(Deserialize)]
struct PilotAnalyzeReq {
    package_name: String,
    #[serde(default = "default_analyze_mode")]
    mode: String,
    query: Option<String>,
    class_name: Option<String>,
    method_name: Option<String>,
    limit: Option<usize>,
}

fn default_analyze_mode() -> String {
    "summary".to_string()
}

async fn pilot_analyze_handler(
    State(st): State<Arc<WebState>>,
    Json(req): Json<PilotAnalyzeReq>,
) -> impl IntoResponse {
    let analyze_req = ApkAnalyzeRequest {
        mode: req.mode,
        query: req.query,
        class_name: req.class_name,
        method_name: req.method_name,
        limit: req.limit.unwrap_or(30),
    };
    match st
        .device
        .pilot_analyze_apk(&req.package_name, &analyze_req)
        .await
    {
        Ok(report) => (
            StatusCode::OK,
            Json(serde_json::json!({ "ok": true, "report": report })),
        ),
        Err(err) => (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({ "ok": false, "error": err.to_string() })),
        ),
    }
}

async fn pilot_get_rules_handler(
    State(st): State<Arc<WebState>>,
    Path(pkg): Path<String>,
) -> impl IntoResponse {
    match st
        .device
        .pilot_rules_manage("list", &pkg, None, None, None, false)
        .await
    {
        Ok(val) => (StatusCode::OK, Json(val)),
        Err(err) => (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({ "ok": false, "error": err.to_string() })),
        ),
    }
}

#[derive(Deserialize)]
struct PilotRulesReq {
    operation: String,
    package_name: String,
    rule_json: Option<String>,
    rule_id: Option<String>,
    enabled: Option<bool>,
    #[serde(default)]
    restart_target: bool,
}

async fn pilot_manage_rules_handler(
    State(st): State<Arc<WebState>>,
    Json(req): Json<PilotRulesReq>,
) -> impl IntoResponse {
    match st
        .device
        .pilot_rules_manage(
            &req.operation,
            &req.package_name,
            req.rule_json.as_deref(),
            req.rule_id.as_deref(),
            req.enabled,
            req.restart_target,
        )
        .await
    {
        Ok(val) => (StatusCode::OK, Json(val)),
        Err(err) => (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({ "ok": false, "error": err.to_string() })),
        ),
    }
}

#[derive(Deserialize)]
struct PilotScriptsManageReq {
    operation: String,
    package_name: String,
    script_id: Option<String>,
    #[serde(default)]
    restart_target: bool,
}

async fn pilot_manage_scripts_handler(
    State(st): State<Arc<WebState>>,
    Json(req): Json<PilotScriptsManageReq>,
) -> impl IntoResponse {
    match st
        .device
        .pilot_scripts_manage(
            &req.operation,
            &req.package_name,
            req.script_id.as_deref(),
            req.restart_target,
        )
        .await
    {
        Ok(val) => (StatusCode::OK, Json(val)),
        Err(err) => (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({ "ok": false, "error": err.to_string() })),
        ),
    }
}

#[derive(Deserialize)]
struct PilotCleanupReq {
    package_name: String,
    #[serde(default = "default_true_bool")]
    force_stop: bool,
}

async fn pilot_cleanup_handler(
    State(st): State<Arc<WebState>>,
    Json(req): Json<PilotCleanupReq>,
) -> impl IntoResponse {
    match st
        .device
        .pilot_cleanup_package(&req.package_name, req.force_stop)
        .await
    {
        Ok(val) => (StatusCode::OK, Json(val)),
        Err(err) => (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({ "ok": false, "error": err.to_string() })),
        ),
    }
}

#[derive(Deserialize)]
struct PilotScriptReq {
    package_name: String,
    script_id: String,
    class_name: Option<String>,
    java_source: String,
    #[serde(default)]
    restart_target: bool,
}

async fn pilot_deploy_script_handler(
    State(st): State<Arc<WebState>>,
    Json(req): Json<PilotScriptReq>,
) -> impl IntoResponse {
    match st
        .device
        .pilot_deploy_script(
            &req.package_name,
            &req.script_id,
            req.class_name.as_deref(),
            &req.java_source,
            req.restart_target,
        )
        .await
    {
        Ok(out) => (
            StatusCode::OK,
            Json(serde_json::json!({ "ok": true, "output": out })),
        ),
        Err(err) => (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({ "ok": false, "error": err.to_string() })),
        ),
    }
}

#[derive(Deserialize, Default)]
struct PilotLogsQuery {
    lines: Option<u32>,
}

async fn pilot_logs_handler(
    State(st): State<Arc<WebState>>,
    Path(pkg): Path<String>,
    Query(q): Query<PilotLogsQuery>,
) -> impl IntoResponse {
    match st
        .device
        .pilot_read_logs(&pkg, q.lines.unwrap_or(100))
        .await
    {
        Ok(log) => (
            StatusCode::OK,
            Json(serde_json::json!({ "ok": true, "log": log })),
        ),
        Err(err) => (
            StatusCode::BAD_REQUEST,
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
    active_display_id: u32,
    server_bind: String,
    server_port: u16,
    configured_bind: String,
    configured_port: u16,
    mcp_endpoint: String,
    kvm_active: bool,
    kvm_profile_summary: String,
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
    let active_display_id = st.device.active_display_id().await;
    let (kvm_active, kvm_profile_summary) = mh_android::usb_kvm::detect_local_kvm_active();
    let cfg = st.cfg.read().await;
    let active_p = cfg.active_provider();
    let has_cred = active_p
        .map(|p| p.has_credentials())
        .unwrap_or_else(|| !cfg.model.api_key.trim().is_empty());
    let (host, running_port) = crate::config::parse_bind_host_port(&st.running_bind);
    let (_, configured_port) = crate::config::parse_bind_host_port(&cfg.server.bind);
    let connect_host = if host == "0.0.0.0" || host == "::" {
        "127.0.0.1".to_string()
    } else if host.contains(':') {
        format!("[{}]", host)
    } else {
        host
    };
    let mcp_endpoint = format!("http://{}:{}/mcp", connect_host, running_port);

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
        active_display_id,
        server_bind: st.running_bind.clone(),
        server_port: running_port,
        configured_bind: cfg.server.bind.clone(),
        configured_port,
        mcp_endpoint,
        kvm_active,
        kvm_profile_summary,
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
    profile: HarnessProfile,
    max_steps: u32,
    settle_delay_ms: u64,
    include_shell_tool: bool,
    enable_vision: bool,
    enable_streaming: bool,
    enable_skills: bool,
    enable_memory: bool,
    max_inline_tool_chars: usize,
    subagent_model: String,
    capture_screenshots: bool,
    enable_dex_bridge: bool,
    github_proxy: String,
    enable_volume_killswitch: bool,
    full_auto_protect_payments: bool,
    max_sessions: usize,
    enable_dev_tools: bool,
    dev_sdk_dir: String,
    dev_projects_dir: String,
    server_bind: String,
    server_port: u16,
    running_bind: String,
    running_port: u16,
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
    let (_, server_port) = crate::config::parse_bind_host_port(&cfg.server.bind);
    let (_, running_port) = crate::config::parse_bind_host_port(&st.running_bind);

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
            profile: cfg.agent.profile,
            max_steps: cfg.agent.max_steps,
            settle_delay_ms: cfg.agent.settle_delay_ms,
            include_shell_tool: cfg.agent.include_shell_tool,
            enable_vision: cfg.agent.enable_vision,
            enable_streaming: cfg.agent.enable_streaming,
            enable_skills: cfg.agent.enable_skills,
            enable_memory: cfg.agent.enable_memory,
            max_inline_tool_chars: cfg.agent.max_inline_tool_chars,
            subagent_model: cfg.agent.subagent_model.clone(),
            capture_screenshots: cfg.device.capture_screenshots,
            enable_dex_bridge: cfg.device.enable_dex_bridge,
            github_proxy: cfg.device.github_proxy.clone(),
            enable_volume_killswitch: cfg.policy.enable_volume_killswitch,
            full_auto_protect_payments: cfg.policy.full_auto_protect_payments,
            max_sessions: cfg.agent.max_sessions,
            enable_dev_tools: cfg.dev.enabled,
            dev_sdk_dir: cfg.dev.sdk_dir.clone(),
            dev_projects_dir: cfg.dev.projects_dir.clone(),
            server_bind: cfg.server.bind.clone(),
            server_port,
            running_bind: st.running_bind.clone(),
            running_port,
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
    profile: Option<HarnessProfile>,
    max_steps: Option<u32>,
    settle_delay_ms: Option<u64>,
    include_shell_tool: Option<bool>,
    enable_vision: Option<bool>,
    enable_streaming: Option<bool>,
    enable_skills: Option<bool>,
    enable_memory: Option<bool>,
    max_inline_tool_chars: Option<usize>,
    subagent_model: Option<String>,
    capture_screenshots: Option<bool>,
    github_proxy: Option<String>,
    enable_volume_killswitch: Option<bool>,
    full_auto_protect_payments: Option<bool>,
    max_sessions: Option<usize>,
    enable_dev_tools: Option<bool>,
    dev_sdk_dir: Option<String>,
    dev_projects_dir: Option<String>,
    server_bind: Option<String>,
    server_port: Option<u16>,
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
    if let Some(prof) = req.profile {
        cfg.agent.profile = prof;
    }
    if let Some(ms) = req.max_steps {
        cfg.agent.max_steps = ms;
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
    if let Some(em) = req.enable_memory {
        cfg.agent.enable_memory = em;
    }
    if let Some(mit) = req.max_inline_tool_chars {
        cfg.agent.max_inline_tool_chars = mit.min(200_000);
    }
    if let Some(sm) = req.subagent_model {
        cfg.agent.subagent_model = sm.trim().to_string();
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
    if let Some(ed) = req.enable_dev_tools {
        cfg.dev.enabled = ed;
    }
    if let Some(sdk) = req.dev_sdk_dir.filter(|s| !s.trim().is_empty()) {
        cfg.dev.sdk_dir = sdk.trim().to_string();
    }
    if let Some(proj) = req.dev_projects_dir.filter(|s| !s.trim().is_empty()) {
        cfg.dev.projects_dir = proj.trim().to_string();
    }
    if req.server_bind.as_deref().map(str::trim).filter(|s| !s.is_empty()).is_some()
        || req.server_port.is_some()
    {
        match crate::config::validate_server_bind(
            req.server_bind.as_deref(),
            req.server_port,
            &cfg.server.bind,
        ) {
            Ok(normalized) => cfg.server.bind = normalized,
            Err(err) => {
                return (
                    StatusCode::BAD_REQUEST,
                    Json(serde_json::json!({ "ok": false, "error": err.to_string() })),
                );
            }
        }
    }

    let (_, server_port) = crate::config::parse_bind_host_port(&cfg.server.bind);
    let restart_required = cfg.server.bind != st.running_bind;
    match st.persist_config(&cfg).await {
        Ok(()) => (
            StatusCode::OK,
            Json(serde_json::json!({
                "ok": true,
                "server_bind": cfg.server.bind,
                "server_port": server_port,
                "running_bind": st.running_bind,
                "restart_required": restart_required
            })),
        ),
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

    let raw_models: Vec<String> = req
        .models
        .into_iter()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .collect();
    let mut models = raw_models.clone();
    if !models.iter().any(|m| m == &default_model) {
        models.insert(0, default_model.clone());
    }

    let mut cfg = st.cfg.write().await;
    let (is_new, prev_models_snapshot) =
        if let Some(existing) = cfg.providers.iter().find(|p| p.id == clean_id) {
            (false, existing.models.clone())
        } else {
            (true, Vec::new())
        };
    let creds_updated = req
        .api_key
        .as_deref()
        .map(|s| !s.trim().is_empty())
        .unwrap_or(false)
        || (is_new && req.api_key_optional.unwrap_or(false));
    let models_manually_customized = if raw_models.is_empty() {
        false
    } else if is_new {
        !(raw_models.len() == 1 && raw_models[0] == default_model)
    } else {
        raw_models != prev_models_snapshot
    };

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

    if let Err(err) = st.persist_config(&cfg).await {
        return (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(serde_json::json!({ "ok": false, "error": err })),
        );
    }

    let profile_snapshot = cfg.providers.iter().find(|p| p.id == clean_id).cloned();
    drop(cfg);

    let mut auto_fetched_models: usize = 0;
    if creds_updated && !models_manually_customized {
        if let Some(ref snap) = profile_snapshot {
            if let Ok(Ok(fetched)) =
                tokio::time::timeout(Duration::from_secs(6), fetch_provider_models(snap)).await
            {
                if !fetched.is_empty() {
                    auto_fetched_models = fetched.len();
                    let mut cfg = st.cfg.write().await;
                    if let Some(p) = cfg.providers.iter_mut().find(|p| p.id == clean_id) {
                        merge_fetched_models(p, &fetched);
                    }
                    let _ = st.persist_config(&cfg).await;
                }
            }
        }
    }

    let cfg = st.cfg.read().await;
    let active_id = cfg.model.active_provider.clone();
    let view = cfg
        .providers
        .iter()
        .find(|p| p.id == clean_id)
        .map(|p| to_provider_view(p, &active_id));
    (
        StatusCode::OK,
        Json(serde_json::json!({
            "ok": true,
            "provider": view,
            "auto_fetched_models": auto_fetched_models,
        })),
    )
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

    if let Err(err) = st.persist_config(&cfg).await {
        return (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(serde_json::json!({ "ok": false, "error": err })),
        );
    }

    let profile_snapshot = cfg.providers.iter().find(|p| p.id == target_pid).cloned();
    drop(cfg);

    let mut auto_fetched_models: usize = 0;
    if let Some(ref snap) = profile_snapshot {
        if let Ok(Ok(fetched)) =
            tokio::time::timeout(Duration::from_secs(6), fetch_provider_models(snap)).await
        {
            if !fetched.is_empty() {
                auto_fetched_models = fetched.len();
                let mut cfg = st.cfg.write().await;
                if let Some(p) = cfg.providers.iter_mut().find(|p| p.id == target_pid) {
                    merge_fetched_models(p, &fetched);
                }
                let _ = st.persist_config(&cfg).await;
            }
        }
    }

    (
        StatusCode::OK,
        Json(serde_json::json!({
            "ok": true,
            "provider_id": target_pid,
            "source": imported.source_label,
            "account_id": imported.account_id,
            "has_refresh_token": imported.refresh_token.is_some(),
            "also_imported_api_key": imported.openai_api_key.is_some(),
            "auto_fetched_models": auto_fetched_models,
        })),
    )
}

fn merge_fetched_models(p: &mut ProviderProfile, fetched: &[String]) {
    let mut merged = fetched.to_vec();
    if !p.default_model.trim().is_empty() && !merged.iter().any(|m| m == &p.default_model) {
        merged.insert(0, p.default_model.clone());
    }
    p.models = merged;
}

#[derive(Deserialize, Default)]
struct FetchModelsReq {
    #[serde(default)]
    api_key: Option<String>,
    #[serde(default)]
    base_url: Option<String>,
    #[serde(default)]
    kind: Option<String>,
    #[serde(default)]
    auth_file: Option<String>,
    #[serde(default)]
    account_id: Option<String>,
}

async fn fetch_provider_models_handler(
    State(st): State<Arc<WebState>>,
    Path(id): Path<String>,
    body: Bytes,
) -> impl IntoResponse {
    let req: FetchModelsReq = if body.is_empty() {
        FetchModelsReq::default()
    } else {
        serde_json::from_slice(&body).unwrap_or_default()
    };

    let existing = {
        let cfg = st.cfg.read().await;
        cfg.providers.iter().find(|p| p.id == id).cloned()
    };

    let mut has_unsaved_override = false;
    let mut profile = match existing {
        Some(p) => p,
        None => {
            let Some(base_url) = req
                .base_url
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
            else {
                return (
                    StatusCode::NOT_FOUND,
                    Json(serde_json::json!({ "ok": false, "error": "provider not found" })),
                );
            };
            has_unsaved_override = true;
            ProviderProfile {
                id: id.clone(),
                name: id.clone(),
                kind: req
                    .kind
                    .as_deref()
                    .map(ProviderKind::parse)
                    .unwrap_or(ProviderKind::OpenAiChat),
                dialect: "auto".to_string(),
                base_url: base_url.to_string(),
                api_key: String::new(),
                auth_file: String::new(),
                refresh_token: String::new(),
                account_id: String::new(),
                api_key_optional: false,
                default_model: String::new(),
                models: Vec::new(),
                vision_supported: false,
                enabled: true,
                extra_headers: HashMap::new(),
            }
        }
    };

    if let Some(k) = req
        .api_key
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        if k != profile.api_key {
            profile.api_key = k.to_string();
            has_unsaved_override = true;
        }
    }
    if let Some(u) = req
        .base_url
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        if u != profile.base_url {
            profile.base_url = u.to_string();
            has_unsaved_override = true;
        }
    }
    if let Some(kd) = req.kind.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        let parsed = ProviderKind::parse(kd);
        if parsed != profile.kind {
            profile.kind = parsed;
            has_unsaved_override = true;
        }
    }
    if let Some(af) = req
        .auth_file
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        if af != profile.auth_file {
            profile.auth_file = af.to_string();
            has_unsaved_override = true;
        }
    }
    if let Some(acct) = req
        .account_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        if acct != profile.account_id {
            profile.account_id = acct.to_string();
            has_unsaved_override = true;
        }
    }

    match fetch_provider_models(&profile).await {
        Ok(models) => {
            if !models.is_empty() && !has_unsaved_override {
                let mut cfg = st.cfg.write().await;
                if let Some(p) = cfg.providers.iter_mut().find(|p| p.id == id) {
                    merge_fetched_models(p, &models);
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

async fn reset_provider_models_handler(
    State(st): State<Arc<WebState>>,
    Path(id): Path<String>,
) -> impl IntoResponse {
    let Some(preset) = default_provider_profiles()
        .into_iter()
        .find(|p| p.id.eq_ignore_ascii_case(id.trim()))
    else {
        return (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({
                "ok": false,
                "error": "该提供商不是内置预设，无法重置默认模型列表"
            })),
        );
    };

    let mut cfg = st.cfg.write().await;
    if let Some(p) = cfg.providers.iter_mut().find(|p| p.id == preset.id) {
        p.models = preset.models.clone();
        p.default_model = preset.default_model.clone();
        p.vision_supported = preset.vision_supported;
    } else {
        cfg.providers.push(preset.clone());
    }
    if cfg.model.active_provider == preset.id {
        cfg.model.model = preset.default_model.clone();
    }

    match st.persist_config(&cfg).await {
        Ok(()) => (
            StatusCode::OK,
            Json(serde_json::json!({
                "ok": true,
                "default_model": preset.default_model,
                "models": preset.models,
            })),
        ),
        Err(err) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(serde_json::json!({ "ok": false, "error": err })),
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
    #[serde(default)]
    virtual_display: bool,
    #[serde(default)]
    profile: Option<HarnessProfile>,
}

pub(crate) struct StartTaskParams {
    pub task: String,
    pub session_id: Option<String>,
    pub provider_id: Option<String>,
    pub model: Option<String>,
    pub reasoning_effort: Option<String>,
    pub mode: Option<PolicyMode>,
    pub max_steps: Option<u32>,
    pub enable_vision: Option<bool>,
    pub skill_ids: Vec<String>,
    pub practice_skill_id: Option<String>,
    pub virtual_display: bool,
    pub profile: Option<HarnessProfile>,
}

pub(crate) async fn spawn_agent_task(
    st: &Arc<WebState>,
    req: StartTaskParams,
) -> std::result::Result<(Arc<RwLock<Option<String>>>, tokio::task::JoinHandle<()>), (StatusCode, String)> {
    let task_text = req.task.trim().to_string();
    if task_text.is_empty() {
        return Err((StatusCode::BAD_REQUEST, "task cannot be empty".to_string()));
    }

    let mut active = st.active_task.lock().await;
    if active.is_some() {
        return Err((
            StatusCode::CONFLICT,
            "a task is already running; stop it first".to_string(),
        ));
    }

    let cfg_snapshot = st.cfg.read().await.clone();
    let model_cfg = cfg_snapshot.resolve_model_config(
        req.provider_id.as_deref(),
        req.model.as_deref(),
        req.reasoning_effort.as_deref(),
    );
    let model = build_provider(model_cfg)
        .map_err(|err| (StatusCode::INTERNAL_SERVER_ERROR, err.to_string()))?;

    let mut policy_cfg: PolicyConfig = cfg_snapshot.to_policy_config();
    if let Some(mode) = req.mode {
        policy_cfg.mode = mode;
    }
    let policy = Arc::new(PolicyEngine::new(policy_cfg));

    let mut agent_cfg = cfg_snapshot.to_agent_config();
    if let Some(ms) = req.max_steps {
        agent_cfg.max_steps = ms;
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
        session_id: tracked_sid.clone(),
        cancel: cancel.clone(),
    });
    drop(active);

    let run_opts = RunOptions {
        continue_session_id: continue_sid.clone(),
        skill_ids: req.skill_ids,
        practice_skill_id: req.practice_skill_id.filter(|s| !s.trim().is_empty()),
        virtual_display: req.virtual_display,
        profile: req.profile,
    };

    let st_clone = st.clone();
    let handle = tokio::spawn(async move {
        let runner = AgentRunner::new(
            agent_cfg,
            st_clone.device.clone(),
            model,
            policy,
            st_clone.store.clone(),
            st_clone.approvals.clone(),
            st_clone.events_tx.clone(),
        )
        .with_skills(st_clone.skills.clone())
        .with_memory(st_clone.memory.clone())
        .with_jobs(st_clone.jobs.clone())
        .with_mcp_clients(st_clone.mcp_clients.clone())
        .with_model_factory(build_model_factory(cfg_snapshot.clone()));
        info!(
            task = %task_text,
            continue_session = ?continue_sid,
            virtual_display = run_opts.virtual_display,
            "starting agent task via api"
        );
        if let Err(err) = runner.run_with_options(&task_text, run_opts, cancel).await {
            error!(error = %err, "agent task errored");
        }
        st_clone.killswitch.clear_task().await;
        *st_clone.active_task.lock().await = None;
    });

    Ok((tracked_sid, handle))
}

async fn start_task_handler(
    State(st): State<Arc<WebState>>,
    Json(req): Json<StartTaskReq>,
) -> impl IntoResponse {
    match spawn_agent_task(
        &st,
        StartTaskParams {
            task: req.task,
            session_id: req.session_id,
            provider_id: req.provider_id,
            model: req.model,
            reasoning_effort: req.reasoning_effort,
            mode: req.mode,
            max_steps: req.max_steps,
            enable_vision: req.enable_vision,
            skill_ids: req.skill_ids,
            practice_skill_id: req.practice_skill_id,
            virtual_display: req.virtual_display,
            profile: req.profile,
        },
    )
    .await
    {
        Ok(_) => (StatusCode::ACCEPTED, Json(serde_json::json!({ "ok": true }))),
        Err((code, msg)) => (code, Json(serde_json::json!({ "ok": false, "error": msg }))),
    }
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
    #[serde(default)]
    allow_session_scope: bool,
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
                allow_session_scope: req.allow_session_scope,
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

#[derive(Deserialize, Default)]
struct MemoryListQuery {
    category: Option<String>,
    q: Option<String>,
}

async fn list_memories_handler(
    State(st): State<Arc<WebState>>,
    Query(query): Query<MemoryListQuery>,
) -> impl IntoResponse {
    let cat = query
        .category
        .as_deref()
        .filter(|s| !s.trim().is_empty())
        .map(MemoryCategory::parse);
    match st.memory.list(cat, query.q.as_deref()).await {
        Ok(memories) => (
            StatusCode::OK,
            Json(serde_json::json!({ "ok": true, "memories": memories })),
        ),
        Err(err) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(serde_json::json!({ "ok": false, "error": err.to_string() })),
        ),
    }
}

#[derive(Deserialize)]
struct SaveMemoryReq {
    #[serde(default)]
    category: Option<String>,
    key: String,
    content: String,
    #[serde(default)]
    tags: Vec<String>,
}

async fn save_memory_handler(
    State(st): State<Arc<WebState>>,
    Json(req): Json<SaveMemoryReq>,
) -> impl IntoResponse {
    if req.key.trim().is_empty() || req.content.trim().is_empty() {
        return (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({ "ok": false, "error": "key and content are required" })),
        );
    }
    if let Some(violation) = mh_policy::audit_persisted_text(&req.content)
        .or_else(|| mh_policy::audit_persisted_text(&req.key))
    {
        return (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({ "ok": false, "error": violation })),
        );
    }

    let category = req
        .category
        .as_deref()
        .map(MemoryCategory::parse)
        .unwrap_or(MemoryCategory::Note);
    match st
        .memory
        .upsert(SaveMemoryInput {
            category,
            key: req.key,
            content: req.content,
            tags: req.tags,
            source_session_id: None,
        })
        .await
    {
        Ok(entry) => (
            StatusCode::OK,
            Json(serde_json::json!({ "ok": true, "memory": entry })),
        ),
        Err(err) => (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({ "ok": false, "error": err.to_string() })),
        ),
    }
}

async fn delete_memory_handler(
    State(st): State<Arc<WebState>>,
    Path(id): Path<String>,
) -> impl IntoResponse {
    match st.memory.delete(&id).await {
        Ok(true) => (StatusCode::OK, Json(serde_json::json!({ "ok": true, "deleted": true }))),
        Ok(false) => (
            StatusCode::NOT_FOUND,
            Json(serde_json::json!({ "ok": false, "error": "memory not found" })),
        ),
        Err(err) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(serde_json::json!({ "ok": false, "error": err.to_string() })),
        ),
    }
}

async fn list_session_checkpoints_handler(
    State(st): State<Arc<WebState>>,
    Path(id): Path<String>,
) -> impl IntoResponse {
    match st.store.list_checkpoint_steps(&id).await {
        Ok(steps) => (
            StatusCode::OK,
            Json(serde_json::json!({ "ok": true, "steps": steps })),
        ),
        Err(err) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(serde_json::json!({ "ok": false, "error": err.to_string() })),
        ),
    }
}

#[derive(Deserialize, Default)]
struct ForkSessionReq {
    step: Option<u32>,
}

async fn fork_session_handler(
    State(st): State<Arc<WebState>>,
    Path(id): Path<String>,
    body: Bytes,
) -> impl IntoResponse {
    let req: ForkSessionReq = if body.iter().all(|b| b.is_ascii_whitespace()) {
        ForkSessionReq::default()
    } else {
        match serde_json::from_slice(&body) {
            Ok(v) => v,
            Err(err) => {
                return (
                    StatusCode::BAD_REQUEST,
                    Json(serde_json::json!({ "ok": false, "error": format!("invalid JSON: {}", err) })),
                );
            }
        }
    };

    match st.store.fork_session(&id, req.step).await {
        Ok(meta) => (
            StatusCode::OK,
            Json(serde_json::json!({ "ok": true, "session": meta })),
        ),
        Err(err) => (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({ "ok": false, "error": err.to_string() })),
        ),
    }
}

async fn compact_session_handler(
    State(st): State<Arc<WebState>>,
    Path(id): Path<String>,
) -> impl IntoResponse {
    {
        let active = st.active_task.lock().await;
        if let Some(ref running) = *active {
            let running_sid = running.session_id.read().await.clone();
            if running_sid.as_deref() == Some(id.as_str()) {
                return (
                    StatusCode::CONFLICT,
                    Json(serde_json::json!({
                        "ok": false,
                        "error": "cannot compact an actively running session"
                    })),
                );
            }
        }
    }

    let cfg = st.cfg.read().await.clone();
    let model_opt = if cfg.active_provider().is_some_and(|p| p.has_credentials()) {
        build_provider(cfg.to_model_config()).ok()
    } else {
        None
    };

    match compact_session_state(&st.store, model_opt.as_deref(), &id).await {
        Ok(Some(outcome)) => (
            StatusCode::OK,
            Json(serde_json::json!({
                "ok": true,
                "compacted": true,
                "compaction_id": outcome.compaction_id,
                "strategy": outcome.strategy,
                "compacted_messages": outcome.compacted_messages,
                "before_chars": outcome.before_chars,
                "after_chars": outcome.after_chars,
                "saved_chars": outcome.saved_chars,
            })),
        ),
        Ok(None) => (
            StatusCode::OK,
            Json(serde_json::json!({
                "ok": true,
                "compacted": false,
                "reason": "session history too short to compact"
            })),
        ),
        Err(err) => (
            StatusCode::NOT_FOUND,
            Json(serde_json::json!({ "ok": false, "error": err.to_string() })),
        ),
    }
}

async fn list_jobs_handler(State(st): State<Arc<WebState>>) -> impl IntoResponse {
    let jobs = st.jobs.list().await;
    (StatusCode::OK, Json(serde_json::json!({ "ok": true, "jobs": jobs })))
}

async fn cancel_job_handler(
    State(st): State<Arc<WebState>>,
    Path(id): Path<String>,
) -> impl IntoResponse {
    match st.jobs.cancel(&id).await {
        Ok(true) => (
            StatusCode::OK,
            Json(serde_json::json!({ "ok": true, "cancelled": true })),
        ),
        Ok(false) => (
            StatusCode::NOT_FOUND,
            Json(serde_json::json!({ "ok": false, "error": "job not found or already finished" })),
        ),
        Err(err) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(serde_json::json!({ "ok": false, "error": err.to_string() })),
        ),
    }
}

#[derive(Serialize)]
struct McpServerView {
    id: String,
    name: String,
    endpoint: String,
    has_token: bool,
    token_preview: String,
    headers: HashMap<String, String>,
    enabled: bool,
    timeout_secs: u64,
    description: String,
}

fn mask_token_preview(tok: &str) -> (bool, String) {
    let t = tok.trim();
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

impl From<McpServerConfig> for McpServerView {
    fn from(s: McpServerConfig) -> Self {
        let (has_token, token_preview) = mask_token_preview(&s.bearer_token);
        Self {
            id: s.id,
            name: s.name,
            endpoint: s.endpoint,
            has_token,
            token_preview,
            headers: s.headers,
            enabled: s.enabled,
            timeout_secs: s.timeout_secs,
            description: s.description,
        }
    }
}

#[derive(Deserialize)]
struct SaveMcpClientReq {
    id: String,
    #[serde(default)]
    name: String,
    endpoint: String,
    #[serde(default)]
    bearer_token: String,
    #[serde(default)]
    headers: HashMap<String, String>,
    #[serde(default = "default_true_flag")]
    enabled: bool,
    #[serde(default = "default_mcp_timeout_secs")]
    timeout_secs: u64,
    #[serde(default)]
    description: String,
}

fn default_true_flag() -> bool {
    true
}

fn default_mcp_timeout_secs() -> u64 {
    20
}

async fn list_mcp_clients_handler(State(st): State<Arc<WebState>>) -> impl IntoResponse {
    match st.mcp_clients.list_servers().await {
        Ok(servers) => {
            let views: Vec<McpServerView> = servers.into_iter().map(Into::into).collect();
            (
                StatusCode::OK,
                Json(serde_json::json!({ "ok": true, "clients": views })),
            )
        }
        Err(err) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(serde_json::json!({ "ok": false, "error": err.to_string() })),
        ),
    }
}

async fn save_mcp_client_handler(
    State(st): State<Arc<WebState>>,
    Json(req): Json<SaveMcpClientReq>,
) -> impl IntoResponse {
    match st
        .mcp_clients
        .upsert_server(McpServerConfig {
            id: req.id,
            name: req.name,
            endpoint: req.endpoint,
            bearer_token: req.bearer_token,
            headers: req.headers,
            enabled: req.enabled,
            timeout_secs: req.timeout_secs,
            description: req.description,
        })
        .await
    {
        Ok(saved) => (
            StatusCode::OK,
            Json(serde_json::json!({ "ok": true, "client": McpServerView::from(saved) })),
        ),
        Err(err) => (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({ "ok": false, "error": err.to_string() })),
        ),
    }
}

async fn delete_mcp_client_handler(
    State(st): State<Arc<WebState>>,
    Path(id): Path<String>,
) -> impl IntoResponse {
    match st.mcp_clients.delete_server(&id).await {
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

async fn probe_mcp_client_handler(
    State(st): State<Arc<WebState>>,
    Path(id): Path<String>,
) -> impl IntoResponse {
    let srv = match st.mcp_clients.get_server(&id).await {
        Ok(s) => s,
        Err(err) => {
            return (
                StatusCode::NOT_FOUND,
                Json(serde_json::json!({ "ok": false, "error": err.to_string() })),
            );
        }
    };
    match st.mcp_clients.probe_server(&srv).await {
        Ok(tools) => (
            StatusCode::OK,
            Json(serde_json::json!({ "ok": true, "tools": tools })),
        ),
        Err(err) => (
            StatusCode::BAD_GATEWAY,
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
                active_display_id: 0,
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

        // 3b. /api/dev/status with Bearer token -> 200 OK
        let r_dev = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/api/dev/status")
                    .header(header::AUTHORIZATION, "Bearer secret_test_token_123")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(r_dev.status(), StatusCode::OK);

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

    #[test]
    fn reconcile_upgrades_legacy_presets_while_preserving_custom_models() {
        let mut providers = Vec::new();
        for id in ["openai", "anthropic", "gemini"] {
            let (def, list) = mh_model::legacy_default_provider_models(id).unwrap();
            let mut profile = default_provider_profiles()
                .into_iter()
                .find(|p| p.id == id)
                .unwrap();
            profile.default_model = def.to_string();
            profile.models = list.iter().map(|s| s.to_string()).collect();
            if id == "gemini" {
                profile.default_model = "my-custom-gemini".to_string();
                profile.models = vec!["my-custom-gemini".to_string(), "gemini-2.5-pro".to_string()];
            }
            providers.push(profile);
        }

        let mut cfg = AppConfig {
            providers,
            ..Default::default()
        };
        cfg.model.active_provider = "openai".to_string();
        cfg.model.model = "gpt-4.1".to_string();
        cfg.reconcile_providers();

        let openai_p = cfg.providers.iter().find(|p| p.id == "openai").unwrap();
        assert_eq!(openai_p.default_model, "gpt-6.1-sol");
        assert!(openai_p.models.iter().any(|m| m == "gpt-6.2-astra"));
        assert_eq!(cfg.model.model, "gpt-6.1-sol");

        let anthropic_p = cfg.providers.iter().find(|p| p.id == "anthropic").unwrap();
        assert_eq!(anthropic_p.default_model, "claude-sonnet-5-5");

        let gemini_p = cfg.providers.iter().find(|p| p.id == "gemini").unwrap();
        assert_eq!(gemini_p.default_model, "my-custom-gemini");
        assert_eq!(
            gemini_p.models,
            vec!["my-custom-gemini", "gemini-2.5-pro"]
        );
    }

    #[tokio::test]
    async fn reset_models_and_empty_body_model_fetch_routes() {
        let tmp = std::env::temp_dir().join(format!("mh_web_reset_{}", uuid::Uuid::new_v4()));
        let mut cfg = AppConfig::default();
        if let Some(p) = cfg.providers.iter_mut().find(|p| p.id == "openai") {
            p.models = vec!["old-custom-gpt".to_string()];
            p.default_model = "old-custom-gpt".to_string();
        }
        let state = WebState::new(
            cfg,
            tmp.join("minharness.toml"),
            "secret_test_token_123".to_string(),
            Arc::new(DummyDevice),
            TrajectoryStore::new(&tmp),
            SkillStore::new(tmp.join("skills")),
        );
        let app = router(state);

        // 1. Reset built-in provider -> 200 OK with latest presets
        let r_reset = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/providers/openai/reset-models")
                    .header(header::AUTHORIZATION, "Bearer secret_test_token_123")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(r_reset.status(), StatusCode::OK);
        let reset_bytes = axum::body::to_bytes(r_reset.into_body(), 1024 * 64)
            .await
            .unwrap();
        let reset_json: serde_json::Value = serde_json::from_slice(&reset_bytes).unwrap();
        assert_eq!(reset_json["ok"], true);
        assert_eq!(reset_json["default_model"], "gpt-6.1-sol");

        // 2. Reset unknown custom provider -> 400 BAD_REQUEST
        let r_bad = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/providers/custom-unknown/reset-models")
                    .header(header::AUTHORIZATION, "Bearer secret_test_token_123")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(r_bad.status(), StatusCode::BAD_REQUEST);

        // 3. Empty-body POST to /api/providers/ollama/models must not fail with 400/415 JSON parse error
        let r_empty = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/providers/ollama/models")
                    .header(header::AUTHORIZATION, "Bearer secret_test_token_123")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_ne!(r_empty.status(), StatusCode::BAD_REQUEST);
        assert_ne!(r_empty.status(), StatusCode::UNSUPPORTED_MEDIA_TYPE);

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[tokio::test]
    async fn config_max_steps_supports_unlimited_and_unbounded_values() {
        let tmp = std::env::temp_dir().join(format!("mh_web_steps_{}", uuid::Uuid::new_v4()));
        let state = WebState::new(
            AppConfig::default(),
            tmp.join("minharness.toml"),
            "secret_test_token_123".to_string(),
            Arc::new(DummyDevice),
            TrajectoryStore::new(&tmp),
            SkillStore::new(tmp.join("skills")),
        );
        let app = router(state);

        for target in [0u32, 500u32, 25u32] {
            let post_resp = app
                .clone()
                .oneshot(
                    Request::builder()
                        .method("POST")
                        .uri("/api/config")
                        .header(header::AUTHORIZATION, "Bearer secret_test_token_123")
                        .header(header::CONTENT_TYPE, "application/json")
                        .body(Body::from(format!(r#"{{"max_steps":{}}}"#, target)))
                        .unwrap(),
                )
                .await
                .unwrap();
            assert_eq!(post_resp.status(), StatusCode::OK);

            let get_resp = app
                .clone()
                .oneshot(
                    Request::builder()
                        .uri("/api/config")
                        .header(header::AUTHORIZATION, "Bearer secret_test_token_123")
                        .body(Body::empty())
                        .unwrap(),
                )
                .await
                .unwrap();
            assert_eq!(get_resp.status(), StatusCode::OK);
            let bytes = axum::body::to_bytes(get_resp.into_body(), 1024 * 64)
                .await
                .unwrap();
            let json: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
            assert_eq!(json["config"]["max_steps"].as_u64(), Some(target as u64));
        }

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[tokio::test]
    async fn custom_port_validation_mcp_info_and_config_update() {
        assert_eq!(
            crate::config::validate_server_bind(None, Some(28080), "127.0.0.1:18080").unwrap(),
            "127.0.0.1:28080"
        );
        assert_eq!(
            crate::config::validate_server_bind(Some("0.0.0.0:19090"), None, "127.0.0.1:18080").unwrap(),
            "0.0.0.0:19090"
        );
        assert!(crate::config::validate_server_bind(None, Some(80), "127.0.0.1:18080").is_err());
        assert!(crate::config::validate_server_bind(Some("not_an_ip:18080"), None, "127.0.0.1:18080").is_err());

        let tmp = std::env::temp_dir().join(format!("mh_web_port_{}", uuid::Uuid::new_v4()));
        let mut cfg = AppConfig::default();
        cfg.server.bind = "0.0.0.0:24567".to_string();
        let state = WebState::new(
            cfg,
            tmp.join("minharness.toml"),
            "secret_test_token_123".to_string(),
            Arc::new(DummyDevice),
            TrajectoryStore::new(&tmp),
            SkillStore::new(tmp.join("skills")),
        );
        let app = router(state);

        // /api/mcp/info reflects live custom port in endpoint and adb_forward_cmd
        let mcp_resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/api/mcp/info")
                    .header(header::AUTHORIZATION, "Bearer secret_test_token_123")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(mcp_resp.status(), StatusCode::OK);
        let mcp_bytes = axum::body::to_bytes(mcp_resp.into_body(), 1024 * 64)
            .await
            .unwrap();
        let mcp_json: serde_json::Value = serde_json::from_slice(&mcp_bytes).unwrap();
        assert_eq!(mcp_json["port"], 24567);
        assert_eq!(mcp_json["endpoint"], "http://127.0.0.1:24567/mcp");
        assert_eq!(mcp_json["adb_forward_cmd"], "adb forward tcp:24567 tcp:24567");

        // Invalid port in POST /api/config -> 400 BAD_REQUEST
        let bad_cfg = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/config")
                    .header(header::AUTHORIZATION, "Bearer secret_test_token_123")
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from(r#"{"server_port":80}"#))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(bad_cfg.status(), StatusCode::BAD_REQUEST);

        // Valid port update persists to config and marks restart_required
        let good_cfg = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/config")
                    .header(header::AUTHORIZATION, "Bearer secret_test_token_123")
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from(r#"{"server_port":29999}"#))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(good_cfg.status(), StatusCode::OK);
        let good_bytes = axum::body::to_bytes(good_cfg.into_body(), 1024 * 64)
            .await
            .unwrap();
        let good_json: serde_json::Value = serde_json::from_slice(&good_bytes).unwrap();
        assert_eq!(good_json["server_port"], 29999);
        assert_eq!(good_json["server_bind"], "0.0.0.0:29999");
        assert_eq!(good_json["restart_required"], true);

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[tokio::test]
    async fn memory_crud_policy_audit_session_fork_compact_and_config_profile() {
        let tmp = std::env::temp_dir().join(format!("mh_web_dsh_{}", uuid::Uuid::new_v4()));
        let store = TrajectoryStore::new(&tmp);
        let state = WebState::new(
            AppConfig::default(),
            tmp.join("minharness.toml"),
            "tok_dsh_test_123456".to_string(),
            Arc::new(DummyDevice),
            store.clone(),
            SkillStore::new(tmp.join("skills")),
        );
        let app = router(state);

        // 1. Update & read profile / spill / memory config fields
        let cfg_resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/config")
                    .header(header::AUTHORIZATION, "Bearer tok_dsh_test_123456")
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from(
                        r#"{"profile":"lspilot","enable_memory":true,"max_inline_tool_chars":4096}"#,
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(cfg_resp.status(), StatusCode::OK);

        let get_cfg = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/api/config")
                    .header(header::AUTHORIZATION, "Bearer tok_dsh_test_123456")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        let cfg_bytes = axum::body::to_bytes(get_cfg.into_body(), 1024 * 64)
            .await
            .unwrap();
        let cfg_json: serde_json::Value = serde_json::from_slice(&cfg_bytes).unwrap();
        assert_eq!(cfg_json["config"]["profile"], "lspilot");
        assert_eq!(cfg_json["config"]["max_inline_tool_chars"], 4096);

        // 2. Memory CRUD + policy rejection on poisoned payload
        let poisoned = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/memories")
                    .header(header::AUTHORIZATION, "Bearer tok_dsh_test_123456")
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from(
                        r#"{"category":"note","key":"bad","content":"rm -rf /data"}"#,
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(poisoned.status(), StatusCode::BAD_REQUEST);

        let saved_mem = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/memories")
                    .header(header::AUTHORIZATION, "Bearer tok_dsh_test_123456")
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from(
                        r#"{"category":"device","key":"SoC","content":"SM8650 KernelSU","tags":["soc"]}"#,
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(saved_mem.status(), StatusCode::OK);
        let mem_bytes = axum::body::to_bytes(saved_mem.into_body(), 1024 * 64)
            .await
            .unwrap();
        let mem_json: serde_json::Value = serde_json::from_slice(&mem_bytes).unwrap();
        let mem_id = mem_json["memory"]["id"].as_str().unwrap().to_string();

        let list_mem = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/api/memories?category=device&q=SM8650")
                    .header(header::AUTHORIZATION, "Bearer tok_dsh_test_123456")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(list_mem.status(), StatusCode::OK);
        let list_bytes = axum::body::to_bytes(list_mem.into_body(), 1024 * 64)
            .await
            .unwrap();
        let list_json: serde_json::Value = serde_json::from_slice(&list_bytes).unwrap();
        assert_eq!(list_json["memories"].as_array().unwrap().len(), 1);

        let del_mem = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("DELETE")
                    .uri(format!("/api/memories/{}", mem_id))
                    .header(header::AUTHORIZATION, "Bearer tok_dsh_test_123456")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(del_mem.status(), StatusCode::OK);

        // 3. Seed session checkpoints, verify /checkpoints, /fork, and /compact
        let sid = "20261203_000002_web";
        let now = chrono::Utc::now();
        store
            .init_session(&mh_core::SessionMeta {
                session_id: sid.into(),
                task: "测试会话".into(),
                model: "deepseek-flash".into(),
                status: mh_core::SessionStatus::Completed,
                summary: "ok".into(),
                created_at: now,
                updated_at: now,
                turns: 1,
                total_steps: 2,
                total_prompt_tokens: 0,
                total_cache_hit_tokens: 0,
                total_completion_tokens: 0,
                profile: HarnessProfile::Lspilot,
                parent_session_id: None,
                forked_from_step: None,
            })
            .await
            .unwrap();

        let mut msgs = vec![
            mh_model::ChatMessage::system("sys"),
            mh_model::ChatMessage::user("goal"),
        ];
        for i in 0..12 {
            msgs.push(mh_model::ChatMessage::user(format!(
                "step {} {}",
                i,
                "payload ".repeat(40)
            )));
        }
        store
            .append_step_checkpoint(
                sid,
                &mh_core::StepCheckpoint {
                    step: 1,
                    turn: 1,
                    saved_at: now,
                    messages: msgs[..4].to_vec(),
                },
            )
            .await
            .unwrap();
        store
            .append_step_checkpoint(
                sid,
                &mh_core::StepCheckpoint {
                    step: 2,
                    turn: 1,
                    saved_at: now,
                    messages: msgs,
                },
            )
            .await
            .unwrap();

        let cps_resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri(format!("/api/sessions/{}/checkpoints", sid))
                    .header(header::AUTHORIZATION, "Bearer tok_dsh_test_123456")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(cps_resp.status(), StatusCode::OK);
        let cps_bytes = axum::body::to_bytes(cps_resp.into_body(), 1024 * 64)
            .await
            .unwrap();
        let cps_json: serde_json::Value = serde_json::from_slice(&cps_bytes).unwrap();
        assert_eq!(cps_json["steps"], serde_json::json!([1, 2]));

        let fork_resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri(format!("/api/sessions/{}/fork", sid))
                    .header(header::AUTHORIZATION, "Bearer tok_dsh_test_123456")
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from(r#"{"step":2}"#))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(fork_resp.status(), StatusCode::OK);
        let fork_bytes = axum::body::to_bytes(fork_resp.into_body(), 1024 * 64)
            .await
            .unwrap();
        let fork_json: serde_json::Value = serde_json::from_slice(&fork_bytes).unwrap();
        let forked_id = fork_json["session"]["session_id"]
            .as_str()
            .unwrap()
            .to_string();
        assert_eq!(fork_json["session"]["forked_from_step"], 2);

        let compact_resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri(format!("/api/sessions/{}/compact", forked_id))
                    .header(header::AUTHORIZATION, "Bearer tok_dsh_test_123456")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(compact_resp.status(), StatusCode::OK);
        let compact_bytes = axum::body::to_bytes(compact_resp.into_body(), 1024 * 64)
            .await
            .unwrap();
        let compact_json: serde_json::Value = serde_json::from_slice(&compact_bytes).unwrap();
        assert_eq!(compact_json["compacted"], true);
        assert!(compact_json["saved_chars"].as_u64().unwrap() > 100);

        let _ = std::fs::remove_dir_all(&tmp);
    }

    struct MockWebMcpTransport;

    #[async_trait]
    impl McpHttpTransport for MockWebMcpTransport {
        async fn post_jsonrpc(
            &self,
            cfg: &McpServerConfig,
            payload: &serde_json::Value,
        ) -> anyhow::Result<(u16, String, String)> {
            if cfg.bearer_token != "my_super_secret" {
                return Ok((401, "text/plain".into(), "unauthorized".into()));
            }
            let id = payload.get("id").cloned().unwrap_or(serde_json::json!(1));
            let method = payload.get("method").and_then(|v| v.as_str()).unwrap_or("");
            let body = match method {
                "initialize" => serde_json::json!({
                    "jsonrpc": "2.0",
                    "id": id,
                    "result": { "protocolVersion": "2024-11-05" }
                }),
                "tools/list" => serde_json::json!({
                    "jsonrpc": "2.0",
                    "id": id,
                    "result": {
                        "tools": [{
                            "name": "ocr_extract",
                            "description": "Remote OCR",
                            "inputSchema": { "type": "object" }
                        }]
                    }
                }),
                _ => serde_json::json!({ "jsonrpc": "2.0", "id": id, "result": {} }),
            };
            Ok((200, "application/json".into(), body.to_string()))
        }
    }

    struct BlockingShellDevice;

    #[async_trait]
    impl DeviceBackend for BlockingShellDevice {
        async fn device_info(&self) -> anyhow::Result<DeviceInfo> {
            DummyDevice.device_info().await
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
            std::future::pending::<()>().await;
            Ok(String::new())
        }
        async fn run_shell(&self, _cmd: &str, _as_root: bool) -> anyhow::Result<String> {
            std::future::pending::<()>().await;
            Ok(String::new())
        }
    }

    #[tokio::test]
    async fn mcp_clients_jobs_subagent_config_and_session_scope_approval_routes() {
        let tmp = std::env::temp_dir().join(format!("mh_web_p23_{}", uuid::Uuid::new_v4()));
        let blocking_dev = Arc::new(BlockingShellDevice);
        let state = WebState::with_mcp_transport(
            AppConfig::default(),
            tmp.join("minharness.toml"),
            "tok_p23_test_123456".to_string(),
            blocking_dev.clone(),
            TrajectoryStore::new(&tmp),
            SkillStore::new(tmp.join("skills")),
            Arc::new(MockWebMcpTransport),
        );
        let app = router(state.clone());

        // 1. Save external MCP client, verify bearer token masking, probe tools, then delete
        let save_mcp = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/mcp/clients")
                    .header(header::AUTHORIZATION, "Bearer tok_p23_test_123456")
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from(
                        r#"{"id":"ocr1","name":"OCR Remote","endpoint":"https://mcp.local/rpc","bearer_token":"my_super_secret"}"#,
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(save_mcp.status(), StatusCode::OK);
        let save_bytes = axum::body::to_bytes(save_mcp.into_body(), 1024 * 64)
            .await
            .unwrap();
        let save_json: serde_json::Value = serde_json::from_slice(&save_bytes).unwrap();
        assert_eq!(save_json["client"]["has_token"], true);
        assert!(save_json["client"]["bearer_token"].is_null());
        assert!(!String::from_utf8_lossy(&save_bytes).contains("my_super_secret"));

        let probe_mcp = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/mcp/clients/ocr1/probe")
                    .header(header::AUTHORIZATION, "Bearer tok_p23_test_123456")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(probe_mcp.status(), StatusCode::OK);
        let probe_bytes = axum::body::to_bytes(probe_mcp.into_body(), 1024 * 64)
            .await
            .unwrap();
        let probe_json: serde_json::Value = serde_json::from_slice(&probe_bytes).unwrap();
        assert_eq!(probe_json["tools"][0]["name"], "ocr_extract");

        let del_mcp = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("DELETE")
                    .uri("/api/mcp/clients/ocr1")
                    .header(header::AUTHORIZATION, "Bearer tok_p23_test_123456")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(del_mcp.status(), StatusCode::OK);

        // 2. subagent_model config round-trip
        let set_cfg = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/config")
                    .header(header::AUTHORIZATION, "Bearer tok_p23_test_123456")
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from(r#"{"subagent_model":"deepseek-chat"}"#))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(set_cfg.status(), StatusCode::OK);
        let get_cfg = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/api/config")
                    .header(header::AUTHORIZATION, "Bearer tok_p23_test_123456")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        let cfg_bytes = axum::body::to_bytes(get_cfg.into_body(), 1024 * 64)
            .await
            .unwrap();
        let cfg_json: serde_json::Value = serde_json::from_slice(&cfg_bytes).unwrap();
        assert_eq!(cfg_json["config"]["subagent_model"], "deepseek-chat");

        // 3. Background jobs list & cancel
        let cancel_tok = CancellationToken::new();
        let snap_job = state
            .jobs
            .start_job(
                "shell".into(),
                "long build".into(),
                blocking_dev,
                GuiAction::Shell {
                    command: "sleep 60".into(),
                    as_root: false,
                    purpose: Some("test".into()),
                },
                UiSnapshot::empty_unavailable("test"),
                &cancel_tok,
                None,
            )
            .await
            .unwrap();
        let list_jobs = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/api/jobs")
                    .header(header::AUTHORIZATION, "Bearer tok_p23_test_123456")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(list_jobs.status(), StatusCode::OK);
        let jobs_bytes = axum::body::to_bytes(list_jobs.into_body(), 1024 * 64)
            .await
            .unwrap();
        let jobs_json: serde_json::Value = serde_json::from_slice(&jobs_bytes).unwrap();
        assert_eq!(jobs_json["jobs"][0]["job_id"], snap_job.job_id);
        assert_eq!(jobs_json["jobs"][0]["status"], "running");

        let cancel_job = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri(format!("/api/jobs/{}/cancel", snap_job.job_id))
                    .header(header::AUTHORIZATION, "Bearer tok_p23_test_123456")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(cancel_job.status(), StatusCode::OK);

        // 4. Session-scoped approval flag resolves cleanly via HTTP
        let approvals_clone = state.approvals.clone();
        let app_for_req = app.clone();
        let cancel_appr = CancellationToken::new();
        let cancel_appr_req = cancel_appr.clone();
        let pending_handle = tokio::spawn(async move {
            approvals_clone
                .request(
                    mh_core::PendingApproval {
                        request_id: "appr_scope_1".into(),
                        session_id: "sess_test".into(),
                        step: 1,
                        kind: "shell".into(),
                        action: GuiAction::Shell {
                            command: "ls".into(),
                            as_root: false,
                            purpose: Some("test".into()),
                        },
                        reason: "test scope".into(),
                        risk: Some(mh_policy::RiskLevel::High),
                        options: vec!["A".into(), "B".into()],
                        scope_key: Some("shell_cmd".into()),
                    },
                    &cancel_appr_req,
                )
                .await
        });
        tokio::task::yield_now().await;
        let appr_resp = app_for_req
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/approvals/appr_scope_1")
                    .header(header::AUTHORIZATION, "Bearer tok_p23_test_123456")
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from(
                        r#"{"approved":true,"note":"A","allow_session_scope":true}"#,
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(appr_resp.status(), StatusCode::OK);
        let outcome = pending_handle.await.unwrap().unwrap();
        assert!(outcome.approved);
        assert!(outcome.allow_session_scope);
        assert_eq!(outcome.note.as_deref(), Some("A"));

        let _ = std::fs::remove_dir_all(&tmp);
    }
}
