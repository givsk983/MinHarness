use super::pairing::AuthPrincipal;
use super::state::WebState;
use axum::{
    extract::{Extension, Path, Query, State},
    http::{header, HeaderName, HeaderValue, StatusCode},
    response::IntoResponse,
    Json,
};
use mh_android::{dex_analyzer::ApkAnalyzeRequest, DisplayTarget, GuiAction, VDisplayFrameResult};
use serde::Deserialize;
use std::sync::Arc;

pub(super) async fn device_handler(State(st): State<Arc<WebState>>) -> impl IntoResponse {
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

pub(super) async fn dev_status_handler(State(st): State<Arc<WebState>>) -> impl IntoResponse {
    match st.device.dev_sdk_status().await {
        Ok(val) => (StatusCode::OK, Json(val)),
        Err(err) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(
                serde_json::json!({ "ok": false, "ready": false, "xposed_ready": false, "error": err.to_string() }),
            ),
        ),
    }
}

pub(super) async fn get_vdisplay_handler(State(st): State<Arc<WebState>>) -> impl IntoResponse {
    match st.device.virtual_display_status().await {
        Ok(val) => (StatusCode::OK, Json(val)),
        Err(err) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(serde_json::json!({ "ok": false, "error": err.to_string() })),
        ),
    }
}

#[derive(Deserialize)]
pub(super) struct VDisplayControlReq {
    operation: String,
    width: Option<u32>,
    height: Option<u32>,
    dpi: Option<u32>,
}

pub(super) async fn control_vdisplay_handler(
    State(st): State<Arc<WebState>>,
    Json(req): Json<VDisplayControlReq>,
) -> impl IntoResponse {
    match st
        .device
        .virtual_display_control(&req.operation, req.width, req.height, req.dpi)
        .await
    {
        Ok(val) => (StatusCode::OK, Json(val)),
        Err(err) => (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({ "ok": false, "error": err.to_string() })),
        ),
    }
}

#[derive(Deserialize, Default)]
pub(super) struct VDisplayScreenshotQuery {
    quality: Option<u8>,
    max_dim: Option<u32>,
    since_seq: Option<u64>,
}

fn attach_vdisplay_headers(
    headers: &mut axum::http::HeaderMap,
    state: &'static str,
    frame_seq: Option<u64>,
    display_id: Option<u32>,
    dims: Option<(u32, u32)>,
) {
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    headers.insert(
        HeaderName::from_static("x-vdisplay-state"),
        HeaderValue::from_static(state),
    );
    if let Some(seq) = frame_seq {
        if let Ok(v) = HeaderValue::from_str(&seq.to_string()) {
            headers.insert(HeaderName::from_static("x-vdisplay-frame-seq"), v);
        }
    }
    if let Some(id) = display_id {
        if let Ok(v) = HeaderValue::from_str(&id.to_string()) {
            headers.insert(HeaderName::from_static("x-vdisplay-id"), v);
        }
    }
    if let Some((w, h)) = dims.filter(|&(w, h)| w > 0 && h > 0) {
        if let Ok(v) = HeaderValue::from_str(&format!("{}x{}", w, h)) {
            headers.insert(HeaderName::from_static("x-vdisplay-size"), v);
        }
    }
}

pub(super) async fn vdisplay_screenshot_handler(
    State(st): State<Arc<WebState>>,
    Query(q): Query<VDisplayScreenshotQuery>,
) -> impl IntoResponse {
    let quality = q.quality.unwrap_or(80).clamp(30, 95);
    let max_dim = q.max_dim.unwrap_or(1080).clamp(240, 2160);
    match st
        .device
        .virtual_display_screenshot_with_options(quality, max_dim, q.since_seq)
        .await
    {
        Ok(VDisplayFrameResult::Frame {
            bytes,
            mime,
            frame_seq,
            display_id,
            width,
            height,
        }) => {
            let mut resp = ([(header::CONTENT_TYPE, mime)], bytes).into_response();
            attach_vdisplay_headers(
                resp.headers_mut(),
                "frame",
                Some(frame_seq),
                Some(display_id),
                Some((width, height)),
            );
            resp
        }
        Ok(VDisplayFrameResult::Unchanged {
            frame_seq,
            display_id,
            width,
            height,
        }) => {
            let mut resp = StatusCode::NOT_MODIFIED.into_response();
            attach_vdisplay_headers(
                resp.headers_mut(),
                "unchanged",
                Some(frame_seq),
                Some(display_id),
                Some((width, height)),
            );
            resp
        }
        Ok(VDisplayFrameResult::WaitingFrame {
            display_id,
            width,
            height,
        }) => {
            let mut resp = (
                StatusCode::NOT_FOUND,
                Json(serde_json::json!({
                    "ok": false,
                    "state": "waiting_frame",
                    "display_id": display_id,
                    "width": width,
                    "height": height,
                    "error": "virtual display has no rendered frame yet; launch an app first"
                })),
            )
                .into_response();
            attach_vdisplay_headers(
                resp.headers_mut(),
                "waiting_frame",
                None,
                Some(display_id),
                Some((width, height)),
            );
            resp
        }
        Ok(VDisplayFrameResult::Inactive) => {
            let mut resp = (
                StatusCode::NOT_FOUND,
                Json(serde_json::json!({
                    "ok": false,
                    "state": "inactive",
                    "error": "virtual display is not active"
                })),
            )
                .into_response();
            attach_vdisplay_headers(resp.headers_mut(), "inactive", None, None, None);
            resp
        }
        Err(err) => {
            let mut resp = (
                StatusCode::NOT_FOUND,
                Json(serde_json::json!({
                    "ok": false,
                    "state": "error",
                    "error": err.to_string()
                })),
            )
                .into_response();
            attach_vdisplay_headers(resp.headers_mut(), "error", None, None, None);
            resp
        }
    }
}

#[derive(Deserialize, Default)]
pub(super) struct ForensicsQuery {
    focus: Option<String>,
    package_name: Option<String>,
    sample_secs: Option<u32>,
}

pub(super) async fn forensics_handler(
    State(st): State<Arc<WebState>>,
    Query(q): Query<ForensicsQuery>,
) -> impl IntoResponse {
    let focus = q.focus.as_deref().unwrap_or("all");
    let secs = q.sample_secs.unwrap_or(3).clamp(1, 8);
    match st
        .device
        .run_forensics(focus, q.package_name.as_deref(), secs)
        .await
    {
        Ok(report) => (
            StatusCode::OK,
            Json(serde_json::json!({
                "ok": true,
                "focus": focus,
                "sample_secs": secs,
                "report": report
            })),
        ),
        Err(err) => (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({ "ok": false, "error": err.to_string() })),
        ),
    }
}

// === L3 Physical AI KVM & LSPilot HTTP APIs ===

pub(super) async fn kvm_status_handler(State(st): State<Arc<WebState>>) -> impl IntoResponse {
    match st.device.kvm_status().await {
        Ok(val) => (StatusCode::OK, Json(val)),
        Err(err) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(serde_json::json!({ "ok": false, "error": err.to_string() })),
        ),
    }
}

#[derive(Deserialize)]
pub(super) struct KvmGadgetReq {
    profile: String,
    #[serde(default)]
    keep_adb: bool,
    mouse_mode: Option<String>,
    iso_path: Option<String>,
    #[serde(default = "default_true_bool")]
    cdrom: bool,
    #[serde(default = "default_true_bool")]
    read_only: bool,
}

fn default_true_bool() -> bool {
    true
}

pub(super) async fn kvm_gadget_handler(
    State(st): State<Arc<WebState>>,
    principal: Option<Extension<AuthPrincipal>>,
    Json(req): Json<KvmGadgetReq>,
) -> impl IntoResponse {
    if let Err(resp) = super::require_master(principal.as_ref().map(|e| &e.0)) {
        return resp;
    }
    match st
        .device
        .kvm_control_gadget(
            &req.profile,
            req.keep_adb,
            req.mouse_mode.as_deref(),
            req.iso_path.as_deref(),
            req.cdrom,
            req.read_only,
        )
        .await
    {
        Ok(out) => (
            StatusCode::OK,
            Json(serde_json::json!({ "ok": true, "output": out })),
        ),
        Err(err) => (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({ "ok": false, "error": err.to_string() })),
        ),
    }
}

#[derive(Deserialize)]
pub(super) struct KvmIsoReq {
    operation: String,
    path: Option<String>,
    #[serde(default = "default_true_bool")]
    cdrom: bool,
    #[serde(default = "default_true_bool")]
    read_only: bool,
    size_mb: Option<u32>,
}

pub(super) async fn kvm_iso_handler(
    State(st): State<Arc<WebState>>,
    principal: Option<Extension<AuthPrincipal>>,
    Json(req): Json<KvmIsoReq>,
) -> impl IntoResponse {
    if let Err(resp) = super::require_master(principal.as_ref().map(|e| &e.0)) {
        return resp;
    }
    match st
        .device
        .kvm_control_iso(
            &req.operation,
            req.path.as_deref(),
            req.cdrom,
            req.read_only,
            req.size_mb,
        )
        .await
    {
        Ok(out) => (
            StatusCode::OK,
            Json(serde_json::json!({ "ok": true, "output": out })),
        ),
        Err(err) => (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({ "ok": false, "error": err.to_string() })),
        ),
    }
}

#[derive(Deserialize)]
pub(super) struct KvmHidReq {
    kind: String,
    keys: Option<String>,
    repeat: Option<u32>,
    interval_ms: Option<u64>,
    hold_ms: Option<u64>,
    text: Option<String>,
    #[serde(default)]
    press_enter: bool,
    char_delay_ms: Option<u64>,
    operation: Option<String>,
    dx: Option<i16>,
    dy: Option<i16>,
    x: Option<u16>,
    y: Option<u16>,
    wheel: Option<i8>,
    button: Option<String>,
}

pub(super) async fn kvm_hid_handler(
    State(st): State<Arc<WebState>>,
    principal: Option<Extension<AuthPrincipal>>,
    Json(req): Json<KvmHidReq>,
) -> impl IntoResponse {
    if let Err(resp) = super::require_master(principal.as_ref().map(|e| &e.0)) {
        return resp;
    }
    let action = match req.kind.trim().to_ascii_lowercase().as_str() {
        "key" => GuiAction::KvmHidKey {
            keys: req.keys.unwrap_or_default(),
            repeat: req.repeat,
            interval_ms: req.interval_ms,
            hold_ms: req.hold_ms,
        },
        "type" => GuiAction::KvmHidType {
            text: req.text.unwrap_or_default(),
            press_enter: req.press_enter,
            char_delay_ms: req.char_delay_ms,
        },
        "mouse" => GuiAction::KvmHidMouse {
            operation: req.operation.unwrap_or_else(|| "click".to_string()),
            dx: req.dx,
            dy: req.dy,
            x: req.x,
            y: req.y,
            wheel: req.wheel,
            button: req.button,
            repeat: req.repeat,
            interval_ms: req.interval_ms,
        },
        other => {
            return (
                StatusCode::BAD_REQUEST,
                Json(
                    serde_json::json!({ "ok": false, "error": format!("unknown hid kind '{}'", other) }),
                ),
            );
        }
    };
    match st.device.kvm_send_hid(&action).await {
        Ok(out) => (
            StatusCode::OK,
            Json(serde_json::json!({ "ok": true, "output": out })),
        ),
        Err(err) => (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({ "ok": false, "error": err.to_string() })),
        ),
    }
}

#[derive(Deserialize, Default)]
pub(super) struct KvmCameraQuery {
    lens: Option<String>,
    quality: Option<u8>,
}

pub(super) async fn kvm_camera_handler(
    State(st): State<Arc<WebState>>,
    Query(q): Query<KvmCameraQuery>,
) -> impl IntoResponse {
    let lens = q.lens.as_deref().unwrap_or("back");
    let quality = q.quality.unwrap_or(82).clamp(50, 95);
    match st.device.capture_camera_frame(lens, quality).await {
        Ok((bytes, mime, _w, _h)) => ([(header::CONTENT_TYPE, mime)], bytes).into_response(),
        Err(err) => (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({ "ok": false, "error": err.to_string() })),
        )
            .into_response(),
    }
}

pub(super) async fn pilot_status_handler(State(st): State<Arc<WebState>>) -> impl IntoResponse {
    match st.device.pilot_status().await {
        Ok(val) => (StatusCode::OK, Json(val)),
        Err(err) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(serde_json::json!({ "ok": false, "error": err.to_string() })),
        ),
    }
}

#[derive(Deserialize)]
pub(super) struct PilotAnalyzeReq {
    package_name: String,
    #[serde(default = "default_analyze_mode")]
    mode: String,
    query: Option<String>,
    class_name: Option<String>,
    method_name: Option<String>,
    limit: Option<usize>,
}

fn default_analyze_mode() -> String {
    "summary".to_string()
}

pub(super) async fn pilot_analyze_handler(
    State(st): State<Arc<WebState>>,
    Json(req): Json<PilotAnalyzeReq>,
) -> impl IntoResponse {
    let analyze_req = ApkAnalyzeRequest {
        mode: req.mode,
        query: req.query,
        class_name: req.class_name,
        method_name: req.method_name,
        limit: req.limit.unwrap_or(30),
    };
    match st
        .device
        .pilot_analyze_apk(&req.package_name, &analyze_req)
        .await
    {
        Ok(report) => (
            StatusCode::OK,
            Json(serde_json::json!({ "ok": true, "report": report })),
        ),
        Err(err) => (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({ "ok": false, "error": err.to_string() })),
        ),
    }
}

pub(super) async fn pilot_get_rules_handler(
    State(st): State<Arc<WebState>>,
    Path(pkg): Path<String>,
) -> impl IntoResponse {
    match st
        .device
        .pilot_rules_manage("list", &pkg, None, None, None, false)
        .await
    {
        Ok(val) => (StatusCode::OK, Json(val)),
        Err(err) => (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({ "ok": false, "error": err.to_string() })),
        ),
    }
}

#[derive(Deserialize)]
pub(super) struct PilotRulesReq {
    operation: String,
    package_name: String,
    rule_json: Option<String>,
    rule_id: Option<String>,
    enabled: Option<bool>,
    #[serde(default)]
    restart_target: bool,
}

pub(super) async fn pilot_manage_rules_handler(
    State(st): State<Arc<WebState>>,
    principal: Option<Extension<AuthPrincipal>>,
    Json(req): Json<PilotRulesReq>,
) -> impl IntoResponse {
    if let Err(resp) = super::require_master(principal.as_ref().map(|e| &e.0)) {
        return resp;
    }
    match st
        .device
        .pilot_rules_manage(
            &req.operation,
            &req.package_name,
            req.rule_json.as_deref(),
            req.rule_id.as_deref(),
            req.enabled,
            req.restart_target,
        )
        .await
    {
        Ok(val) => (StatusCode::OK, Json(val)),
        Err(err) => (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({ "ok": false, "error": err.to_string() })),
        ),
    }
}

#[derive(Deserialize)]
pub(super) struct PilotScriptsManageReq {
    operation: String,
    package_name: String,
    script_id: Option<String>,
    #[serde(default)]
    restart_target: bool,
}

pub(super) async fn pilot_manage_scripts_handler(
    State(st): State<Arc<WebState>>,
    principal: Option<Extension<AuthPrincipal>>,
    Json(req): Json<PilotScriptsManageReq>,
) -> impl IntoResponse {
    if let Err(resp) = super::require_master(principal.as_ref().map(|e| &e.0)) {
        return resp;
    }
    match st
        .device
        .pilot_scripts_manage(
            &req.operation,
            &req.package_name,
            req.script_id.as_deref(),
            req.restart_target,
        )
        .await
    {
        Ok(val) => (StatusCode::OK, Json(val)),
        Err(err) => (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({ "ok": false, "error": err.to_string() })),
        ),
    }
}

#[derive(Deserialize)]
pub(super) struct PilotCleanupReq {
    package_name: String,
    #[serde(default = "default_true_bool")]
    force_stop: bool,
}

pub(super) async fn pilot_cleanup_handler(
    State(st): State<Arc<WebState>>,
    principal: Option<Extension<AuthPrincipal>>,
    Json(req): Json<PilotCleanupReq>,
) -> impl IntoResponse {
    if let Err(resp) = super::require_master(principal.as_ref().map(|e| &e.0)) {
        return resp;
    }
    match st
        .device
        .pilot_cleanup_package(&req.package_name, req.force_stop)
        .await
    {
        Ok(val) => (StatusCode::OK, Json(val)),
        Err(err) => (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({ "ok": false, "error": err.to_string() })),
        ),
    }
}

#[derive(Deserialize)]
pub(super) struct PilotScriptReq {
    package_name: String,
    script_id: String,
    class_name: Option<String>,
    java_source: String,
    #[serde(default)]
    restart_target: bool,
}

pub(super) async fn pilot_deploy_script_handler(
    State(st): State<Arc<WebState>>,
    principal: Option<Extension<AuthPrincipal>>,
    Json(req): Json<PilotScriptReq>,
) -> impl IntoResponse {
    if let Err(resp) = super::require_master(principal.as_ref().map(|e| &e.0)) {
        return resp;
    }
    match st
        .device
        .pilot_deploy_script(
            &req.package_name,
            &req.script_id,
            req.class_name.as_deref(),
            &req.java_source,
            req.restart_target,
        )
        .await
    {
        Ok(out) => (
            StatusCode::OK,
            Json(serde_json::json!({ "ok": true, "output": out })),
        ),
        Err(err) => (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({ "ok": false, "error": err.to_string() })),
        ),
    }
}

#[derive(Deserialize, Default)]
pub(super) struct PilotLogsQuery {
    lines: Option<u32>,
}

pub(super) async fn pilot_logs_handler(
    State(st): State<Arc<WebState>>,
    Path(pkg): Path<String>,
    Query(q): Query<PilotLogsQuery>,
) -> impl IntoResponse {
    match st
        .device
        .pilot_read_logs(&pkg, q.lines.unwrap_or(100))
        .await
    {
        Ok(log) => (
            StatusCode::OK,
            Json(serde_json::json!({ "ok": true, "log": log })),
        ),
        Err(err) => (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({ "ok": false, "error": err.to_string() })),
        ),
    }
}

#[derive(Deserialize, Default)]
pub(super) struct ObserveQuery {
    display_id: Option<u32>,
    som: Option<bool>,
}

pub(super) async fn observe_handler(
    State(st): State<Arc<WebState>>,
    Query(q): Query<ObserveQuery>,
) -> impl IntoResponse {
    let target = DisplayTarget::from_display_id(q.display_id.unwrap_or(0));
    let use_som = q.som.unwrap_or(false);
    let obs_res = if use_som {
        st.device.observe_som_on(target).await
    } else {
        st.device.observe_on(target, true).await
    };
    match obs_res {
        Ok(mut snap) => {
            use base64::Engine as _;
            let policy = mh_policy::PolicyEngine::new(st.cfg.read().await.to_policy_config());
            let privacy_blocked = policy.is_privacy_blocked_package(&snap.foreground_package);
            if privacy_blocked {
                snap = mh_android::UiSnapshot::privacy_blocked(&snap.foreground_package);
            }
            let screenshot_b64 = snap
                .screenshot_png
                .as_ref()
                .map(|b| base64::engine::general_purpose::STANDARD.encode(b));
            let screenshot_mime = snap.screenshot_mime_type().to_string();
            let mut ui_text = snap.to_llm_text();
            if policy.redact_pii_enabled() && !privacy_blocked {
                ui_text = mh_policy::redact_pii_text(&ui_text);
            }
            (
                StatusCode::OK,
                Json(serde_json::json!({
                    "ok": true,
                    "privacy_blocked": privacy_blocked,
                    "foreground_package": snap.foreground_package,
                    "foreground_activity": snap.foreground_activity,
                    "screen": snap.screen,
                    "display_id": snap.display_id,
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
                    "som_annotated": snap.som_annotated,
                    "som_marks_count": snap.som_marks.len(),
                })),
            )
        }
        Err(err) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(serde_json::json!({ "ok": false, "error": err.to_string() })),
        ),
    }
}

pub(super) async fn get_screenshot_handler(
    State(st): State<Arc<WebState>>,
    Path((id, file)): Path<(String, String)>,
) -> impl IntoResponse {
    match st.store.read_screenshot(&id, &file).await {
        Ok((bytes, mime)) => ([(header::CONTENT_TYPE, mime)], bytes).into_response(),
        Err(_) => StatusCode::NOT_FOUND.into_response(),
    }
}
