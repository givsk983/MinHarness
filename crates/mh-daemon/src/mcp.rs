use crate::web::{StartTaskParams, WebState};
use anyhow::Result;
use axum::{
    body::Bytes,
    extract::State,
    http::{header, StatusCode},
    response::IntoResponse,
};
use base64::Engine as _;
use mh_android::{DisplayTarget, GuiAction, UiSnapshot};
use mh_core::parse_tool_call;
use mh_policy::{PolicyConfig, PolicyDecision, PolicyEngine, PolicyMode};
use serde_json::{json, Value};
use std::io::{BufRead, Write};
use std::sync::Arc;
use tokio::sync::mpsc;
use tokio::time::{sleep, Duration, Instant};

const MCP_PROTOCOL_VERSION: &str = "2024-11-05";

pub async fn mcp_http_handler(State(st): State<Arc<WebState>>, body: Bytes) -> impl IntoResponse {
    let parsed: Value = match serde_json::from_slice(&body) {
        Ok(v) => v,
        Err(err) => {
            let err_resp = json_rpc_error(Value::Null, -32700, format!("Parse error: {}", err));
            return (
                StatusCode::OK,
                [(header::CONTENT_TYPE, "application/json")],
                serde_json::to_vec(&err_resp).unwrap_or_default(),
            )
                .into_response();
        }
    };

    if let Some(arr) = parsed.as_array() {
        let mut responses = Vec::new();
        for item in arr {
            if let Some(resp) = handle_jsonrpc_message(&st, item).await {
                responses.push(resp);
            }
        }
        if responses.is_empty() {
            return StatusCode::ACCEPTED.into_response();
        }
        return (
            StatusCode::OK,
            [(header::CONTENT_TYPE, "application/json")],
            serde_json::to_vec(&responses).unwrap_or_default(),
        )
            .into_response();
    }

    match handle_jsonrpc_message(&st, &parsed).await {
        Some(resp) => (
            StatusCode::OK,
            [(header::CONTENT_TYPE, "application/json")],
            serde_json::to_vec(&resp).unwrap_or_default(),
        )
            .into_response(),
        None => StatusCode::ACCEPTED.into_response(),
    }
}

pub async fn run_mcp_stdio(st: Arc<WebState>) -> Result<()> {
    let (tx, mut rx) = mpsc::unbounded_channel::<String>();
    std::thread::spawn(move || {
        let stdin = std::io::stdin();
        let locked = stdin.lock();
        for line_res in locked.lines() {
            match line_res {
                Ok(line) => {
                    if tx.send(line).is_err() {
                        break;
                    }
                }
                Err(_) => break,
            }
        }
    });

    while let Some(line) = rx.recv().await {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let parsed: Value = match serde_json::from_str(trimmed) {
            Ok(v) => v,
            Err(err) => {
                let err_resp = json_rpc_error(Value::Null, -32700, format!("Parse error: {}", err));
                let mut out = serde_json::to_string(&err_resp)?;
                out.push('\n');
                let mut stdout = std::io::stdout().lock();
                stdout.write_all(out.as_bytes())?;
                stdout.flush()?;
                continue;
            }
        };

        if let Some(arr) = parsed.as_array() {
            let mut responses = Vec::new();
            for item in arr {
                if let Some(resp) = handle_jsonrpc_message(&st, item).await {
                    responses.push(resp);
                }
            }
            if !responses.is_empty() {
                let mut out = serde_json::to_string(&responses)?;
                out.push('\n');
                let mut stdout = std::io::stdout().lock();
                stdout.write_all(out.as_bytes())?;
                stdout.flush()?;
            }
        } else if let Some(resp) = handle_jsonrpc_message(&st, &parsed).await {
            let mut out = serde_json::to_string(&resp)?;
            out.push('\n');
            let mut stdout = std::io::stdout().lock();
            stdout.write_all(out.as_bytes())?;
            stdout.flush()?;
        }
    }

    Ok(())
}

pub async fn handle_jsonrpc_message(st: &Arc<WebState>, msg: &Value) -> Option<Value> {
    let id = msg.get("id").cloned();
    let Some(method) = msg.get("method").and_then(|m| m.as_str()) else {
        return id.map(|req_id| json_rpc_error(req_id, -32600, "Invalid Request: missing method".into()));
    };
    let params = msg.get("params").cloned().unwrap_or_else(|| json!({}));

    // Notifications without an id do not receive JSON-RPC responses
    if id.is_none() || method.starts_with("notifications/") {
        return None;
    }
    let req_id = id.unwrap_or(Value::Null);

    match method {
        "initialize" => Some(json_rpc_ok(
            req_id,
            json!({
                "protocolVersion": MCP_PROTOCOL_VERSION,
                "capabilities": {
                    "tools": { "listChanged": false },
                    "resources": { "subscribe": false, "listChanged": false }
                },
                "serverInfo": {
                    "name": "minharness",
                    "version": env!("CARGO_PKG_VERSION")
                }
            }),
        )),
        "ping" => Some(json_rpc_ok(req_id, json!({}))),
        "tools/list" => Some(json_rpc_ok(req_id, json!({ "tools": mcp_tool_definitions() }))),
        "tools/call" => {
            let name = params.get("name").and_then(|s| s.as_str()).unwrap_or("");
            let args = params.get("arguments").cloned().unwrap_or_else(|| json!({}));
            match call_mcp_tool(st, name, args).await {
                Ok(result) => Some(json_rpc_ok(req_id, result)),
                Err(err) => Some(json_rpc_ok(
                    req_id,
                    json!({
                        "content": [{ "type": "text", "text": err }],
                        "isError": true
                    }),
                )),
            }
        }
        "resources/list" => Some(json_rpc_ok(
            req_id,
            json!({
                "resources": [
                    {
                        "uri": "minharness://device/info",
                        "name": "Android Device Info",
                        "description": "Model, Android version, root status, DEX bridge, and active display ID",
                        "mimeType": "application/json"
                    },
                    {
                        "uri": "minharness://device/screen",
                        "name": "Live Android UI Tree",
                        "description": "Current pruned UI hierarchy on the active display",
                        "mimeType": "text/plain"
                    },
                    {
                        "uri": "minharness://device/vdisplay",
                        "name": "Virtual Display Status",
                        "description": "Headless background VirtualDisplay state and routing",
                        "mimeType": "application/json"
                    },
                    {
                        "uri": "minharness://skills",
                        "name": "Cultivated Skills",
                        "description": "User-cultivated reusable Android automation skills",
                        "mimeType": "application/json"
                    }
                ]
            }),
        )),
        "resources/read" => {
            let uri = params.get("uri").and_then(|s| s.as_str()).unwrap_or("");
            match read_mcp_resource(st, uri).await {
                Ok((mime, text)) => Some(json_rpc_ok(
                    req_id,
                    json!({
                        "contents": [{
                            "uri": uri,
                            "mimeType": mime,
                            "text": text
                        }]
                    }),
                )),
                Err(err) => Some(json_rpc_error(req_id, -32602, err)),
            }
        }
        other => Some(json_rpc_error(
            req_id,
            -32601,
            format!("Method not found: {}", other),
        )),
    }
}

pub fn mcp_tool_definitions() -> Vec<Value> {
    vec![
        json!({
            "name": "android_device_info",
            "description": "Read connected Android device hardware info, Android/SDK version, root availability, DEX bridge status, and active display ID.",
            "inputSchema": {
                "type": "object",
                "properties": {}
            }
        }),
        json!({
            "name": "android_observe",
            "description": "Capture the current Android UI tree (and optional screenshot) on the active display (main display 0 or background VirtualDisplay).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "include_screenshot": { "type": "boolean", "default": true },
                    "display_id": { "type": "integer", "minimum": 0, "description": "Optional target display_id (0 = Main Display, >0 = VirtualDisplay)." }
                }
            }
        }),
        json!({
            "name": "android_action",
            "description": "Execute a single typed GUI action on the active Android display (launch_app, tap, double_tap, long_press, swipe, scroll_element, type_text, press_key, open_uri, wake_screen, clipboard).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "action": {
                        "type": "string",
                        "enum": ["launch_app", "tap", "double_tap", "long_press", "swipe", "scroll_element", "type_text", "press_key", "open_uri", "wake_screen", "clipboard"]
                    },
                    "query": { "type": "string" },
                    "element_id": { "type": "integer" },
                    "x": { "type": "integer", "minimum": 0, "maximum": 1000 },
                    "y": { "type": "integer", "minimum": 0, "maximum": 1000 },
                    "x1": { "type": "integer", "minimum": 0, "maximum": 1000 },
                    "y1": { "type": "integer", "minimum": 0, "maximum": 1000 },
                    "x2": { "type": "integer", "minimum": 0, "maximum": 1000 },
                    "y2": { "type": "integer", "minimum": 0, "maximum": 1000 },
                    "direction": { "type": "string", "enum": ["down", "up", "left", "right"] },
                    "amount": { "type": "number" },
                    "duration_ms": { "type": "integer" },
                    "text": { "type": "string" },
                    "clear_first": { "type": "boolean" },
                    "press_enter": { "type": "boolean" },
                    "key": { "type": "string", "enum": ["BACK", "HOME", "ENTER", "RECENTS", "DELETE", "TAB"] },
                    "uri": { "type": "string" },
                    "operation": { "type": "string", "enum": ["get", "set"] },
                    "confirm": { "type": "boolean", "default": false, "description": "Set true only after user confirms a high-risk/sensitive prompt." }
                },
                "required": ["action"]
            }
        }),
        json!({
            "name": "android_virtual_display",
            "description": "Create, inspect, switch to, or destroy a headless background Android VirtualDisplay so GUI automation runs invisibly without touching the user's main screen.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "operation": { "type": "string", "enum": ["status", "create", "destroy", "use_virtual", "use_main"] },
                    "width": { "type": "integer", "default": 1080 },
                    "height": { "type": "integer", "default": 2400 },
                    "dpi": { "type": "integer", "default": 420 }
                },
                "required": ["operation"]
            }
        }),
        json!({
            "name": "android_probe_system",
            "description": "Read-only root kernel/hardware/battery/KernelSU probe (battery fuel-gauge health, CPU WALT/freq tables, GPU KGSL, KernelSU modules).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "scope": { "type": "string", "enum": ["all", "battery", "hardware", "ksu"], "default": "all" }
                }
            }
        }),
        json!({
            "name": "android_forensics",
            "description": "Read-only root forensics for live battery wattage/power draw, kernel wakeup sources & batterystats wakelocks, foreground/target app FPS & frame jank (gfxinfo), and thermal CPU frequency clamping.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "focus": { "type": "string", "enum": ["all", "power", "fps", "thermal", "wakelocks"], "default": "all" },
                    "package_name": { "type": "string" },
                    "sample_secs": { "type": "integer", "minimum": 1, "maximum": 8, "default": 3 }
                }
            }
        }),
        json!({
            "name": "android_shell",
            "description": "Run a shell command on the Android device (always audited by MinHarness safety denylist; non-read-only or root commands require confirm=true in safe_gui mode).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "command": { "type": "string" },
                    "as_root": { "type": "boolean", "default": false },
                    "purpose": { "type": "string" },
                    "confirm": { "type": "boolean", "default": false }
                },
                "required": ["command", "purpose"]
            }
        }),
        json!({
            "name": "android_dev_project",
            "description": "On-device native Android App & LSPosed module factory (sdk_status, init [app|lsposed], list_files, read_file, write_file, edit_file, build_apk, read_logcat, inspect_app).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "action": {
                        "type": "string",
                        "enum": ["sdk_status", "init", "list_files", "read_file", "write_file", "edit_file", "build_apk", "read_logcat", "inspect_app"]
                    },
                    "project_id": { "type": "string" },
                    "app_name": { "type": "string" },
                    "package_name": { "type": "string" },
                    "template": { "type": "string", "enum": ["app", "lsposed"] },
                    "target_packages": { "type": "array", "items": { "type": "string" } },
                    "description": { "type": "string" },
                    "min_sdk": { "type": "integer" },
                    "target_sdk": { "type": "integer" },
                    "path": { "type": "string" },
                    "content": { "type": "string" },
                    "old_text": { "type": "string" },
                    "new_text": { "type": "string" },
                    "replace_all": { "type": "boolean" },
                    "start_line": { "type": "integer" },
                    "end_line": { "type": "integer" },
                    "include_build": { "type": "boolean" },
                    "install": { "type": "boolean" },
                    "clean": { "type": "boolean" },
                    "tag": { "type": "string" },
                    "errors_only": { "type": "boolean" },
                    "lines": { "type": "integer" },
                    "mode": { "type": "string", "enum": ["all", "ui", "package", "lsposed"] },
                    "confirm": { "type": "boolean", "default": false }
                },
                "required": ["action"]
            }
        }),
        json!({
            "name": "android_list_apps",
            "description": "List installed Android package names on the device (optionally filtered by substring).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "filter": { "type": "string" }
                }
            }
        }),
        json!({
            "name": "android_run_task",
            "description": "Delegate a multi-step high-level goal to MinHarness's autonomous Android agent (optionally inside a headless background VirtualDisplay).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "task": { "type": "string" },
                    "virtual_display": { "type": "boolean", "default": false },
                    "mode": { "type": "string", "enum": ["observe_only", "safe_gui", "full_auto"] },
                    "max_steps": { "type": "integer" },
                    "wait": { "type": "boolean", "default": true },
                    "timeout_secs": { "type": "integer", "default": 180 }
                },
                "required": ["task"]
            }
        }),
        json!({
            "name": "android_kvm",
            "description": "L3 Physical AI KVM controller: probe USB gadget/HID/ISO capabilities, enable ConfigFS HID keyboard/mouse or ISO storage, capture phone camera frame of external target screen, and inject physical HID keys/typing/mouse.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "action": { "type": "string", "enum": ["status", "gadget", "iso", "camera", "hid_key", "hid_type", "hid_mouse"] },
                    "profile": { "type": "string", "enum": ["hid", "hid_storage", "storage", "restore"] },
                    "keep_adb": { "type": "boolean" },
                    "mouse_mode": { "type": "string", "enum": ["rel", "abs"] },
                    "iso_path": { "type": "string" },
                    "operation": { "type": "string" },
                    "path": { "type": "string" },
                    "cdrom": { "type": "boolean" },
                    "read_only": { "type": "boolean" },
                    "size_mb": { "type": "integer" },
                    "lens": { "type": "string", "enum": ["back", "front"] },
                    "reason": { "type": "string" },
                    "quality": { "type": "integer" },
                    "keys": { "type": "string" },
                    "repeat": { "type": "integer" },
                    "interval_ms": { "type": "integer" },
                    "hold_ms": { "type": "integer" },
                    "text": { "type": "string" },
                    "press_enter": { "type": "boolean" },
                    "char_delay_ms": { "type": "integer" },
                    "dx": { "type": "integer" },
                    "dy": { "type": "integer" },
                    "x": { "type": "integer" },
                    "y": { "type": "integer" },
                    "wheel": { "type": "integer" },
                    "button": { "type": "string" },
                    "confirm": { "type": "boolean", "default": false }
                },
                "required": ["action"]
            }
        }),
        json!({
            "name": "android_pilot",
            "description": "LSPilot static APK/DEX analyzer (summary, classes, methods, string xrefs, Dalvik disassembly, resources) & dynamic LSPosed Hook runtime (zero-recompile JSON rules, single-DEX InMemoryDexClassLoader scripts, and runtime logs).",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "action": { "type": "string", "enum": ["analyze_apk", "rules", "deploy_script", "read_logs"] },
                    "package_name": { "type": "string" },
                    "mode": { "type": "string", "enum": ["summary", "search_classes", "search_methods", "search_strings", "inspect_class", "disassemble_method", "resources"] },
                    "query": { "type": "string" },
                    "class_name": { "type": "string" },
                    "method_name": { "type": "string" },
                    "limit": { "type": "integer" },
                    "operation": { "type": "string", "enum": ["list", "upsert", "toggle", "delete", "clear"] },
                    "rule_json": { "type": "string" },
                    "rule_id": { "type": "string" },
                    "enabled": { "type": "boolean" },
                    "restart_target": { "type": "boolean" },
                    "script_id": { "type": "string" },
                    "java_source": { "type": "string" },
                    "lines": { "type": "integer" },
                    "confirm": { "type": "boolean", "default": false }
                },
                "required": ["action", "package_name"]
            }
        }),
    ]
}

async fn read_mcp_resource(st: &Arc<WebState>, uri: &str) -> std::result::Result<(&'static str, String), String> {
    match uri {
        "minharness://device/info" => {
            let info = st.device.device_info().await.map_err(|e| e.to_string())?;
            let json = serde_json::to_string_pretty(&info).map_err(|e| e.to_string())?;
            Ok(("application/json", json))
        }
        "minharness://device/screen" => {
            let snap = st.device.observe(false).await.map_err(|e| e.to_string())?;
            Ok(("text/plain", snap.to_llm_text()))
        }
        "minharness://device/vdisplay" => {
            let vd = st.device.virtual_display_status().await.map_err(|e| e.to_string())?;
            let json = serde_json::to_string_pretty(&vd).map_err(|e| e.to_string())?;
            Ok(("application/json", json))
        }
        "minharness://skills" => {
            let list = st.skills.list_skills().await.map_err(|e| e.to_string())?;
            let json = serde_json::to_string_pretty(&list).map_err(|e| e.to_string())?;
            Ok(("application/json", json))
        }
        other => Err(format!("Unknown resource URI: {}", other)),
    }
}

async fn evaluate_action_for_mcp(
    st: &Arc<WebState>,
    action: &GuiAction,
    snap: &UiSnapshot,
    confirm: bool,
) -> std::result::Result<(), String> {
    let policy_cfg: PolicyConfig = st.cfg.read().await.to_policy_config();
    let policy = PolicyEngine::new(policy_cfg);
    match policy.evaluate(action, snap) {
        PolicyDecision::Allow => Ok(()),
        PolicyDecision::Deny { reason } => Err(format!("Blocked by MinHarness safety policy: {}", reason)),
        PolicyDecision::RequireApproval { reason, risk } => {
            if confirm {
                Ok(())
            } else {
                Err(format!(
                    "Action requires explicit human confirmation (risk={:?}): {}. Re-call with confirm=true only after confirming with the user.",
                    risk, reason
                ))
            }
        }
    }
}

async fn call_mcp_tool(
    st: &Arc<WebState>,
    name: &str,
    args: Value,
) -> std::result::Result<Value, String> {
    let confirm = args
        .get("confirm")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);

    match name {
        "android_device_info" => {
            let info = st.device.device_info().await.map_err(|e| e.to_string())?;
            let txt = serde_json::to_string_pretty(&info).map_err(|e| e.to_string())?;
            Ok(mcp_text(txt))
        }
        "android_observe" => {
            let ss = args
                .get("include_screenshot")
                .and_then(|v| v.as_bool())
                .unwrap_or(true);
            let disp_id = args
                .get("display_id")
                .and_then(|v| v.as_u64())
                .unwrap_or(0) as u32;
            let snap = st
                .device
                .observe_on(DisplayTarget::from_display_id(disp_id), ss)
                .await
                .map_err(|e| e.to_string())?;
            let mut content = vec![json!({
                "type": "text",
                "text": snap.to_llm_text()
            })];
            if let Some(bytes) = snap.screenshot_png.as_ref() {
                let b64 = base64::engine::general_purpose::STANDARD.encode(bytes);
                content.push(json!({
                    "type": "image",
                    "data": b64,
                    "mimeType": snap.screenshot_mime_type()
                }));
            }
            Ok(json!({ "content": content }))
        }
        "android_action" => {
            let act_name = args
                .get("action")
                .and_then(|v| v.as_str())
                .ok_or_else(|| "android_action requires 'action'".to_string())?;
            let action = parse_tool_call(act_name, &args.to_string()).map_err(|e| e.to_string())?;
            let need_live_snap = matches!(
                action,
                GuiAction::Tap { .. }
                    | GuiAction::DoubleTap { .. }
                    | GuiAction::LongPress { .. }
                    | GuiAction::Swipe { .. }
                    | GuiAction::ScrollElement { .. }
                    | GuiAction::TypeText { .. }
                    | GuiAction::PressKey { .. }
            );
            let snap = if need_live_snap {
                st.device.observe(false).await.map_err(|e| e.to_string())?
            } else {
                UiSnapshot::empty_unavailable("mcp")
            };
            evaluate_action_for_mcp(st, &action, &snap, confirm).await?;
            let out = st
                .device
                .execute_action(&action, &snap)
                .await
                .map_err(|e| e.to_string())?;
            Ok(mcp_text(out))
        }
        "android_virtual_display" => {
            let action =
                parse_tool_call("virtual_display", &args.to_string()).map_err(|e| e.to_string())?;
            let snap = UiSnapshot::empty_unavailable("mcp");
            evaluate_action_for_mcp(st, &action, &snap, true).await?;
            let out = st
                .device
                .execute_action(&action, &snap)
                .await
                .map_err(|e| e.to_string())?;
            Ok(mcp_text(out))
        }
        "android_probe_system" => {
            let action =
                parse_tool_call("probe_system", &args.to_string()).map_err(|e| e.to_string())?;
            let snap = UiSnapshot::empty_unavailable("mcp");
            let out = st
                .device
                .execute_action(&action, &snap)
                .await
                .map_err(|e| e.to_string())?;
            Ok(mcp_text(out))
        }
        "android_forensics" => {
            let action =
                parse_tool_call("probe_forensics", &args.to_string()).map_err(|e| e.to_string())?;
            let snap = UiSnapshot::empty_unavailable("mcp");
            let out = st
                .device
                .execute_action(&action, &snap)
                .await
                .map_err(|e| e.to_string())?;
            Ok(mcp_text(out))
        }
        "android_shell" => {
            let action = parse_tool_call("shell", &args.to_string()).map_err(|e| e.to_string())?;
            let snap = UiSnapshot::empty_unavailable("mcp");
            evaluate_action_for_mcp(st, &action, &snap, confirm).await?;
            let out = st
                .device
                .execute_action(&action, &snap)
                .await
                .map_err(|e| e.to_string())?;
            Ok(mcp_text(out))
        }
        "android_dev_project" => {
            let sub = args
                .get("action")
                .and_then(|v| v.as_str())
                .ok_or_else(|| "android_dev_project requires 'action'".to_string())?;
            let tool_name = match sub {
                "sdk_status" => "dev_sdk_status",
                "init" => "dev_init_project",
                "list_files" => "dev_list_files",
                "read_file" => "dev_read_file",
                "write_file" => "dev_write_file",
                "edit_file" => "dev_edit_file",
                "build_apk" => "dev_build_apk",
                "read_logcat" => "dev_read_logcat",
                "inspect_app" => "dev_inspect_app",
                other => return Err(format!("Unsupported android_dev_project action '{}'", other)),
            };
            let action = parse_tool_call(tool_name, &args.to_string()).map_err(|e| e.to_string())?;
            let snap = UiSnapshot::empty_unavailable("mcp");
            evaluate_action_for_mcp(st, &action, &snap, confirm).await?;
            let out = st
                .device
                .execute_action(&action, &snap)
                .await
                .map_err(|e| e.to_string())?;
            Ok(mcp_text(out))
        }
        "android_list_apps" => {
            let filter = args
                .get("filter")
                .and_then(|v| v.as_str())
                .map(|s| s.trim().to_ascii_lowercase())
                .filter(|s| !s.is_empty());
            let pkgs = st.device.list_packages().await.map_err(|e| e.to_string())?;
            let matched: Vec<String> = pkgs
                .into_iter()
                .filter(|p| {
                    filter
                        .as_ref()
                        .map(|f| p.to_ascii_lowercase().contains(f))
                        .unwrap_or(true)
                })
                .collect();
            Ok(mcp_text(matched.join("\n")))
        }
        "android_run_task" => {
            let task = args
                .get("task")
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| "android_run_task requires non-empty 'task'".to_string())?
                .to_string();
            let virtual_display = args
                .get("virtual_display")
                .and_then(|v| v.as_bool())
                .unwrap_or(false);
            let max_steps = args
                .get("max_steps")
                .and_then(|v| v.as_u64())
                .map(|n| n as u32);
            let mode = match args.get("mode").and_then(|v| v.as_str()) {
                Some("observe_only") => Some(PolicyMode::ObserveOnly),
                Some("safe_gui") => Some(PolicyMode::SafeGui),
                Some("full_auto") => Some(PolicyMode::FullAuto),
                Some(other) => return Err(format!("invalid mode '{}'", other)),
                None => None,
            };
            let wait = args.get("wait").and_then(|v| v.as_bool()).unwrap_or(true);
            let timeout_secs = args
                .get("timeout_secs")
                .and_then(|v| v.as_u64())
                .unwrap_or(180)
                .clamp(10, 600);

            let (sid_slot, join_handle) = crate::web::spawn_agent_task(
                st,
                StartTaskParams {
                    task,
                    session_id: None,
                    provider_id: None,
                    model: None,
                    reasoning_effort: None,
                    mode,
                    max_steps,
                    enable_vision: None,
                    skill_ids: Vec::new(),
                    practice_skill_id: None,
                    virtual_display,
                    profile: None,
                    observe_mode: None,
                    attachments: Vec::new(),
                    max_prompt_tokens: None,
                    approval_timeout_secs: None,
                },
            )
            .await
            .map_err(|(_, msg)| msg)?;

            if !wait {
                sleep(Duration::from_millis(200)).await;
                let sid = sid_slot.read().await.clone();
                return Ok(mcp_text(
                    serde_json::to_string_pretty(&json!({
                        "started": true,
                        "session_id": sid
                    }))
                    .unwrap_or_default(),
                ));
            }

            let deadline = Instant::now() + Duration::from_secs(timeout_secs);
            loop {
                if join_handle.is_finished() {
                    break;
                }
                if Instant::now() >= deadline {
                    return Ok(mcp_text(format!(
                        "Task is still running after {}s (session_id={:?}).",
                        timeout_secs,
                        sid_slot.read().await.clone()
                    )));
                }
                sleep(Duration::from_millis(250)).await;
            }
            let sid = sid_slot.read().await.clone();
            if let Some(ref s) = sid {
                if let Ok(meta) = st.store.read_meta(s).await {
                    return Ok(mcp_text(
                        serde_json::to_string_pretty(&meta).unwrap_or_else(|_| meta.summary),
                    ));
                }
            }
            Ok(mcp_text("Task finished.".to_string()))
        }
        "android_kvm" => {
            let sub = args
                .get("action")
                .and_then(|v| v.as_str())
                .ok_or_else(|| "android_kvm requires 'action'".to_string())?;
            if sub == "camera" {
                let action =
                    parse_tool_call("kvm_capture_camera", &args.to_string()).map_err(|e| e.to_string())?;
                let snap = UiSnapshot::empty_unavailable("mcp");
                evaluate_action_for_mcp(st, &action, &snap, confirm).await?;
                let lens = args.get("lens").and_then(|v| v.as_str()).unwrap_or("back");
                let quality = args.get("quality").and_then(|v| v.as_u64()).unwrap_or(82).clamp(50, 95) as u8;
                let (bytes, mime, w, h) = st
                    .device
                    .capture_camera_frame(lens, quality)
                    .await
                    .map_err(|e| e.to_string())?;
                let b64 = base64::engine::general_purpose::STANDARD.encode(&bytes);
                return Ok(json!({
                    "content": [
                        { "type": "text", "text": format!("Captured {} camera frame ({}x{}, {} bytes)", lens, w, h, bytes.len()) },
                        { "type": "image", "data": b64, "mimeType": mime }
                    ]
                }));
            }
            let tool_name = match sub {
                "status" => "kvm_status",
                "gadget" => "kvm_usb_gadget",
                "iso" => "kvm_iso",
                "hid_key" => "kvm_hid_key",
                "hid_type" => "kvm_hid_type",
                "hid_mouse" => "kvm_hid_mouse",
                other => return Err(format!("Unsupported android_kvm action '{}'", other)),
            };
            let action = parse_tool_call(tool_name, &args.to_string()).map_err(|e| e.to_string())?;
            let snap = UiSnapshot::empty_unavailable("mcp");
            evaluate_action_for_mcp(st, &action, &snap, confirm).await?;
            let out = st
                .device
                .execute_action(&action, &snap)
                .await
                .map_err(|e| e.to_string())?;
            Ok(mcp_text(out))
        }
        "android_pilot" => {
            let sub = args
                .get("action")
                .and_then(|v| v.as_str())
                .ok_or_else(|| "android_pilot requires 'action'".to_string())?;
            let tool_name = match sub {
                "analyze_apk" => "pilot_analyze_apk",
                "rules" => "pilot_rules",
                "deploy_script" => "pilot_deploy_script",
                "read_logs" => "pilot_read_logs",
                other => return Err(format!("Unsupported android_pilot action '{}'", other)),
            };
            let action = parse_tool_call(tool_name, &args.to_string()).map_err(|e| e.to_string())?;
            let snap = UiSnapshot::empty_unavailable("mcp");
            evaluate_action_for_mcp(st, &action, &snap, confirm).await?;
            let out = st
                .device
                .execute_action(&action, &snap)
                .await
                .map_err(|e| e.to_string())?;
            Ok(mcp_text(out))
        }
        other => Err(format!("Unknown tool '{}'", other)),
    }
}

fn mcp_text(text: String) -> Value {
    json!({
        "content": [{ "type": "text", "text": text }]
    })
}

fn json_rpc_ok(id: Value, result: Value) -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "result": result
    })
}

fn json_rpc_error(id: Value, code: i64, message: String) -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "error": {
            "code": code,
            "message": message
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::AppConfig;
    use crate::web::{router, WebState};
    use async_trait::async_trait;
    use axum::body::Body;
    use axum::http::Request;
    use mh_android::{DeviceBackend, DeviceInfo, ScreenSize};
    use mh_core::{SkillStore, TrajectoryStore};
    use tower::ServiceExt;

    struct McpMockDevice;

    #[async_trait]
    impl DeviceBackend for McpMockDevice {
        async fn device_info(&self) -> Result<DeviceInfo> {
            Ok(DeviceInfo {
                model: "MCP-Mock-Phone".into(),
                android_version: "16".into(),
                sdk_int: 36,
                abi: "arm64-v8a".into(),
                screen: ScreenSize::default(),
                is_root_available: true,
                transport: "mock".into(),
                dex_bridge_active: true,
                active_display_id: 0,
            })
        }
        async fn list_packages(&self) -> Result<Vec<String>> {
            Ok(vec!["com.android.settings".into(), "com.minharness.app".into()])
        }
        async fn observe(&self, _capture_screenshot: bool) -> Result<UiSnapshot> {
            Ok(UiSnapshot::empty_unavailable("mock"))
        }
        async fn execute_action(&self, action: &GuiAction, _snap: &UiSnapshot) -> Result<String> {
            match action {
                GuiAction::ProbeForensics { focus, .. } => Ok(format!("forensics:{}", focus)),
                GuiAction::VirtualDisplay { operation, .. } => Ok(format!("vdisp:{}", operation)),
                _ => Ok("mock_ok".into()),
            }
        }
        async fn run_shell(&self, _cmd: &str, _as_root: bool) -> Result<String> {
            Ok(String::new())
        }
    }

    fn test_state(tmp: &std::path::Path) -> Arc<WebState> {
        WebState::new(
            AppConfig::default(),
            tmp.join("minharness.toml"),
            "mcp_secret_token".to_string(),
            Arc::new(McpMockDevice),
            TrajectoryStore::new(tmp),
            SkillStore::new(tmp.join("skills")),
        )
    }

    #[tokio::test]
    async fn mcp_initialize_tools_resources_and_policy_guardrails() {
        let tmp = std::env::temp_dir().join(format!("mh_mcp_test_{}", uuid::Uuid::new_v4()));
        let st = test_state(&tmp);

        // 1. initialize
        let init = handle_jsonrpc_message(
            &st,
            &json!({ "jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {} }),
        )
        .await
        .unwrap();
        assert_eq!(init["result"]["protocolVersion"], MCP_PROTOCOL_VERSION);
        assert_eq!(init["result"]["serverInfo"]["name"], "minharness");

        // 2. notifications/initialized returns None
        let notif = handle_jsonrpc_message(
            &st,
            &json!({ "jsonrpc": "2.0", "method": "notifications/initialized" }),
        )
        .await;
        assert!(notif.is_none());

        // 3. tools/list
        let list = handle_jsonrpc_message(
            &st,
            &json!({ "jsonrpc": "2.0", "id": 2, "method": "tools/list" }),
        )
        .await
        .unwrap();
        let tools = list["result"]["tools"].as_array().unwrap();
        assert_eq!(tools.len(), 12);

        // 4. resources/list & resources/read
        let rlist = handle_jsonrpc_message(
            &st,
            &json!({ "jsonrpc": "2.0", "id": 3, "method": "resources/list" }),
        )
        .await
        .unwrap();
        assert_eq!(rlist["result"]["resources"].as_array().unwrap().len(), 4);

        // 5. android_device_info
        let info = handle_jsonrpc_message(
            &st,
            &json!({
                "jsonrpc": "2.0",
                "id": 4,
                "method": "tools/call",
                "params": { "name": "android_device_info", "arguments": {} }
            }),
        )
        .await
        .unwrap();
        let text = info["result"]["content"][0]["text"].as_str().unwrap();
        assert!(text.contains("MCP-Mock-Phone"));

        // 6. android_shell hard blocks destructive pattern even if confirm=true
        let blocked = handle_jsonrpc_message(
            &st,
            &json!({
                "jsonrpc": "2.0",
                "id": 5,
                "method": "tools/call",
                "params": {
                    "name": "android_shell",
                    "arguments": {
                        "command": "dd if=/dev/zero of=/dev/block/bootdevice/by-name/boot",
                        "as_root": true,
                        "purpose": "test block",
                        "confirm": true
                    }
                }
            }),
        )
        .await
        .unwrap();
        assert_eq!(blocked["result"]["isError"], true);
        assert!(blocked["result"]["content"][0]["text"]
            .as_str()
            .unwrap()
            .contains("Blocked by MinHarness safety policy"));

        // 7. android_pilot rules mutation on payment package requires confirmation
        let gated_pilot = handle_jsonrpc_message(
            &st,
            &json!({
                "jsonrpc": "2.0",
                "id": 6,
                "method": "tools/call",
                "params": {
                    "name": "android_pilot",
                    "arguments": {
                        "action": "rules",
                        "operation": "upsert",
                        "package_name": "com.eg.android.AlipayGphone",
                        "rule_json": "{}"
                    }
                }
            }),
        )
        .await
        .unwrap();
        assert_eq!(gated_pilot["result"]["isError"], true);
        assert!(gated_pilot["result"]["content"][0]["text"]
            .as_str()
            .unwrap()
            .contains("confirmation"));

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[tokio::test]
    async fn mcp_http_route_enforces_bearer_auth() {
        let tmp = std::env::temp_dir().join(format!("mh_mcp_http_{}", uuid::Uuid::new_v4()));
        let st = test_state(&tmp);
        let app = router(st);

        let body = r#"{"jsonrpc":"2.0","id":1,"method":"ping"}"#;
        let unauth = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/mcp")
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from(body))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(unauth.status(), StatusCode::UNAUTHORIZED);

        let auth = app
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/mcp")
                    .header(header::AUTHORIZATION, "Bearer mcp_secret_token")
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from(body))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(auth.status(), StatusCode::OK);
        let bytes = axum::body::to_bytes(auth.into_body(), 1024 * 64)
            .await
            .unwrap();
        let val: Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(val["id"], 1);
        assert!(val.get("result").is_some());

        let _ = std::fs::remove_dir_all(&tmp);
    }
}
