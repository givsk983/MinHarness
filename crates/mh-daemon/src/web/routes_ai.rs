use super::pairing::AuthPrincipal;
use super::state::WebState;
use axum::{
    body::Bytes,
    extract::{Extension, Path, State},
    http::StatusCode,
    response::IntoResponse,
    Json,
};
use mh_core::HarnessProfile;
use mh_model::{
    default_provider_profiles, detect_local_codex_auth_path, fetch_provider_models,
    load_codex_auth_from_path, parse_codex_auth_json, ProviderKind, ProviderProfile,
};
use mh_policy::PolicyMode;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::Path as StdPath;
use std::sync::Arc;
use std::time::Duration;

pub(super) async fn mcp_info_handler(
    State(st): State<Arc<WebState>>,
    principal: Option<Extension<AuthPrincipal>>,
) -> impl IntoResponse {
    let is_master = matches!(
        principal.as_ref().map(|e| &e.0),
        Some(AuthPrincipal::Master)
    );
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
    let scheme = if st.tls_enabled { "https" } else { "http" };
    let endpoint = format!("{}://{}:{}/mcp", scheme, connect_host, port);
    let tools_count = crate::mcp::mcp_tool_definitions().len();
    let displayed_token = if is_master {
        st.auth_token.as_str()
    } else {
        "<MASTER_AUTH_TOKEN>"
    };
    let snippet = serde_json::json!({
        "mcpServers": {
            "minharness-android": {
                "url": endpoint,
                "headers": {
                    "Authorization": format!("Bearer {}", displayed_token)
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
        "tls_enabled": st.tls_enabled,
        "auth_token": if is_master { st.auth_token.as_str() } else { "" },
        "auth_token_redacted": !is_master,
        "tools_count": tools_count,
        "adb_forward_cmd": format!("adb forward tcp:{} tcp:{}", port, port),
        "stdio_cmd": "minharness --transport adb mcp",
        "client_config": snippet
    }))
}

#[derive(Serialize)]
struct RunningTaskSummary {
    session_id: String,
    task: String,
    started_at: String,
    virtual_display: bool,
    exclusive_gui: bool,
    gui_lane: String,
}

#[derive(Serialize)]
struct StatusResp {
    running: bool,
    running_count: usize,
    running_tasks: Vec<RunningTaskSummary>,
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
    tls_enabled: bool,
    tls_fingerprint_sha256: Option<String>,
    mcp_endpoint: String,
    kvm_active: bool,
    kvm_profile_summary: String,
    channels_total: usize,
    channels_running: usize,
    pending_approvals: Vec<mh_core::PendingApproval>,
}

pub(super) async fn status_handler(State(st): State<Arc<WebState>>) -> impl IntoResponse {
    let (running, running_count, running_tasks, active_task, active_session_id) = {
        let guard = st.running_tasks.read().await;
        let mut summaries: Vec<(&super::state::ActiveTask, RunningTaskSummary)> = guard
            .values()
            .map(|t| {
                (
                    t,
                    RunningTaskSummary {
                        session_id: t.session_id.clone(),
                        task: t.task.clone(),
                        started_at: t.started_at.to_rfc3339(),
                        virtual_display: t.virtual_display,
                        exclusive_gui: t.exclusive_gui,
                        gui_lane: t.gui_lane.as_str().to_string(),
                    },
                )
            })
            .collect();
        summaries.sort_by(|a, b| b.0.started_at.cmp(&a.0.started_at));
        let primary = summaries
            .iter()
            .find(|(t, _)| t.exclusive_gui)
            .or_else(|| summaries.first())
            .map(|(t, _)| (t.task.clone(), t.session_id.clone()));
        let count = summaries.len();
        let list: Vec<RunningTaskSummary> = summaries.into_iter().map(|(_, s)| s).collect();
        (
            count > 0,
            count,
            list,
            primary.as_ref().map(|p| p.0.clone()),
            primary.map(|p| p.1),
        )
    };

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
    let (channels_total, channels_running) = st.channels.counts().await;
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
    let scheme = if st.tls_enabled { "https" } else { "http" };
    let mcp_endpoint = format!("{}://{}:{}/mcp", scheme, connect_host, running_port);
    let tls_fingerprint_sha256 = st.tls_fingerprint_sha256.read().await.clone();

    Json(StatusResp {
        running,
        running_count,
        running_tasks,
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
        tls_enabled: st.tls_enabled,
        tls_fingerprint_sha256,
        mcp_endpoint,
        kvm_active,
        kvm_profile_summary,
        channels_total,
        channels_running,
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
    observe_mode: mh_core::ObserveMode,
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
    privacy_blocked_packages: Vec<String>,
    redact_pii_before_llm: bool,
    web_search_provider: String,
    web_search_endpoint: String,
    has_web_search_api_key: bool,
    vision_model: String,
    planner_model: String,
    executor_model: String,
    enable_som_overlay: bool,
    max_sessions: usize,
    enable_dev_tools: bool,
    dev_sdk_dir: String,
    dev_projects_dir: String,
    server_bind: String,
    server_port: u16,
    running_bind: String,
    running_port: u16,
    tls_enabled: bool,
    tls_running: bool,
    tls_cert_path: String,
    tls_key_path: String,
    tls_self_signed: bool,
    tls_extra_sans: Vec<String>,
    tls_fingerprint_sha256: Option<String>,
    tls_cert_expires_at: Option<String>,
    allow_lan_origins: bool,
    allow_tailscale_origins: bool,
    allow_wireguard_origins: bool,
    wireguard_cidrs: Vec<String>,
    allowed_origins: Vec<String>,
    allow_legacy_query_token: bool,
    local_fallback_enabled: bool,
    local_fallback_url: String,
    local_fallback_model: String,
    has_local_fallback_api_key: bool,
    local_fallback_timeout_secs: u64,
    local_probe_timeout_ms: u64,
    local_health_cache_ttl_secs: u64,
    local_failure_threshold: u32,
    offline_only: bool,
    privacy_force_local: bool,
}

pub(super) async fn get_config_handler(State(st): State<Arc<WebState>>) -> impl IntoResponse {
    let cfg = st.cfg.read().await;
    let active_p = cfg.active_provider();
    let has_cred = active_p
        .map(|p| p.has_credentials())
        .unwrap_or_else(|| !cfg.model.api_key.trim().is_empty());
    let preview = active_p.map(|p| p.masked_key_preview()).unwrap_or_else(|| {
        let k = cfg.model.api_key.trim();
        if k.len() > 10 {
            format!("{}...{}", &k[..6], &k[k.len() - 4..])
        } else if !k.is_empty() {
            "***".to_string()
        } else {
            String::new()
        }
    });
    let (_, server_port) = crate::config::parse_bind_host_port(&cfg.server.bind);
    let (_, running_port) = crate::config::parse_bind_host_port(&st.running_bind);
    let tls_fingerprint_sha256 = st.tls_fingerprint_sha256.read().await.clone();
    let tls_cert_expires_at = st.tls_expires_at.read().await.clone();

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
            observe_mode: cfg.agent.observe_mode,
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
            privacy_blocked_packages: cfg.policy.privacy_blocked_packages.clone(),
            redact_pii_before_llm: cfg.policy.redact_pii_before_llm,
            web_search_provider: cfg.agent.web_search_provider.clone(),
            web_search_endpoint: cfg.agent.web_search_endpoint.clone(),
            has_web_search_api_key: !cfg.agent.web_search_api_key.trim().is_empty(),
            vision_model: cfg.agent.vision_model.clone(),
            planner_model: cfg.agent.planner_model.clone(),
            executor_model: cfg.agent.executor_model.clone(),
            enable_som_overlay: cfg.agent.enable_som_overlay,
            max_sessions: cfg.agent.max_sessions,
            enable_dev_tools: cfg.dev.enabled,
            dev_sdk_dir: cfg.dev.sdk_dir.clone(),
            dev_projects_dir: cfg.dev.projects_dir.clone(),
            server_bind: cfg.server.bind.clone(),
            server_port,
            running_bind: st.running_bind.clone(),
            running_port,
            tls_enabled: cfg.server.tls_enabled,
            tls_running: st.tls_enabled,
            tls_cert_path: cfg.server.tls_cert_path.clone(),
            tls_key_path: cfg.server.tls_key_path.clone(),
            tls_self_signed: cfg.server.tls_self_signed,
            tls_extra_sans: cfg.server.tls_extra_sans.clone(),
            tls_fingerprint_sha256,
            tls_cert_expires_at,
            allow_lan_origins: cfg.server.allow_lan_origins,
            allow_tailscale_origins: cfg.server.allow_tailscale_origins,
            allow_wireguard_origins: cfg.server.allow_wireguard_origins,
            wireguard_cidrs: cfg.server.wireguard_cidrs.clone(),
            allowed_origins: cfg.server.allowed_origins.clone(),
            allow_legacy_query_token: cfg.server.allow_legacy_query_token,
            local_fallback_enabled: cfg.local_fallback.enabled,
            local_fallback_url: cfg.local_fallback.endpoint_url.clone(),
            local_fallback_model: cfg.local_fallback.model.clone(),
            has_local_fallback_api_key: !cfg.local_fallback.api_key.trim().is_empty(),
            local_fallback_timeout_secs: cfg.local_fallback.timeout_secs,
            local_probe_timeout_ms: cfg.local_fallback.probe_timeout_ms,
            local_health_cache_ttl_secs: cfg.local_fallback.health_cache_ttl_secs,
            local_failure_threshold: cfg.local_fallback.failure_threshold,
            offline_only: cfg.local_fallback.offline_only,
            privacy_force_local: cfg.local_fallback.privacy_force_local,
        }
    }))
}

#[derive(Deserialize)]
pub(super) struct UpdateConfigReq {
    active_provider: Option<String>,
    base_url: Option<String>,
    model: Option<String>,
    reasoning_effort: Option<String>,
    provider_dialect: Option<String>,
    api_key: Option<String>,
    mode: Option<PolicyMode>,
    profile: Option<HarnessProfile>,
    observe_mode: Option<mh_core::ObserveMode>,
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
    privacy_blocked_packages: Option<Vec<String>>,
    redact_pii_before_llm: Option<bool>,
    web_search_provider: Option<String>,
    web_search_api_key: Option<String>,
    web_search_endpoint: Option<String>,
    vision_model: Option<String>,
    planner_model: Option<String>,
    executor_model: Option<String>,
    enable_som_overlay: Option<bool>,
    max_sessions: Option<usize>,
    enable_dev_tools: Option<bool>,
    dev_sdk_dir: Option<String>,
    dev_projects_dir: Option<String>,
    server_bind: Option<String>,
    server_port: Option<u16>,
    tls_enabled: Option<bool>,
    tls_cert_path: Option<String>,
    tls_key_path: Option<String>,
    tls_self_signed: Option<bool>,
    tls_extra_sans: Option<Vec<String>>,
    allow_lan_origins: Option<bool>,
    allow_tailscale_origins: Option<bool>,
    allow_wireguard_origins: Option<bool>,
    wireguard_cidrs: Option<Vec<String>>,
    allowed_origins: Option<Vec<String>>,
    allow_legacy_query_token: Option<bool>,
    local_fallback_enabled: Option<bool>,
    local_fallback_url: Option<String>,
    local_fallback_model: Option<String>,
    local_fallback_api_key: Option<String>,
    local_fallback_timeout_secs: Option<u64>,
    local_probe_timeout_ms: Option<u64>,
    local_health_cache_ttl_secs: Option<u64>,
    local_failure_threshold: Option<u32>,
    offline_only: Option<bool>,
    privacy_force_local: Option<bool>,
}

fn urls_same_origin(a: &str, b: &str) -> bool {
    let (Ok(ua), Ok(ub)) = (url::Url::parse(a.trim()), url::Url::parse(b.trim())) else {
        return false;
    };
    if ua.scheme() != ub.scheme() || ua.port_or_known_default() != ub.port_or_known_default() {
        return false;
    }
    match (ua.host_str(), ub.host_str()) {
        (Some(ha), Some(hb)) => ha.eq_ignore_ascii_case(hb),
        _ => false,
    }
}

pub(super) async fn update_config_handler(
    State(st): State<Arc<WebState>>,
    principal: Option<Extension<AuthPrincipal>>,
    Json(req): Json<UpdateConfigReq>,
) -> impl IntoResponse {
    let touches_server_security = req.server_bind.is_some()
        || req.server_port.is_some()
        || req.tls_enabled.is_some()
        || req.tls_cert_path.is_some()
        || req.tls_key_path.is_some()
        || req.tls_self_signed.is_some()
        || req.tls_extra_sans.is_some()
        || req.allow_lan_origins.is_some()
        || req.allow_tailscale_origins.is_some()
        || req.allow_wireguard_origins.is_some()
        || req.wireguard_cidrs.is_some()
        || req.allowed_origins.is_some()
        || req.allow_legacy_query_token.is_some()
        || req.mode.is_some()
        || req.include_shell_tool.is_some()
        || req.enable_volume_killswitch.is_some()
        || req.full_auto_protect_payments.is_some()
        || req.privacy_blocked_packages.is_some()
        || req.redact_pii_before_llm.is_some()
        || req.enable_dev_tools.is_some()
        || req.dev_sdk_dir.is_some()
        || req.dev_projects_dir.is_some()
        || req.github_proxy.is_some()
        || req.web_search_provider.is_some()
        || req.web_search_api_key.is_some()
        || req.web_search_endpoint.is_some()
        || req.base_url.is_some()
        || req.api_key.is_some()
        || req.local_fallback_enabled.is_some()
        || req.local_fallback_url.is_some()
        || req.local_fallback_model.is_some()
        || req.local_fallback_api_key.is_some()
        || req.local_fallback_timeout_secs.is_some()
        || req.local_probe_timeout_ms.is_some()
        || req.local_health_cache_ttl_secs.is_some()
        || req.local_failure_threshold.is_some()
        || req.offline_only.is_some()
        || req.privacy_force_local.is_some();
    if touches_server_security {
        if let Err(resp) = super::require_master(principal.as_ref().map(|e| &e.0)) {
            return resp;
        }
    }
    let mut cfg = st.cfg.write().await;

    // Pre-validate candidate server bind / TLS / origin settings BEFORE mutating in-memory config.
    let cand_bind = if req
        .server_bind
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .is_some()
        || req.server_port.is_some()
    {
        match crate::config::validate_server_bind(
            req.server_bind.as_deref(),
            req.server_port,
            &cfg.server.bind,
        ) {
            Ok(normalized) => Some(normalized),
            Err(err) => {
                return (
                    StatusCode::BAD_REQUEST,
                    Json(serde_json::json!({ "ok": false, "error": err.to_string() })),
                );
            }
        }
    } else {
        None
    };

    let old_cert = cfg.server.tls_cert_path.clone();
    let old_key = cfg.server.tls_key_path.clone();
    let old_ss = cfg.server.tls_self_signed;
    let old_sans = cfg.server.tls_extra_sans.clone();

    let cand_tls_enabled = req.tls_enabled.unwrap_or(cfg.server.tls_enabled);
    let cand_cert = req
        .tls_cert_path
        .as_deref()
        .map(|s| s.trim().to_string())
        .unwrap_or_else(|| cfg.server.tls_cert_path.clone());
    let cand_key = req
        .tls_key_path
        .as_deref()
        .map(|s| s.trim().to_string())
        .unwrap_or_else(|| cfg.server.tls_key_path.clone());
    let cand_self_signed = req.tls_self_signed.unwrap_or(cfg.server.tls_self_signed);
    let cand_extra_sans = match req.tls_extra_sans {
        Some(sans) => match super::tls::validate_tls_extra_sans(&sans) {
            Ok(norm) => norm,
            Err(err) => {
                return (
                    StatusCode::BAD_REQUEST,
                    Json(serde_json::json!({ "ok": false, "error": err })),
                );
            }
        },
        None => cfg.server.tls_extra_sans.clone(),
    };
    let cand_wg_cidrs = match req.wireguard_cidrs {
        Some(cidrs) => match super::origin::validate_wireguard_cidrs(&cidrs) {
            Ok(norm) => Some(norm),
            Err(err) => {
                return (
                    StatusCode::BAD_REQUEST,
                    Json(serde_json::json!({ "ok": false, "error": err })),
                );
            }
        },
        None => None,
    };
    let cand_allowed_origins = match req.allowed_origins {
        Some(origins) => match super::origin::validate_allowed_origins(&origins) {
            Ok(norm) => Some(norm),
            Err(err) => {
                return (
                    StatusCode::BAD_REQUEST,
                    Json(serde_json::json!({ "ok": false, "error": err })),
                );
            }
        },
        None => None,
    };

    if let Some(ref raw_url) = req.local_fallback_url {
        let trimmed = raw_url.trim();
        if !trimmed.is_empty() && !mh_model::is_strict_loopback_url(trimmed) {
            return (
                StatusCode::BAD_REQUEST,
                Json(serde_json::json!({
                    "ok": false,
                    "error": "local_fallback_url must be a strict loopback URL (127.0.0.1 / [::1] / localhost)"
                })),
            );
        }
        let has_saved_key = !cfg.local_fallback.api_key.trim().is_empty();
        if has_saved_key
            && !trimmed.is_empty()
            && !cfg.local_fallback.endpoint_url.trim().is_empty()
            && !urls_same_origin(&cfg.local_fallback.endpoint_url, trimmed)
            && req.local_fallback_api_key.is_none()
        {
            return (
                StatusCode::BAD_REQUEST,
                Json(serde_json::json!({
                    "ok": false,
                    "error": "changing local_fallback_url requires re-entering or clearing local_fallback_api_key to prevent credential leakage"
                })),
            );
        }
    }

    if cand_tls_enabled {
        if !cand_cert.is_empty() || !cand_key.is_empty() {
            if cand_cert.is_empty() || cand_key.is_empty() {
                return (
                    StatusCode::BAD_REQUEST,
                    Json(serde_json::json!({
                        "ok": false,
                        "error": "TLS requires both tls_cert_path and tls_key_path when either is set"
                    })),
                );
            }
            if let Err(err) = super::tls::validate_custom_tls_files(&cand_cert, &cand_key) {
                return (
                    StatusCode::BAD_REQUEST,
                    Json(serde_json::json!({
                        "ok": false,
                        "error": format!("invalid custom TLS certificate/key: {}", err)
                    })),
                );
            }
        } else if !cand_self_signed {
            return (
                StatusCode::BAD_REQUEST,
                Json(serde_json::json!({
                    "ok": false,
                    "error": "tls_enabled=true requires tls_cert_path/tls_key_path or tls_self_signed=true"
                })),
            );
        }
    }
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
    if let Some(om) = req.observe_mode {
        cfg.agent.observe_mode = om;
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
    if let Some(pkgs) = req.privacy_blocked_packages {
        cfg.policy.privacy_blocked_packages = pkgs
            .into_iter()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .collect();
    }
    if let Some(red) = req.redact_pii_before_llm {
        cfg.policy.redact_pii_before_llm = red;
    }
    if let Some(wsp) = req.web_search_provider {
        cfg.agent.web_search_provider = wsp.trim().to_ascii_lowercase();
    }
    if let Some(wsk) = req.web_search_api_key {
        cfg.agent.web_search_api_key = wsk.trim().to_string();
    }
    if let Some(wse) = req.web_search_endpoint {
        cfg.agent.web_search_endpoint = wse.trim().to_string();
    }
    if let Some(vm) = req.vision_model {
        cfg.agent.vision_model = vm.trim().to_string();
    }
    if let Some(pm) = req.planner_model {
        cfg.agent.planner_model = pm.trim().to_string();
    }
    if let Some(em) = req.executor_model {
        cfg.agent.executor_model = em.trim().to_string();
    }
    if let Some(som) = req.enable_som_overlay {
        cfg.agent.enable_som_overlay = som;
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
    if let Some(normalized) = cand_bind {
        cfg.server.bind = normalized;
    }

    cfg.server.tls_enabled = cand_tls_enabled;
    cfg.server.tls_cert_path = cand_cert;
    cfg.server.tls_key_path = cand_key;
    cfg.server.tls_self_signed = cand_self_signed;
    cfg.server.tls_extra_sans = cand_extra_sans;
    if let Some(v) = req.allow_lan_origins {
        cfg.server.allow_lan_origins = v;
    }
    if let Some(v) = req.allow_tailscale_origins {
        cfg.server.allow_tailscale_origins = v;
    }
    if let Some(v) = req.allow_wireguard_origins {
        cfg.server.allow_wireguard_origins = v;
    }
    if let Some(norm) = cand_wg_cidrs {
        cfg.server.wireguard_cidrs = norm;
    }
    if let Some(norm) = cand_allowed_origins {
        cfg.server.allowed_origins = norm;
    }
    if let Some(v) = req.allow_legacy_query_token {
        cfg.server.allow_legacy_query_token = v;
    }

    let mut local_fallback_changed = false;
    if let Some(v) = req.local_fallback_enabled {
        cfg.local_fallback.enabled = v;
        local_fallback_changed = true;
    }
    if let Some(raw_url) = req.local_fallback_url {
        cfg.local_fallback.endpoint_url = raw_url.trim().to_string();
        local_fallback_changed = true;
    }
    if let Some(m) = req.local_fallback_model {
        cfg.local_fallback.model = m.trim().to_string();
        local_fallback_changed = true;
    }
    if let Some(k) = req.local_fallback_api_key {
        cfg.local_fallback.api_key = k.trim().to_string();
        local_fallback_changed = true;
    }
    if let Some(v) = req.local_fallback_timeout_secs {
        cfg.local_fallback.timeout_secs = v.max(5);
        local_fallback_changed = true;
    }
    if let Some(v) = req.local_probe_timeout_ms {
        cfg.local_fallback.probe_timeout_ms = v.clamp(50, 5_000);
        local_fallback_changed = true;
    }
    if let Some(v) = req.local_health_cache_ttl_secs {
        cfg.local_fallback.health_cache_ttl_secs = v.min(300);
        local_fallback_changed = true;
    }
    if let Some(v) = req.local_failure_threshold {
        cfg.local_fallback.failure_threshold = v.clamp(1, 20);
        local_fallback_changed = true;
    }
    if let Some(v) = req.offline_only {
        cfg.local_fallback.offline_only = v;
        local_fallback_changed = true;
    }
    if let Some(v) = req.privacy_force_local {
        cfg.local_fallback.privacy_force_local = v;
        local_fallback_changed = true;
    }
    if local_fallback_changed {
        st.local_health_cache.invalidate().await;
        st.cloud_health_tracker.reset();
    }

    let (_, server_port) = crate::config::parse_bind_host_port(&cfg.server.bind);
    let tls_config_changed = cfg.server.tls_enabled != st.tls_enabled
        || (cfg.server.tls_enabled
            && (old_cert != cfg.server.tls_cert_path
                || old_key != cfg.server.tls_key_path
                || old_ss != cfg.server.tls_self_signed
                || old_sans != cfg.server.tls_extra_sans));
    let restart_required = cfg.server.bind != st.running_bind || tls_config_changed;
    match st.persist_config(&cfg).await {
        Ok(()) => (
            StatusCode::OK,
            Json(serde_json::json!({
                "ok": true,
                "server_bind": cfg.server.bind,
                "server_port": server_port,
                "running_bind": st.running_bind,
                "tls_enabled": cfg.server.tls_enabled,
                "tls_running": st.tls_enabled,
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

pub(super) async fn list_providers_handler(State(st): State<Arc<WebState>>) -> impl IntoResponse {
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
pub(super) struct UpsertProviderReq {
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

pub(super) async fn upsert_provider_handler(
    State(st): State<Arc<WebState>>,
    principal: Option<Extension<AuthPrincipal>>,
    Json(req): Json<UpsertProviderReq>,
) -> impl IntoResponse {
    if let Err(resp) = super::require_master(principal.as_ref().map(|e| &e.0)) {
        return resp;
    }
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
            Json(
                serde_json::json!({ "ok": false, "error": "provider id is required (ASCII letters/digits/-/_)" }),
            ),
        );
    }
    let name = req.name.trim().to_string();
    let base_url = req.base_url.trim().to_string();
    let default_model = req.default_model.trim().to_string();
    if name.is_empty() || base_url.is_empty() || default_model.is_empty() {
        return (
            StatusCode::BAD_REQUEST,
            Json(
                serde_json::json!({ "ok": false, "error": "name, base_url, and default_model are required" }),
            ),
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
        let has_saved_cred =
            !existing.api_key.trim().is_empty() || !existing.refresh_token.trim().is_empty();
        let supplied_new_key = req
            .api_key
            .as_deref()
            .map(str::trim)
            .is_some_and(|s| !s.is_empty());
        if has_saved_cred && !urls_same_origin(&existing.base_url, &base_url) && !supplied_new_key {
            return (
                StatusCode::BAD_REQUEST,
                Json(serde_json::json!({
                    "ok": false,
                    "error": "changing provider base_url requires re-entering api_key to prevent credential leakage"
                })),
            );
        }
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
        if let Some(snap) = profile_snapshot {
            if let Ok(Ok(fetched)) =
                tokio::time::timeout(Duration::from_secs(6), fetch_provider_models(&snap)).await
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

pub(super) async fn delete_provider_handler(
    State(st): State<Arc<WebState>>,
    principal: Option<Extension<AuthPrincipal>>,
    Path(id): Path<String>,
) -> impl IntoResponse {
    if let Err(resp) = super::require_master(principal.as_ref().map(|e| &e.0)) {
        return resp;
    }
    let mut cfg = st.cfg.write().await;
    if cfg.providers.len() <= 1 {
        return (
            StatusCode::BAD_REQUEST,
            Json(
                serde_json::json!({ "ok": false, "error": "cannot delete the last remaining provider" }),
            ),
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
pub(super) struct SwitchProviderReq {
    provider_id: String,
    model: Option<String>,
    reasoning_effort: Option<String>,
}

pub(super) async fn switch_provider_handler(
    State(st): State<Arc<WebState>>,
    principal: Option<Extension<AuthPrincipal>>,
    Json(req): Json<SwitchProviderReq>,
) -> impl IntoResponse {
    if let Err(resp) = super::require_master(principal.as_ref().map(|e| &e.0)) {
        return resp;
    }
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
pub(super) struct ImportCodexReq {
    raw_json: Option<String>,
    auth_path: Option<String>,
    provider_id: Option<String>,
    #[serde(default)]
    set_active: bool,
}

pub(super) async fn import_codex_auth_handler(
    State(st): State<Arc<WebState>>,
    principal: Option<Extension<AuthPrincipal>>,
    Json(req): Json<ImportCodexReq>,
) -> impl IntoResponse {
    if let Err(resp) = super::require_master(principal.as_ref().map(|e| &e.0)) {
        return resp;
    }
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
    if let Some(snap) = profile_snapshot {
        if let Ok(Ok(fetched)) =
            tokio::time::timeout(Duration::from_secs(6), fetch_provider_models(&snap)).await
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

pub(super) async fn fetch_provider_models_handler(
    State(st): State<Arc<WebState>>,
    principal: Option<Extension<AuthPrincipal>>,
    Path(id): Path<String>,
    body: Bytes,
) -> impl IntoResponse {
    let req: FetchModelsReq = if body.is_empty() {
        FetchModelsReq::default()
    } else {
        serde_json::from_slice(&body).unwrap_or_default()
    };

    let has_sensitive_override = req
        .base_url
        .as_deref()
        .map(str::trim)
        .is_some_and(|s| !s.is_empty())
        || req
            .api_key
            .as_deref()
            .map(str::trim)
            .is_some_and(|s| !s.is_empty())
        || req
            .auth_file
            .as_deref()
            .map(str::trim)
            .is_some_and(|s| !s.is_empty())
        || req
            .account_id
            .as_deref()
            .map(str::trim)
            .is_some_and(|s| !s.is_empty());
    if has_sensitive_override {
        if let Err(resp) = super::require_master(principal.as_ref().map(|e| &e.0)) {
            return resp;
        }
    }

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

    let supplied_new_key = req
        .api_key
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    if let Some(u) = req
        .base_url
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        if !urls_same_origin(&profile.base_url, u) && supplied_new_key.is_none() {
            // Never send stored credentials to a different origin.
            profile.api_key.clear();
            profile.refresh_token.clear();
            profile.auth_file.clear();
        }
        if u != profile.base_url {
            profile.base_url = u.to_string();
            has_unsaved_override = true;
        }
    }
    if let Some(k) = supplied_new_key {
        if k != profile.api_key {
            profile.api_key = k.to_string();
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

pub(super) async fn reset_provider_models_handler(
    State(st): State<Arc<WebState>>,
    principal: Option<Extension<AuthPrincipal>>,
    Path(id): Path<String>,
) -> impl IntoResponse {
    if let Err(resp) = super::require_master(principal.as_ref().map(|e| &e.0)) {
        return resp;
    }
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
