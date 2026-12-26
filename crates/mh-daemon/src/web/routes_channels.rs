use super::pairing::AuthPrincipal;
use super::state::WebState;
use crate::channels::{
    router::{route_inbound_callback, route_inbound_message, InboundCallback, InboundMessage},
    webhook::{authenticate_inbound_request, parse_webhook_inbound, WebhookInboundPayload},
    ChannelConfig, ChannelKind,
};
use axum::{
    body::Bytes,
    extract::{Extension, Path, State},
    http::{HeaderMap, StatusCode},
    response::IntoResponse,
    Json,
};
use std::sync::Arc;

pub(super) async fn list_channels_handler(State(st): State<Arc<WebState>>) -> impl IntoResponse {
    match st.channels.list_status().await {
        Ok(channels) => (
            StatusCode::OK,
            Json(serde_json::json!({ "ok": true, "channels": channels })),
        ),
        Err(err) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(serde_json::json!({ "ok": false, "error": err.to_string() })),
        ),
    }
}

pub(super) async fn save_channel_handler(
    State(st): State<Arc<WebState>>,
    principal: Option<Extension<AuthPrincipal>>,
    Json(req): Json<ChannelConfig>,
) -> impl IntoResponse {
    if let Err(resp) = super::require_master(principal.as_ref().map(|e| &e.0)) {
        return resp;
    }
    match st.channels.upsert_channel(st.clone(), req).await {
        Ok(view) => (
            StatusCode::OK,
            Json(serde_json::json!({ "ok": true, "channel": view })),
        ),
        Err(err) => (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({ "ok": false, "error": err.to_string() })),
        ),
    }
}

pub(super) async fn delete_channel_handler(
    State(st): State<Arc<WebState>>,
    principal: Option<Extension<AuthPrincipal>>,
    Path(id): Path<String>,
) -> impl IntoResponse {
    if let Err(resp) = super::require_master(principal.as_ref().map(|e| &e.0)) {
        return resp;
    }
    match st.channels.delete_channel(&id).await {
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

pub(super) async fn start_channel_handler(
    State(st): State<Arc<WebState>>,
    principal: Option<Extension<AuthPrincipal>>,
    Path(id): Path<String>,
) -> impl IntoResponse {
    if let Err(resp) = super::require_master(principal.as_ref().map(|e| &e.0)) {
        return resp;
    }
    match st.channels.start_channel(st.clone(), &id).await {
        Ok(()) => (StatusCode::OK, Json(serde_json::json!({ "ok": true }))),
        Err(err) => (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({ "ok": false, "error": err.to_string() })),
        ),
    }
}

pub(super) async fn stop_channel_handler(
    State(st): State<Arc<WebState>>,
    principal: Option<Extension<AuthPrincipal>>,
    Path(id): Path<String>,
) -> impl IntoResponse {
    if let Err(resp) = super::require_master(principal.as_ref().map(|e| &e.0)) {
        return resp;
    }
    match st.channels.stop_channel(&id).await {
        Ok(()) => (StatusCode::OK, Json(serde_json::json!({ "ok": true }))),
        Err(err) => (
            StatusCode::NOT_FOUND,
            Json(serde_json::json!({ "ok": false, "error": err.to_string() })),
        ),
    }
}

pub(super) async fn test_channel_handler(
    State(st): State<Arc<WebState>>,
    Path(id): Path<String>,
) -> impl IntoResponse {
    match st.channels.test_channel(&id).await {
        Ok(report) if report.ok => (
            StatusCode::OK,
            Json(serde_json::json!({ "ok": true, "report": report })),
        ),
        Ok(report) => (
            StatusCode::BAD_GATEWAY,
            Json(serde_json::json!({
                "ok": false,
                "error": report.error.clone().unwrap_or_else(|| report.summary.clone()),
                "report": report,
            })),
        ),
        Err(err) => (
            StatusCode::NOT_FOUND,
            Json(serde_json::json!({ "ok": false, "error": err.to_string() })),
        ),
    }
}

pub(super) async fn list_bindings_handler(State(st): State<Arc<WebState>>) -> impl IntoResponse {
    match st.channels.list_bindings().await {
        Ok(bindings) => (
            StatusCode::OK,
            Json(serde_json::json!({ "ok": true, "bindings": bindings })),
        ),
        Err(err) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(serde_json::json!({ "ok": false, "error": err.to_string() })),
        ),
    }
}

pub(super) async fn clear_binding_handler(
    State(st): State<Arc<WebState>>,
    Path((id, chat_id)): Path<(String, String)>,
) -> impl IntoResponse {
    match st.channels.clear_binding(&id, &chat_id).await {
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

pub(super) async fn webhook_inbound_default_handler(
    State(st): State<Arc<WebState>>,
    headers: HeaderMap,
    body: Bytes,
) -> impl IntoResponse {
    let Some(id) = st.channels.find_default_webhook_channel_id().await else {
        return (
            StatusCode::NOT_FOUND,
            Json(serde_json::json!({ "ok": false, "error": "no webhook channel configured" })),
        )
            .into_response();
    };
    handle_webhook_inbound_for(&st, &id, &headers, &body)
        .await
        .into_response()
}

pub(super) async fn webhook_inbound_by_id_handler(
    State(st): State<Arc<WebState>>,
    Path(id): Path<String>,
    headers: HeaderMap,
    body: Bytes,
) -> impl IntoResponse {
    handle_webhook_inbound_for(&st, &id, &headers, &body)
        .await
        .into_response()
}

async fn handle_webhook_inbound_for(
    st: &Arc<WebState>,
    id: &str,
    headers: &HeaderMap,
    body: &Bytes,
) -> (StatusCode, Json<serde_json::Value>) {
    let Some(cfg) = st.channels.get_channel_raw(id).await else {
        return (
            StatusCode::NOT_FOUND,
            Json(serde_json::json!({ "ok": false, "error": "webhook channel not found" })),
        );
    };
    if cfg.kind != ChannelKind::Webhook {
        return (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({ "ok": false, "error": "target channel is not a webhook" })),
        );
    }
    if !cfg.enabled {
        return (
            StatusCode::FORBIDDEN,
            Json(serde_json::json!({ "ok": false, "error": "webhook channel is disabled" })),
        );
    }

    let now = chrono::Utc::now().timestamp();
    if let Err((code, msg)) = authenticate_inbound_request(&cfg, headers, body, now) {
        return (code, Json(serde_json::json!({ "ok": false, "error": msg })));
    }

    let parsed = match parse_webhook_inbound(body) {
        Ok(p) => p,
        Err(msg) => {
            return (
                StatusCode::BAD_REQUEST,
                Json(serde_json::json!({ "ok": false, "error": msg })),
            );
        }
    };

    let res = match parsed {
        WebhookInboundPayload::Message {
            chat_id,
            user_id,
            text,
            message_id,
        } => {
            route_inbound_message(
                st,
                InboundMessage {
                    channel_id: cfg.id,
                    chat_id,
                    user_id,
                    text,
                    message_id,
                },
            )
            .await
        }
        WebhookInboundPayload::Callback {
            chat_id,
            user_id,
            request_id,
            approved,
            allow_session_scope,
            note,
        } => {
            route_inbound_callback(
                st,
                InboundCallback {
                    channel_id: cfg.id,
                    chat_id,
                    user_id,
                    callback_id: None,
                    request_id,
                    approved,
                    allow_session_scope,
                    note,
                },
            )
            .await
        }
    };

    if !res.authorized {
        return (
            StatusCode::FORBIDDEN,
            Json(serde_json::json!({ "ok": false, "error": "sender not in channel allowlist" })),
        );
    }

    let status = if res.ok {
        StatusCode::OK
    } else {
        StatusCode::CONFLICT
    };
    (
        status,
        Json(serde_json::json!({
            "ok": res.ok,
            "authorized": true,
            "steered": res.steered,
            "steer_id": res.steer_id,
            "steer_status": res.steer_status,
            "session_id": res.session_id,
            "reply": res.reply_text,
        })),
    )
}
