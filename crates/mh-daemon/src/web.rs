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
    routing::{get, post},
    Json, Router,
};
use futures_util::{stream, SinkExt, Stream, StreamExt};
use mh_android::{DeviceBackend, KillSwitchHub};
use mh_core::{
    events::{HarnessEvent, TimestampedEvent},
    AgentRunner, ApprovalBroker, ApprovalOutcome, TrajectoryStore,
};
use mh_model::OpenAiCompatProvider;
use mh_policy::{PolicyConfig, PolicyEngine, PolicyMode};
use serde::{Deserialize, Serialize};
use std::convert::Infallible;
use std::path::PathBuf;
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
    pub approvals: Arc<ApprovalBroker>,
    pub killswitch: Arc<KillSwitchHub>,
    pub events_tx: broadcast::Sender<TimestampedEvent>,
    active_task: Mutex<Option<ActiveTask>>,
}

impl WebState {
    pub fn new(
        cfg: AppConfig,
        config_path: PathBuf,
        auth_token: String,
        device: Arc<dyn DeviceBackend>,
        store: TrajectoryStore,
    ) -> Arc<Self> {
        let killswitch = KillSwitchHub::start(cfg.policy.enable_volume_killswitch);
        let (events_tx, _) = broadcast::channel(512);
        Arc::new(Self {
            cfg: RwLock::new(cfg),
            config_path,
            auth_token,
            device,
            store,
            approvals: Arc::new(ApprovalBroker::new()),
            killswitch,
            events_tx,
            active_task: Mutex::new(None),
        })
    }
}

pub fn router(state: Arc<WebState>) -> Router {
    let protected = Router::new()
        .route("/api/device", get(device_handler))
        .route("/api/observe", get(observe_handler))
        .route("/api/status", get(status_handler))
        .route("/api/config", get(get_config_handler).post(update_config_handler))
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

/// Enforces Bearer / Header / Query Token auth + Origin anti-CSRF check on all privileged endpoints.
async fn auth_middleware(
    State(st): State<Arc<WebState>>,
    req: Request,
    next: Next,
) -> Response {
    // 1. Reject cross-origin browser requests (blocks CSRF / DNS-rebinding from malicious webpages)
    if let Some(origin) = req.headers().get(header::ORIGIN).and_then(|v| v.to_str().ok()) {
        if !is_allowed_local_origin(origin) {
            warn!(origin = %origin, "rejected cross-origin request to MinHarness daemon");
            return (
                StatusCode::FORBIDDEN,
                Json(serde_json::json!({ "ok": false, "error": "forbidden origin" })),
            )
                .into_response();
        }
    }

    // 2. Verify shared secret token (constant-time comparison)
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
        if let Some(tok) = auth.strip_prefix("Bearer ").or_else(|| auth.strip_prefix("bearer ")) {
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
    model: String,
    reasoning_effort: String,
    provider_dialect: String,
    mode: PolicyMode,
    has_api_key: bool,
    enable_vision: bool,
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

    let pending = st.approvals.list_pending().await;
    let cfg = st.cfg.read().await;
    Json(StatusResp {
        running,
        active_task,
        active_session_id,
        model: cfg.model.model.clone(),
        reasoning_effort: mh_model::normalize_reasoning_effort(&cfg.model.reasoning_effort)
            .to_string(),
        provider_dialect: mh_model::normalize_provider_dialect(&cfg.model.provider_dialect)
            .to_string(),
        mode: cfg.policy.mode,
        has_api_key: !cfg.model.api_key.trim().is_empty(),
        enable_vision: cfg.agent.enable_vision,
        pending_approvals: pending,
    })
}

#[derive(Serialize)]
struct ConfigView {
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
    capture_screenshots: bool,
    enable_dex_bridge: bool,
    github_proxy: String,
    enable_volume_killswitch: bool,
    full_auto_protect_payments: bool,
    max_sessions: usize,
}

async fn get_config_handler(State(st): State<Arc<WebState>>) -> impl IntoResponse {
    let cfg = st.cfg.read().await;
    let key = cfg.model.api_key.trim();
    let preview = if key.len() > 10 {
        format!("{}...{}", &key[..6], &key[key.len() - 4..])
    } else if !key.is_empty() {
        "***".to_string()
    } else {
        String::new()
    };
    Json(serde_json::json!({
        "ok": true,
        "config": ConfigView {
            base_url: cfg.model.base_url.clone(),
            model: cfg.model.model.clone(),
            reasoning_effort: mh_model::normalize_reasoning_effort(&cfg.model.reasoning_effort).to_string(),
            provider_dialect: mh_model::normalize_provider_dialect(&cfg.model.provider_dialect).to_string(),
            has_api_key: !key.is_empty(),
            api_key_preview: preview,
            mode: cfg.policy.mode,
            max_steps: cfg.agent.max_steps,
            settle_delay_ms: cfg.agent.settle_delay_ms,
            include_shell_tool: cfg.agent.include_shell_tool,
            enable_vision: cfg.agent.enable_vision,
            enable_streaming: cfg.agent.enable_streaming,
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
    if let Some(u) = req.base_url.filter(|s| !s.trim().is_empty()) {
        cfg.model.base_url = u.trim().to_string();
    }
    if let Some(m) = req.model.filter(|s| !s.trim().is_empty()) {
        cfg.model.model = m.trim().to_string();
    }
    if let Some(re) = req.reasoning_effort.filter(|s| !s.trim().is_empty()) {
        cfg.model.reasoning_effort = mh_model::normalize_reasoning_effort(&re).to_string();
    }
    if let Some(pd) = req.provider_dialect.filter(|s| !s.trim().is_empty()) {
        cfg.model.provider_dialect = mh_model::normalize_provider_dialect(&pd).to_string();
    }
    if let Some(k) = req.api_key.filter(|s| !s.trim().is_empty()) {
        cfg.model.api_key = k.trim().to_string();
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

    match toml::to_string_pretty(&*cfg) {
        Ok(toml_text) => {
            if let Some(parent) = st.config_path.parent() {
                if !parent.as_os_str().is_empty() {
                    let _ = tokio::fs::create_dir_all(parent).await;
                }
            }
            if let Err(err) = tokio::fs::write(&st.config_path, toml_text).await {
                return (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    Json(serde_json::json!({ "ok": false, "error": format!("failed to save config: {}", err) })),
                );
            }
            (StatusCode::OK, Json(serde_json::json!({ "ok": true })))
        }
        Err(err) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(serde_json::json!({ "ok": false, "error": err.to_string() })),
        ),
    }
}

/// Server-Sent Events stream for lightweight native mobile clients (Android App / Overlay).
async fn sse_handler(
    State(st): State<Arc<WebState>>,
) -> Sse<impl Stream<Item = Result<Event, Infallible>>> {
    let rx = st.events_tx.subscribe();
    let stream = stream::unfold(rx, |mut rx| async move {
        loop {
            match rx.recv().await {
                Ok(ev) => {
                    if let Ok(json) = serde_json::to_string(&ev) {
                        return Some((Ok(Event::default().data(json)), rx));
                    }
                }
                Err(broadcast::error::RecvError::Lagged(_)) => continue,
                Err(broadcast::error::RecvError::Closed) => return None,
            }
        }
    });
    Sse::new(stream).keep_alive(KeepAlive::new().interval(Duration::from_secs(15)))
}

#[derive(Deserialize)]
struct StartTaskReq {
    task: String,
    /// Optional existing session_id to continue in multi-turn conversation mode!
    session_id: Option<String>,
    model: Option<String>,
    reasoning_effort: Option<String>,
    mode: Option<PolicyMode>,
    max_steps: Option<u32>,
    enable_vision: Option<bool>,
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
    let mut model_cfg = cfg_snapshot.to_model_config();
    if let Some(m) = req.model.filter(|s| !s.trim().is_empty()) {
        model_cfg.model = m;
    }
    if let Some(re) = req.reasoning_effort.filter(|s| !s.trim().is_empty()) {
        model_cfg.reasoning_effort = mh_model::normalize_reasoning_effort(&re).to_string();
    }
    let model = match OpenAiCompatProvider::new(model_cfg) {
        Ok(m) => Arc::new(m),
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
    st.killswitch.set_enabled(cfg_snapshot.policy.enable_volume_killswitch);
    st.killswitch.bind_task(cancel.clone()).await;

    let continue_sid = req.session_id.filter(|s| !s.trim().is_empty());
    let tracked_sid = Arc::new(RwLock::new(continue_sid.clone()));

    // Observe the first SessionStarted/TurnStarted event to record active_session_id
    {
        let mut rx = st.events_tx.subscribe();
        let sid_slot = tracked_sid.clone();
        let track_cancel = cancel.clone();
        tokio::spawn(async move {
            loop {
                tokio::select! {
                    _ = track_cancel.cancelled() => break,
                    ev = rx.recv() => {
                        if let Ok(e) = ev {
                            if matches!(e.event, HarnessEvent::SessionStarted { .. } | HarnessEvent::TurnStarted { .. }) {
                                *sid_slot.write().await = Some(e.session_id);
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
        );
        info!(
            task = %task_text,
            continue_session = ?continue_sid,
            "starting agent task via api"
        );
        if let Err(err) = runner
            .run_with_session(&task_text, continue_sid.as_deref(), cancel)
            .await
        {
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
        async fn execute_action(&self, _action: &GuiAction, _snap: &UiSnapshot) -> anyhow::Result<String> {
            Ok("ok".into())
        }
        async fn run_shell(&self, _cmd: &str, _as_root: bool) -> anyhow::Result<String> {
            Ok(String::new())
        }
    }

    #[tokio::test]
    async fn enforces_bearer_token_and_blocks_cross_origin_requests() {
        let tmp = std::env::temp_dir().join(format!("mh_web_test_{}", uuid::Uuid::new_v4()));
        let state = WebState::new(
            AppConfig::default(),
            tmp.join("minharness.toml"),
            "secret_test_token_123".to_string(),
            Arc::new(DummyDevice),
            TrajectoryStore::new(&tmp),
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

        // 3. /api/status with valid Bearer token -> 200 OK
        let r_auth = app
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
        assert_eq!(r_auth.status(), StatusCode::OK);

        // 4. Cross-origin request even WITH token -> 403 Forbidden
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
