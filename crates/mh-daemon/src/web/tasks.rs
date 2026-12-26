use super::pairing::AuthPrincipal;
use super::state::{build_model_factory, ActiveTask, GuiLane, SteerError, WebState};
use axum::{
    body::Bytes,
    extract::{
        ws::{Message, WebSocket, WebSocketUpgrade},
        Extension, Path, State,
    },
    http::StatusCode,
    response::{
        sse::{Event, KeepAlive, Sse},
        IntoResponse, Response,
    },
    Json,
};
use futures_util::{stream, SinkExt, StreamExt};
use mh_core::{
    AgentRunner, ApprovalOutcome, HarnessProfile, ObserveMode, RunOptions, TaskAttachment,
};
use mh_model::build_provider;
use mh_policy::{PolicyConfig, PolicyEngine, PolicyMode};
use serde::Deserialize;
use std::convert::Infallible;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::{broadcast, mpsc, RwLock};
use tokio_util::sync::CancellationToken;
use tracing::{error, info};

fn policy_mode_rank(mode: PolicyMode) -> u8 {
    match mode {
        PolicyMode::ObserveOnly => 0,
        PolicyMode::SafeGui => 1,
        PolicyMode::FullAuto => 2,
    }
}

fn resolve_stream_guard(
    st: &WebState,
    principal: Option<&AuthPrincipal>,
) -> Result<Option<(CancellationToken, tokio::time::Instant)>, StatusCode> {
    match principal {
        Some(AuthPrincipal::Master) => Ok(None),
        Some(AuthPrincipal::PairedSession(v)) => {
            let Some((cancel, expires_at)) = st.pairing.session_lifecycle(&v.session_id) else {
                return Err(StatusCode::UNAUTHORIZED);
            };
            let rem = (expires_at - chrono::Utc::now())
                .to_std()
                .unwrap_or(Duration::ZERO);
            if rem.is_zero() {
                cancel.cancel();
                return Err(StatusCode::UNAUTHORIZED);
            }
            Ok(Some((cancel, tokio::time::Instant::now() + rem)))
        }
        None => Err(StatusCode::UNAUTHORIZED),
    }
}

// === SSE / Tasks / Approvals / WebSocket ===

pub(super) async fn sse_handler(
    State(st): State<Arc<WebState>>,
    principal: Option<Extension<AuthPrincipal>>,
) -> Response {
    let guard = match resolve_stream_guard(&st, principal.as_ref().map(|e| &e.0)) {
        Ok(g) => g,
        Err(code) => {
            return (
                code,
                Json(serde_json::json!({
                    "ok": false,
                    "error": "paired session revoked or expired"
                })),
            )
                .into_response();
        }
    };
    let rx = st.events_tx.subscribe();
    let stream = stream::unfold(
        (rx, true, guard),
        |(mut rx, send_hello, guard)| async move {
            if let Some((ref cancel, deadline)) = guard {
                if cancel.is_cancelled() || tokio::time::Instant::now() >= deadline {
                    return None;
                }
            }
            if send_hello {
                return Some((
                    Ok::<Event, Infallible>(Event::default().comment("connected")),
                    (rx, false, guard),
                ));
            }
            loop {
                match guard {
                    Some((ref cancel, deadline)) => {
                        tokio::select! {
                            biased;
                            _ = cancel.cancelled() => return None,
                            _ = tokio::time::sleep_until(deadline) => return None,
                            res = rx.recv() => match res {
                                Ok(ev) => {
                                    if let Ok(json) = serde_json::to_string(&ev) {
                                        return Some((Ok(Event::default().data(json)), (rx, false, guard)));
                                    }
                                }
                                Err(broadcast::error::RecvError::Lagged(_)) => continue,
                                Err(broadcast::error::RecvError::Closed) => return None,
                            }
                        }
                    }
                    None => match rx.recv().await {
                        Ok(ev) => {
                            if let Ok(json) = serde_json::to_string(&ev) {
                                return Some((Ok(Event::default().data(json)), (rx, false, guard)));
                            }
                        }
                        Err(broadcast::error::RecvError::Lagged(_)) => continue,
                        Err(broadcast::error::RecvError::Closed) => return None,
                    },
                }
            }
        },
    );
    Sse::new(stream)
        .keep_alive(KeepAlive::new().interval(Duration::from_secs(10)))
        .into_response()
}

#[derive(Deserialize)]
pub(super) struct StartTaskReq {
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
    #[serde(default)]
    observe_mode: Option<ObserveMode>,
    #[serde(default)]
    attachments: Vec<TaskAttachment>,
}

pub(crate) struct StartTaskParams {
    pub task: String,
    pub new_session_id: Option<String>,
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
    pub observe_mode: Option<ObserveMode>,
    pub attachments: Vec<TaskAttachment>,
    pub max_prompt_tokens: Option<u64>,
    pub approval_timeout_secs: Option<u64>,
}

pub(crate) async fn spawn_agent_task(
    st: &Arc<WebState>,
    req: StartTaskParams,
) -> std::result::Result<
    (Arc<RwLock<Option<String>>>, tokio::task::JoinHandle<()>),
    (StatusCode, String),
> {
    let task_text = req.task.trim().to_string();
    if task_text.is_empty() {
        return Err((StatusCode::BAD_REQUEST, "task cannot be empty".to_string()));
    }

    let cfg_snapshot = st.cfg.read().await.clone();
    let mut agent_cfg = cfg_snapshot.to_agent_config();
    if let Some(ms) = req.max_steps {
        agent_cfg.max_steps = ms;
    }
    if let Some(ev) = req.enable_vision {
        agent_cfg.enable_vision = ev;
    }

    let effective_profile = req.profile.unwrap_or(agent_cfg.profile);
    let effective_observe = req.observe_mode.unwrap_or(agent_cfg.observe_mode);
    let exclusive_gui = req.virtual_display
        || (!matches!(effective_observe, ObserveMode::Lazy)
            && !(matches!(effective_observe, ObserveMode::Auto)
                && effective_profile.prefers_lazy_observe()));
    let gui_lane = if req.virtual_display {
        GuiLane::VirtualDisplay
    } else if exclusive_gui {
        GuiLane::MainDisplay
    } else {
        GuiLane::None
    };

    let continue_sid = req.session_id.filter(|s| !s.trim().is_empty());
    let effective_sid = continue_sid
        .clone()
        .or(req.new_session_id)
        .unwrap_or_else(|| uuid::Uuid::new_v4().to_string());

    {
        let running = st.running_tasks.read().await;
        if running.contains_key(&effective_sid) {
            return Err((
                StatusCode::CONFLICT,
                "this session is already running; steer or stop it first".to_string(),
            ));
        }
        if gui_lane == GuiLane::MainDisplay
            && running.values().any(|t| t.gui_lane == GuiLane::MainDisplay)
        {
            return Err((
                StatusCode::CONFLICT,
                "a Main Display GUI task is already running; stop it first, use VirtualDisplay, or use Assistant profile"
                    .to_string(),
            ));
        }
        if gui_lane == GuiLane::VirtualDisplay
            && running
                .values()
                .any(|t| t.gui_lane == GuiLane::VirtualDisplay)
        {
            return Err((
                StatusCode::CONFLICT,
                "a VirtualDisplay GUI task is already running; stop it first".to_string(),
            ));
        }
    }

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

    let cancel = CancellationToken::new();
    let (steer_tx, steer_rx) = mpsc::unbounded_channel();
    let started_at = chrono::Utc::now();

    let session = st
        .store
        .prepare_session(effective_sid.clone(), continue_sid.is_some())
        .await
        .map_err(|err| (StatusCode::CONFLICT, err.to_string()))?;

    let should_bind_killswitch = {
        let mut running = st.running_tasks.write().await;
        if running.contains_key(&effective_sid) {
            return Err((
                StatusCode::CONFLICT,
                "this session is already running; steer or stop it first".to_string(),
            ));
        }
        if gui_lane == GuiLane::MainDisplay
            && running.values().any(|t| t.gui_lane == GuiLane::MainDisplay)
        {
            return Err((
                StatusCode::CONFLICT,
                "a Main Display GUI task is already running; stop it first, use VirtualDisplay, or use Assistant profile"
                    .to_string(),
            ));
        }
        if gui_lane == GuiLane::VirtualDisplay
            && running
                .values()
                .any(|t| t.gui_lane == GuiLane::VirtualDisplay)
        {
            return Err((
                StatusCode::CONFLICT,
                "a VirtualDisplay GUI task is already running; stop it first".to_string(),
            ));
        }
        let has_main = running.values().any(|t| t.gui_lane == GuiLane::MainDisplay);
        let has_vdisp = running
            .values()
            .any(|t| t.gui_lane == GuiLane::VirtualDisplay);
        running.insert(
            effective_sid.clone(),
            ActiveTask {
                session_id: effective_sid.clone(),
                task: mh_policy::redact_record_text(&task_text),
                cancel: cancel.clone(),
                steer_tx,
                started_at,
                virtual_display: req.virtual_display,
                exclusive_gui,
                gui_lane,
            },
        );
        match gui_lane {
            GuiLane::MainDisplay => true,
            GuiLane::VirtualDisplay => !has_main,
            GuiLane::None => !has_main && !has_vdisp,
        }
    };

    st.killswitch
        .set_enabled(cfg_snapshot.policy.enable_volume_killswitch);
    if should_bind_killswitch {
        st.killswitch.bind_task(cancel.clone()).await;
    }

    *st.last_session_id.write().await = Some(effective_sid.clone());
    let tracked_sid = Arc::new(RwLock::new(Some(effective_sid.clone())));

    let run_opts = RunOptions {
        continue_session_id: continue_sid.clone(),
        session_id_override: Some(effective_sid.clone()),
        skill_ids: req.skill_ids,
        practice_skill_id: req.practice_skill_id.filter(|s| !s.trim().is_empty()),
        virtual_display: req.virtual_display,
        profile: req.profile,
        observe_mode: req.observe_mode,
        attachments: req.attachments,
        max_prompt_tokens: req.max_prompt_tokens,
        approval_timeout_secs: req.approval_timeout_secs,
        offline_only: false,
        privacy_force_local: false,
    };

    let st_clone = st.clone();
    let sid_for_cleanup = effective_sid.clone();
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
        .with_ssh_hosts(st_clone.ssh_hosts.clone())
        .with_scheduler(
            st_clone.scheduler.clone(),
            st_clone.scheduler_notify.clone(),
        )
        .with_model_factory(build_model_factory(cfg_snapshot.clone()))
        .with_local_health_cache(st_clone.local_health_cache.clone())
        .with_cloud_health_tracker(st_clone.cloud_health_tracker.clone())
        .with_resource_locks(st_clone.resource_locks.clone());
        info!(
            session_id = %sid_for_cleanup,
            continue_session = ?continue_sid,
            virtual_display = run_opts.virtual_display,
            exclusive_gui = exclusive_gui,
            "starting agent task via api"
        );
        if runner
            .run_prepared_with_steer_receipts(session, &task_text, run_opts, steer_rx, cancel)
            .await
            .is_err()
        {
            error!(session_id = %sid_for_cleanup, "agent task errored");
            // Storage itself may be unavailable. Close live subscribers without
            // writing to a possibly damaged session or exposing raw I/O errors.
            let _ = st_clone
                .events_tx
                .send(mh_core::TrajectoryStore::make_event(
                    &sid_for_cleanup,
                    mh_core::events::HarnessEvent::SessionFinished {
                        status: mh_core::SessionStatus::Failed,
                        summary: "会话记录写入失败，请检查存储后再继续".into(),
                        total_steps: 0,
                        total_prompt_tokens: 0,
                        total_cache_hit_tokens: 0,
                        total_completion_tokens: 0,
                        action_cards: Vec::new(),
                    },
                ));
        }
        let next_cancel = {
            let mut map = st_clone.running_tasks.write().await;
            map.remove(&sid_for_cleanup);
            map.values()
                .find(|t| t.gui_lane == GuiLane::MainDisplay)
                .or_else(|| map.values().find(|t| t.gui_lane == GuiLane::VirtualDisplay))
                .or_else(|| map.values().next())
                .map(|t| t.cancel.clone())
        };
        if let Some(tok) = next_cancel {
            st_clone.killswitch.bind_task(tok).await;
        } else {
            st_clone.killswitch.clear_task().await;
        }
    });

    Ok((tracked_sid, handle))
}

pub(super) async fn start_task_handler(
    State(st): State<Arc<WebState>>,
    principal: Option<Extension<AuthPrincipal>>,
    Json(req): Json<StartTaskReq>,
) -> impl IntoResponse {
    let is_master = matches!(
        principal.as_ref().map(|e| &e.0),
        Some(AuthPrincipal::Master)
    );
    if !is_master {
        if let Some(requested_mode) = req.mode {
            let current_mode = st.cfg.read().await.policy.mode;
            if policy_mode_rank(requested_mode) > policy_mode_rank(current_mode) {
                return (
                    StatusCode::FORBIDDEN,
                    Json(serde_json::json!({
                        "ok": false,
                        "error": "master auth token required to escalate policy mode"
                    })),
                );
            }
        }
    }
    match spawn_agent_task(
        &st,
        StartTaskParams {
            task: req.task,
            new_session_id: None,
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
            observe_mode: req.observe_mode,
            attachments: req.attachments,
            max_prompt_tokens: None,
            approval_timeout_secs: None,
        },
    )
    .await
    {
        Ok((sid_slot, _)) => {
            let sid = sid_slot.read().await.clone();
            (
                StatusCode::ACCEPTED,
                Json(serde_json::json!({ "ok": true, "session_id": sid })),
            )
        }
        Err((code, msg)) => (code, Json(serde_json::json!({ "ok": false, "error": msg }))),
    }
}

// Externally tagged JSON requires exactly one key. Never default to global stop.
#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
enum StopTaskReq {
    SessionId(String),
    All(bool),
}

pub(super) async fn stop_task_handler(
    State(st): State<Arc<WebState>>,
    body: Bytes,
) -> impl IntoResponse {
    let target = match serde_json::from_slice::<StopTaskReq>(&body) {
        Ok(StopTaskReq::SessionId(id)) if !id.is_empty() && id.trim() == id && id != "null" => {
            Some(id)
        }
        Ok(StopTaskReq::All(true)) => None,
        _ => {
            return (
                StatusCode::BAD_REQUEST,
                Json(serde_json::json!({"ok": false, "error": "expected session_id or all:true"})),
            );
        }
    };
    let stopped_ids = st.stop_running_task(target.as_deref()).await;
    if target.is_some() && stopped_ids.is_empty() {
        return (
            StatusCode::NOT_FOUND,
            Json(serde_json::json!({"ok": false, "error": "task no longer running"})),
        );
    }
    (
        StatusCode::OK,
        Json(serde_json::json!({
            "ok": true,
            "stopped": !stopped_ids.is_empty(),
            "stopped_sessions": stopped_ids,
        })),
    )
}

#[derive(Deserialize)]
pub(super) struct SteerTaskReq {
    text: String,
}

pub(super) async fn steer_task_handler(
    State(st): State<Arc<WebState>>,
    Path(session_id): Path<String>,
    Json(req): Json<SteerTaskReq>,
) -> impl IntoResponse {
    let text = req.text.trim().to_string();
    if text.is_empty() {
        return (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({ "ok": false, "error": "steer text cannot be empty" })),
        );
    }
    match st.steer_running_task(&session_id, text).await {
        Ok(queued) => {
            let result = serde_json::json!({
                "ok": true, "session_id": session_id, "steer_id": queued.id, "status": "queued"
            });
            tokio::spawn(async move { queued.report(&st, &session_id).await });
            (StatusCode::ACCEPTED, Json(result))
        }
        Err(SteerError::NotRunning) => (
            StatusCode::NOT_FOUND,
            Json(
                serde_json::json!({ "ok": false, "status": "undelivered", "error": "session is not running" }),
            ),
        ),
        Err(SteerError::Closed) => (
            StatusCode::GONE,
            Json(
                serde_json::json!({ "ok": false, "status": "undelivered", "error": "task steer channel closed" }),
            ),
        ),
    }
}

#[derive(Deserialize)]
pub(super) struct ResolveApprovalReq {
    approved: bool,
    note: Option<String>,
    #[serde(default)]
    allow_session_scope: bool,
}

pub(super) async fn resolve_approval_handler(
    State(st): State<Arc<WebState>>,
    Path(id): Path<String>,
    Json(req): Json<ResolveApprovalReq>,
) -> impl IntoResponse {
    if st
        .approvals
        .resolve(
            &id,
            ApprovalOutcome {
                approved: req.approved,
                note: req.note,
                allow_session_scope: req.allow_session_scope,
            },
        )
        .await
    {
        (StatusCode::OK, Json(serde_json::json!({ "ok": true })))
    } else {
        (
            StatusCode::NOT_FOUND,
            Json(serde_json::json!({
                "ok": false,
                "error": "approval request not found or expired"
            })),
        )
    }
}

pub(super) async fn ws_handler(
    ws: WebSocketUpgrade,
    State(st): State<Arc<WebState>>,
    principal: Option<Extension<AuthPrincipal>>,
) -> Response {
    let guard = match resolve_stream_guard(&st, principal.as_ref().map(|e| &e.0)) {
        Ok(g) => g,
        Err(code) => {
            return (
                code,
                Json(serde_json::json!({
                    "ok": false,
                    "error": "paired session revoked or expired"
                })),
            )
                .into_response();
        }
    };
    ws.on_upgrade(move |socket| handle_ws(socket, st, guard))
        .into_response()
}

async fn handle_ws(
    socket: WebSocket,
    st: Arc<WebState>,
    guard: Option<(CancellationToken, tokio::time::Instant)>,
) {
    let (mut sender, mut receiver) = socket.split();
    let mut rx = st.events_tx.subscribe();
    let done = CancellationToken::new();
    let done_send = done.clone();
    let send_guard = guard.clone();

    let send_task = tokio::spawn(async move {
        loop {
            match send_guard {
                Some((ref cancel, deadline)) => {
                    tokio::select! {
                        biased;
                        _ = done_send.cancelled() => break,
                        _ = cancel.cancelled() => {
                            let _ = sender.send(Message::Close(None)).await;
                            break;
                        }
                        _ = tokio::time::sleep_until(deadline) => {
                            let _ = sender.send(Message::Close(None)).await;
                            break;
                        }
                        res = rx.recv() => match res {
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
                }
                None => {
                    tokio::select! {
                        biased;
                        _ = done_send.cancelled() => break,
                        res = rx.recv() => match res {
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
                }
            }
        }
    });

    loop {
        match guard {
            Some((ref cancel, deadline)) => {
                tokio::select! {
                    biased;
                    _ = cancel.cancelled() => break,
                    _ = tokio::time::sleep_until(deadline) => break,
                    msg = receiver.next() => match msg {
                        Some(Ok(Message::Close(_))) | None => break,
                        Some(Ok(_)) => continue,
                        Some(Err(_)) => break,
                    }
                }
            }
            None => match receiver.next().await {
                Some(Ok(Message::Close(_))) | None => break,
                Some(Ok(_)) => continue,
                Some(Err(_)) => break,
            },
        }
    }
    done.cancel();
    let _ = send_task.await;
}
