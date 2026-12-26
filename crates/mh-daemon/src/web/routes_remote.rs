use super::pairing::AuthPrincipal;
use super::state::WebState;
use axum::{
    body::Bytes,
    extract::{Extension, Path, Query, State},
    http::StatusCode,
    response::IntoResponse,
    Json,
};
use mh_core::{effective_group_label, McpServerConfig, SshHostConfig};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::sync::Arc;

fn default_true_flag() -> bool {
    true
}

fn default_mcp_timeout_secs() -> u64 {
    20
}

fn default_ssh_port() -> u16 {
    22
}

fn default_ssh_timeout_secs() -> u64 {
    30
}

#[derive(Deserialize, Default)]
pub(super) struct FleetFilterQuery {
    group: Option<String>,
    tag: Option<String>,
}

#[derive(Deserialize, Default)]
pub(super) struct FleetProbeReq {
    #[serde(default)]
    group: Option<String>,
    #[serde(default)]
    tag: Option<String>,
}

// === External MCP Client Fleet Handlers ===

#[derive(Serialize)]
pub(super) struct McpServerView {
    id: String,
    name: String,
    endpoint: String,
    has_token: bool,
    token_preview: String,
    headers: HashMap<String, String>,
    enabled: bool,
    timeout_secs: u64,
    description: String,
    group: String,
    tags: Vec<String>,
    tool_allowlist: Vec<String>,
    cached_tools_count: Option<usize>,
    last_probe_latency_ms: Option<u64>,
    last_probed_at_ms: Option<i64>,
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

fn to_mcp_view(s: McpServerConfig, cache_meta: Option<(i64, u64, usize)>) -> McpServerView {
    let (has_token, token_preview) = mask_token_preview(&s.bearer_token);
    let group = effective_group_label(&s.group).to_string();
    McpServerView {
        id: s.id,
        name: s.name,
        endpoint: s.endpoint,
        has_token,
        token_preview,
        headers: s.headers,
        enabled: s.enabled,
        timeout_secs: s.timeout_secs,
        description: s.description,
        group,
        tags: s.tags,
        tool_allowlist: s.tool_allowlist,
        cached_tools_count: cache_meta.map(|m| m.2),
        last_probe_latency_ms: cache_meta.map(|m| m.1),
        last_probed_at_ms: cache_meta.map(|m| m.0),
    }
}

#[derive(Deserialize)]
pub(super) struct SaveMcpClientReq {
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
    #[serde(default)]
    group: String,
    #[serde(default)]
    tags: Vec<String>,
    #[serde(default)]
    tool_allowlist: Vec<String>,
}

pub(super) async fn list_mcp_clients_handler(
    State(st): State<Arc<WebState>>,
    Query(q): Query<FleetFilterQuery>,
) -> impl IntoResponse {
    match st.mcp_clients.list_servers().await {
        Ok(servers) => {
            let g_filter = q.group.as_deref().map(str::trim).filter(|s| !s.is_empty());
            let t_filter = q.tag.as_deref().map(str::trim).filter(|s| !s.is_empty());
            let mut views = Vec::new();
            for s in servers {
                if let Some(g) = g_filter {
                    if !effective_group_label(&s.group).eq_ignore_ascii_case(g) {
                        continue;
                    }
                }
                if let Some(t) = t_filter {
                    if !s.tags.iter().any(|x| x.eq_ignore_ascii_case(t)) {
                        continue;
                    }
                }
                let cache_meta = st.mcp_clients.cached_status(&s.id).await;
                views.push(to_mcp_view(s, cache_meta));
            }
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

pub(super) async fn save_mcp_client_handler(
    State(st): State<Arc<WebState>>,
    principal: Option<Extension<AuthPrincipal>>,
    Json(req): Json<SaveMcpClientReq>,
) -> impl IntoResponse {
    if let Err(resp) = super::require_master(principal.as_ref().map(|e| &e.0)) {
        return resp;
    }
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
            group: req.group,
            tags: req.tags,
            tool_allowlist: req.tool_allowlist,
        })
        .await
    {
        Ok(saved) => (
            StatusCode::OK,
            Json(serde_json::json!({ "ok": true, "client": to_mcp_view(saved, None) })),
        ),
        Err(err) => (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({ "ok": false, "error": err.to_string() })),
        ),
    }
}

pub(super) async fn delete_mcp_client_handler(
    State(st): State<Arc<WebState>>,
    principal: Option<Extension<AuthPrincipal>>,
    Path(id): Path<String>,
) -> impl IntoResponse {
    if let Err(resp) = super::require_master(principal.as_ref().map(|e| &e.0)) {
        return resp;
    }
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

pub(super) async fn probe_mcp_client_handler(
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
    let report = st.mcp_clients.probe_server_detailed(&srv).await;
    if report.ok {
        (
            StatusCode::OK,
            Json(serde_json::json!({
                "ok": true,
                "tools": report.tools,
                "report": report,
            })),
        )
    } else {
        let err_msg = report
            .error
            .clone()
            .unwrap_or_else(|| "MCP probe failed".to_string());
        (
            StatusCode::BAD_GATEWAY,
            Json(serde_json::json!({
                "ok": false,
                "error": err_msg,
                "report": report,
            })),
        )
    }
}

pub(super) async fn probe_all_mcp_clients_handler(
    State(st): State<Arc<WebState>>,
    body: Bytes,
) -> impl IntoResponse {
    let req: FleetProbeReq = if body.is_empty() {
        FleetProbeReq::default()
    } else {
        serde_json::from_slice(&body).unwrap_or_default()
    };
    match st
        .mcp_clients
        .probe_fleet(req.group.as_deref(), req.tag.as_deref())
        .await
    {
        Ok(reports) => {
            let total = reports.len();
            let online = reports.iter().filter(|r| r.ok).count();
            let offline = total.saturating_sub(online);
            (
                StatusCode::OK,
                Json(serde_json::json!({
                    "ok": true,
                    "total": total,
                    "online": online,
                    "offline": offline,
                    "reports": reports,
                })),
            )
        }
        Err(err) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(serde_json::json!({ "ok": false, "error": err.to_string() })),
        ),
    }
}

// === Controlled Key-Only SSH Host Registry Handlers ===

#[derive(Deserialize)]
pub(super) struct SaveSshHostReq {
    id: String,
    #[serde(default)]
    name: String,
    host: String,
    #[serde(default = "default_ssh_port")]
    port: u16,
    user: String,
    identity_file: String,
    #[serde(default = "default_true_flag")]
    verify_host_key: bool,
    #[serde(default)]
    known_hosts_file: String,
    #[serde(default)]
    group: String,
    #[serde(default = "default_true_flag")]
    enabled: bool,
    #[serde(default)]
    tags: Vec<String>,
    #[serde(default = "default_ssh_timeout_secs")]
    timeout_secs: u64,
    #[serde(default)]
    description: String,
    #[serde(default)]
    password: Option<String>,
}

pub(super) async fn list_ssh_hosts_handler(
    State(st): State<Arc<WebState>>,
    Query(q): Query<FleetFilterQuery>,
) -> impl IntoResponse {
    match st
        .ssh_hosts
        .list_hosts_filtered(q.group.as_deref(), q.tag.as_deref())
        .await
    {
        Ok(hosts) => (
            StatusCode::OK,
            Json(serde_json::json!({ "ok": true, "hosts": hosts })),
        ),
        Err(err) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(serde_json::json!({ "ok": false, "error": err.to_string() })),
        ),
    }
}

pub(super) async fn save_ssh_host_handler(
    State(st): State<Arc<WebState>>,
    principal: Option<Extension<AuthPrincipal>>,
    Json(req): Json<SaveSshHostReq>,
) -> impl IntoResponse {
    if let Err(resp) = super::require_master(principal.as_ref().map(|e| &e.0)) {
        return resp;
    }
    if req
        .password
        .as_deref()
        .map(str::trim)
        .is_some_and(|p| !p.is_empty())
    {
        return (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({
                "ok": false,
                "error": "SSH password authentication is forbidden by security policy; use public-key identity_file instead"
            })),
        );
    }

    match st
        .ssh_hosts
        .upsert_host(SshHostConfig {
            id: req.id,
            name: req.name,
            host: req.host,
            port: req.port,
            user: req.user,
            identity_file: req.identity_file,
            verify_host_key: req.verify_host_key,
            known_hosts_file: req.known_hosts_file,
            group: req.group,
            enabled: req.enabled,
            tags: req.tags,
            timeout_secs: req.timeout_secs,
            description: req.description,
        })
        .await
    {
        Ok(saved) => (
            StatusCode::OK,
            Json(serde_json::json!({ "ok": true, "host": saved })),
        ),
        Err(err) => (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({ "ok": false, "error": err.to_string() })),
        ),
    }
}

pub(super) async fn delete_ssh_host_handler(
    State(st): State<Arc<WebState>>,
    principal: Option<Extension<AuthPrincipal>>,
    Path(id): Path<String>,
) -> impl IntoResponse {
    if let Err(resp) = super::require_master(principal.as_ref().map(|e| &e.0)) {
        return resp;
    }
    match st.ssh_hosts.delete_host(&id).await {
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

pub(super) async fn probe_ssh_host_handler(
    State(st): State<Arc<WebState>>,
    Path(id): Path<String>,
) -> impl IntoResponse {
    let host = match st.ssh_hosts.get_host(&id).await {
        Ok(h) => h,
        Err(err) => {
            return (
                StatusCode::NOT_FOUND,
                Json(serde_json::json!({ "ok": false, "error": err.to_string() })),
            );
        }
    };
    let report = st.ssh_hosts.probe_host(&host).await;
    if report.ok {
        (
            StatusCode::OK,
            Json(serde_json::json!({ "ok": true, "report": report })),
        )
    } else {
        let err_msg = report
            .error
            .clone()
            .unwrap_or_else(|| "SSH probe failed".to_string());
        (
            StatusCode::BAD_GATEWAY,
            Json(serde_json::json!({
                "ok": false,
                "error": err_msg,
                "report": report,
            })),
        )
    }
}

pub(super) async fn probe_all_ssh_hosts_handler(
    State(st): State<Arc<WebState>>,
    body: Bytes,
) -> impl IntoResponse {
    let req: FleetProbeReq = if body.is_empty() {
        FleetProbeReq::default()
    } else {
        serde_json::from_slice(&body).unwrap_or_default()
    };
    match st
        .ssh_hosts
        .probe_fleet(req.group.as_deref(), req.tag.as_deref())
        .await
    {
        Ok(reports) => {
            let total = reports.len();
            let online = reports.iter().filter(|r| r.ok).count();
            let offline = total.saturating_sub(online);
            (
                StatusCode::OK,
                Json(serde_json::json!({
                    "ok": true,
                    "total": total,
                    "online": online,
                    "offline": offline,
                    "reports": reports,
                })),
            )
        }
        Err(err) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(serde_json::json!({ "ok": false, "error": err.to_string() })),
        ),
    }
}
