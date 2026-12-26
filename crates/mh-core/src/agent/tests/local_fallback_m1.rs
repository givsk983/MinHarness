use super::*;
use crate::analytics::{compute_analytics_report, AnalyticsWindow, PricingConfig};
use mh_android::{Bounds, DeviceBackend, DeviceInfo, GuiAction, ScreenSize, UiNode, UiSnapshot};
use mh_model::{
    ChatMessage, FunctionCall, ModelProvider, ModelResponse, TokenUsage, ToolCall, ToolDefinition,
};
use mh_policy::{PolicyConfig, PolicyEngine};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use tokio::sync::{broadcast, Mutex};
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

struct SimpleDevice;

#[async_trait::async_trait]
impl DeviceBackend for SimpleDevice {
    async fn device_info(&self) -> Result<DeviceInfo> {
        Ok(DeviceInfo {
            model: "LocalFallback Test".into(),
            android_version: "15".into(),
            sdk_int: 35,
            abi: "arm64-v8a".into(),
            screen: ScreenSize {
                width: 1080,
                height: 2400,
            },
            is_root_available: false,
            transport: "mock".into(),
            dex_bridge_active: false,
            active_display_id: 0,
        })
    }

    async fn list_packages(&self) -> Result<Vec<String>> {
        Ok(vec!["com.android.settings".into()])
    }

    async fn observe(&self, _include_screenshot: bool) -> Result<UiSnapshot> {
        Ok(UiSnapshot {
            foreground_package: "com.android.settings".into(),
            foreground_activity: ".Settings".into(),
            screen: ScreenSize {
                width: 1080,
                height: 2400,
            },
            display_id: 0,
            rotation: 0,
            screen_on: true,
            screen_locked: false,
            keyboard_visible: false,
            nodes: vec![UiNode {
                id: 1,
                class_short: "TextView".into(),
                text: "Wi-Fi".into(),
                content_desc: String::new(),
                resource_id: "wifi".into(),
                bounds: Bounds {
                    left: 0,
                    top: 0,
                    right: 400,
                    bottom: 120,
                },
                norm_bounds: [0, 0, 370, 50],
                clickable: true,
                long_clickable: false,
                scrollable: false,
                checkable: false,
                checked: false,
                editable: false,
                focused: false,
                password: false,
                enabled: true,
            }],
            state_hash: "lf_hash_1".into(),
            capture_ms: 5,
            screenshot_png: None,
            screenshot_mime: None,
            som_annotated: false,
            som_marks: Vec::new(),
        })
    }

    async fn execute_action(&self, _action: &GuiAction, _snap: &UiSnapshot) -> Result<String> {
        Ok("ok".into())
    }

    async fn run_shell(&self, _cmd: &str, _as_root: bool) -> Result<String> {
        Ok(String::new())
    }
}

struct ScriptedCloudModel {
    name: &'static str,
    calls: Arc<AtomicUsize>,
    fail_from_call: usize,
    fail_err: &'static str,
    captured_sys: Arc<Mutex<Vec<String>>>,
}

#[async_trait::async_trait]
impl ModelProvider for ScriptedCloudModel {
    fn model_name(&self) -> &str {
        self.name
    }

    fn is_local_endpoint(&self) -> bool {
        false
    }

    async fn chat(
        &self,
        messages: &[ChatMessage],
        _tools: &[ToolDefinition],
    ) -> Result<ModelResponse> {
        let idx = self.calls.fetch_add(1, Ordering::SeqCst);
        let sys = messages[0]
            .content
            .as_ref()
            .and_then(|c| c.as_text())
            .unwrap_or("")
            .to_string();
        self.captured_sys.lock().await.push(sys);
        if idx >= self.fail_from_call {
            return Err(anyhow::anyhow!("{}", self.fail_err));
        }
        Ok(ModelResponse {
            content: None,
            reasoning_content: Some("cloud secret reasoning".into()),
            tool_calls: vec![ToolCall {
                id: format!("c_{}", idx),
                kind: "function".into(),
                function: FunctionCall {
                    name: "wait".into(),
                    arguments: r#"{"seconds":0.01}"#.into(),
                },
            }],
            usage: TokenUsage {
                prompt_tokens: 1_000,
                completion_tokens: 100,
                total_tokens: 1_100,
                prompt_cache_hit_tokens: 0,
                prompt_cache_miss_tokens: 1_000,
            },
        })
    }
}

struct RecordedLocalCall {
    sys_prompt: String,
    saw_foreign_reasoning: bool,
}

struct MockLocalModel {
    name: &'static str,
    is_local: bool,
    calls: Arc<AtomicUsize>,
    log: Arc<Mutex<Vec<RecordedLocalCall>>>,
    finish_on_call: usize,
}

#[async_trait::async_trait]
impl ModelProvider for MockLocalModel {
    fn model_name(&self) -> &str {
        self.name
    }

    fn is_local_endpoint(&self) -> bool {
        self.is_local
    }

    async fn chat(
        &self,
        messages: &[ChatMessage],
        _tools: &[ToolDefinition],
    ) -> Result<ModelResponse> {
        let idx = self.calls.fetch_add(1, Ordering::SeqCst);
        let sys_prompt = messages[0]
            .content
            .as_ref()
            .and_then(|c| c.as_text())
            .unwrap_or("")
            .to_string();
        let saw_foreign_reasoning = messages
            .iter()
            .skip(1)
            .any(|m| m.reasoning_content.is_some());
        self.log.lock().await.push(RecordedLocalCall {
            sys_prompt,
            saw_foreign_reasoning,
        });
        let tc = if idx >= self.finish_on_call {
            ToolCall {
                id: format!("loc_done_{}", idx),
                kind: "function".into(),
                function: FunctionCall {
                    name: "done".into(),
                    arguments: r#"{"summary":"completed locally"}"#.into(),
                },
            }
        } else {
            ToolCall {
                id: format!("loc_wait_{}", idx),
                kind: "function".into(),
                function: FunctionCall {
                    name: "wait".into(),
                    arguments: r#"{"seconds":0.01}"#.into(),
                },
            }
        };
        Ok(ModelResponse {
            content: Some("local step".into()),
            reasoning_content: None,
            tool_calls: vec![tc],
            usage: TokenUsage {
                prompt_tokens: 500,
                completion_tokens: 50,
                total_tokens: 550,
                prompt_cache_hit_tokens: 0,
                prompt_cache_miss_tokens: 500,
            },
        })
    }
}

#[tokio::test]
async fn cloud_outage_falls_back_latches_preserves_prefix_and_costs_zero() {
    let tmp = std::env::temp_dir().join(format!("mh_lf_fb_{}", Uuid::new_v4()));
    let store = TrajectoryStore::new(&tmp);
    let (tx, mut rx) = broadcast::channel(64);
    let cloud_calls = Arc::new(AtomicUsize::new(0));
    let cloud_sys = Arc::new(Mutex::new(Vec::new()));
    let local_calls = Arc::new(AtomicUsize::new(0));
    let local_log = Arc::new(Mutex::new(Vec::new()));

    let cloud = Arc::new(ScriptedCloudModel {
        name: "deepseek-flash",
        calls: cloud_calls.clone(),
        fail_from_call: 1, // step 1 ok with reasoning, step 2 fails with outage
        fail_err: "error sending request: connection refused",
        captured_sys: cloud_sys.clone(),
    });
    let local = Arc::new(MockLocalModel {
        name: "my-local-gguf-q4",
        is_local: true,
        calls: local_calls.clone(),
        log: local_log.clone(),
        finish_on_call: 1, // step 2 waits locally, step 3 finishes locally (tests latching)
    });

    let runner = AgentRunner::new(
        AgentConfig {
            profile: HarnessProfile::Assistant,
            observe_mode: ObserveMode::Lazy,
            enable_streaming: false,
            local_fallback: LocalFallbackConfig {
                enabled: true,
                endpoint_url: "http://127.0.0.1:8080/v1".into(),
                model: "my-local-gguf-q4".into(),
                failure_threshold: 1,
                ..Default::default()
            },
            ..Default::default()
        },
        Arc::new(SimpleDevice),
        cloud,
        Arc::new(PolicyEngine::new(PolicyConfig::default())),
        store.clone(),
        Arc::new(ApprovalBroker::new()),
        tx,
    )
    .with_local_fallback_provider(local);

    let res = runner
        .run("test fallback and latching", CancellationToken::new())
        .await
        .unwrap();
    assert_eq!(res.status, SessionStatus::Completed);
    assert_eq!(res.summary, "completed locally");
    // Step 1 hit cloud (ok), step 2 hit cloud (fail) -> fell back to local, step 3 stayed latched on local!
    assert_eq!(cloud_calls.load(Ordering::SeqCst), 2);
    assert_eq!(local_calls.load(Ordering::SeqCst), 2);

    let c_sys = cloud_sys.lock().await;
    let l_log = local_log.lock().await;
    assert_eq!(
        c_sys[0], l_log[0].sys_prompt,
        "messages[0] must be byte-for-byte immutable"
    );
    assert_eq!(
        c_sys[0], l_log[1].sys_prompt,
        "messages[0] must stay immutable on latched steps"
    );
    assert!(
        !l_log[0].saw_foreign_reasoning,
        "cloud reasoning_content must be stripped on fallback"
    );

    let mut roles = Vec::new();
    let mut saw_retry_notice = false;
    while let Ok(ev) = rx.try_recv() {
        match ev.event {
            HarnessEvent::ModelResponded { model_role, .. } => {
                if let Some(r) = model_role {
                    roles.push(r);
                }
            }
            HarnessEvent::RetryNotice { reason, .. } => {
                if reason.contains("本地兜底") {
                    saw_retry_notice = true;
                }
            }
            _ => {}
        }
    }
    assert_eq!(
        roles,
        vec![
            ModelRole::Primary,
            ModelRole::LocalFallback,
            ModelRole::LocalFallback
        ]
    );
    assert!(saw_retry_notice);

    let pricing = PricingConfig::default();
    let rep = compute_analytics_report(
        &store,
        &pricing,
        AnalyticsWindow::Today,
        Some(0),
        &[],
        Utc::now(),
    )
    .await
    .unwrap();
    let local_model_row = rep
        .by_model
        .iter()
        .find(|m| m.model == "my-local-gguf-q4")
        .expect("local fallback model must appear in analytics");
    assert_eq!(local_model_row.rate_source, "local_free");
    assert_eq!(local_model_row.estimated_cost_usd, 0.0);
    let local_role_row = rep
        .by_role
        .iter()
        .find(|r| r.role == "local_fallback")
        .expect("local_fallback role must appear in analytics");
    assert_eq!(local_role_row.model_calls, 2);
    assert_eq!(local_role_row.estimated_cost_usd, 0.0);

    let _ = std::fs::remove_dir_all(tmp);
}

#[tokio::test]
async fn failure_threshold_counts_across_runs_and_trips_circuit_breaker() {
    let tmp = std::env::temp_dir().join(format!("mh_lf_thresh_{}", Uuid::new_v4()));
    let store = TrajectoryStore::new(&tmp);
    let (tx, _rx) = broadcast::channel(64);
    let cloud_calls = Arc::new(AtomicUsize::new(0));
    let local_calls = Arc::new(AtomicUsize::new(0));
    let tracker = CloudHealthTracker::new();

    let runner = AgentRunner::new(
        AgentConfig {
            profile: HarnessProfile::Assistant,
            observe_mode: ObserveMode::Lazy,
            enable_streaming: false,
            local_fallback: LocalFallbackConfig {
                enabled: true,
                endpoint_url: "http://127.0.0.1:8080/v1".into(),
                model: "qwen2.5-3b".into(),
                failure_threshold: 2,
                ..Default::default()
            },
            ..Default::default()
        },
        Arc::new(SimpleDevice),
        Arc::new(ScriptedCloudModel {
            name: "deepseek-flash",
            calls: cloud_calls.clone(),
            fail_from_call: 0,
            fail_err: "model call failed after 3 attempts: HTTP 503",
            captured_sys: Arc::new(Mutex::new(Vec::new())),
        }),
        Arc::new(PolicyEngine::new(PolicyConfig::default())),
        store.clone(),
        Arc::new(ApprovalBroker::new()),
        tx,
    )
    .with_cloud_health_tracker(tracker.clone())
    .with_local_fallback_provider(Arc::new(MockLocalModel {
        name: "qwen2.5-3b",
        is_local: true,
        calls: local_calls.clone(),
        log: Arc::new(Mutex::new(Vec::new())),
        finish_on_call: 0,
    }));

    // Run 1: failure #1 < threshold (2) -> does NOT fall back yet
    let r1 = runner.run("run1", CancellationToken::new()).await.unwrap();
    assert_eq!(r1.status, SessionStatus::Failed);
    assert_eq!(cloud_calls.load(Ordering::SeqCst), 1);
    assert_eq!(local_calls.load(Ordering::SeqCst), 0);
    assert_eq!(tracker.consecutive_failures(), 1);

    // Run 2: failure #2 >= threshold (2) -> falls back to local and succeeds
    let r2 = runner.run("run2", CancellationToken::new()).await.unwrap();
    assert_eq!(r2.status, SessionStatus::Completed);
    assert_eq!(cloud_calls.load(Ordering::SeqCst), 2);
    assert_eq!(local_calls.load(Ordering::SeqCst), 1);
    assert_eq!(tracker.consecutive_failures(), 2);

    // Run 3: circuit is open -> routes straight to local without touching cloud
    let r3 = runner.run("run3", CancellationToken::new()).await.unwrap();
    assert_eq!(r3.status, SessionStatus::Completed);
    assert_eq!(cloud_calls.load(Ordering::SeqCst), 2);
    assert_eq!(local_calls.load(Ordering::SeqCst), 2);

    let _ = std::fs::remove_dir_all(tmp);
}

#[tokio::test]
async fn offline_only_and_privacy_force_local_fail_closed() {
    let tmp = std::env::temp_dir().join(format!("mh_lf_block_{}", Uuid::new_v4()));
    let store = TrajectoryStore::new(&tmp);
    let (tx, _rx) = broadcast::channel(64);

    // 1. offline_only=true with local_fallback disabled -> 0 cloud calls (including planner/executor/vision)
    let cloud_calls = Arc::new(AtomicUsize::new(0));
    let runner_offline = AgentRunner::new(
        AgentConfig {
            profile: HarnessProfile::Assistant,
            observe_mode: ObserveMode::Lazy,
            planner_model: "deepseek:deepseek-v4-pro".into(),
            executor_model: "deepseek:deepseek-flash".into(),
            vision_model: "gemini:gemini-4-neon".into(),
            local_fallback: LocalFallbackConfig {
                enabled: false,
                offline_only: true,
                ..Default::default()
            },
            ..Default::default()
        },
        Arc::new(SimpleDevice),
        Arc::new(ScriptedCloudModel {
            name: "deepseek-flash",
            calls: cloud_calls.clone(),
            fail_from_call: 99,
            fail_err: "should not be called",
            captured_sys: Arc::new(Mutex::new(Vec::new())),
        }),
        Arc::new(PolicyEngine::new(PolicyConfig::default())),
        store.clone(),
        Arc::new(ApprovalBroker::new()),
        tx.clone(),
    )
    .with_model_factory(Arc::new({
        let cc = cloud_calls.clone();
        move |_| {
            Ok(Arc::new(ScriptedCloudModel {
                name: "cloud-routed",
                calls: cc.clone(),
                fail_from_call: 99,
                fail_err: "should not be called",
                captured_sys: Arc::new(Mutex::new(Vec::new())),
            }))
        }
    }));

    let r_off = runner_offline
        .run("must not touch cloud", CancellationToken::new())
        .await
        .unwrap();
    assert_eq!(r_off.status, SessionStatus::Failed);
    assert!(r_off.summary.contains("offline_only_local"));
    assert_eq!(cloud_calls.load(Ordering::SeqCst), 0);

    // 2. privacy_force_local=true with non-loopback injected provider -> still hard blocked!
    let bad_local_calls = Arc::new(AtomicUsize::new(0));
    let runner_bad_local = AgentRunner::new(
        AgentConfig {
            profile: HarnessProfile::Assistant,
            observe_mode: ObserveMode::Lazy,
            local_fallback: LocalFallbackConfig {
                enabled: true,
                privacy_force_local: true,
                ..Default::default()
            },
            ..Default::default()
        },
        Arc::new(SimpleDevice),
        Arc::new(ScriptedCloudModel {
            name: "deepseek-flash",
            calls: cloud_calls.clone(),
            fail_from_call: 99,
            fail_err: "should not be called",
            captured_sys: Arc::new(Mutex::new(Vec::new())),
        }),
        Arc::new(PolicyEngine::new(PolicyConfig::default())),
        store.clone(),
        Arc::new(ApprovalBroker::new()),
        tx.clone(),
    )
    .with_local_fallback_provider(Arc::new(MockLocalModel {
        name: "fake-remote",
        is_local: false,
        calls: bad_local_calls.clone(),
        log: Arc::new(Mutex::new(Vec::new())),
        finish_on_call: 0,
    }));

    let r_bad = runner_bad_local
        .run("must block non-loopback fallback", CancellationToken::new())
        .await
        .unwrap();
    assert_eq!(r_bad.status, SessionStatus::Failed);
    assert!(r_bad.summary.contains("privacy_force_local"));
    assert_eq!(cloud_calls.load(Ordering::SeqCst), 0);
    assert_eq!(bad_local_calls.load(Ordering::SeqCst), 0);

    // 3. privacy_force_local=true with healthy loopback local fallback -> succeeds with 0 cloud calls
    let good_local_calls = Arc::new(AtomicUsize::new(0));
    let runner_ok = AgentRunner::new(
        AgentConfig {
            profile: HarnessProfile::Assistant,
            observe_mode: ObserveMode::Lazy,
            local_fallback: LocalFallbackConfig {
                enabled: true,
                privacy_force_local: true,
                ..Default::default()
            },
            ..Default::default()
        },
        Arc::new(SimpleDevice),
        Arc::new(ScriptedCloudModel {
            name: "deepseek-flash",
            calls: cloud_calls.clone(),
            fail_from_call: 99,
            fail_err: "should not be called",
            captured_sys: Arc::new(Mutex::new(Vec::new())),
        }),
        Arc::new(PolicyEngine::new(PolicyConfig::default())),
        store.clone(),
        Arc::new(ApprovalBroker::new()),
        tx,
    )
    .with_local_fallback_provider(Arc::new(MockLocalModel {
        name: "local-privacy-model",
        is_local: true,
        calls: good_local_calls.clone(),
        log: Arc::new(Mutex::new(Vec::new())),
        finish_on_call: 0,
    }));

    let r_ok = runner_ok
        .run("private local task", CancellationToken::new())
        .await
        .unwrap();
    assert_eq!(r_ok.status, SessionStatus::Completed);
    assert_eq!(cloud_calls.load(Ordering::SeqCst), 0);
    assert_eq!(good_local_calls.load(Ordering::SeqCst), 1);

    let _ = std::fs::remove_dir_all(tmp);
}

#[tokio::test]
async fn privacy_force_local_guards_subagent_and_memory_consolidation() {
    let tmp = std::env::temp_dir().join(format!("mh_lf_tools_{}", Uuid::new_v4()));
    let store = TrajectoryStore::new(&tmp);
    let mem_store = crate::memory::MemoryStore::new(tmp.join("memory"));
    let (tx, mut rx_tools) = broadcast::channel(64);
    mem_store
        .upsert(crate::memory::SaveMemoryInput {
            category: crate::memory::MemoryCategory::Note,
            key: "k1".into(),
            content: "note one".into(),
            tags: vec![],
            importance: Some(1.0),
            pinned: Some(false),
            source_session_id: None,
        })
        .await
        .unwrap();
    mem_store
        .upsert(crate::memory::SaveMemoryInput {
            category: crate::memory::MemoryCategory::Note,
            key: "k2".into(),
            content: "note two".into(),
            tags: vec![],
            importance: Some(1.0),
            pinned: Some(false),
            source_session_id: None,
        })
        .await
        .unwrap();

    struct LocalToolDriver(AtomicUsize);

    #[async_trait::async_trait]
    impl ModelProvider for LocalToolDriver {
        fn model_name(&self) -> &str {
            "local-driver"
        }
        fn is_local_endpoint(&self) -> bool {
            true
        }
        async fn chat(
            &self,
            _messages: &[ChatMessage],
            _tools: &[ToolDefinition],
        ) -> Result<ModelResponse> {
            let step = self.0.fetch_add(1, Ordering::SeqCst);
            let tc = match step {
                0 => ToolCall {
                    id: "sub1".into(),
                    kind: "function".into(),
                    function: FunctionCall {
                        name: "delegate_subagent".into(),
                        arguments: r#"{"goal":"sub task","model":"deepseek:deepseek-flash","profile":"assistant"}"#.into(),
                    },
                },
                1 => ToolCall {
                    id: "mem1".into(),
                    kind: "function".into(),
                    function: FunctionCall {
                        name: "memory_consolidate".into(),
                        arguments: r#"{"mode":"llm","dry_run":true}"#.into(),
                    },
                },
                _ => ToolCall {
                    id: "done1".into(),
                    kind: "function".into(),
                    function: FunctionCall {
                        name: "done".into(),
                        arguments: r#"{"summary":"guarded"}"#.into(),
                    },
                },
            };
            Ok(ModelResponse {
                content: None,
                reasoning_content: None,
                tool_calls: vec![tc],
                usage: TokenUsage::default(),
            })
        }
    }

    let cloud_calls = Arc::new(AtomicUsize::new(0));
    let runner = AgentRunner::new(
        AgentConfig {
            profile: HarnessProfile::Full,
            observe_mode: ObserveMode::Lazy,
            enable_memory: true,
            local_fallback: LocalFallbackConfig {
                enabled: false,
                privacy_force_local: true,
                ..Default::default()
            },
            ..Default::default()
        },
        Arc::new(SimpleDevice),
        Arc::new(LocalToolDriver(AtomicUsize::new(0))),
        Arc::new(PolicyEngine::new(PolicyConfig::default())),
        store,
        Arc::new(ApprovalBroker::new()),
        tx,
    )
    .with_memory(mem_store)
    .with_model_factory(Arc::new({
        let cc = cloud_calls.clone();
        move |_| {
            Ok(Arc::new(ScriptedCloudModel {
                name: "deepseek-flash",
                calls: cc.clone(),
                fail_from_call: 99,
                fail_err: "should not be called",
                captured_sys: Arc::new(Mutex::new(Vec::new())),
            }))
        }
    }));

    let res = runner
        .run(
            "delegate to cloud while privacy_force_local",
            CancellationToken::new(),
        )
        .await
        .unwrap();
    assert_eq!(res.status, SessionStatus::Completed);
    assert_eq!(
        cloud_calls.load(Ordering::SeqCst),
        0,
        "subagent must not call cloud under privacy_force_local"
    );
    let mut blocked_outputs = Vec::new();
    while let Ok(ev) = rx_tools.try_recv() {
        if let HarnessEvent::ActionExecuted { ok, output, .. } = ev.event {
            if !ok {
                blocked_outputs.push(output);
            }
        }
    }
    assert!(
        blocked_outputs
            .iter()
            .any(|o| o.contains("Subagent delegation blocked")),
        "expected subagent block message, got {:?}",
        blocked_outputs
    );
    // Parent driver itself is strictly loopback-local, so memory_consolidate runs on it
    // instead of any cloud endpoint (0 cloud calls total).
    assert!(
        blocked_outputs
            .iter()
            .any(|o| o.contains("LLM consolidation failed")),
        "expected memory consolidation to attempt local driver only, got {:?}",
        blocked_outputs
    );
    let _ = std::fs::remove_dir_all(tmp);
}

#[tokio::test]
async fn end_to_end_real_loopback_http_fallback_probe_cache_and_zero_cost() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let models_hits = Arc::new(AtomicUsize::new(0));
    let chat_hits = Arc::new(AtomicUsize::new(0));
    let seen_sys = Arc::new(Mutex::new(String::new()));
    let mh_c = models_hits.clone();
    let ch_c = chat_hits.clone();
    let sys_c = seen_sys.clone();

    let server = tokio::spawn(async move {
        loop {
            let Ok((mut sock, _)) = listener.accept().await else {
                break;
            };
            let mut buf = vec![0u8; 65536];
            let n = sock.read(&mut buf).await.unwrap_or(0);
            if n == 0 {
                continue;
            }
            let req = String::from_utf8_lossy(&buf[..n]).to_string();
            let first_line = req.lines().next().unwrap_or("");
            let (status, body) = if first_line.starts_with("GET /v1/models") {
                mh_c.fetch_add(1, Ordering::SeqCst);
                (
                    "200 OK",
                    r#"{"data":[{"id":"qwen2.5-3b-instruct"}]}"#.to_string(),
                )
            } else if first_line.starts_with("POST /v1/chat/completions") {
                ch_c.fetch_add(1, Ordering::SeqCst);
                if let Some((_, raw_body)) = req.split_once("\r\n\r\n") {
                    if let Ok(v) = serde_json::from_str::<serde_json::Value>(raw_body) {
                        if let Some(s) = v["messages"][0]["content"].as_str() {
                            *sys_c.lock().await = s.to_string();
                        }
                    }
                }
                (
                    "200 OK",
                    serde_json::json!({
                        "id": "chatcmpl_local_1",
                        "object": "chat.completion",
                        "model": "qwen2.5-3b-instruct",
                        "choices": [{
                            "index": 0,
                            "finish_reason": "tool_calls",
                            "message": {
                                "role": "assistant",
                                "content": "ok via local http",
                                "tool_calls": [{
                                    "id": "call_local_done",
                                    "type": "function",
                                    "function": {
                                        "name": "done",
                                        "arguments": "{\"summary\":\"loopback ok\"}"
                                    }
                                }]
                            }
                        }],
                        "usage": {
                            "prompt_tokens": 321,
                            "completion_tokens": 42,
                            "total_tokens": 363
                        }
                    })
                    .to_string(),
                )
            } else {
                ("404 Not Found", "{}".to_string())
            };
            let resp = format!(
                "HTTP/1.1 {}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                status,
                body.len(),
                body
            );
            let _ = sock.write_all(resp.as_bytes()).await;
        }
    });

    let tmp = std::env::temp_dir().join(format!("mh_lf_e2e_{}", Uuid::new_v4()));
    let store = TrajectoryStore::new(&tmp);
    let (tx, _rx) = broadcast::channel(64);
    let cache = LocalHealthCache::new();
    let tracker = CloudHealthTracker::new();
    let cloud_calls = Arc::new(AtomicUsize::new(0));
    let runner = AgentRunner::new(
        AgentConfig {
            profile: HarnessProfile::Assistant,
            observe_mode: ObserveMode::Lazy,
            enable_streaming: false,
            local_fallback: LocalFallbackConfig {
                enabled: true,
                endpoint_url: format!("http://{}/v1", addr),
                model: "qwen2.5-3b-instruct".into(),
                probe_timeout_ms: 500,
                health_cache_ttl_secs: 30,
                failure_threshold: 1,
                ..Default::default()
            },
            ..Default::default()
        },
        Arc::new(SimpleDevice),
        Arc::new(ScriptedCloudModel {
            name: "deepseek-flash",
            calls: cloud_calls.clone(),
            fail_from_call: 0,
            fail_err: "error sending request: network is unreachable",
            captured_sys: Arc::new(Mutex::new(Vec::new())),
        }),
        Arc::new(PolicyEngine::new(PolicyConfig::default())),
        store.clone(),
        Arc::new(ApprovalBroker::new()),
        tx,
    )
    .with_local_health_cache(cache.clone())
    .with_cloud_health_tracker(tracker);

    let r1 = runner
        .run("first offline task", CancellationToken::new())
        .await
        .unwrap();
    assert_eq!(r1.status, SessionStatus::Completed);
    assert_eq!(r1.summary, "loopback ok");
    assert_eq!(cloud_calls.load(Ordering::SeqCst), 1);
    assert_eq!(models_hits.load(Ordering::SeqCst), 1);
    assert_eq!(chat_hits.load(Ordering::SeqCst), 1);
    assert!(!seen_sys.lock().await.is_empty());

    // Second run uses cached probe AND open cloud circuit (0 extra /v1/models or cloud calls!)
    let r2 = runner
        .run("second offline task", CancellationToken::new())
        .await
        .unwrap();
    assert_eq!(r2.status, SessionStatus::Completed);
    assert_eq!(cloud_calls.load(Ordering::SeqCst), 1);
    assert_eq!(models_hits.load(Ordering::SeqCst), 1);
    assert_eq!(chat_hits.load(Ordering::SeqCst), 2);

    let rep = compute_analytics_report(
        &store,
        &PricingConfig::default(),
        AnalyticsWindow::Today,
        Some(0),
        &[],
        Utc::now(),
    )
    .await
    .unwrap();
    assert_eq!(rep.overview.estimated_cost_usd, 0.0);
    assert_eq!(rep.overview.unpriced_model_calls, 0);
    assert_eq!(rep.by_model[0].rate_source, "local_free");
    assert_eq!(rep.by_role[0].role, "local_fallback");

    server.abort();
    let _ = std::fs::remove_dir_all(tmp);
}

#[tokio::test]
async fn offline_only_blocks_web_fetch_and_web_search_even_with_local_model() {
    let tmp = std::env::temp_dir().join(format!("mh_lf_offline_web_{}", Uuid::new_v4()));
    let store = TrajectoryStore::new(&tmp);
    let (tx, mut rx) = broadcast::channel(64);

    struct OfflineWebDriver(AtomicUsize);

    #[async_trait::async_trait]
    impl ModelProvider for OfflineWebDriver {
        fn model_name(&self) -> &str {
            "local-web-driver"
        }
        fn is_local_endpoint(&self) -> bool {
            true
        }
        async fn chat(
            &self,
            _messages: &[ChatMessage],
            _tools: &[ToolDefinition],
        ) -> Result<ModelResponse> {
            let step = self.0.fetch_add(1, Ordering::SeqCst);
            let tc = match step {
                0 => ToolCall {
                    id: "wf1".into(),
                    kind: "function".into(),
                    function: FunctionCall {
                        name: "web_fetch".into(),
                        arguments: r#"{"url":"https://example.com"}"#.into(),
                    },
                },
                1 => ToolCall {
                    id: "ws1".into(),
                    kind: "function".into(),
                    function: FunctionCall {
                        name: "web_search".into(),
                        arguments: r#"{"query":"secret private query"}"#.into(),
                    },
                },
                _ => ToolCall {
                    id: "done_off".into(),
                    kind: "function".into(),
                    function: FunctionCall {
                        name: "done".into(),
                        arguments: r#"{"summary":"offline web blocked"}"#.into(),
                    },
                },
            };
            Ok(ModelResponse {
                content: None,
                reasoning_content: None,
                tool_calls: vec![tc],
                usage: TokenUsage::default(),
            })
        }
    }

    let runner = AgentRunner::new(
        AgentConfig {
            profile: HarnessProfile::Full,
            observe_mode: ObserveMode::Lazy,
            local_fallback: LocalFallbackConfig {
                offline_only: true,
                ..Default::default()
            },
            ..Default::default()
        },
        Arc::new(SimpleDevice),
        Arc::new(OfflineWebDriver(AtomicUsize::new(0))),
        Arc::new(PolicyEngine::new(PolicyConfig::default())),
        store,
        Arc::new(ApprovalBroker::new()),
        tx,
    );

    let res = runner
        .run(
            "try outbound web under offline_only",
            CancellationToken::new(),
        )
        .await
        .unwrap();
    assert_eq!(res.status, SessionStatus::Completed);

    let mut blocked = Vec::new();
    while let Ok(ev) = rx.try_recv() {
        if let HarnessEvent::ActionExecuted { ok, output, .. } = ev.event {
            if !ok {
                blocked.push(output);
            }
        }
    }
    assert!(
        blocked
            .iter()
            .any(|o| o.contains("Blocked by offline_only") && o.contains("web_fetch")),
        "expected web_fetch offline block, got {:?}",
        blocked
    );
    assert!(
        blocked
            .iter()
            .any(|o| o.contains("Blocked by offline_only") && o.contains("web_search")),
        "expected web_search offline block, got {:?}",
        blocked
    );

    let _ = std::fs::remove_dir_all(tmp);
}
