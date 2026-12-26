//! HTTP API routes for zero-bloat external local inference engine management (`llama-server` / `.gguf`).
//!
//! Security boundary:
//! - Read-only status/models and server-configured loopback health probes are accessible to
//!   authenticated sessions without exposing raw `api_key`.
//! - All mutating/privileged operations (`config`, `start`, `stop`, `delete model`, and `logs`)
//!   strictly require `AuthPrincipal::Master`.

use super::pairing::AuthPrincipal;
use super::state::WebState;
use crate::local_llm::{
    should_sync_fallback_endpoint, validate_and_normalize_config, LocalLlmConfig,
    DEFAULT_LOG_TAIL_BYTES,
};
use axum::{
    extract::{Extension, Path, Query, State},
    http::StatusCode,
    response::IntoResponse,
    Json,
};
use serde::Deserialize;
use std::sync::Arc;

pub(super) async fn status_handler(State(st): State<Arc<WebState>>) -> impl IntoResponse {
    let (llm_cfg, fb_cfg) = {
        let cfg = st.cfg.read().await;
        (cfg.local_llm.clone(), cfg.to_local_fallback_config())
    };
    let status = st
        .local_llm
        .status(
            &llm_cfg,
            st.store.root_dir(),
            &fb_cfg,
            &st.local_health_cache,
            false,
        )
        .await;
    (
        StatusCode::OK,
        Json(serde_json::json!({
            "ok": true,
            "status": status,
        })),
    )
}

pub(super) async fn list_models_handler(State(st): State<Arc<WebState>>) -> impl IntoResponse {
    let llm_cfg = st.cfg.read().await.local_llm.clone();
    let scan = st
        .local_llm
        .list_models(&llm_cfg, st.store.root_dir())
        .await;
    (
        StatusCode::OK,
        Json(serde_json::json!({
            "ok": true,
            "models_dir": scan.models_dir,
            "exists": scan.exists,
            "models": scan.models,
            "skipped_invalid": scan.skipped_invalid,
        })),
    )
}

#[derive(Deserialize, Default)]
pub(super) struct ProbeReq {
    #[serde(default)]
    force: bool,
}

pub(super) async fn probe_handler(
    State(st): State<Arc<WebState>>,
    body: Option<Json<ProbeReq>>,
) -> impl IntoResponse {
    let force = body.map(|b| b.force).unwrap_or(false);
    let (llm_cfg, fb_cfg) = {
        let cfg = st.cfg.read().await;
        (cfg.local_llm.clone(), cfg.to_local_fallback_config())
    };
    // Only probe the server-configured endpoint (never accept arbitrary URLs from request body).
    let health = st
        .local_llm
        .probe(&llm_cfg, &fb_cfg, &st.local_health_cache, force)
        .await;
    (
        StatusCode::OK,
        Json(serde_json::json!({
            "ok": true,
            "health": health,
        })),
    )
}

#[derive(Deserialize, Default)]
pub(super) struct LogsQuery {
    bytes: Option<usize>,
}

pub(super) async fn logs_handler(
    State(st): State<Arc<WebState>>,
    principal: Option<Extension<AuthPrincipal>>,
    Query(query): Query<LogsQuery>,
) -> impl IntoResponse {
    if let Err(resp) = super::require_master(principal.as_ref().map(|e| &e.0)) {
        return resp;
    }
    let bytes = query.bytes.unwrap_or(DEFAULT_LOG_TAIL_BYTES);
    let api_key = st.cfg.read().await.local_llm.api_key.clone();
    match st.local_llm.read_log_tail_redacted(
        bytes,
        (!api_key.trim().is_empty()).then_some(api_key.as_str()),
    ) {
        Ok(log) => (
            StatusCode::OK,
            Json(serde_json::json!({
                "ok": true,
                "log": log,
            })),
        ),
        Err(err) => (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({
                "ok": false,
                "error": err.to_string(),
            })),
        ),
    }
}

#[derive(Deserialize, Default)]
pub(super) struct UpdateLocalLlmConfigReq {
    binary_path: Option<String>,
    models_dir: Option<String>,
    selected_model: Option<String>,
    host: Option<String>,
    port: Option<u16>,
    ctx_size: Option<u32>,
    threads: Option<u32>,
    gpu_layers: Option<u32>,
    batch_size: Option<u32>,
    extra_args: Option<Vec<String>>,
    api_key: Option<String>,
    clear_api_key: Option<bool>,
    allow_non_loopback: Option<bool>,
    auto_sync_fallback: Option<bool>,
}

pub(super) async fn update_config_handler(
    State(st): State<Arc<WebState>>,
    principal: Option<Extension<AuthPrincipal>>,
    Json(req): Json<UpdateLocalLlmConfigReq>,
) -> impl IntoResponse {
    if let Err(resp) = super::require_master(principal.as_ref().map(|e| &e.0)) {
        return resp;
    }

    let mut cfg = st.cfg.write().await;
    let mut candidate: LocalLlmConfig = cfg.local_llm.clone();
    if let Some(v) = req.binary_path {
        candidate.binary_path = v;
    }
    if let Some(v) = req.models_dir {
        candidate.models_dir = v;
    }
    if let Some(v) = req.selected_model {
        candidate.selected_model = v;
    }
    if let Some(v) = req.host {
        candidate.host = v;
    }
    if let Some(v) = req.port {
        candidate.port = v;
    }
    if let Some(v) = req.ctx_size {
        candidate.ctx_size = v;
    }
    if let Some(v) = req.threads {
        candidate.threads = v;
    }
    if let Some(v) = req.gpu_layers {
        candidate.gpu_layers = v;
    }
    if let Some(v) = req.batch_size {
        candidate.batch_size = v;
    }
    if let Some(v) = req.extra_args {
        candidate.extra_args = v;
    }
    if req.clear_api_key.unwrap_or(false) {
        candidate.api_key.clear();
    } else if let Some(k) = req.api_key {
        let trimmed = k.trim();
        if !trimmed.is_empty() {
            candidate.api_key = trimmed.to_string();
        }
    }
    if let Some(v) = req.allow_non_loopback {
        candidate.allow_non_loopback = v;
    }
    if let Some(v) = req.auto_sync_fallback {
        candidate.auto_sync_fallback = v;
    }

    let normalized = match validate_and_normalize_config(&candidate, st.store.root_dir()) {
        Ok(n) => n,
        Err(err) => {
            return (
                StatusCode::BAD_REQUEST,
                Json(serde_json::json!({ "ok": false, "error": err.to_string() })),
            );
        }
    };

    cfg.local_llm = normalized.clone();
    if normalized.auto_sync_fallback {
        if let Some(url) = should_sync_fallback_endpoint(&normalized.host, normalized.port) {
            cfg.local_fallback.endpoint_url = url;
            if !normalized.selected_model.trim().is_empty() {
                cfg.local_fallback.model = normalized.selected_model.clone();
            }
            if !normalized.api_key.trim().is_empty() {
                cfg.local_fallback.api_key = normalized.api_key.clone();
            } else if req.clear_api_key.unwrap_or(false) {
                cfg.local_fallback.api_key.clear();
            }
        }
    }

    let models_dir = st
        .local_llm
        .effective_models_dir(&cfg.local_llm, st.store.root_dir());
    let view = cfg.local_llm.to_view(&models_dir);
    let save_res = st.persist_config(&cfg).await;
    drop(cfg);

    if let Err(err) = save_res {
        return (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(serde_json::json!({ "ok": false, "error": err })),
        );
    }

    st.local_health_cache.invalidate().await;
    st.cloud_health_tracker.reset();

    (
        StatusCode::OK,
        Json(serde_json::json!({
            "ok": true,
            "config": view,
        })),
    )
}

#[derive(Deserialize, Default)]
pub(super) struct StartReq {
    model: Option<String>,
}

pub(super) async fn start_handler(
    State(st): State<Arc<WebState>>,
    principal: Option<Extension<AuthPrincipal>>,
    body: Option<Json<StartReq>>,
) -> impl IntoResponse {
    if let Err(resp) = super::require_master(principal.as_ref().map(|e| &e.0)) {
        return resp;
    }

    let model_override = body
        .and_then(|b| b.0.model)
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());

    let llm_cfg = st.cfg.read().await.local_llm.clone();
    match st
        .local_llm
        .start(
            &llm_cfg,
            st.store.root_dir(),
            model_override.as_deref(),
            false,
        )
        .await
    {
        Ok(status) => {
            if let Some(ref active_model) = status.active_model {
                let mut cfg = st.cfg.write().await;
                cfg.local_llm.selected_model = active_model.clone();
                if cfg.local_llm.auto_sync_fallback {
                    if let Some(url) = should_sync_fallback_endpoint(&status.host, status.port) {
                        cfg.local_fallback.endpoint_url = url;
                        cfg.local_fallback.model = active_model.clone();
                        cfg.local_fallback.api_key = cfg.local_llm.api_key.trim().to_string();
                    }
                }
                let _ = st.persist_config(&cfg).await;
            }
            st.local_health_cache.invalidate().await;
            st.cloud_health_tracker.reset();
            (
                StatusCode::OK,
                Json(serde_json::json!({
                    "ok": true,
                    "status": status,
                })),
            )
        }
        Err(err) => (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({
                "ok": false,
                "error": err.to_string(),
            })),
        ),
    }
}

pub(super) async fn stop_handler(
    State(st): State<Arc<WebState>>,
    principal: Option<Extension<AuthPrincipal>>,
) -> impl IntoResponse {
    if let Err(resp) = super::require_master(principal.as_ref().map(|e| &e.0)) {
        return resp;
    }

    match st.local_llm.stop().await {
        Ok((stopped, pid, exit_code)) => {
            st.local_health_cache.invalidate().await;
            (
                StatusCode::OK,
                Json(serde_json::json!({
                    "ok": true,
                    "stopped": stopped,
                    "pid": pid,
                    "exit_code": exit_code,
                })),
            )
        }
        Err(err) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(serde_json::json!({
                "ok": false,
                "error": err.to_string(),
            })),
        ),
    }
}

pub(super) async fn delete_model_handler(
    State(st): State<Arc<WebState>>,
    principal: Option<Extension<AuthPrincipal>>,
    Path(name): Path<String>,
) -> impl IntoResponse {
    if let Err(resp) = super::require_master(principal.as_ref().map(|e| &e.0)) {
        return resp;
    }

    let llm_cfg = st.cfg.read().await.local_llm.clone();
    match st
        .local_llm
        .delete_model(&llm_cfg, st.store.root_dir(), &name)
        .await
    {
        Ok(deleted) => {
            let mut cfg = st.cfg.write().await;
            if cfg.local_llm.selected_model == deleted {
                cfg.local_llm.selected_model.clear();
                let _ = st.persist_config(&cfg).await;
            }
            (
                StatusCode::OK,
                Json(serde_json::json!({
                    "ok": true,
                    "deleted": deleted,
                })),
            )
        }
        Err(err) => (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({
                "ok": false,
                "error": err.to_string(),
            })),
        ),
    }
}
