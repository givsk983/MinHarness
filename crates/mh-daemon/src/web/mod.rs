pub mod origin;
pub mod pairing;
mod routes_ai;
mod routes_analytics;
mod routes_channels;
mod routes_device;
mod routes_local_llm;
mod routes_pair;
mod routes_remote;
mod routes_scheduler;
mod routes_workspace;
mod state;
mod tasks;
#[cfg(test)]
mod tests;
pub mod tls;

pub use pairing::AuthPrincipal;
pub(crate) use state::build_model_factory;
pub use state::WebState;
pub(crate) use tasks::{spawn_agent_task, StartTaskParams};

use crate::channels::crypto::constant_time_eq;
use axum::{
    extract::{DefaultBodyLimit, Request, State},
    http::{header, HeaderValue, StatusCode},
    middleware::{self, Next},
    response::{Html, IntoResponse, Response},
    routing::{delete, get, post},
    Json, Router,
};
pub(crate) use routes_pair::require_master;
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
        .route(
            "/api/pilot/status",
            get(routes_device::pilot_status_handler),
        )
        .route(
            "/api/pilot/analyze",
            post(routes_device::pilot_analyze_handler),
        )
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
        .route(
            "/api/pilot/cleanup",
            post(routes_device::pilot_cleanup_handler),
        )
        .route(
            "/api/pilot/script",
            post(routes_device::pilot_deploy_script_handler),
        )
        .route(
            "/api/pilot/logs/:pkg",
            get(routes_device::pilot_logs_handler),
        )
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
        .route(
            "/api/skills/:id/macro",
            get(routes_workspace::get_skill_macro_handler)
                .post(routes_workspace::save_skill_macro_handler)
                .delete(routes_workspace::delete_skill_macro_handler),
        )
        .route(
            "/api/skills/:id/macro/crystallize",
            post(routes_workspace::crystallize_skill_macro_handler),
        )
        .route(
            "/api/skills/:id/macro/toggle",
            post(routes_workspace::toggle_skill_macro_handler),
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
        .route("/api/approvals/:id", post(tasks::resolve_approval_handler))
        .route(
            "/api/sessions",
            get(routes_workspace::list_sessions_handler),
        )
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
        // Personal Cost, Token & Efficiency Analytics
        .route(
            "/api/analytics/summary",
            get(routes_analytics::analytics_summary_handler),
        )
        // Zero-bloat external local inference engine (llama-server / .gguf)
        .route(
            "/api/local-llm/status",
            get(routes_local_llm::status_handler),
        )
        .route(
            "/api/local-llm/models",
            get(routes_local_llm::list_models_handler),
        )
        .route(
            "/api/local-llm/models/*name",
            delete(routes_local_llm::delete_model_handler),
        )
        .route(
            "/api/local-llm/probe",
            post(routes_local_llm::probe_handler),
        )
        .route(
            "/api/local-llm/config",
            post(routes_local_llm::update_config_handler),
        )
        .route(
            "/api/local-llm/start",
            post(routes_local_llm::start_handler),
        )
        .route("/api/local-llm/stop", post(routes_local_llm::stop_handler))
        .route("/api/local-llm/logs", get(routes_local_llm::logs_handler))
        .route(
            "/api/analytics/pricing",
            get(routes_analytics::get_analytics_pricing_handler)
                .post(routes_analytics::update_analytics_pricing_handler),
        )
        .route(
            "/api/analytics/pricing/rates/:pattern",
            delete(routes_analytics::delete_analytics_rate_handler),
        )
        // Pairing session inspection, downgrade, management & TLS cert rotation
        .route("/api/pair/me", get(routes_pair::pair_me_handler))
        .route("/api/pair/logout", post(routes_pair::pair_logout_handler))
        .route("/api/pair/create", post(routes_pair::create_pair_handler))
        .route(
            "/api/pair/session-from-token",
            post(routes_pair::session_from_token_handler),
        )
        .route(
            "/api/pair/sessions",
            get(routes_pair::list_pair_sessions_handler),
        )
        .route(
            "/api/pair/sessions/revoke-all",
            post(routes_pair::revoke_all_pair_sessions_handler),
        )
        .route(
            "/api/pair/sessions/:id",
            delete(routes_pair::revoke_pair_session_handler),
        )
        .route(
            "/api/tls/regenerate",
            post(routes_pair::regenerate_tls_cert_handler),
        )
        .route("/ws", get(tasks::ws_handler))
        .route_layer(middleware::from_fn_with_state(
            state.clone(),
            auth_middleware,
        ));

    // Public pairing redemption route still gets strict Origin enforcement, tight body limit, + security headers.
    let pair_public = Router::new()
        .route("/api/pair/redeem", post(routes_pair::redeem_pair_handler))
        .layer(DefaultBodyLimit::max(4096))
        .route_layer(middleware::from_fn_with_state(
            state.clone(),
            origin_only_middleware,
        ));

    Router::new()
        .route("/", get(index_handler))
        .route("/styles.css", get(styles_css))
        .route("/task-control.js", get(task_control_script))
        .route("/qr-render.js", get(qr_render_script))
        .route("/app-core.js", get(app_core_script))
        .route("/modals-workspace.js", get(modals_workspace_script))
        .route("/modals-ops.js", get(modals_ops_script))
        .route("/modals-device.js", get(modals_device_script))
        .route("/local-llm.js", get(local_llm_script))
        .route("/api/health", get(health_handler))
        .route(
            "/api/channels/webhook/inbound",
            post(routes_channels::webhook_inbound_default_handler),
        )
        .route(
            "/api/channels/webhook/:id/inbound",
            post(routes_channels::webhook_inbound_by_id_handler),
        )
        .merge(pair_public)
        .merge(protected)
        .layer(middleware::from_fn(security_headers_middleware))
        .with_state(state)
}

async fn security_headers_middleware(req: Request, next: Next) -> Response {
    let is_api = req.uri().path().starts_with("/api/");
    let mut resp = next.run(req).await;
    let headers = resp.headers_mut();
    headers
        .entry(header::X_CONTENT_TYPE_OPTIONS)
        .or_insert_with(|| HeaderValue::from_static("nosniff"));
    headers
        .entry(header::REFERRER_POLICY)
        .or_insert_with(|| HeaderValue::from_static("no-referrer"));
    headers
        .entry(header::X_FRAME_OPTIONS)
        .or_insert_with(|| HeaderValue::from_static("SAMEORIGIN"));
    headers
        .entry(header::CONTENT_SECURITY_POLICY)
        .or_insert_with(|| {
            HeaderValue::from_static(
                "default-src 'self'; script-src 'self' 'unsafe-inline'; style-src 'self' 'unsafe-inline'; img-src 'self' data: blob:; connect-src 'self' ws: wss:; frame-ancestors 'self'; base-uri 'none'; form-action 'self'",
            )
        });
    if is_api {
        headers
            .entry(header::CACHE_CONTROL)
            .or_insert_with(|| HeaderValue::from_static("no-store"));
    }
    resp
}

struct OriginCheckMeta {
    has_valid_origin: bool,
    sec_fetch_site: Option<String>,
}

fn forbidden_origin_response(msg: &'static str) -> Response {
    (
        StatusCode::FORBIDDEN,
        Json(serde_json::json!({ "ok": false, "error": msg })),
    )
        .into_response()
}

fn parse_optional_utf8_header(
    headers: &axum::http::HeaderMap,
    name: axum::http::header::HeaderName,
) -> Result<Option<String>, ()> {
    match headers.get(name) {
        None => Ok(None),
        Some(v) => v.to_str().map(|s| Some(s.to_string())).map_err(|_| ()),
    }
}

async fn check_request_origin(
    st: &WebState,
    headers: &axum::http::HeaderMap,
) -> Result<OriginCheckMeta, Response> {
    let Ok(origin) = parse_optional_utf8_header(headers, header::ORIGIN) else {
        warn!("rejected request with non-UTF-8 Origin header");
        return Err(forbidden_origin_response("invalid origin header"));
    };
    let Ok(host) = parse_optional_utf8_header(headers, header::HOST) else {
        warn!("rejected request with non-UTF-8 Host header");
        return Err(forbidden_origin_response("invalid host header"));
    };
    let Ok(sec_fetch_site_raw) = parse_optional_utf8_header(
        headers,
        axum::http::header::HeaderName::from_static("sec-fetch-site"),
    ) else {
        warn!("rejected request with non-UTF-8 Sec-Fetch-Site header");
        return Err(forbidden_origin_response("invalid sec-fetch-site header"));
    };
    let sec_fetch_site = sec_fetch_site_raw.map(|s| s.trim().to_ascii_lowercase());

    let server_cfg = st.cfg.read().await.server.clone();
    let has_valid_origin = if let Some(ref origin_val) = origin {
        if !origin::is_allowed_origin(origin_val, host.as_deref(), &server_cfg, st.tls_enabled) {
            warn!(origin = %origin_val, host = ?host, tls = st.tls_enabled, "rejected cross-origin request to MinHarness daemon");
            return Err(forbidden_origin_response("forbidden origin"));
        }
        true
    } else {
        false
    };

    if let Some(ref sfs) = sec_fetch_site {
        if sfs != "same-origin" && sfs != "none" {
            let explicitly_allowed = origin
                .as_deref()
                .map(|o| origin::is_explicit_allowed_origin(o, &server_cfg, st.tls_enabled))
                .unwrap_or(false);
            if !explicitly_allowed {
                warn!(sec_fetch_site = %sfs, origin = ?origin, "rejected cross-site Sec-Fetch-Site request");
                return Err(forbidden_origin_response("forbidden cross-site request"));
            }
        }
    }

    Ok(OriginCheckMeta {
        has_valid_origin,
        sec_fetch_site,
    })
}

async fn origin_only_middleware(
    State(st): State<Arc<WebState>>,
    req: Request,
    next: Next,
) -> Response {
    if let Err(rej) = check_request_origin(&st, req.headers()).await {
        return rej;
    }
    next.run(req).await
}

async fn auth_middleware(
    State(st): State<Arc<WebState>>,
    mut req: Request,
    next: Next,
) -> Response {
    let origin_meta = match check_request_origin(&st, req.headers()).await {
        Ok(m) => m,
        Err(rej) => return rej,
    };

    let allow_legacy_query = st.cfg.read().await.server.allow_legacy_query_token;
    let mut used_legacy_query = false;
    let mut used_cookie_auth = false;

    let principal = if st.auth_token.is_empty() {
        warn!("rejecting request because daemon auth_token is empty (fail-closed)");
        None
    } else if let Some(tok) = extract_header_token(&req) {
        if constant_time_eq(tok.as_bytes(), st.auth_token.as_bytes()) {
            Some(AuthPrincipal::Master)
        } else if tok.starts_with(pairing::SESSION_TOKEN_PREFIX) {
            st.pairing
                .verify_session_token(&tok)
                .map(AuthPrincipal::PairedSession)
        } else {
            None
        }
    } else if let Some(cookie_tok) = pairing::parse_session_cookie(req.headers()) {
        // Session cookies ONLY accept short-lived `mhs_` session tickets, never the master token.
        used_cookie_auth = true;
        st.pairing
            .verify_session_token(&cookie_tok)
            .map(AuthPrincipal::PairedSession)
    } else if let Some(query_tok) = extract_query_token(&req) {
        if allow_legacy_query {
            if constant_time_eq(query_tok.as_bytes(), st.auth_token.as_bytes()) {
                used_legacy_query = true;
                warn!(path = %req.uri().path(), "deprecated URL ?token= auth used; switch to /api/pair/redeem");
                Some(AuthPrincipal::Master)
            } else {
                None
            }
        } else {
            None
        }
    } else {
        None
    };

    let Some(principal) = principal else {
        return (
            StatusCode::UNAUTHORIZED,
            Json(serde_json::json!({
                "ok": false,
                "error": "unauthorized: missing or invalid MinHarness credentials"
            })),
        )
            .into_response();
    };

    if used_cookie_auth {
        let method = req.method();
        let is_state_changing = !matches!(
            method,
            &axum::http::Method::GET | &axum::http::Method::HEAD | &axum::http::Method::OPTIONS
        );
        let is_ws_upgrade = req.uri().path() == "/ws"
            || req
                .headers()
                .get(header::UPGRADE)
                .and_then(|v| v.to_str().ok())
                .map(|s| s.eq_ignore_ascii_case("websocket"))
                .unwrap_or(false);
        if (is_state_changing || is_ws_upgrade)
            && !(origin_meta.has_valid_origin
                || origin_meta.sec_fetch_site.as_deref() == Some("same-origin"))
        {
            return forbidden_origin_response(
                "missing Origin or Sec-Fetch-Site for cookie-authenticated request",
            );
        }
    }

    req.extensions_mut().insert(principal);
    let mut resp = next.run(req).await;
    if used_legacy_query {
        resp.headers_mut()
            .insert("deprecation", HeaderValue::from_static("true"));
        resp.headers_mut().insert(
            header::WARNING,
            HeaderValue::from_static(
                "299 - \"URL ?token= authentication is deprecated; use /api/pair/redeem\"",
            ),
        );
    }
    resp
}

fn extract_header_token(req: &Request) -> Option<String> {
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
    None
}

fn extract_query_token(req: &Request) -> Option<String> {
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

async fn styles_css() -> impl IntoResponse {
    (
        [("content-type", "text/css; charset=utf-8")],
        include_str!("../../web/styles.css"),
    )
}

async fn task_control_script() -> impl IntoResponse {
    (
        [("content-type", "text/javascript; charset=utf-8")],
        include_str!("../../web/task-control.js"),
    )
}

async fn qr_render_script() -> impl IntoResponse {
    (
        [("content-type", "text/javascript; charset=utf-8")],
        include_str!("../../web/qr-render.js"),
    )
}

async fn app_core_script() -> impl IntoResponse {
    (
        [("content-type", "text/javascript; charset=utf-8")],
        include_str!("../../web/app-core.js"),
    )
}

async fn modals_workspace_script() -> impl IntoResponse {
    (
        [("content-type", "text/javascript; charset=utf-8")],
        include_str!("../../web/modals-workspace.js"),
    )
}

async fn modals_ops_script() -> impl IntoResponse {
    (
        [("content-type", "text/javascript; charset=utf-8")],
        include_str!("../../web/modals-ops.js"),
    )
}

async fn modals_device_script() -> impl IntoResponse {
    (
        [("content-type", "text/javascript; charset=utf-8")],
        include_str!("../../web/modals-device.js"),
    )
}

async fn local_llm_script() -> impl IntoResponse {
    (
        [("content-type", "text/javascript; charset=utf-8")],
        include_str!("../../web/local-llm.js"),
    )
}

async fn index_handler() -> Html<&'static str> {
    Html(INDEX_HTML)
}

async fn health_handler() -> impl IntoResponse {
    Json(serde_json::json!({ "ok": true, "service": "MinHarness", "auth_required": true }))
}
