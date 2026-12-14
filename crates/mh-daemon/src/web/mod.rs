mod routes_ai;
mod routes_channels;
mod routes_device;
mod routes_remote;
mod routes_scheduler;
mod routes_workspace;
mod state;
mod tasks;
#[cfg(test)]
mod tests;

pub use state::WebState;
pub(crate) use state::build_model_factory;
pub(crate) use tasks::{spawn_agent_task, StartTaskParams};

use axum::{
    extract::{Request, State},
    http::{header, StatusCode},
    middleware::{self, Next},
    response::{Html, IntoResponse, Response},
    routing::{delete, get, post},
    Json, Router,
};
use std::sync::Arc;
use tracing::warn;

const INDEX_HTML: &str = include_str!("../../web/index.html");

pub fn router(state: Arc<WebState>) -> Router {
    let protected = Router::new()
        .route("/api/device", get(routes_device::device_handler))
        .route("/api/dev/status", get(routes_device::dev_status_handler))
        .route(
            "/api/vdisplay",
            get(routes_device::get_vdisplay_handler).post(routes_device::control_vdisplay_handler),
        )
        .route(
            "/api/vdisplay/screenshot",
            get(routes_device::vdisplay_screenshot_handler),
        )
        .route("/api/forensics", get(routes_device::forensics_handler))
        .route("/api/kvm/status", get(routes_device::kvm_status_handler))
        .route("/api/kvm/gadget", post(routes_device::kvm_gadget_handler))
        .route("/api/kvm/iso", post(routes_device::kvm_iso_handler))
        .route("/api/kvm/hid", post(routes_device::kvm_hid_handler))
        .route("/api/kvm/camera", get(routes_device::kvm_camera_handler))
        .route("/api/pilot/status", get(routes_device::pilot_status_handler))
        .route("/api/pilot/analyze", post(routes_device::pilot_analyze_handler))
        .route(
            "/api/pilot/rules/:pkg",
            get(routes_device::pilot_get_rules_handler),
        )
        .route(
            "/api/pilot/rules",
            post(routes_device::pilot_manage_rules_handler),
        )
        .route(
            "/api/pilot/scripts",
            post(routes_device::pilot_manage_scripts_handler),
        )
        .route("/api/pilot/cleanup", post(routes_device::pilot_cleanup_handler))
        .route(
            "/api/pilot/script",
            post(routes_device::pilot_deploy_script_handler),
        )
        .route("/api/pilot/logs/:pkg", get(routes_device::pilot_logs_handler))
        .route("/api/mcp/info", get(routes_ai::mcp_info_handler))
        .route("/mcp", post(crate::mcp::mcp_http_handler))
        .route("/api/observe", get(routes_device::observe_handler))
        .route("/api/status", get(routes_ai::status_handler))
        .route(
            "/api/config",
            get(routes_ai::get_config_handler).post(routes_ai::update_config_handler),
        )
        // Multi-AI Provider management & instant model switching
        .route(
            "/api/providers",
            get(routes_ai::list_providers_handler).post(routes_ai::upsert_provider_handler),
        )
        .route(
            "/api/providers/active",
            post(routes_ai::switch_provider_handler),
        )
        .route(
            "/api/providers/codex/import",
            post(routes_ai::import_codex_auth_handler),
        )
        .route(
            "/api/providers/:id",
            delete(routes_ai::delete_provider_handler),
        )
        .route(
            "/api/providers/:id/models",
            post(routes_ai::fetch_provider_models_handler),
        )
        .route(
            "/api/providers/:id/reset-models",
            post(routes_ai::reset_provider_models_handler),
        )
        // Skill Workshop & Cultivation APIs
        .route(
            "/api/skills",
            get(routes_workspace::list_skills_handler).post(routes_workspace::save_skill_handler),
        )
        .route(
            "/api/skills/cultivate",
            post(routes_workspace::cultivate_skill_handler),
        )
        .route(
            "/api/skills/import",
            post(routes_workspace::import_skill_md_handler),
        )
        .route(
            "/api/skills/:id",
            get(routes_workspace::get_skill_handler).delete(routes_workspace::delete_skill_handler),
        )
        .route(
            "/api/skills/:id/toggle",
            post(routes_workspace::toggle_skill_handler),
        )
        .route(
            "/api/skills/:id/lesson",
            post(routes_workspace::add_skill_lesson_handler),
        )
        .route(
            "/api/skills/:id/rollback",
            post(routes_workspace::rollback_skill_handler),
        )
        .route(
            "/api/skills/:id/export",
            get(routes_workspace::export_skill_md_handler),
        )
        // Persistent Device & App Notebook Memories
        .route(
            "/api/memories",
            get(routes_workspace::list_memories_handler)
                .post(routes_workspace::save_memory_handler),
        )
        .route(
            "/api/memories/maintain",
            post(routes_workspace::maintain_memories_handler),
        )
        .route(
            "/api/memories/:id",
            delete(routes_workspace::delete_memory_handler),
        )
        // Background jobs & external MCP client fleet
        .route("/api/jobs", get(routes_workspace::list_jobs_handler))
        .route(
            "/api/jobs/:id/cancel",
            post(routes_workspace::cancel_job_handler),
        )
        // Proactive Scheduler & Zero-Token Sentinel Fleet
        .route(
            "/api/scheduler/jobs",
            get(routes_scheduler::list_scheduler_jobs_handler)
                .post(routes_scheduler::upsert_scheduler_job_handler),
        )
        .route(
            "/api/scheduler/jobs/:id",
            delete(routes_scheduler::delete_scheduler_job_handler),
        )
        .route(
            "/api/scheduler/jobs/:id/toggle",
            post(routes_scheduler::toggle_scheduler_job_handler),
        )
        .route(
            "/api/scheduler/runs",
            get(routes_scheduler::list_scheduler_runs_handler),
        )
        .route(
            "/api/scheduler/tick",
            post(routes_scheduler::scheduler_tick_handler),
        )
        .route(
            "/api/sentinel/event",
            post(routes_scheduler::sentinel_event_handler),
        )
        .route(
            "/api/mcp/clients",
            get(routes_remote::list_mcp_clients_handler)
                .post(routes_remote::save_mcp_client_handler),
        )
        .route(
            "/api/mcp/clients/probe-all",
            post(routes_remote::probe_all_mcp_clients_handler),
        )
        .route(
            "/api/mcp/clients/:id",
            delete(routes_remote::delete_mcp_client_handler),
        )
        .route(
            "/api/mcp/clients/:id/probe",
            post(routes_remote::probe_mcp_client_handler),
        )
        .route(
            "/api/ssh/hosts",
            get(routes_remote::list_ssh_hosts_handler).post(routes_remote::save_ssh_host_handler),
        )
        .route(
            "/api/ssh/hosts/probe-all",
            post(routes_remote::probe_all_ssh_hosts_handler),
        )
        .route(
            "/api/ssh/hosts/:id",
            delete(routes_remote::delete_ssh_host_handler),
        )
        .route(
            "/api/ssh/hosts/:id/probe",
            post(routes_remote::probe_ssh_host_handler),
        )
        // Remote messaging channels (Telegram / Feishu / Matrix / Webhook)
        .route(
            "/api/channels",
            get(routes_channels::list_channels_handler).post(routes_channels::save_channel_handler),
        )
        .route(
            "/api/channels/bindings",
            get(routes_channels::list_bindings_handler),
        )
        .route(
            "/api/channels/:id",
            delete(routes_channels::delete_channel_handler),
        )
        .route(
            "/api/channels/:id/start",
            post(routes_channels::start_channel_handler),
        )
        .route(
            "/api/channels/:id/stop",
            post(routes_channels::stop_channel_handler),
        )
        .route(
            "/api/channels/:id/test",
            post(routes_channels::test_channel_handler),
        )
        .route(
            "/api/channels/:id/bindings/:chat_id",
            delete(routes_channels::clear_binding_handler),
        )
        // Task execution, SSE, WS, approvals & trajectories
        .route("/api/events", get(tasks::sse_handler))
        .route("/api/tasks", post(tasks::start_task_handler))
        .route("/api/tasks/stop", post(tasks::stop_task_handler))
        .route(
            "/api/tasks/:session_id/steer",
            post(tasks::steer_task_handler),
        )
        .route(
            "/api/approvals/:id",
            post(tasks::resolve_approval_handler),
        )
        .route("/api/sessions", get(routes_workspace::list_sessions_handler))
        .route(
            "/api/sessions/prune",
            post(routes_workspace::prune_sessions_handler),
        )
        .route(
            "/api/sessions/:id",
            get(routes_workspace::get_session_handler)
                .delete(routes_workspace::delete_session_handler),
        )
        .route(
            "/api/sessions/:id/audit",
            get(routes_workspace::audit_session_handler),
        )
        .route(
            "/api/sessions/:id/checkpoints",
            get(routes_workspace::list_session_checkpoints_handler),
        )
        .route(
            "/api/sessions/:id/fork",
            post(routes_workspace::fork_session_handler),
        )
        .route(
            "/api/sessions/:id/compact",
            post(routes_workspace::compact_session_handler),
        )
        .route(
            "/api/sessions/:id/screenshots/:file",
            get(routes_device::get_screenshot_handler),
        )
        .route("/ws", get(tasks::ws_handler))
        .route_layer(middleware::from_fn_with_state(state.clone(), auth_middleware));

    Router::new()
        .route("/", get(index_handler))
        .route("/task-control.js", get(task_control_script))
        .route("/api/health", get(health_handler))
        .route(
            "/api/channels/webhook/inbound",
            post(routes_channels::webhook_inbound_default_handler),
        )
        .route(
            "/api/channels/webhook/:id/inbound",
            post(routes_channels::webhook_inbound_by_id_handler),
        )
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
        let allow_lan =
            st.running_bind.starts_with("0.0.0.0:") || st.running_bind.starts_with("[::]:");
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
        if let Some(rest) = lower
            .strip_prefix("http://")
            .or_else(|| lower.strip_prefix("https://"))
        {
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

async fn task_control_script() -> impl IntoResponse {
    (
        [("content-type", "text/javascript; charset=utf-8")],
        include_str!("../../web/task-control.js"),
    )
}

async fn index_handler() -> Html<&'static str> {
    Html(INDEX_HTML)
}

async fn health_handler() -> impl IntoResponse {
    Json(serde_json::json!({ "ok": true, "service": "MinHarness", "auth_required": true }))
}
