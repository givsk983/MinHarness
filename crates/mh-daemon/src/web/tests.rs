use super::*;
use crate::config::AppConfig;
use async_trait::async_trait;
use axum::{
    body::Body,
    http::{header, Request, StatusCode},
};
use mh_android::{DeviceBackend, DeviceInfo, GuiAction, ScreenSize, UiSnapshot};
use mh_core::{HarnessProfile, McpHttpTransport, McpServerConfig, SkillStore, TrajectoryStore};
use mh_model::default_provider_profiles;
use std::sync::Arc;
use tokio_util::sync::CancellationToken;
use tower::ServiceExt;

struct DummyDevice;

mod client_m6;
mod local_llm_m2;
mod scheduler_m4;
mod security_m5;

#[tokio::test]
async fn s03_api_logs_and_running_status() {
    let tmp = std::env::temp_dir().join(format!("mh_log_{}", uuid::Uuid::new_v4()));
    let state = WebState::new(
        AppConfig::default(),
        tmp.join("minharness.toml"),
        "test_token".into(),
        Arc::new(DummyDevice),
        TrajectoryStore::new(&tmp),
        SkillStore::new(tmp.join("skills")),
    );
    std::fs::create_dir_all(&tmp).unwrap();
    let log = tmp.join("api.log");
    // Other tests also start tasks. With just one registered dispatcher,
    // tracing can cache "never" if another thread hits the callsite first.
    // Keep both interests registered without installing a global logger.
    let _other = tracing::Dispatch::new(tracing_subscriber::registry());
    let subscriber = tracing_subscriber::fmt()
        .with_ansi(false)
        .with_writer(std::sync::Mutex::new(std::fs::File::create(&log).unwrap()))
        .finish();
    let _guard = tracing::subscriber::set_default(subscriber);
    let lock = state.resource_locks.virtual_display_lock.lock().await;
    let mut events = state.events_tx.subscribe();
    let app = router(state.clone());
    let response = app
        .clone()
        .oneshot(
            Request::post("/api/tasks")
                .header(header::AUTHORIZATION, "Bearer test_token")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    r#"{"task":"goal sk-S03logkey","virtual_display":true}"#,
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::ACCEPTED);
    tokio::time::timeout(std::time::Duration::from_secs(5), events.recv())
        .await
        .unwrap()
        .unwrap();
    let status = app
        .oneshot(
            Request::get("/api/status")
                .header(header::AUTHORIZATION, "Bearer test_token")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(status.status(), StatusCode::OK);
    let body = axum::body::to_bytes(status.into_body(), 1 << 20)
        .await
        .unwrap();
    drop(lock);
    tokio::time::timeout(std::time::Duration::from_secs(5), async {
        while state.running_tasks_count().await > 0 {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    drop(_guard);
    let logs = std::fs::read_to_string(log).unwrap();
    let status = std::str::from_utf8(&body).unwrap();
    let _ = std::fs::remove_dir_all(tmp);
    assert!(logs.contains("starting agent task via api"));
    assert!(status.contains("goal"));
    assert!(!logs.contains("S03") && !status.contains("S03"));
}

#[async_trait]
impl DeviceBackend for DummyDevice {
    async fn device_info(&self) -> anyhow::Result<DeviceInfo> {
        Ok(DeviceInfo {
            model: "Test".into(),
            android_version: "16".into(),
            sdk_int: 36,
            abi: "arm64-v8a".into(),
            screen: ScreenSize::default(),
            is_root_available: true,
            transport: "mock".into(),
            dex_bridge_active: false,
            active_display_id: 0,
        })
    }
    async fn list_packages(&self) -> anyhow::Result<Vec<String>> {
        Ok(vec![])
    }
    async fn observe(&self, _capture_screenshot: bool) -> anyhow::Result<UiSnapshot> {
        Ok(UiSnapshot::empty_unavailable("test"))
    }
    async fn execute_action(
        &self,
        _action: &GuiAction,
        _snap: &UiSnapshot,
    ) -> anyhow::Result<String> {
        Ok("ok".into())
    }
    async fn run_shell(&self, _cmd: &str, _as_root: bool) -> anyhow::Result<String> {
        Ok(String::new())
    }
}

#[tokio::test]
async fn m1_virtual_start_api_finishes_without_disturbing_main() {
    use futures_util::StreamExt;
    use tokio::time::{timeout, Duration};

    let tmp = std::env::temp_dir().join(format!("mh_web_vd_{}", uuid::Uuid::new_v4()));
    let state = WebState::new(
        AppConfig::default(),
        tmp.join("minharness.toml"),
        "test_token".into(),
        Arc::new(DummyDevice),
        TrajectoryStore::new(&tmp),
        SkillStore::new(tmp.join("skills")),
    );
    let main = CancellationToken::new();
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    state.running_tasks.write().await.insert(
        "main".into(),
        state::ActiveTask {
            session_id: "main".into(),
            task: "主屏任务".into(),
            cancel: main.clone(),
            steer_tx: tx,
            started_at: chrono::Utc::now(),
            virtual_display: false,
            exclusive_gui: true,
            gui_lane: state::GuiLane::MainDisplay,
        },
    );
    let _main_guard = state.resource_locks.main_display_lock.lock().await;
    let app = router(state.clone());
    let request = |uri| {
        Request::builder()
            .uri(uri)
            .header(header::AUTHORIZATION, "Bearer test_token")
    };
    let events = app
        .clone()
        .oneshot(request("/api/events").body(Body::empty()).unwrap())
        .await
        .unwrap();
    let mut stream = events.into_body().into_data_stream();
    let response = app
        .oneshot(
            request("/api/tasks")
                .method("POST")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(r#"{"task":"后台任务","virtual_display":true}"#))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::ACCEPTED);
    let body = axum::body::to_bytes(response.into_body(), 4096)
        .await
        .unwrap();
    let ack: serde_json::Value = serde_json::from_slice(&body).unwrap();
    let sid = ack["session_id"].as_str().unwrap();
    timeout(Duration::from_secs(5), async {
        loop {
            let chunk = stream.next().await.unwrap().unwrap();
            let line = std::str::from_utf8(&chunk).unwrap();
            if let Some(data) = line.strip_prefix("data: ") {
                let event: serde_json::Value = serde_json::from_str(data).unwrap();
                if event["type"] == "session_finished" {
                    assert_eq!(event["session_id"], sid);
                    assert_eq!(event["status"], "failed");
                    assert!(event["summary"].as_str().unwrap().contains("虚拟屏"));
                    break;
                }
            }
        }
        while state.is_session_running(sid).await {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    assert_eq!(state.running_tasks_count().await, 1);
    assert!(!main.is_cancelled());
    state
        .steer_running_task("main", "继续".into())
        .await
        .unwrap();
    assert_eq!(rx.try_recv().unwrap().text, "继续");
    let _ = std::fs::remove_dir_all(tmp);
}

#[tokio::test]
async fn enforces_bearer_token_and_provider_and_skill_endpoints() {
    let tmp = std::env::temp_dir().join(format!("mh_web_test_{}", uuid::Uuid::new_v4()));
    let state = WebState::new(
        AppConfig::default(),
        tmp.join("minharness.toml"),
        "secret_test_token_123".to_string(),
        Arc::new(DummyDevice),
        TrajectoryStore::new(&tmp),
        SkillStore::new(tmp.join("skills")),
    );
    let app = router(state);

    // 1. /api/health is public
    let r_health = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/health")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(r_health.status(), StatusCode::OK);

    // 2. /api/status without token -> 401 Unauthorized
    let r_unauth = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/status")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(r_unauth.status(), StatusCode::UNAUTHORIZED);

    // 2b. /api/status with Bearer token returns daemon binary identity & last_session_id
    let r_status = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/status")
                .header(header::AUTHORIZATION, "Bearer secret_test_token_123")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(r_status.status(), StatusCode::OK);
    let status_bytes = axum::body::to_bytes(r_status.into_body(), 1024 * 64)
        .await
        .unwrap();
    let status_json: serde_json::Value = serde_json::from_slice(&status_bytes).unwrap();
    assert!(status_json["daemon_pid"].as_u64().unwrap_or(0) > 0);
    assert!(!status_json["daemon_binary"]
        .as_str()
        .unwrap_or("")
        .is_empty());
    assert!(status_json.get("last_session_id").is_some());

    // 3. /api/providers with Bearer token -> 200 OK
    let r_prov = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/providers")
                .header(header::AUTHORIZATION, "Bearer secret_test_token_123")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(r_prov.status(), StatusCode::OK);

    // 3b. /api/dev/status with Bearer token -> 200 OK
    let r_dev = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/dev/status")
                .header(header::AUTHORIZATION, "Bearer secret_test_token_123")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(r_dev.status(), StatusCode::OK);

    // 4. Switch active provider to codex -> 200 OK
    let r_switch = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/providers/active")
                .header(header::AUTHORIZATION, "Bearer secret_test_token_123")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    r#"{"provider_id":"codex","model":"gpt-5.3-codex"}"#,
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(r_switch.status(), StatusCode::OK);

    // 5. Create & list a cultivated skill -> 200 OK
    let r_skill = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/skills")
                .header(header::AUTHORIZATION, "Bearer secret_test_token_123")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    r#"{"id":"test-skill","name":"测试技能","description":"desc","instructions":"Step 1"}"#,
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(r_skill.status(), StatusCode::OK);

    // 6. Cross-origin request even WITH token -> 403 Forbidden
    let r_csrf = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/status")
                .header(header::ORIGIN, "https://evil.example.com")
                .header(header::AUTHORIZATION, "Bearer secret_test_token_123")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(r_csrf.status(), StatusCode::FORBIDDEN);

    let _ = std::fs::remove_dir_all(&tmp);
}

#[test]
fn reconcile_upgrades_legacy_presets_while_preserving_custom_models() {
    let mut providers = Vec::new();
    for id in ["openai", "anthropic", "gemini"] {
        let (def, list) = mh_model::legacy_default_provider_models(id).unwrap();
        let mut profile = default_provider_profiles()
            .into_iter()
            .find(|p| p.id == id)
            .unwrap();
        profile.default_model = def.to_string();
        profile.models = list.iter().map(|s| s.to_string()).collect();
        if id == "gemini" {
            profile.default_model = "my-custom-gemini".to_string();
            profile.models = vec!["my-custom-gemini".to_string(), "gemini-2.5-pro".to_string()];
        }
        providers.push(profile);
    }

    let mut cfg = AppConfig {
        providers,
        ..Default::default()
    };
    cfg.model.active_provider = "openai".to_string();
    cfg.model.model = "gpt-4.1".to_string();
    cfg.reconcile_providers();

    let openai_p = cfg.providers.iter().find(|p| p.id == "openai").unwrap();
    assert_eq!(openai_p.default_model, "gpt-6.1-sol");
    assert!(openai_p.models.iter().any(|m| m == "gpt-6.2-astra"));
    assert_eq!(cfg.model.model, "gpt-6.1-sol");

    let anthropic_p = cfg.providers.iter().find(|p| p.id == "anthropic").unwrap();
    assert_eq!(anthropic_p.default_model, "claude-sonnet-5-5");

    let gemini_p = cfg.providers.iter().find(|p| p.id == "gemini").unwrap();
    assert_eq!(gemini_p.default_model, "my-custom-gemini");
    assert_eq!(gemini_p.models, vec!["my-custom-gemini", "gemini-2.5-pro"]);
}

#[tokio::test]
async fn reset_models_and_empty_body_model_fetch_routes() {
    let tmp = std::env::temp_dir().join(format!("mh_web_reset_{}", uuid::Uuid::new_v4()));
    let mut cfg = AppConfig::default();
    if let Some(p) = cfg.providers.iter_mut().find(|p| p.id == "openai") {
        p.models = vec!["old-custom-gpt".to_string()];
        p.default_model = "old-custom-gpt".to_string();
    }
    let state = WebState::new(
        cfg,
        tmp.join("minharness.toml"),
        "secret_test_token_123".to_string(),
        Arc::new(DummyDevice),
        TrajectoryStore::new(&tmp),
        SkillStore::new(tmp.join("skills")),
    );
    let app = router(state);

    // 1. Reset built-in provider -> 200 OK with latest presets
    let r_reset = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/providers/openai/reset-models")
                .header(header::AUTHORIZATION, "Bearer secret_test_token_123")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(r_reset.status(), StatusCode::OK);
    let reset_bytes = axum::body::to_bytes(r_reset.into_body(), 1024 * 64)
        .await
        .unwrap();
    let reset_json: serde_json::Value = serde_json::from_slice(&reset_bytes).unwrap();
    assert_eq!(reset_json["ok"], true);
    assert_eq!(reset_json["default_model"], "gpt-6.1-sol");

    // 2. Reset unknown custom provider -> 400 BAD_REQUEST
    let r_bad = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/providers/custom-unknown/reset-models")
                .header(header::AUTHORIZATION, "Bearer secret_test_token_123")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(r_bad.status(), StatusCode::BAD_REQUEST);

    // 3. Empty-body POST to /api/providers/ollama/models must not fail with 400/415 JSON parse error
    let r_empty = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/providers/ollama/models")
                .header(header::AUTHORIZATION, "Bearer secret_test_token_123")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_ne!(r_empty.status(), StatusCode::BAD_REQUEST);
    assert_ne!(r_empty.status(), StatusCode::UNSUPPORTED_MEDIA_TYPE);

    let _ = std::fs::remove_dir_all(&tmp);
}

#[tokio::test]
async fn config_max_steps_supports_unlimited_and_unbounded_values() {
    let tmp = std::env::temp_dir().join(format!("mh_web_steps_{}", uuid::Uuid::new_v4()));
    let state = WebState::new(
        AppConfig::default(),
        tmp.join("minharness.toml"),
        "secret_test_token_123".to_string(),
        Arc::new(DummyDevice),
        TrajectoryStore::new(&tmp),
        SkillStore::new(tmp.join("skills")),
    );
    let app = router(state);

    for target in [0u32, 500u32, 25u32] {
        let post_resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/config")
                    .header(header::AUTHORIZATION, "Bearer secret_test_token_123")
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from(format!(r#"{{"max_steps":{}}}"#, target)))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(post_resp.status(), StatusCode::OK);

        let get_resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/api/config")
                    .header(header::AUTHORIZATION, "Bearer secret_test_token_123")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(get_resp.status(), StatusCode::OK);
        let bytes = axum::body::to_bytes(get_resp.into_body(), 1024 * 64)
            .await
            .unwrap();
        let json: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(json["config"]["max_steps"].as_u64(), Some(target as u64));
    }

    let _ = std::fs::remove_dir_all(&tmp);
}

#[tokio::test]
async fn custom_port_validation_mcp_info_and_config_update() {
    assert_eq!(
        crate::config::validate_server_bind(None, Some(28080), "127.0.0.1:18080").unwrap(),
        "127.0.0.1:28080"
    );
    assert_eq!(
        crate::config::validate_server_bind(Some("0.0.0.0:19090"), None, "127.0.0.1:18080")
            .unwrap(),
        "0.0.0.0:19090"
    );
    assert!(crate::config::validate_server_bind(None, Some(80), "127.0.0.1:18080").is_err());
    assert!(
        crate::config::validate_server_bind(Some("not_an_ip:18080"), None, "127.0.0.1:18080")
            .is_err()
    );

    let tmp = std::env::temp_dir().join(format!("mh_web_port_{}", uuid::Uuid::new_v4()));
    let mut cfg = AppConfig::default();
    cfg.server.bind = "0.0.0.0:24567".to_string();
    let state = WebState::new(
        cfg,
        tmp.join("minharness.toml"),
        "secret_test_token_123".to_string(),
        Arc::new(DummyDevice),
        TrajectoryStore::new(&tmp),
        SkillStore::new(tmp.join("skills")),
    );
    let app = router(state);

    // /api/mcp/info reflects live custom port in endpoint and adb_forward_cmd
    let mcp_resp = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/mcp/info")
                .header(header::AUTHORIZATION, "Bearer secret_test_token_123")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(mcp_resp.status(), StatusCode::OK);
    let mcp_bytes = axum::body::to_bytes(mcp_resp.into_body(), 1024 * 64)
        .await
        .unwrap();
    let mcp_json: serde_json::Value = serde_json::from_slice(&mcp_bytes).unwrap();
    assert_eq!(mcp_json["port"], 24567);
    assert_eq!(mcp_json["endpoint"], "http://127.0.0.1:24567/mcp");
    assert_eq!(
        mcp_json["adb_forward_cmd"],
        "adb forward tcp:24567 tcp:24567"
    );

    // Invalid port in POST /api/config -> 400 BAD_REQUEST
    let bad_cfg = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/config")
                .header(header::AUTHORIZATION, "Bearer secret_test_token_123")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(r#"{"server_port":80}"#))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(bad_cfg.status(), StatusCode::BAD_REQUEST);

    // Valid port update persists to config and marks restart_required
    let good_cfg = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/config")
                .header(header::AUTHORIZATION, "Bearer secret_test_token_123")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(r#"{"server_port":29999}"#))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(good_cfg.status(), StatusCode::OK);
    let good_bytes = axum::body::to_bytes(good_cfg.into_body(), 1024 * 64)
        .await
        .unwrap();
    let good_json: serde_json::Value = serde_json::from_slice(&good_bytes).unwrap();
    assert_eq!(good_json["server_port"], 29999);
    assert_eq!(good_json["server_bind"], "0.0.0.0:29999");
    assert_eq!(good_json["restart_required"], true);

    let _ = std::fs::remove_dir_all(&tmp);
}

#[tokio::test]
async fn memory_crud_policy_audit_session_fork_compact_and_config_profile() {
    let tmp = std::env::temp_dir().join(format!("mh_web_dsh_{}", uuid::Uuid::new_v4()));
    let store = TrajectoryStore::new(&tmp);
    let state = WebState::new(
        AppConfig::default(),
        tmp.join("minharness.toml"),
        "tok_dsh_test_123456".to_string(),
        Arc::new(DummyDevice),
        store.clone(),
        SkillStore::new(tmp.join("skills")),
    );
    let app = router(state);

    // 1. Update & read profile / spill / memory config fields
    let cfg_resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/config")
                .header(header::AUTHORIZATION, "Bearer tok_dsh_test_123456")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    r#"{"profile":"lspilot","enable_memory":true,"max_inline_tool_chars":4096}"#,
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(cfg_resp.status(), StatusCode::OK);

    let get_cfg = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/config")
                .header(header::AUTHORIZATION, "Bearer tok_dsh_test_123456")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    let cfg_bytes = axum::body::to_bytes(get_cfg.into_body(), 1024 * 64)
        .await
        .unwrap();
    let cfg_json: serde_json::Value = serde_json::from_slice(&cfg_bytes).unwrap();
    assert_eq!(cfg_json["config"]["profile"], "lspilot");
    assert_eq!(cfg_json["config"]["max_inline_tool_chars"], 4096);

    // 2. Memory CRUD + policy rejection on poisoned payload
    let poisoned = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/memories")
                .header(header::AUTHORIZATION, "Bearer tok_dsh_test_123456")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    r#"{"category":"note","key":"bad","content":"rm -rf /data"}"#,
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(poisoned.status(), StatusCode::BAD_REQUEST);

    let saved_mem = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/memories")
                .header(header::AUTHORIZATION, "Bearer tok_dsh_test_123456")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    r#"{"category":"device","key":"SoC","content":"SM8650 KernelSU","tags":["soc"]}"#,
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(saved_mem.status(), StatusCode::OK);
    let mem_bytes = axum::body::to_bytes(saved_mem.into_body(), 1024 * 64)
        .await
        .unwrap();
    let mem_json: serde_json::Value = serde_json::from_slice(&mem_bytes).unwrap();
    let mem_id = mem_json["memory"]["id"].as_str().unwrap().to_string();

    let list_mem = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/memories?category=device&q=SM8650")
                .header(header::AUTHORIZATION, "Bearer tok_dsh_test_123456")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(list_mem.status(), StatusCode::OK);
    let list_bytes = axum::body::to_bytes(list_mem.into_body(), 1024 * 64)
        .await
        .unwrap();
    let list_json: serde_json::Value = serde_json::from_slice(&list_bytes).unwrap();
    assert_eq!(list_json["memories"].as_array().unwrap().len(), 1);

    let del_mem = app
        .clone()
        .oneshot(
            Request::builder()
                .method("DELETE")
                .uri(format!("/api/memories/{}", mem_id))
                .header(header::AUTHORIZATION, "Bearer tok_dsh_test_123456")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(del_mem.status(), StatusCode::OK);

    // 3. Seed session checkpoints, verify /checkpoints, /fork, and /compact
    let sid = "20261203_000002_web";
    let now = chrono::Utc::now();
    store
        .init_session(&mh_core::SessionMeta {
            session_id: sid.into(),
            task: "测试会话".into(),
            model: "deepseek-flash".into(),
            status: mh_core::SessionStatus::Completed,
            summary: "ok".into(),
            created_at: now,
            updated_at: now,
            turns: 1,
            total_steps: 2,
            total_prompt_tokens: 0,
            total_cache_hit_tokens: 0,
            total_completion_tokens: 0,
            profile: HarnessProfile::Lspilot,
            parent_session_id: None,
            forked_from_step: None,
            role_call_counts: std::collections::BTreeMap::new(),
            model_call_counts: std::collections::BTreeMap::new(),
        })
        .await
        .unwrap();

    let mut msgs = vec![
        mh_model::ChatMessage::system("sys"),
        mh_model::ChatMessage::user("goal"),
    ];
    for i in 0..12 {
        msgs.push(mh_model::ChatMessage::user(format!(
            "step {} {}",
            i,
            "payload ".repeat(40)
        )));
    }
    store
        .append_step_checkpoint(
            sid,
            &mh_core::StepCheckpoint {
                step: 1,
                turn: 1,
                saved_at: now,
                messages: msgs[..4].to_vec(),
            },
        )
        .await
        .unwrap();
    store
        .append_step_checkpoint(
            sid,
            &mh_core::StepCheckpoint {
                step: 2,
                turn: 1,
                saved_at: now,
                messages: msgs,
            },
        )
        .await
        .unwrap();

    let cps_resp = app
        .clone()
        .oneshot(
            Request::builder()
                .uri(format!("/api/sessions/{}/checkpoints", sid))
                .header(header::AUTHORIZATION, "Bearer tok_dsh_test_123456")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(cps_resp.status(), StatusCode::OK);
    let cps_bytes = axum::body::to_bytes(cps_resp.into_body(), 1024 * 64)
        .await
        .unwrap();
    let cps_json: serde_json::Value = serde_json::from_slice(&cps_bytes).unwrap();
    assert_eq!(cps_json["steps"], serde_json::json!([1, 2]));

    let fork_resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri(format!("/api/sessions/{}/fork", sid))
                .header(header::AUTHORIZATION, "Bearer tok_dsh_test_123456")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(r#"{"step":2}"#))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(fork_resp.status(), StatusCode::OK);
    let fork_bytes = axum::body::to_bytes(fork_resp.into_body(), 1024 * 64)
        .await
        .unwrap();
    let fork_json: serde_json::Value = serde_json::from_slice(&fork_bytes).unwrap();
    let forked_id = fork_json["session"]["session_id"]
        .as_str()
        .unwrap()
        .to_string();
    assert_eq!(fork_json["session"]["forked_from_step"], 2);

    let compact_resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri(format!("/api/sessions/{}/compact", forked_id))
                .header(header::AUTHORIZATION, "Bearer tok_dsh_test_123456")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(compact_resp.status(), StatusCode::OK);
    let compact_bytes = axum::body::to_bytes(compact_resp.into_body(), 1024 * 64)
        .await
        .unwrap();
    let compact_json: serde_json::Value = serde_json::from_slice(&compact_bytes).unwrap();
    assert_eq!(compact_json["compacted"], true);
    assert!(compact_json["saved_chars"].as_u64().unwrap() > 100);

    let _ = std::fs::remove_dir_all(&tmp);
}

struct MockWebMcpTransport;

#[async_trait]
impl McpHttpTransport for MockWebMcpTransport {
    async fn post_jsonrpc(
        &self,
        cfg: &McpServerConfig,
        payload: &serde_json::Value,
    ) -> anyhow::Result<(u16, String, String)> {
        if cfg.bearer_token != "my_super_secret" {
            return Ok((401, "text/plain".into(), "unauthorized".into()));
        }
        let id = payload.get("id").cloned().unwrap_or(serde_json::json!(1));
        let method = payload.get("method").and_then(|v| v.as_str()).unwrap_or("");
        let body = match method {
            "initialize" => serde_json::json!({
                "jsonrpc": "2.0",
                "id": id,
                "result": { "protocolVersion": "2024-11-05" }
            }),
            "tools/list" => serde_json::json!({
                "jsonrpc": "2.0",
                "id": id,
                "result": {
                    "tools": [{
                        "name": "ocr_extract",
                        "description": "Remote OCR",
                        "inputSchema": { "type": "object" }
                    }]
                }
            }),
            _ => serde_json::json!({ "jsonrpc": "2.0", "id": id, "result": {} }),
        };
        Ok((200, "application/json".into(), body.to_string()))
    }
}

struct BlockingShellDevice;

#[async_trait]
impl DeviceBackend for BlockingShellDevice {
    async fn device_info(&self) -> anyhow::Result<DeviceInfo> {
        DummyDevice.device_info().await
    }
    async fn list_packages(&self) -> anyhow::Result<Vec<String>> {
        Ok(vec![])
    }
    async fn observe(&self, _capture_screenshot: bool) -> anyhow::Result<UiSnapshot> {
        Ok(UiSnapshot::empty_unavailable("test"))
    }
    async fn execute_action(
        &self,
        _action: &GuiAction,
        _snap: &UiSnapshot,
    ) -> anyhow::Result<String> {
        std::future::pending::<()>().await;
        Ok(String::new())
    }
    async fn run_shell(&self, _cmd: &str, _as_root: bool) -> anyhow::Result<String> {
        std::future::pending::<()>().await;
        Ok(String::new())
    }
}

#[tokio::test]
async fn mcp_clients_jobs_subagent_config_and_session_scope_approval_routes() {
    let tmp = std::env::temp_dir().join(format!("mh_web_p23_{}", uuid::Uuid::new_v4()));
    let blocking_dev = Arc::new(BlockingShellDevice);
    let state = WebState::with_mcp_transport(
        AppConfig::default(),
        tmp.join("minharness.toml"),
        "tok_p23_test_123456".to_string(),
        blocking_dev.clone(),
        TrajectoryStore::new(&tmp),
        SkillStore::new(tmp.join("skills")),
        Arc::new(MockWebMcpTransport),
    );
    let app = router(state.clone());

    // 1. Save external MCP client, verify bearer token masking, probe tools, then delete
    let save_mcp = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/mcp/clients")
                .header(header::AUTHORIZATION, "Bearer tok_p23_test_123456")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    r#"{"id":"ocr1","name":"OCR Remote","endpoint":"https://mcp.local/rpc","bearer_token":"my_super_secret","group":"desktop","tags":["ocr","mac"],"tool_allowlist":["ocr_*"]}"#,
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(save_mcp.status(), StatusCode::OK);
    let save_bytes = axum::body::to_bytes(save_mcp.into_body(), 1024 * 64)
        .await
        .unwrap();
    let save_json: serde_json::Value = serde_json::from_slice(&save_bytes).unwrap();
    assert_eq!(save_json["client"]["has_token"], true);
    assert_eq!(save_json["client"]["group"], "desktop");
    assert_eq!(save_json["client"]["tags"][0], "ocr");
    assert_eq!(save_json["client"]["tool_allowlist"][0], "ocr_*");
    assert!(save_json["client"]["bearer_token"].is_null());
    assert!(!String::from_utf8_lossy(&save_bytes).contains("my_super_secret"));

    let probe_mcp = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/mcp/clients/ocr1/probe")
                .header(header::AUTHORIZATION, "Bearer tok_p23_test_123456")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(probe_mcp.status(), StatusCode::OK);
    let probe_bytes = axum::body::to_bytes(probe_mcp.into_body(), 1024 * 64)
        .await
        .unwrap();
    let probe_json: serde_json::Value = serde_json::from_slice(&probe_bytes).unwrap();
    assert_eq!(probe_json["tools"][0]["name"], "ocr_extract");
    assert_eq!(probe_json["report"]["group"], "desktop");

    let probe_all = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/mcp/clients/probe-all")
                .header(header::AUTHORIZATION, "Bearer tok_p23_test_123456")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(probe_all.status(), StatusCode::OK);
    let pa_bytes = axum::body::to_bytes(probe_all.into_body(), 1024 * 64)
        .await
        .unwrap();
    let pa_json: serde_json::Value = serde_json::from_slice(&pa_bytes).unwrap();
    assert_eq!(pa_json["total"], 1);
    assert_eq!(pa_json["online"], 1);

    let del_mcp = app
        .clone()
        .oneshot(
            Request::builder()
                .method("DELETE")
                .uri("/api/mcp/clients/ocr1")
                .header(header::AUTHORIZATION, "Bearer tok_p23_test_123456")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(del_mcp.status(), StatusCode::OK);

    // 2. subagent_model config round-trip
    let set_cfg = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/config")
                .header(header::AUTHORIZATION, "Bearer tok_p23_test_123456")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(r#"{"subagent_model":"deepseek-chat"}"#))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(set_cfg.status(), StatusCode::OK);
    let get_cfg = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/config")
                .header(header::AUTHORIZATION, "Bearer tok_p23_test_123456")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    let cfg_bytes = axum::body::to_bytes(get_cfg.into_body(), 1024 * 64)
        .await
        .unwrap();
    let cfg_json: serde_json::Value = serde_json::from_slice(&cfg_bytes).unwrap();
    assert_eq!(cfg_json["config"]["subagent_model"], "deepseek-chat");

    // 3. Background jobs list & cancel
    let cancel_tok = CancellationToken::new();
    let snap_job = state
        .jobs
        .start_job(
            "shell".into(),
            "long build".into(),
            blocking_dev,
            GuiAction::Shell {
                command: "sleep 60".into(),
                as_root: false,
                purpose: Some("test".into()),
            },
            UiSnapshot::empty_unavailable("test"),
            &cancel_tok,
            None,
        )
        .await
        .unwrap();
    let list_jobs = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/jobs")
                .header(header::AUTHORIZATION, "Bearer tok_p23_test_123456")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(list_jobs.status(), StatusCode::OK);
    let jobs_bytes = axum::body::to_bytes(list_jobs.into_body(), 1024 * 64)
        .await
        .unwrap();
    let jobs_json: serde_json::Value = serde_json::from_slice(&jobs_bytes).unwrap();
    assert_eq!(jobs_json["jobs"][0]["job_id"], snap_job.job_id);
    assert_eq!(jobs_json["jobs"][0]["status"], "running");

    let cancel_job = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri(format!("/api/jobs/{}/cancel", snap_job.job_id))
                .header(header::AUTHORIZATION, "Bearer tok_p23_test_123456")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(cancel_job.status(), StatusCode::OK);

    // 4. Session-scoped approval flag resolves cleanly via HTTP
    let approvals_clone = state.approvals.clone();
    let app_for_req = app.clone();
    let cancel_appr = CancellationToken::new();
    let cancel_appr_req = cancel_appr.clone();
    let pending_handle = tokio::spawn(async move {
        approvals_clone
            .request(
                mh_core::PendingApproval {
                    request_id: "appr_scope_1".into(),
                    session_id: "sess_test".into(),
                    step: 1,
                    kind: "shell".into(),
                    action: GuiAction::Shell {
                        command: "ls".into(),
                        as_root: false,
                        purpose: Some("test".into()),
                    },
                    reason: "test scope".into(),
                    risk: Some(mh_policy::RiskLevel::High),
                    options: vec!["A".into(), "B".into()],
                    scope_key: Some("shell_cmd".into()),
                },
                &cancel_appr_req,
            )
            .await
    });
    tokio::task::yield_now().await;
    let appr_resp = app_for_req
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/approvals/appr_scope_1")
                .header(header::AUTHORIZATION, "Bearer tok_p23_test_123456")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    r#"{"approved":true,"note":"A","allow_session_scope":true}"#,
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(appr_resp.status(), StatusCode::OK);
    let outcome = pending_handle.await.unwrap().unwrap();
    assert!(outcome.approved);
    assert!(outcome.allow_session_scope);
    assert_eq!(outcome.note.as_deref(), Some("A"));

    let _ = std::fs::remove_dir_all(&tmp);
}

#[tokio::test]
async fn m1_web_concurrency_lanes_steer_scoped_stop_and_config() {
    let tmp = std::env::temp_dir().join(format!("mh_web_m1_{}", uuid::Uuid::new_v4()));
    let mut cfg = AppConfig::default();
    if let Some(p) = cfg.providers.iter_mut().find(|p| p.id == "openai") {
        p.api_key = "sk-test-dummy".into();
        p.base_url = "http://127.0.0.1:1/v1".into();
    }
    cfg.model.api_key = "sk-test-dummy".into();
    cfg.model.base_url = "http://127.0.0.1:1/v1".into();

    let state = WebState::new(
        cfg,
        tmp.join("minharness.toml"),
        "tok_m1_web_123".to_string(),
        Arc::new(DummyDevice),
        TrajectoryStore::new(&tmp),
        SkillStore::new(tmp.join("skills")),
    );
    let app = router(state.clone());

    // 1. Update profile=assistant & observe_mode=lazy via /api/config
    let cfg_post = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/config")
                .header(header::AUTHORIZATION, "Bearer tok_m1_web_123")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    r#"{"profile":"assistant","observe_mode":"lazy"}"#,
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(cfg_post.status(), StatusCode::OK);

    let cfg_get = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/config")
                .header(header::AUTHORIZATION, "Bearer tok_m1_web_123")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(cfg_get.status(), StatusCode::OK);
    let cfg_bytes = axum::body::to_bytes(cfg_get.into_body(), 1024 * 64)
        .await
        .unwrap();
    let cfg_json: serde_json::Value = serde_json::from_slice(&cfg_bytes).unwrap();
    assert_eq!(cfg_json["config"]["profile"], "assistant");
    assert_eq!(cfg_json["config"]["observe_mode"], "lazy");

    // 2. Register an active VirtualDisplay GUI session and an active concurrent Assistant session
    let gui_cancel = CancellationToken::new();
    let chat_cancel = CancellationToken::new();
    let (gui_steer_tx, mut gui_steer_rx) = tokio::sync::mpsc::unbounded_channel();
    let (chat_steer_tx, mut chat_steer_rx) = tokio::sync::mpsc::unbounded_channel();
    {
        let mut map = state.running_tasks.write().await;
        map.insert(
            "sess_gui_1".into(),
            crate::web::state::ActiveTask {
                session_id: "sess_gui_1".into(),
                task: "后台刷屏幕".into(),
                cancel: gui_cancel.clone(),
                steer_tx: gui_steer_tx,
                started_at: chrono::Utc::now(),
                virtual_display: true,
                exclusive_gui: true,
                gui_lane: crate::web::state::GuiLane::VirtualDisplay,
            },
        );
        map.insert(
            "sess_chat_1".into(),
            crate::web::state::ActiveTask {
                session_id: "sess_chat_1".into(),
                task: "解答问题".into(),
                cancel: chat_cancel.clone(),
                steer_tx: chat_steer_tx,
                started_at: chrono::Utc::now(),
                virtual_display: false,
                exclusive_gui: false,
                gui_lane: crate::web::state::GuiLane::None,
            },
        );
    }

    // 3. Second VirtualDisplay task -> 409 Conflict; MainDisplay GUI task while VirtualDisplay is busy -> 202 Accepted!
    let r_vd_conflict = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/tasks")
                .header(header::AUTHORIZATION, "Bearer tok_m1_web_123")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    r#"{"task":"再开一个虚拟屏GUI","virtual_display":true}"#,
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(r_vd_conflict.status(), StatusCode::CONFLICT);

    let r_main_allowed = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/tasks")
                .header(header::AUTHORIZATION, "Bearer tok_m1_web_123")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    r#"{"task":"主屏并行GUI","profile":"full","observe_mode":"auto"}"#,
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(r_main_allowed.status(), StatusCode::ACCEPTED);
    let ma_bytes = axum::body::to_bytes(r_main_allowed.into_body(), 1024 * 64)
        .await
        .unwrap();
    let ma_json: serde_json::Value = serde_json::from_slice(&ma_bytes).unwrap();
    if let Some(ma_sid) = ma_json["session_id"].as_str() {
        let mut map = state.running_tasks.write().await;
        if let Some(t) = map.remove(ma_sid) {
            t.cancel.cancel();
        }
    }

    // Register an active MainDisplay task and confirm a second MainDisplay task returns 409 Conflict
    let main_cancel = CancellationToken::new();
    let (main_steer_tx, _main_steer_rx) = tokio::sync::mpsc::unbounded_channel();
    {
        let mut map = state.running_tasks.write().await;
        map.insert(
            "sess_main_1".into(),
            crate::web::state::ActiveTask {
                session_id: "sess_main_1".into(),
                task: "主屏前台任务".into(),
                cancel: main_cancel.clone(),
                steer_tx: main_steer_tx,
                started_at: chrono::Utc::now(),
                virtual_display: false,
                exclusive_gui: true,
                gui_lane: crate::web::state::GuiLane::MainDisplay,
            },
        );
    }
    let r_main_conflict = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/tasks")
                .header(header::AUTHORIZATION, "Bearer tok_m1_web_123")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    r#"{"task":"再开一个主屏GUI","profile":"full","observe_mode":"always"}"#,
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(r_main_conflict.status(), StatusCode::CONFLICT);
    {
        state.running_tasks.write().await.remove("sess_main_1");
    }

    // 4. Steer running session -> 202 Accepted and delivered to channel
    let mut steer_events = state.events_tx.subscribe();
    let r_steer = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/tasks/sess_gui_1/steer")
                .header(header::AUTHORIZATION, "Bearer tok_m1_web_123")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(r#"{"text":"先等一下再确认"}"#))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(r_steer.status(), StatusCode::ACCEPTED);
    let body = axum::body::to_bytes(r_steer.into_body(), 1024)
        .await
        .unwrap();
    let response: serde_json::Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(response["status"], "queued");
    let steer_id = response["steer_id"].as_str().unwrap();
    assert_eq!(
        gui_steer_rx
            .recv()
            .await
            .as_ref()
            .map(|input| input.text.as_str()),
        Some("先等一下再确认")
    );
    let undelivered = tokio::time::timeout(std::time::Duration::from_secs(2), async {
        loop {
            let event = steer_events.recv().await.unwrap();
            if let mh_core::HarnessEvent::SteerUndelivered { steer_id } = event.event {
                break (event.session_id, steer_id);
            }
        }
    })
    .await
    .unwrap();
    assert_eq!(undelivered, ("sess_gui_1".into(), steer_id.into()));

    // 5. Status reports running_count=2 and both sessions
    let r_status = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/status")
                .header(header::AUTHORIZATION, "Bearer tok_m1_web_123")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(r_status.status(), StatusCode::OK);
    let st_bytes = axum::body::to_bytes(r_status.into_body(), 1024 * 64)
        .await
        .unwrap();
    let st_json: serde_json::Value = serde_json::from_slice(&st_bytes).unwrap();
    assert_eq!(st_json["running"], true);
    assert_eq!(st_json["running_count"], 2);
    assert_eq!(st_json["running_tasks"].as_array().unwrap().len(), 2);

    // 6. Launch non-exclusive Assistant task while GUI task is running -> 202 Accepted with session_id
    let r_chat_start = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/tasks")
                .header(header::AUTHORIZATION, "Bearer tok_m1_web_123")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    r#"{"task":"并行问答","profile":"assistant","observe_mode":"lazy"}"#,
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(r_chat_start.status(), StatusCode::ACCEPTED);
    let cs_bytes = axum::body::to_bytes(r_chat_start.into_body(), 1024 * 64)
        .await
        .unwrap();
    let cs_json: serde_json::Value = serde_json::from_slice(&cs_bytes).unwrap();
    assert!(cs_json["session_id"]
        .as_str()
        .is_some_and(|s| !s.is_empty()));

    assert!(chat_steer_rx.try_recv().is_err());
    let stop_request = |body: &'static str| {
        app.clone().oneshot(
            Request::post("/api/tasks/stop")
                .header(header::AUTHORIZATION, "Bearer tok_m1_web_123")
                .body(Body::from(body))
                .unwrap(),
        )
    };
    for invalid in [
        "{",
        "",
        "{}",
        "null",
        "[]",
        "[true]",
        r#"{"all":false}"#,
        r#"{"session_id":" "}"#,
        r#"{"session_id":null,"all":true}"#,
        r#"{"session_id":"sess_gui_1","all":true}"#,
        r#"{"all":true,"extra":1}"#,
        r#"{"all":true,"all":true}"#,
    ] {
        let response = stop_request(invalid).await.unwrap();
        assert!(
            !gui_cancel.is_cancelled() && !chat_cancel.is_cancelled(),
            "{invalid:?}"
        );
        assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    }
    let stale = stop_request(r#"{"session_id":"expired"}"#).await.unwrap();
    assert_eq!(stale.status(), StatusCode::NOT_FOUND);
    assert!(!gui_cancel.is_cancelled() && !chat_cancel.is_cancelled());

    // 7. Scoped stop cancels ONLY sess_gui_1, keeping sess_chat_1 alive
    let r_stop_one = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/tasks/stop")
                .header(header::AUTHORIZATION, "Bearer tok_m1_web_123")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(r#"{"session_id":"sess_gui_1"}"#))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(r_stop_one.status(), StatusCode::OK);
    assert!(gui_cancel.is_cancelled());
    assert!(!chat_cancel.is_cancelled());
    let r_late_steer = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/tasks/sess_gui_1/steer")
                .header(header::AUTHORIZATION, "Bearer tok_m1_web_123")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(r#"{"text":"after stopping"}"#))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(r_late_steer.status(), StatusCode::GONE);
    let body = axum::body::to_bytes(r_late_steer.into_body(), 1024)
        .await
        .unwrap();
    let response: serde_json::Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(response["status"], "undelivered");
    assert!(gui_steer_rx.try_recv().is_err());

    // 8. Explicit global stop cancels remaining running tasks
    let r_stop_all = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/tasks/stop")
                .header(header::AUTHORIZATION, "Bearer tok_m1_web_123")
                .body(Body::from(r#"{"all":true}"#))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(r_stop_all.status(), StatusCode::OK);
    assert!(chat_cancel.is_cancelled());

    let _ = std::fs::remove_dir_all(&tmp);
}

struct PrivacyBlockedDevice;

#[async_trait]
impl DeviceBackend for PrivacyBlockedDevice {
    async fn device_info(&self) -> anyhow::Result<DeviceInfo> {
        DummyDevice.device_info().await
    }
    async fn list_packages(&self) -> anyhow::Result<Vec<String>> {
        Ok(vec!["com.icbc".into()])
    }
    async fn observe(&self, _capture_screenshot: bool) -> anyhow::Result<UiSnapshot> {
        Ok(UiSnapshot {
            foreground_package: "com.icbc".into(),
            foreground_activity: ".BankMain".into(),
            screen: ScreenSize::default(),
            display_id: 0,
            rotation: 0,
            screen_on: true,
            screen_locked: false,
            keyboard_visible: false,
            nodes: vec![],
            state_hash: "raw_bank_hash".into(),
            capture_ms: 4,
            screenshot_png: Some(vec![0x89, b'P', b'N', b'G', 1, 2]),
            screenshot_mime: Some("image/png".into()),
            som_annotated: false,
            som_marks: Vec::new(),
        })
    }
    async fn execute_action(
        &self,
        _action: &GuiAction,
        _snap: &UiSnapshot,
    ) -> anyhow::Result<String> {
        Ok("ok".into())
    }
    async fn run_shell(&self, _cmd: &str, _as_root: bool) -> anyhow::Result<String> {
        Ok(String::new())
    }
}

#[tokio::test]
async fn m2_observe_endpoint_blocks_privacy_blacklisted_package() {
    let tmp = std::env::temp_dir().join(format!("mh_web_m2_priv_{}", uuid::Uuid::new_v4()));
    let state = WebState::new(
        AppConfig::default(),
        tmp.join("minharness.toml"),
        "tok_m2_priv_123".to_string(),
        Arc::new(PrivacyBlockedDevice),
        TrajectoryStore::new(&tmp),
        SkillStore::new(tmp.join("skills")),
    );
    let app = router(state);

    let r = app
        .oneshot(
            Request::builder()
                .uri("/api/observe")
                .header(header::AUTHORIZATION, "Bearer tok_m2_priv_123")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::OK);
    let bytes = axum::body::to_bytes(r.into_body(), 1024 * 64)
        .await
        .unwrap();
    let j: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(j["privacy_blocked"], true);
    assert!(j["screenshot_b64"].is_null());
    assert!(j["ui_text"]
        .as_str()
        .unwrap()
        .contains("Privacy Guard Active"));

    let _ = std::fs::remove_dir_all(&tmp);
}

#[tokio::test]
async fn m2_config_persists_privacy_and_web_search_without_leaking_key() {
    let tmp = std::env::temp_dir().join(format!("mh_web_m2_cfg_{}", uuid::Uuid::new_v4()));
    let state = WebState::new(
        AppConfig::default(),
        tmp.join("minharness.toml"),
        "tok_m2_cfg_123".to_string(),
        Arc::new(DummyDevice),
        TrajectoryStore::new(&tmp),
        SkillStore::new(tmp.join("skills")),
    );
    let app = router(state);

    let r_post = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/config")
                .header(header::AUTHORIZATION, "Bearer tok_m2_cfg_123")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    r#"{"privacy_blocked_packages":["com.custom.vault"," "],"redact_pii_before_llm":true,"web_search_provider":"TAVILY","web_search_api_key":"tvly-secret-key","web_search_endpoint":"https://search.example.com"}"#,
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(r_post.status(), StatusCode::OK);

    let r_get = app
        .oneshot(
            Request::builder()
                .uri("/api/config")
                .header(header::AUTHORIZATION, "Bearer tok_m2_cfg_123")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(r_get.status(), StatusCode::OK);
    let bytes = axum::body::to_bytes(r_get.into_body(), 1024 * 64)
        .await
        .unwrap();
    let text = String::from_utf8(bytes.to_vec()).unwrap();
    assert!(!text.contains("tvly-secret-key"));
    let j: serde_json::Value = serde_json::from_str(&text).unwrap();
    assert_eq!(j["config"]["redact_pii_before_llm"], true);
    assert_eq!(
        j["config"]["privacy_blocked_packages"],
        serde_json::json!(["com.custom.vault"])
    );
    assert_eq!(j["config"]["web_search_provider"], "tavily");
    assert_eq!(j["config"]["has_web_search_api_key"], true);
    assert_eq!(
        j["config"]["web_search_endpoint"],
        "https://search.example.com"
    );

    let _ = std::fs::remove_dir_all(&tmp);
}

#[tokio::test]
async fn m3_tasks_endpoint_accepts_multimodal_attachments() {
    let tmp = std::env::temp_dir().join(format!("mh_web_m3_att_{}", uuid::Uuid::new_v4()));
    let mut cfg = AppConfig::default();
    if let Some(p) = cfg.providers.iter_mut().find(|p| p.id == "deepseek") {
        p.api_key = "sk-test-dummy".into();
        p.base_url = "http://127.0.0.1:1/v1".into();
    }
    cfg.model.api_key = "sk-test-dummy".into();
    cfg.model.base_url = "http://127.0.0.1:1/v1".into();

    let store = TrajectoryStore::new(&tmp);
    let state = WebState::new(
        cfg,
        tmp.join("minharness.toml"),
        "tok_m3_att_123".to_string(),
        Arc::new(DummyDevice),
        store.clone(),
        SkillStore::new(tmp.join("skills")),
    );
    let app = router(state.clone());

    let r = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/tasks")
                .header(header::AUTHORIZATION, "Bearer tok_m3_att_123")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    r#"{"task":"看图说话","profile":"assistant","observe_mode":"lazy","attachments":[{"name":"shot.png","mime_type":"image/png","data_base64":"AAAA"}]}"#,
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(r.status(), StatusCode::ACCEPTED);
    let bytes = axum::body::to_bytes(r.into_body(), 1024 * 64)
        .await
        .unwrap();
    let j: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
    let sid = j["session_id"].as_str().unwrap().to_string();

    // Wait briefly for the spawned task to write the attachment before hitting dummy URL
    for _ in 0..20 {
        if store
            .session_dir(&sid)
            .join("attachments/0_shot.png")
            .exists()
        {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(25)).await;
    }
    assert!(
        store
            .session_dir(&sid)
            .join("attachments/0_shot.png")
            .exists(),
        "expected attachment saved under session dir"
    );

    let _ = app
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/tasks/stop")
                .header(header::AUTHORIZATION, "Bearer tok_m3_att_123")
                .body(Body::from(r#"{"all":true}"#))
                .unwrap(),
        )
        .await;
    tokio::time::sleep(std::time::Duration::from_millis(40)).await;
    let _ = std::fs::remove_dir_all(&tmp);
}

#[tokio::test]
async fn m3_config_persists_vision_model() {
    let tmp = std::env::temp_dir().join(format!("mh_web_m3_vm_{}", uuid::Uuid::new_v4()));
    let state = WebState::new(
        AppConfig::default(),
        tmp.join("minharness.toml"),
        "tok_m3_vm_123".to_string(),
        Arc::new(DummyDevice),
        TrajectoryStore::new(&tmp),
        SkillStore::new(tmp.join("skills")),
    );
    let app = router(state);

    let r_post = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/config")
                .header(header::AUTHORIZATION, "Bearer tok_m3_vm_123")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(r#"{"vision_model":"openai:gpt-5.4"}"#))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(r_post.status(), StatusCode::OK);

    let r_get = app
        .oneshot(
            Request::builder()
                .uri("/api/config")
                .header(header::AUTHORIZATION, "Bearer tok_m3_vm_123")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(r_get.status(), StatusCode::OK);
    let bytes = axum::body::to_bytes(r_get.into_body(), 1024 * 64)
        .await
        .unwrap();
    let j: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(j["config"]["vision_model"], "openai:gpt-5.4");

    let _ = std::fs::remove_dir_all(&tmp);
}

#[tokio::test]
async fn m1_config_persists_model_routing_and_som_overlay() {
    let tmp = std::env::temp_dir().join(format!("mh_web_m1_route_{}", uuid::Uuid::new_v4()));
    let state = WebState::new(
        AppConfig::default(),
        tmp.join("minharness.toml"),
        "tok_m1_route_123".to_string(),
        Arc::new(DummyDevice),
        TrajectoryStore::new(&tmp),
        SkillStore::new(tmp.join("skills")),
    );
    let app = router(state);

    let r_post = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/config")
                .header(header::AUTHORIZATION, "Bearer tok_m1_route_123")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    r#"{"planner_model":"deepseek:deepseek-v4-pro","executor_model":"deepseek:deepseek-flash","vision_model":"gemini:gemini-4-neon","enable_som_overlay":false}"#,
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(r_post.status(), StatusCode::OK);

    let r_get = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/config")
                .header(header::AUTHORIZATION, "Bearer tok_m1_route_123")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(r_get.status(), StatusCode::OK);
    let bytes = axum::body::to_bytes(r_get.into_body(), 1024 * 64)
        .await
        .unwrap();
    let j: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(j["config"]["planner_model"], "deepseek:deepseek-v4-pro");
    assert_eq!(j["config"]["executor_model"], "deepseek:deepseek-flash");
    assert_eq!(j["config"]["vision_model"], "gemini:gemini-4-neon");
    assert_eq!(j["config"]["enable_som_overlay"], false);

    // Verify TOML persistence on disk
    let reloaded = AppConfig::load(Some(&tmp.join("minharness.toml"))).unwrap();
    assert_eq!(reloaded.agent.planner_model, "deepseek:deepseek-v4-pro");
    assert_eq!(reloaded.agent.executor_model, "deepseek:deepseek-flash");
    assert!(!reloaded.agent.enable_som_overlay);

    // Verify /api/observe?som=true respects privacy guard & returns SoM metadata
    let r_obs = app
        .oneshot(
            Request::builder()
                .uri("/api/observe?som=true")
                .header(header::AUTHORIZATION, "Bearer tok_m1_route_123")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(r_obs.status(), StatusCode::OK);
    let obs_bytes = axum::body::to_bytes(r_obs.into_body(), 1024 * 64)
        .await
        .unwrap();
    let obs_json: serde_json::Value = serde_json::from_slice(&obs_bytes).unwrap();
    assert_eq!(obs_json["ok"], true);
    assert_eq!(obs_json["som_annotated"], false);
    assert_eq!(obs_json["som_marks_count"], 0);

    let _ = std::fs::remove_dir_all(&tmp);
}

#[test]
fn m3_start_task_req_parses_observe_mode_and_attachments() {
    let raw = r#"{
        "task": "分析文件",
        "profile": "assistant",
        "observe_mode": "lazy",
        "attachments": [
            {"name": "log.txt", "mime_type": "text/plain", "text_content": "hello"}
        ]
    }"#;
    let parsed: serde_json::Value = serde_json::from_str(raw).unwrap();
    assert_eq!(parsed["observe_mode"], "lazy");
    assert_eq!(parsed["attachments"][0]["name"], "log.txt");
    let att: mh_core::TaskAttachment =
        serde_json::from_value(parsed["attachments"][0].clone()).unwrap();
    assert_eq!(att.name, "log.txt");
    assert_eq!(att.text_content.as_deref(), Some("hello"));
}

#[tokio::test]
async fn m4_scheduler_routes_and_zero_token_sentinel_filtering() {
    let tmp = std::env::temp_dir().join(format!("mh_web_m4_sched_{}", uuid::Uuid::new_v4()));
    let state = WebState::new(
        AppConfig::default(),
        tmp.join("minharness.toml"),
        "tok_m4_sched_123".to_string(),
        Arc::new(DummyDevice),
        TrajectoryStore::new(&tmp),
        SkillStore::new(tmp.join("skills")),
    );
    let app = router(state.clone());

    // 1. Prompts containing secrets or destructive shell commands must be rejected with 400
    let bad_resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/scheduler/jobs")
                .header(header::AUTHORIZATION, "Bearer tok_m4_sched_123")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    r#"{"name":"Bad","trigger_type":"cron","cron_expr":"0 8 * * *","prompt":"Export with sk-abcdefghijklmnopqrstuvwxyz123456"}"#,
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(bad_resp.status(), StatusCode::BAD_REQUEST);

    // 2. Create a notification sentinel rule & list it
    let create_resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/scheduler/jobs")
                .header(header::AUTHORIZATION, "Bearer tok_m4_sched_123")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    r#"{"id":"pickup_watch","name":"取件码提醒","trigger_type":"notification","event_rule_json":"{\"packages\":[\"com.sankuai.meituan\"],\"keywords\":[\"取件码\"]}","prompt":"记录取件码","cooldown_secs":60}"#,
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(create_resp.status(), StatusCode::OK);

    let list_resp = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/scheduler/jobs")
                .header(header::AUTHORIZATION, "Bearer tok_m4_sched_123")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(list_resp.status(), StatusCode::OK);
    let list_bytes = axum::body::to_bytes(list_resp.into_body(), 1024 * 64)
        .await
        .unwrap();
    let list_json: serde_json::Value = serde_json::from_slice(&list_bytes).unwrap();
    assert_eq!(list_json["jobs"][0]["id"], "pickup_watch");

    // 3. Anti-loop & privacy-blocked notifications drop at 0 tokens (no session created!)
    let self_notif = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/sentinel/event")
                .header(header::AUTHORIZATION, "Bearer tok_m4_sched_123")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    r#"{"kind":"notification","package":"com.minharness.app","title":"MinHarness","text":"取件码已完成"}"#,
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(self_notif.status(), StatusCode::OK);
    let sn_bytes = axum::body::to_bytes(self_notif.into_body(), 1024 * 64)
        .await
        .unwrap();
    let sn_json: serde_json::Value = serde_json::from_slice(&sn_bytes).unwrap();
    assert_eq!(sn_json["matched_count"], 0);
    assert!(sn_json["dropped_reason"]
        .as_str()
        .unwrap_or("")
        .contains("anti_loop"));

    let bank_notif = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/sentinel/event")
                .header(header::AUTHORIZATION, "Bearer tok_m4_sched_123")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    r#"{"kind":"notification","package":"com.icbc","title":"ICBC","text":"验证码 998811 取件码"}"#,
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    let bn_bytes = axum::body::to_bytes(bank_notif.into_body(), 1024 * 64)
        .await
        .unwrap();
    let bn_json: serde_json::Value = serde_json::from_slice(&bn_bytes).unwrap();
    assert_eq!(bn_json["matched_count"], 0);
    assert!(bn_json["dropped_reason"]
        .as_str()
        .unwrap_or("")
        .contains("privacy_blocked"));

    // 4. Unmatched notification drops cleanly with 0 tokens and 0 runs
    let miss_notif = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/sentinel/event")
                .header(header::AUTHORIZATION, "Bearer tok_m4_sched_123")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    r#"{"kind":"notification","package":"com.sankuai.meituan","title":"广告","text":"今日满减优惠"}"#,
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    let mn_bytes = axum::body::to_bytes(miss_notif.into_body(), 1024 * 64)
        .await
        .unwrap();
    let mn_json: serde_json::Value = serde_json::from_slice(&mn_bytes).unwrap();
    assert_eq!(mn_json["matched_count"], 0);

    // 5. Tick, toggle, runs, delete routes
    let tick_resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/scheduler/tick")
                .header(header::AUTHORIZATION, "Bearer tok_m4_sched_123")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(tick_resp.status(), StatusCode::OK);

    let runs_resp = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/scheduler/runs?limit=10")
                .header(header::AUTHORIZATION, "Bearer tok_m4_sched_123")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(runs_resp.status(), StatusCode::OK);

    let tog_resp = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/scheduler/jobs/pickup_watch/toggle")
                .header(header::AUTHORIZATION, "Bearer tok_m4_sched_123")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(r#"{"enabled":false}"#))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(tog_resp.status(), StatusCode::OK);

    let del_resp = app
        .oneshot(
            Request::builder()
                .method("DELETE")
                .uri("/api/scheduler/jobs/pickup_watch")
                .header(header::AUTHORIZATION, "Bearer tok_m4_sched_123")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(del_resp.status(), StatusCode::OK);

    let _ = std::fs::remove_dir_all(&tmp);
}

#[tokio::test]
async fn m6_config_persists_privacy_and_personal_data_switches() {
    let tmp = std::env::temp_dir().join(format!("mh_web_m6_polcfg_{}", uuid::Uuid::new_v4()));
    let cfg_path = tmp.join("minharness.toml");
    let mut initial_cfg = AppConfig::default();
    initial_cfg.policy.allow_calendar_read = false;
    initial_cfg.policy.allow_contacts_read = true;
    initial_cfg.policy.allow_local_docs_read = false;
    initial_cfg.policy.local_docs_allowlist = vec!["/sdcard/Notes".into()];
    let state = WebState::new(
        initial_cfg,
        cfg_path.clone(),
        "tok_m6_polcfg".into(),
        Arc::new(DummyDevice),
        TrajectoryStore::new(&tmp),
        SkillStore::new(tmp.join("skills")),
    );
    let app = router(state.clone());

    let post_r = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/config")
                .header(header::AUTHORIZATION, "Bearer tok_m6_polcfg")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    r#"{"full_auto_protect_payments":false,"redact_pii_before_llm":true}"#,
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(post_r.status(), StatusCode::OK);

    let get_r = app
        .oneshot(
            Request::builder()
                .uri("/api/config")
                .header(header::AUTHORIZATION, "Bearer tok_m6_polcfg")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(get_r.status(), StatusCode::OK);
    let bytes = axum::body::to_bytes(get_r.into_body(), 1024 * 64)
        .await
        .unwrap();
    let j: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(j["config"]["full_auto_protect_payments"], false);
    assert_eq!(j["config"]["redact_pii_before_llm"], true);

    let disk_toml = std::fs::read_to_string(&cfg_path).unwrap();
    let reloaded: AppConfig = toml::from_str(&disk_toml).unwrap();
    assert!(!reloaded.policy.full_auto_protect_payments);
    assert!(reloaded.policy.redact_pii_before_llm);
    assert!(!reloaded.policy.allow_calendar_read);
    assert!(reloaded.policy.allow_contacts_read);
    assert!(!reloaded.policy.allow_local_docs_read);
    assert_eq!(reloaded.policy.local_docs_allowlist, vec!["/sdcard/Notes"]);

    let _ = std::fs::remove_dir_all(&tmp);
}

#[tokio::test]
async fn m6_scheduler_routes_require_bearer_auth() {
    let tmp = std::env::temp_dir().join(format!("mh_web_m6_auth_{}", uuid::Uuid::new_v4()));
    let state = WebState::new(
        AppConfig::default(),
        tmp.join("minharness.toml"),
        "tok_m6_secret_99".into(),
        Arc::new(DummyDevice),
        TrajectoryStore::new(&tmp),
        SkillStore::new(tmp.join("skills")),
    );
    let app = router(state);

    for (method, uri, body) in [
        ("GET", "/api/scheduler/jobs", ""),
        ("POST", "/api/scheduler/tick", ""),
        (
            "POST",
            "/api/sentinel/event",
            r#"{"kind":"battery","level":10,"charging":false}"#,
        ),
    ] {
        let req = Request::builder()
            .method(method)
            .uri(uri)
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(body.to_string()))
            .unwrap();
        let resp = app.clone().oneshot(req).await.unwrap();
        assert_eq!(
            resp.status(),
            StatusCode::UNAUTHORIZED,
            "expected 401 for unauthenticated {} {}",
            method,
            uri
        );
    }

    let _ = std::fs::remove_dir_all(&tmp);
}

#[tokio::test]
async fn m6_scheduler_http_rejects_secret_prompt_and_returns_404_missing_job() {
    let tmp = std::env::temp_dir().join(format!("mh_web_m6_sched_sec_{}", uuid::Uuid::new_v4()));
    let state = WebState::new(
        AppConfig::default(),
        tmp.join("minharness.toml"),
        "tok_m6_sched_404".into(),
        Arc::new(DummyDevice),
        TrajectoryStore::new(&tmp),
        SkillStore::new(tmp.join("skills")),
    );
    let app = router(state);

    // Upsert with secret key inside prompt is rejected with 400
    let bad_job = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/scheduler/jobs")
                .header(header::AUTHORIZATION, "Bearer tok_m6_sched_404")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    r#"{"name":"Leak","trigger_type":"cron","cron_expr":"0 8 * * *","prompt":"Use sk-abcdefghijklmnopqrstuvwxyz123456"}"#,
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(bad_job.status(), StatusCode::BAD_REQUEST);

    let miss_del = app
        .clone()
        .oneshot(
            Request::builder()
                .method("DELETE")
                .uri("/api/scheduler/jobs/does_not_exist")
                .header(header::AUTHORIZATION, "Bearer tok_m6_sched_404")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(miss_del.status(), StatusCode::NOT_FOUND);

    let miss_tog = app
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/scheduler/jobs/does_not_exist/toggle")
                .header(header::AUTHORIZATION, "Bearer tok_m6_sched_404")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(r#"{"enabled":true}"#))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(miss_tog.status(), StatusCode::NOT_FOUND);

    let _ = std::fs::remove_dir_all(&tmp);
}

struct MockWebSshTransport;

#[async_trait]
impl mh_core::SshTransport for MockWebSshTransport {
    async fn exec(
        &self,
        host: &mh_core::SshHostConfig,
        _command: &str,
        _timeout: std::time::Duration,
    ) -> anyhow::Result<mh_core::SshExecResult> {
        if host.id == "nas_offline" {
            anyhow::bail!("no route to host");
        }
        Ok(mh_core::SshExecResult {
            host_id: host.id.clone(),
            exit_code: 0,
            stdout: format!("Linux 6.8.0 x86_64\n{}\n", host.id),
            stderr: String::new(),
            duration_ms: 12,
            timed_out: false,
        })
    }
}

#[tokio::test]
async fn m2_ssh_hosts_routes_reject_passwords_crud_filter_and_probe() {
    let tmp = std::env::temp_dir().join(format!("mh_web_ssh_{}", uuid::Uuid::new_v4()));
    let state = WebState::with_transports(
        AppConfig::default(),
        tmp.join("minharness.toml"),
        "tok_m2_ssh_999".to_string(),
        Arc::new(DummyDevice),
        TrajectoryStore::new(&tmp),
        SkillStore::new(tmp.join("skills")),
        None,
        Some(Arc::new(MockWebSshTransport)),
    );
    let app = router(state);

    // 1. Reject plaintext password field
    let bad_pw = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/ssh/hosts")
                .header(header::AUTHORIZATION, "Bearer tok_m2_ssh_999")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    r#"{"id":"pc1","host":"192.168.1.10","user":"me","identity_file":"/tmp/k","password":"secret"}"#,
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(bad_pw.status(), StatusCode::BAD_REQUEST);

    // 2. Save valid NAS and Desktop hosts
    let save_nas = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/ssh/hosts")
                .header(header::AUTHORIZATION, "Bearer tok_m2_ssh_999")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    r#"{"id":"nas_main","name":"Synology","host":"192.168.1.50","port":2222,"user":"admin","identity_file":"/data/local/tmp/id_ed25519","group":"nas","tags":["docker"]}"#,
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(save_nas.status(), StatusCode::OK);

    let save_off = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/ssh/hosts")
                .header(header::AUTHORIZATION, "Bearer tok_m2_ssh_999")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    r#"{"id":"nas_offline","name":"Offline","host":"192.168.1.51","user":"admin","identity_file":"/data/local/tmp/id_ed25519","group":"nas"}"#,
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(save_off.status(), StatusCode::OK);

    let save_pc = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/ssh/hosts")
                .header(header::AUTHORIZATION, "Bearer tok_m2_ssh_999")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    r#"{"id":"pc_mac","name":"Mac","host":"192.168.1.20","user":"dev","identity_file":"/data/local/tmp/id_ed25519","group":"desktop","tags":["work"]}"#,
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(save_pc.status(), StatusCode::OK);

    // 3. List filtered by group=desktop
    let list_pc = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/ssh/hosts?group=desktop")
                .header(header::AUTHORIZATION, "Bearer tok_m2_ssh_999")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(list_pc.status(), StatusCode::OK);
    let list_bytes = axum::body::to_bytes(list_pc.into_body(), 1024 * 64)
        .await
        .unwrap();
    let list_json: serde_json::Value = serde_json::from_slice(&list_bytes).unwrap();
    assert_eq!(list_json["hosts"].as_array().unwrap().len(), 1);
    assert_eq!(list_json["hosts"][0]["id"], "pc_mac");

    // 4. Probe single online host & probe-all mixed NAS fleet
    let p_one = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/ssh/hosts/nas_main/probe")
                .header(header::AUTHORIZATION, "Bearer tok_m2_ssh_999")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(p_one.status(), StatusCode::OK);

    let p_all = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/ssh/hosts/probe-all")
                .header(header::AUTHORIZATION, "Bearer tok_m2_ssh_999")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(r#"{"group":"nas"}"#))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(p_all.status(), StatusCode::OK);
    let pa_bytes = axum::body::to_bytes(p_all.into_body(), 1024 * 64)
        .await
        .unwrap();
    let pa_json: serde_json::Value = serde_json::from_slice(&pa_bytes).unwrap();
    assert_eq!(pa_json["total"], 2);
    assert_eq!(pa_json["online"], 1);
    assert_eq!(pa_json["offline"], 1);

    // 5. Delete host
    let del = app
        .oneshot(
            Request::builder()
                .method("DELETE")
                .uri("/api/ssh/hosts/nas_offline")
                .header(header::AUTHORIZATION, "Bearer tok_m2_ssh_999")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(del.status(), StatusCode::OK);

    let _ = std::fs::remove_dir_all(&tmp);
}

#[derive(Clone, Copy)]
enum MockVDisplayMode {
    Frame,
    WaitingFrame,
    Inactive,
}

struct MockVDisplayPreviewDevice {
    mode: Arc<tokio::sync::RwLock<MockVDisplayMode>>,
    last_opts: Arc<tokio::sync::RwLock<Option<(u8, u32, Option<u64>)>>>,
}

#[async_trait]
impl DeviceBackend for MockVDisplayPreviewDevice {
    async fn device_info(&self) -> anyhow::Result<DeviceInfo> {
        DummyDevice.device_info().await
    }
    async fn list_packages(&self) -> anyhow::Result<Vec<String>> {
        Ok(vec![])
    }
    async fn observe(&self, _capture_screenshot: bool) -> anyhow::Result<UiSnapshot> {
        Ok(UiSnapshot::empty_unavailable("vdisplay-preview-mock"))
    }
    async fn execute_action(
        &self,
        _action: &GuiAction,
        _snap: &UiSnapshot,
    ) -> anyhow::Result<String> {
        Ok("ok".into())
    }
    async fn run_shell(&self, _cmd: &str, _as_root: bool) -> anyhow::Result<String> {
        Ok(String::new())
    }
    async fn virtual_display_screenshot_with_options(
        &self,
        quality: u8,
        max_dim: u32,
        since_seq: Option<u64>,
    ) -> anyhow::Result<mh_android::VDisplayFrameResult> {
        *self.last_opts.write().await = Some((quality, max_dim, since_seq));
        let mode = *self.mode.read().await;
        match mode {
            MockVDisplayMode::Frame => {
                if since_seq == Some(7) {
                    Ok(mh_android::VDisplayFrameResult::Unchanged {
                        frame_seq: 7,
                        display_id: 2,
                        width: 1080,
                        height: 2400,
                    })
                } else {
                    Ok(mh_android::VDisplayFrameResult::Frame {
                        bytes: vec![0xFF, 0xD8, 0xFF, 0xD9],
                        mime: "image/jpeg".to_string(),
                        frame_seq: 7,
                        display_id: 2,
                        width: 1080,
                        height: 2400,
                    })
                }
            }
            MockVDisplayMode::WaitingFrame => Ok(mh_android::VDisplayFrameResult::WaitingFrame {
                display_id: 2,
                width: 1080,
                height: 2400,
            }),
            MockVDisplayMode::Inactive => Ok(mh_android::VDisplayFrameResult::Inactive),
        }
    }
}

#[tokio::test]
async fn vdisplay_screenshot_preview_query_params_and_states() {
    let tmp = std::env::temp_dir().join(format!("mh_web_vd_prev_{}", uuid::Uuid::new_v4()));
    let mode = Arc::new(tokio::sync::RwLock::new(MockVDisplayMode::Frame));
    let last_opts = Arc::new(tokio::sync::RwLock::new(None));
    let dev = Arc::new(MockVDisplayPreviewDevice {
        mode: mode.clone(),
        last_opts: last_opts.clone(),
    });
    let state = WebState::new(
        AppConfig::default(),
        tmp.join("minharness.toml"),
        "tok_vd_prev_123".to_string(),
        dev,
        TrajectoryStore::new(&tmp),
        SkillStore::new(tmp.join("skills")),
    );
    let app = router(state);

    // 1. Fresh frame with clamped quality & max_dim
    let r_frame = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/vdisplay/screenshot?max_dim=480&quality=58")
                .header(header::AUTHORIZATION, "Bearer tok_vd_prev_123")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(r_frame.status(), StatusCode::OK);
    assert_eq!(r_frame.headers().get("x-vdisplay-state").unwrap(), "frame");
    assert_eq!(r_frame.headers().get("x-vdisplay-frame-seq").unwrap(), "7");
    assert_eq!(r_frame.headers().get("x-vdisplay-id").unwrap(), "2");
    assert_eq!(
        r_frame.headers().get("x-vdisplay-size").unwrap(),
        "1080x2400"
    );
    assert_eq!(*last_opts.read().await, Some((58, 480, None)));
    let bytes = axum::body::to_bytes(r_frame.into_body(), 1024)
        .await
        .unwrap();
    assert_eq!(bytes.as_ref(), &[0xFF, 0xD8, 0xFF, 0xD9]);

    // 2. Unchanged frame on matching since_seq -> 304 Not Modified
    let r_unchanged = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/vdisplay/screenshot?max_dim=480&quality=58&since_seq=7")
                .header(header::AUTHORIZATION, "Bearer tok_vd_prev_123")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(r_unchanged.status(), StatusCode::NOT_MODIFIED);
    assert_eq!(
        r_unchanged.headers().get("x-vdisplay-state").unwrap(),
        "unchanged"
    );
    assert_eq!(
        r_unchanged.headers().get("x-vdisplay-frame-seq").unwrap(),
        "7"
    );
    assert_eq!(*last_opts.read().await, Some((58, 480, Some(7))));

    // 3. Waiting frame -> 404 with x-vdisplay-state: waiting_frame
    *mode.write().await = MockVDisplayMode::WaitingFrame;
    let r_wait = app
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/vdisplay/screenshot")
                .header(header::AUTHORIZATION, "Bearer tok_vd_prev_123")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(r_wait.status(), StatusCode::NOT_FOUND);
    assert_eq!(
        r_wait.headers().get("x-vdisplay-state").unwrap(),
        "waiting_frame"
    );
    assert_eq!(
        r_wait.headers().get("x-vdisplay-size").unwrap(),
        "1080x2400"
    );

    // 4. Inactive -> 404 with x-vdisplay-state: inactive
    *mode.write().await = MockVDisplayMode::Inactive;
    let r_inact = app
        .oneshot(
            Request::builder()
                .uri("/api/vdisplay/screenshot")
                .header(header::AUTHORIZATION, "Bearer tok_vd_prev_123")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(r_inact.status(), StatusCode::NOT_FOUND);
    assert_eq!(
        r_inact.headers().get("x-vdisplay-state").unwrap(),
        "inactive"
    );

    let _ = std::fs::remove_dir_all(&tmp);
}

#[tokio::test]
async fn analytics_api_auth_aggregation_pricing_and_delete() {
    let tmp = std::env::temp_dir().join(format!("mh_web_analytics_{}", uuid::Uuid::new_v4()));
    let store = TrajectoryStore::new(&tmp);
    let now = chrono::Utc::now();
    let sid = "analytics_demo_1";
    store
        .init_session(&mh_core::SessionMeta {
            session_id: sid.into(),
            task: "打开设置并查看版本".into(),
            model: "deepseek-flash".into(),
            status: mh_core::SessionStatus::Completed,
            summary: "ok".into(),
            created_at: now,
            updated_at: now,
            turns: 1,
            total_steps: 2,
            total_prompt_tokens: 0,
            total_cache_hit_tokens: 0,
            total_completion_tokens: 0,
            profile: HarnessProfile::Full,
            parent_session_id: None,
            forked_from_step: None,
            role_call_counts: std::collections::BTreeMap::new(),
            model_call_counts: std::collections::BTreeMap::new(),
        })
        .await
        .unwrap();

    let ev1 = mh_core::TimestampedEvent {
        ts: now,
        session_id: sid.into(),
        event: mh_core::HarnessEvent::ModelResponded {
            step: 1,
            content: None,
            reasoning: None,
            tool_calls: vec![],
            usage: mh_model::TokenUsage {
                prompt_tokens: 1_000_000,
                completion_tokens: 0,
                total_tokens: 1_000_000,
                prompt_cache_hit_tokens: 500_000,
                prompt_cache_miss_tokens: 500_000,
            },
            latency_ms: 800,
            model: Some("deepseek-flash".into()),
            model_role: Some(mh_core::ModelRole::Executor),
            route_reason: None,
        },
    };
    let ev2 = mh_core::TimestampedEvent {
        ts: now,
        session_id: sid.into(),
        event: mh_core::HarnessEvent::StepObserved {
            step: 1,
            foreground_package: "com.android.settings".into(),
            foreground_activity: ".Settings".into(),
            node_count: 12,
            state_hash: "abc".into(),
            capture_ms: 150,
            ui_text: "settings".into(),
            screenshot_file: None,
        },
    };
    let ev3 = mh_core::TimestampedEvent {
        ts: now,
        session_id: sid.into(),
        event: mh_core::HarnessEvent::ActionExecuted {
            step: 1,
            action: GuiAction::Wait { seconds: 1.0 },
            ok: true,
            output: "ok".into(),
            duration_ms: 100,
        },
    };
    store.append_event(&ev1).await.unwrap();
    store.append_event(&ev2).await.unwrap();
    store.append_event(&ev3).await.unwrap();

    let state = WebState::new(
        AppConfig::default(),
        tmp.join("minharness.toml"),
        "tok_analytics_123".into(),
        Arc::new(DummyDevice),
        store,
        SkillStore::new(tmp.join("skills")),
    );
    let app = router(state);

    // 1. Unauthorized without token
    let unauth = app
        .clone()
        .oneshot(
            Request::get("/api/analytics/summary")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(unauth.status(), StatusCode::UNAUTHORIZED);

    // 2. Summary with builtin rate: miss=0.5M*0.28 + hit=0.5M*0.028 = 0.14 + 0.014 = 0.154
    let resp = app
        .clone()
        .oneshot(
            Request::get("/api/analytics/summary?range=7d&tz_offset_mins=0")
                .header(header::AUTHORIZATION, "Bearer tok_analytics_123")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let body: serde_json::Value = serde_json::from_slice(
        &axum::body::to_bytes(resp.into_body(), 1 << 20)
            .await
            .unwrap(),
    )
    .unwrap();
    assert_eq!(body["ok"], true);
    let cost = body["report"]["overview"]["estimated_cost_usd"]
        .as_f64()
        .unwrap();
    assert!((cost - 0.154).abs() < 1e-6, "unexpected cost {}", cost);
    assert_eq!(body["report"]["by_role"][0]["role"], "executor");
    assert_eq!(body["report"]["by_model"][0]["rate_source"], "builtin");
    assert_eq!(body["report"]["overview"]["actions_ok"], 1);

    // 3. Reject negative rate with 400
    let bad = app
        .clone()
        .oneshot(
            Request::post("/api/analytics/pricing")
                .header(header::AUTHORIZATION, "Bearer tok_analytics_123")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    r#"{"upsert_rate":{"pattern":"deepseek-flash","input_per_1m":-1.0,"cache_hit_per_1m":0.0,"output_per_1m":0.0}}"#,
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(bad.status(), StatusCode::BAD_REQUEST);

    // 4. Upsert custom rate + currency/budget immediately affects summary
    let upd = app
        .clone()
        .oneshot(
            Request::post("/api/analytics/pricing")
                .header(header::AUTHORIZATION, "Bearer tok_analytics_123")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    r#"{"currency":"CNY","usd_to_cny":7.2,"monthly_budget_usd":10.0,"upsert_rate":{"pattern":"deepseek-flash","input_per_1m":1.0,"cache_hit_per_1m":0.2,"output_per_1m":2.0}}"#,
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(upd.status(), StatusCode::OK);

    let resp2 = app
        .clone()
        .oneshot(
            Request::get("/api/analytics/summary?range=7d&tz_offset_mins=0")
                .header(header::AUTHORIZATION, "Bearer tok_analytics_123")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    let body2: serde_json::Value = serde_json::from_slice(
        &axum::body::to_bytes(resp2.into_body(), 1 << 20)
            .await
            .unwrap(),
    )
    .unwrap();
    // Custom rate: 0.5M*1.0 + 0.5M*0.2 = 0.6
    let cost2 = body2["report"]["overview"]["estimated_cost_usd"]
        .as_f64()
        .unwrap();
    assert!((cost2 - 0.6).abs() < 1e-6, "unexpected cost2 {}", cost2);
    assert_eq!(body2["report"]["by_model"][0]["rate_source"], "custom");
    assert_eq!(body2["pricing"]["currency"], "CNY");

    // 5. Delete custom rate restores builtin rate
    let del = app
        .clone()
        .oneshot(
            Request::delete("/api/analytics/pricing/rates/deepseek-flash")
                .header(header::AUTHORIZATION, "Bearer tok_analytics_123")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(del.status(), StatusCode::OK);

    let resp3 = app
        .oneshot(
            Request::get("/api/analytics/summary?range=7d&tz_offset_mins=0")
                .header(header::AUTHORIZATION, "Bearer tok_analytics_123")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    let body3: serde_json::Value = serde_json::from_slice(
        &axum::body::to_bytes(resp3.into_body(), 1 << 20)
            .await
            .unwrap(),
    )
    .unwrap();
    let cost3 = body3["report"]["overview"]["estimated_cost_usd"]
        .as_f64()
        .unwrap();
    assert!((cost3 - 0.154).abs() < 1e-6, "unexpected cost3 {}", cost3);
    assert_eq!(body3["report"]["by_model"][0]["rate_source"], "builtin");

    let _ = std::fs::remove_dir_all(&tmp);
}

#[tokio::test]
async fn skill_macro_api_crystallize_gate_toggle_audit_and_delete() {
    let tmp = std::env::temp_dir().join(format!("mh_web_macro_{}", uuid::Uuid::new_v4()));
    let store = TrajectoryStore::new(&tmp);
    let skills = SkillStore::new(tmp.join("skills"));
    skills
        .save_skill(mh_core::SaveSkillInput {
            id: Some("open-wifi".into()),
            name: "打开设置".into(),
            description: "desc".into(),
            instructions: "launch settings".into(),
            triggers: vec!["打开设置".into()],
            tags: vec!["test".into()],
            enabled: Some(true),
            change_note: None,
            source_session_id: Some("sess_m1".into()),
            bonus_xp: 0,
        })
        .await
        .unwrap();

    store
        .append_event(&mh_core::TimestampedEvent {
            ts: chrono::Utc::now(),
            session_id: "sess_m1".into(),
            event: mh_core::HarnessEvent::ActionExecuted {
                step: 1,
                action: GuiAction::LaunchApp {
                    query: "设置".into(),
                },
                ok: true,
                output: "ok".into(),
                duration_ms: 50,
            },
        })
        .await
        .unwrap();

    let state = WebState::new(
        AppConfig::default(),
        tmp.join("minharness.toml"),
        "tok_macro_123".into(),
        Arc::new(DummyDevice),
        store,
        skills,
    );
    let app = router(state);

    // 1. Lv.1 skill rejects crystallize without allow_early
    let r_gate = app
        .clone()
        .oneshot(
            Request::post("/api/skills/open-wifi/macro/crystallize")
                .header(header::AUTHORIZATION, "Bearer tok_macro_123")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(r#"{}"#))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(r_gate.status(), StatusCode::BAD_REQUEST);

    // 2. Succeeds with allow_early: true
    let r_ok = app
        .clone()
        .oneshot(
            Request::post("/api/skills/open-wifi/macro/crystallize")
                .header(header::AUTHORIZATION, "Bearer tok_macro_123")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(r#"{"allow_early":true}"#))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(r_ok.status(), StatusCode::OK);
    let ok_json: serde_json::Value = serde_json::from_slice(
        &axum::body::to_bytes(r_ok.into_body(), 1 << 20)
            .await
            .unwrap(),
    )
    .unwrap();
    assert_eq!(ok_json["macro"]["steps"].as_array().unwrap().len(), 1);
    assert_eq!(ok_json["macro"]["auto_complete"], true);

    // 3. Toggle disabled and read back
    let r_tog = app
        .clone()
        .oneshot(
            Request::post("/api/skills/open-wifi/macro/toggle")
                .header(header::AUTHORIZATION, "Bearer tok_macro_123")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(r#"{"enabled":false}"#))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(r_tog.status(), StatusCode::OK);
    let r_get = app
        .clone()
        .oneshot(
            Request::get("/api/skills/open-wifi/macro")
                .header(header::AUTHORIZATION, "Bearer tok_macro_123")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    let get_json: serde_json::Value = serde_json::from_slice(
        &axum::body::to_bytes(r_get.into_body(), 1 << 20)
            .await
            .unwrap(),
    )
    .unwrap();
    assert_eq!(get_json["macro"]["enabled"], false);

    // 4. Reject secret inside POST /api/skills/:id/macro
    let r_bad = app
        .clone()
        .oneshot(
            Request::post("/api/skills/open-wifi/macro")
                .header(header::AUTHORIZATION, "Bearer tok_macro_123")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    r#"{"steps":[{"label":"bad","action":{"op":"type_text","text":"sk-1234567890abcdef12345678"}}]}"#,
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(r_bad.status(), StatusCode::BAD_REQUEST);

    // 5. Delete macro cleanly
    let r_del = app
        .oneshot(
            Request::delete("/api/skills/open-wifi/macro")
                .header(header::AUTHORIZATION, "Bearer tok_macro_123")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(r_del.status(), StatusCode::OK);
    let _ = std::fs::remove_dir_all(&tmp);
}

#[tokio::test]
async fn v055_m1_local_fallback_config_validation_master_gate_and_persistence() {
    let tmp = std::env::temp_dir().join(format!("mh_v055_m1_cfg_{}", uuid::Uuid::new_v4()));
    let mut cfg = AppConfig::default();
    cfg.agent.data_dir = tmp.to_string_lossy().into_owned();
    let cfg_path = tmp.join("minharness.toml");
    let store = TrajectoryStore::new(&tmp);
    let skills = SkillStore::new(tmp.join("skills"));
    let state = WebState::new(
        cfg,
        cfg_path.clone(),
        "tok_v055_master".into(),
        Arc::new(DummyDevice),
        store,
        skills,
    );
    let app = router(state.clone());

    // 1. Reject non-loopback local_fallback_url atomically (400 Bad Request, state untouched)
    let r_bad = app
        .clone()
        .oneshot(
            Request::post("/api/config")
                .header(header::AUTHORIZATION, "Bearer tok_v055_master")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    r#"{"offline_only":true,"local_fallback_url":"http://192.168.1.99:8080/v1"}"#,
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(r_bad.status(), StatusCode::BAD_REQUEST);
    assert!(!state.cfg.read().await.local_fallback.offline_only);

    // 2. Save valid loopback local_fallback config (with api_key masked on GET)
    state
        .cloud_health_tracker
        .record_failure(2, "simulated outage");
    state
        .cloud_health_tracker
        .record_failure(2, "simulated outage #2");
    assert_eq!(state.cloud_health_tracker.consecutive_failures(), 2);

    let r_ok = app
        .clone()
        .oneshot(
            Request::post("/api/config")
                .header(header::AUTHORIZATION, "Bearer tok_v055_master")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    r#"{"local_fallback_enabled":true,"local_fallback_url":"http://127.0.0.1:8088/v1","local_fallback_model":"qwen2.5-3b-instruct","local_fallback_api_key":"local-secret-123","local_fallback_timeout_secs":90,"local_probe_timeout_ms":300,"local_health_cache_ttl_secs":20,"local_failure_threshold":3,"offline_only":false,"privacy_force_local":true}"#,
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(r_ok.status(), StatusCode::OK);
    // Updating local_fallback config resets stale cloud circuit state
    assert_eq!(state.cloud_health_tracker.consecutive_failures(), 0);

    let r_get = app
        .clone()
        .oneshot(
            Request::get("/api/config")
                .header(header::AUTHORIZATION, "Bearer tok_v055_master")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(r_get.status(), StatusCode::OK);
    let body_bytes = axum::body::to_bytes(r_get.into_body(), 1 << 20)
        .await
        .unwrap();
    let body_text = String::from_utf8_lossy(&body_bytes);
    assert!(
        !body_text.contains("local-secret-123"),
        "raw local_fallback_api_key must not be exposed"
    );
    let j: serde_json::Value = serde_json::from_slice(&body_bytes).unwrap();
    assert_eq!(j["config"]["local_fallback_enabled"], true);
    assert_eq!(
        j["config"]["local_fallback_url"],
        "http://127.0.0.1:8088/v1"
    );
    assert_eq!(j["config"]["local_fallback_model"], "qwen2.5-3b-instruct");
    assert_eq!(j["config"]["has_local_fallback_api_key"], true);
    assert_eq!(j["config"]["local_fallback_timeout_secs"], 90);
    assert_eq!(j["config"]["local_probe_timeout_ms"], 300);
    assert_eq!(j["config"]["local_health_cache_ttl_secs"], 20);
    assert_eq!(j["config"]["local_failure_threshold"], 3);
    assert_eq!(j["config"]["offline_only"], false);
    assert_eq!(j["config"]["privacy_force_local"], true);

    let reloaded = AppConfig::load(Some(&cfg_path)).unwrap();
    assert!(reloaded.local_fallback.enabled);
    assert!(reloaded.local_fallback.privacy_force_local);
    assert_eq!(reloaded.local_fallback.failure_threshold, 3);
    assert_eq!(
        reloaded.to_agent_config().local_fallback.model,
        "qwen2.5-3b-instruct"
    );

    // 3. Paired (non-master) session cannot weaken privacy_force_local or redirect local_fallback_url
    let pair_code = state
        .pairing
        .create_code(120, 3600, Some("test-tablet"))
        .unwrap()
        .code;
    let r_pair = app
        .clone()
        .oneshot(
            Request::post("/api/pair/redeem")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    serde_json::json!({ "code": pair_code, "label": "test-tablet" }).to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(r_pair.status(), StatusCode::OK);
    let cookie_hdr = r_pair
        .headers()
        .get(header::SET_COOKIE)
        .unwrap()
        .to_str()
        .unwrap()
        .split(';')
        .next()
        .unwrap()
        .to_string();

    let r_forbid = app
        .clone()
        .oneshot(
            Request::post("/api/config")
                .header(header::COOKIE, &cookie_hdr)
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(r#"{"privacy_force_local":false}"#))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(r_forbid.status(), StatusCode::FORBIDDEN);
    assert!(state.cfg.read().await.local_fallback.privacy_force_local);

    // 4. Changing local_fallback_url to another origin without supplying/clearing api_key -> 400
    let r_rekey = app
        .clone()
        .oneshot(
            Request::post("/api/config")
                .header(header::AUTHORIZATION, "Bearer tok_v055_master")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    r#"{"local_fallback_url":"http://127.0.0.1:9999/v1"}"#,
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(r_rekey.status(), StatusCode::BAD_REQUEST);
    assert_eq!(
        state.cfg.read().await.local_fallback.endpoint_url,
        "http://127.0.0.1:8088/v1"
    );

    // 5. Paired session cannot switch active provider or reset built-in model lists
    let r_sw = app
        .clone()
        .oneshot(
            Request::post("/api/providers/active")
                .header(header::COOKIE, &cookie_hdr)
                .header(header::ORIGIN, "http://127.0.0.1:18080")
                .header(header::HOST, "127.0.0.1:18080")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(r#"{"provider_id":"openai","model":"gpt-4o"}"#))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(r_sw.status(), StatusCode::FORBIDDEN);

    let r_rst = app
        .oneshot(
            Request::post("/api/providers/openai/reset-models")
                .header(header::COOKIE, &cookie_hdr)
                .header(header::ORIGIN, "http://127.0.0.1:18080")
                .header(header::HOST, "127.0.0.1:18080")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(r_rst.status(), StatusCode::FORBIDDEN);

    let _ = std::fs::remove_dir_all(&tmp);
}
