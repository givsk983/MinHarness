use super::state::{build_model_factory, ActiveTask, GuiLane, WebState};
use axum::{
    body::Bytes,
    extract::{
        ws::{Message, WebSocket, WebSocketUpgrade},
        Path, State,
    },
    http::StatusCode,
    response::{
        sse::{Event, KeepAlive, Sse},
        IntoResponse,
    },
    Json,
};
use futures_util::{stream, SinkExt, Stream, StreamExt};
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

// === SSE / Tasks / Approvals / WebSocket ===

pub(super) async fn sse_handler(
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
            && running.values().any(|t| t.gui_lane == GuiLane::VirtualDisplay)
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
            && running.values().any(|t| t.gui_lane == GuiLane::VirtualDisplay)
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
                task: task_text.clone(),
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
        .with_scheduler(st_clone.scheduler.clone(), st_clone.scheduler_notify.clone())
        .with_model_factory(build_model_factory(cfg_snapshot.clone()))
        .with_resource_locks(st_clone.resource_locks.clone());
        info!(
            session_id = %sid_for_cleanup,
            task = %task_text,
            continue_session = ?continue_sid,
            virtual_display = run_opts.virtual_display,
            exclusive_gui = exclusive_gui,
            "starting agent task via api"
        );
        if let Err(err) = runner
            .run_with_options_and_steer(&task_text, run_opts, Some(steer_rx), cancel)
            .await
        {
            error!(error = %err, session_id = %sid_for_cleanup, "agent task errored");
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

#[derive(Deserialize, Default)]
pub(super) struct StopTaskReq {
    session_id: Option<String>,
    #[serde(default)]
    all: bool,
}

pub(super) async fn stop_task_handler(
    State(st): State<Arc<WebState>>,
    body: Bytes,
) -> impl IntoResponse {
    let req: StopTaskReq = if body.is_empty() {
        StopTaskReq::default()
    } else {
        serde_json::from_slice(&body).unwrap_or_default()
    };
    let target_sid = req.session_id.filter(|s| !s.trim().is_empty());
    let mut stopped_ids = Vec::new();
    {
        let guard = st.running_tasks.read().await;
        if let Some(ref sid) = target_sid {
            if let Some(task) = guard.get(sid) {
                task.cancel.cancel();
                stopped_ids.push(sid.clone());
            }
        } else {
            let _ = req.all;
            for (sid, task) in guard.iter() {
                task.cancel.cancel();
                stopped_ids.push(sid.clone());
            }
        }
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
    let guard = st.running_tasks.read().await;
    let Some(task) = guard.get(&session_id) else {
        return (
            StatusCode::NOT_FOUND,
            Json(serde_json::json!({ "ok": false, "error": "session is not running" })),
        );
    };
    match task.steer_tx.send(text) {
        Ok(()) => (
            StatusCode::ACCEPTED,
            Json(serde_json::json!({ "ok": true, "session_id": session_id })),
        ),
        Err(_) => (
            StatusCode::GONE,
            Json(serde_json::json!({ "ok": false, "error": "task steer channel closed" })),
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
) -> impl IntoResponse {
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
