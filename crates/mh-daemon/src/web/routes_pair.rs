//! HTTP routes for one-time pairing, paired session management, and TLS metadata/rotation.

use super::pairing::{
    build_clear_session_cookie, build_session_cookie, parse_session_cookie, AuthPrincipal,
    PairError, DEFAULT_PAIR_TTL_SECS, DEFAULT_SESSION_TTL_SECS,
};
use super::state::WebState;
use axum::{
    extract::{ConnectInfo, Extension, Path, State},
    http::{header, HeaderMap, HeaderValue, StatusCode},
    response::IntoResponse,
    Json,
};
use serde::Deserialize;
use std::net::SocketAddr;
use std::sync::Arc;

pub(crate) fn require_master(
    principal: Option<&AuthPrincipal>,
) -> Result<(), (StatusCode, Json<serde_json::Value>)> {
    if principal.map(AuthPrincipal::is_master).unwrap_or(false) {
        Ok(())
    } else {
        Err((
            StatusCode::FORBIDDEN,
            Json(serde_json::json!({
                "ok": false,
                "error": "master auth token required for this operation"
            })),
        ))
    }
}

fn pair_error_response(err: PairError) -> (StatusCode, HeaderMap, Json<serde_json::Value>) {
    let mut headers = HeaderMap::new();
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    match err {
        PairError::InvalidOrExpired => (
            StatusCode::UNAUTHORIZED,
            headers,
            Json(serde_json::json!({
                "ok": false,
                "error": "invalid or expired pairing code"
            })),
        ),
        PairError::RateLimited(retry_secs) => {
            if let Ok(hv) = HeaderValue::from_str(&retry_secs.to_string()) {
                headers.insert(header::RETRY_AFTER, hv);
            }
            (
                StatusCode::TOO_MANY_REQUESTS,
                headers,
                Json(serde_json::json!({
                    "ok": false,
                    "error": "too many failed pairing attempts; try again later"
                })),
            )
        }
        PairError::TooManyPending => (
            StatusCode::TOO_MANY_REQUESTS,
            headers,
            Json(serde_json::json!({
                "ok": false,
                "error": "too many active pairing codes; wait for expiry"
            })),
        ),
        PairError::TooManySessions => (
            StatusCode::TOO_MANY_REQUESTS,
            headers,
            Json(serde_json::json!({
                "ok": false,
                "error": "too many active paired sessions; revoke unused sessions first"
            })),
        ),
        PairError::RngFailed => (
            StatusCode::INTERNAL_SERVER_ERROR,
            headers,
            Json(serde_json::json!({
                "ok": false,
                "error": "CSPRNG failure"
            })),
        ),
    }
}

#[derive(Deserialize, Default)]
pub(super) struct CreatePairReq {
    ttl_secs: Option<i64>,
    session_ttl_secs: Option<i64>,
    label: Option<String>,
}

pub(super) async fn create_pair_handler(
    State(st): State<Arc<WebState>>,
    principal: Option<Extension<AuthPrincipal>>,
    headers: HeaderMap,
    Json(req): Json<CreatePairReq>,
) -> impl IntoResponse {
    if let Err(resp) = require_master(principal.as_ref().map(|e| &e.0)) {
        return (resp.0, HeaderMap::new(), resp.1);
    }
    let ttl = req.ttl_secs.unwrap_or(DEFAULT_PAIR_TTL_SECS);
    let sess_ttl = req.session_ttl_secs.unwrap_or(DEFAULT_SESSION_TTL_SECS);
    match st.pairing.create_code(ttl, sess_ttl, req.label.as_deref()) {
        Ok(created) => {
            let scheme = if st.tls_enabled { "https" } else { "http" };
            let (bind_host, bind_port) = crate::config::parse_bind_host_port(&st.running_bind);
            let fallback_host = if bind_host == "0.0.0.0" || bind_host == "::" {
                format!("127.0.0.1:{}", bind_port)
            } else if bind_host.contains(':') {
                format!("[{}]:{}", bind_host, bind_port)
            } else {
                format!("{}:{}", bind_host, bind_port)
            };
            let display_host = headers
                .get(header::HOST)
                .and_then(|v| v.to_str().ok())
                .and_then(super::origin::validate_host_authority)
                .unwrap_or(fallback_host);
            // Put pairing code in URL fragment (#pair=) so it is never sent in HTTP requests, access logs, or Referer.
            let pair_url = format!("{}://{}/#pair={}", scheme, display_host, created.code);
            let fp = st.tls_fingerprint_sha256.read().await.clone();
            let mut resp_headers = HeaderMap::new();
            resp_headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
            (
                StatusCode::OK,
                resp_headers,
                Json(serde_json::json!({
                    "ok": true,
                    "pair_id": created.pair_id,
                    "code": created.code,
                    "ttl_secs": created.ttl_secs,
                    "session_ttl_secs": created.session_ttl_secs,
                    "expires_at": created.expires_at,
                    "pair_url": pair_url,
                    "tls_enabled": st.tls_enabled,
                    "tls_fingerprint_sha256": fp,
                })),
            )
        }
        Err(err) => pair_error_response(err),
    }
}

#[derive(Deserialize)]
pub(super) struct RedeemPairReq {
    code: String,
    label: Option<String>,
    /// `"cookie"` (default, HttpOnly; SameSite=Strict, token omitted from JSON) or `"bearer"` (returns session_token).
    #[serde(default = "default_delivery")]
    delivery: String,
}

fn default_delivery() -> String {
    "cookie".to_string()
}

pub(super) async fn redeem_pair_handler(
    State(st): State<Arc<WebState>>,
    connect_info: Option<Extension<ConnectInfo<SocketAddr>>>,
    Json(req): Json<RedeemPairReq>,
) -> impl IntoResponse {
    let client_ip = connect_info.map(|Extension(ConnectInfo(sa))| sa.ip());
    let delivery = req.delivery.trim().to_ascii_lowercase();
    let want_cookie = delivery != "bearer";
    let want_bearer = delivery == "bearer" || delivery == "both";

    match st
        .pairing
        .redeem_code(&req.code, req.label.as_deref(), client_ip)
    {
        Ok(redeemed) => {
            let mut resp_headers = HeaderMap::new();
            resp_headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
            if want_cookie {
                let cookie = build_session_cookie(
                    &redeemed.session_token,
                    redeemed.session_ttl_secs,
                    st.tls_enabled,
                );
                if let Ok(hv) = HeaderValue::from_str(&cookie) {
                    resp_headers.insert(header::SET_COOKIE, hv);
                }
            }
            let mut body = serde_json::json!({
                "ok": true,
                "session": redeemed.view,
                "expires_in_secs": redeemed.session_ttl_secs,
                "delivery": if want_cookie && want_bearer { "both" } else if want_bearer { "bearer" } else { "cookie" },
                "tls_enabled": st.tls_enabled,
            });
            if want_bearer {
                body["session_token"] = serde_json::json!(redeemed.session_token);
            }
            (StatusCode::OK, resp_headers, Json(body))
        }
        Err(err) => pair_error_response(err),
    }
}

#[derive(Deserialize, Default)]
pub(super) struct SessionFromTokenReq {
    label: Option<String>,
    session_ttl_secs: Option<i64>,
}

/// Exchange an authenticated master Bearer/header token for a short-lived HttpOnly cookie session
/// so browsers never persist the long-lived master token in sessionStorage or URLs.
pub(super) async fn session_from_token_handler(
    State(st): State<Arc<WebState>>,
    principal: Option<Extension<AuthPrincipal>>,
    connect_info: Option<Extension<ConnectInfo<SocketAddr>>>,
    body: Option<Json<SessionFromTokenReq>>,
) -> impl IntoResponse {
    if let Err(resp) = require_master(principal.as_ref().map(|e| &e.0)) {
        return (resp.0, HeaderMap::new(), resp.1);
    }
    let req = body.map(|b| b.0).unwrap_or_default();
    let ttl = req.session_ttl_secs.unwrap_or(DEFAULT_SESSION_TTL_SECS);
    let client_ip = connect_info.map(|Extension(ConnectInfo(sa))| sa.ip());
    match st
        .pairing
        .create_session_from_master(req.label.as_deref(), ttl, client_ip)
    {
        Ok(redeemed) => {
            let mut resp_headers = HeaderMap::new();
            resp_headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
            let cookie = build_session_cookie(
                &redeemed.session_token,
                redeemed.session_ttl_secs,
                st.tls_enabled,
            );
            if let Ok(hv) = HeaderValue::from_str(&cookie) {
                resp_headers.insert(header::SET_COOKIE, hv);
            }
            (
                StatusCode::OK,
                resp_headers,
                Json(serde_json::json!({
                    "ok": true,
                    "session": redeemed.view,
                    "expires_in_secs": redeemed.session_ttl_secs,
                    "tls_enabled": st.tls_enabled,
                })),
            )
        }
        Err(err) => pair_error_response(err),
    }
}

pub(super) async fn pair_me_handler(
    State(st): State<Arc<WebState>>,
    principal: Option<Extension<AuthPrincipal>>,
) -> impl IntoResponse {
    let cfg = st.cfg.read().await;
    let fp = st.tls_fingerprint_sha256.read().await.clone();
    let expires_at_cert = st.tls_expires_at.read().await.clone();
    let (pending_codes, active_sessions) = st.pairing.active_counts();
    let mut resp_headers = HeaderMap::new();
    resp_headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));

    let (kind, session) = match principal.as_ref().map(|e| &e.0) {
        Some(AuthPrincipal::Master) => ("master", None),
        Some(AuthPrincipal::PairedSession(v)) => ("paired", Some(v.clone())),
        None => ("unknown", None),
    };
    (
        StatusCode::OK,
        resp_headers,
        Json(serde_json::json!({
            "ok": true,
            "principal": kind,
            "session": session,
            "tls_enabled": st.tls_enabled,
            "tls_self_signed": st.tls_self_signed,
            "tls_fingerprint_sha256": fp,
            "tls_cert_expires_at": expires_at_cert,
            "allow_lan_origins": cfg.server.allow_lan_origins,
            "allow_tailscale_origins": cfg.server.allow_tailscale_origins,
            "allow_wireguard_origins": cfg.server.allow_wireguard_origins,
            "wireguard_cidrs": cfg.server.wireguard_cidrs,
            "allowed_origins": cfg.server.allowed_origins,
            "allow_legacy_query_token": cfg.server.allow_legacy_query_token,
            "pending_codes": pending_codes,
            "active_sessions": active_sessions,
        })),
    )
}

pub(super) async fn pair_logout_handler(
    State(st): State<Arc<WebState>>,
    principal: Option<Extension<AuthPrincipal>>,
    headers: HeaderMap,
) -> impl IntoResponse {
    let mut revoked = false;
    if let Some(Extension(AuthPrincipal::PairedSession(v))) = principal {
        revoked = st.pairing.revoke_session(&v.session_id);
    } else if let Some(tok) = parse_session_cookie(&headers) {
        if let Some(v) = st.pairing.verify_session_token(&tok) {
            revoked = st.pairing.revoke_session(&v.session_id);
        }
    }
    let mut resp_headers = HeaderMap::new();
    resp_headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    if let Ok(hv) = HeaderValue::from_str(&build_clear_session_cookie(st.tls_enabled)) {
        resp_headers.insert(header::SET_COOKIE, hv);
    }
    (
        StatusCode::OK,
        resp_headers,
        Json(serde_json::json!({ "ok": true, "revoked": revoked })),
    )
}

pub(super) async fn list_pair_sessions_handler(
    State(st): State<Arc<WebState>>,
    principal: Option<Extension<AuthPrincipal>>,
) -> impl IntoResponse {
    if let Err(resp) = require_master(principal.as_ref().map(|e| &e.0)) {
        return (resp.0, HeaderMap::new(), resp.1);
    }
    let (pending_codes, _) = st.pairing.active_counts();
    let sessions = st.pairing.list_sessions();
    let mut resp_headers = HeaderMap::new();
    resp_headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    (
        StatusCode::OK,
        resp_headers,
        Json(serde_json::json!({
            "ok": true,
            "pending_codes": pending_codes,
            "sessions": sessions,
        })),
    )
}

pub(super) async fn revoke_pair_session_handler(
    State(st): State<Arc<WebState>>,
    principal: Option<Extension<AuthPrincipal>>,
    Path(id): Path<String>,
) -> impl IntoResponse {
    if let Err(resp) = require_master(principal.as_ref().map(|e| &e.0)) {
        return resp;
    }
    let ok = st.pairing.revoke_session(&id);
    if ok {
        (
            StatusCode::OK,
            Json(serde_json::json!({ "ok": true, "revoked": true })),
        )
    } else {
        (
            StatusCode::NOT_FOUND,
            Json(serde_json::json!({ "ok": false, "error": "paired session not found" })),
        )
    }
}

pub(super) async fn revoke_all_pair_sessions_handler(
    State(st): State<Arc<WebState>>,
    principal: Option<Extension<AuthPrincipal>>,
) -> impl IntoResponse {
    if let Err(resp) = require_master(principal.as_ref().map(|e| &e.0)) {
        return resp;
    }
    let revoked_count = st.pairing.revoke_all_sessions();
    (
        StatusCode::OK,
        Json(serde_json::json!({ "ok": true, "revoked_count": revoked_count })),
    )
}

pub(super) async fn regenerate_tls_cert_handler(
    State(st): State<Arc<WebState>>,
    principal: Option<Extension<AuthPrincipal>>,
) -> impl IntoResponse {
    if let Err(resp) = require_master(principal.as_ref().map(|e| &e.0)) {
        return resp;
    }
    let cfg = st.cfg.read().await;
    if !cfg.server.tls_cert_path.trim().is_empty() || !cfg.server.tls_key_path.trim().is_empty() {
        return (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({
                "ok": false,
                "error": "custom TLS cert/key paths are configured; clear them to regenerate self-signed certificate"
            })),
        );
    }
    let (running_host, _) = crate::config::parse_bind_host_port(&st.running_bind);
    let (cfg_host, _) = crate::config::parse_bind_host_port(&cfg.server.bind);
    let bind_ip: std::net::IpAddr = running_host
        .parse()
        .or_else(|_| cfg_host.parse())
        .unwrap_or(std::net::IpAddr::V4(std::net::Ipv4Addr::LOCALHOST));
    let extra_sans = cfg.server.tls_extra_sans.clone();
    drop(cfg);

    match super::tls::regenerate_self_signed_tls(st.store.root_dir(), bind_ip, &extra_sans) {
        Ok((fp, expires_at)) => (
            StatusCode::OK,
            Json(serde_json::json!({
                "ok": true,
                "tls_fingerprint_sha256": fp,
                "tls_cert_expires_at": expires_at,
                "restart_required": true,
                "message": "自签名证书已重新生成，请重启引擎使其生效"
            })),
        ),
        Err(err) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(serde_json::json!({ "ok": false, "error": err.to_string() })),
        ),
    }
}
