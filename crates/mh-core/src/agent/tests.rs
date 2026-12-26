use super::*;
use crate::memory::MemoryStore;
use crate::trajectory::{ConversationState, SessionMeta, TrajectoryStore};
use async_trait::async_trait;
use chrono::Utc;
use mh_android::{Bounds, DeviceBackend, DeviceInfo, GuiAction, ScreenSize, UiNode, UiSnapshot};
use mh_model::{ChatMessage, FunctionCall, ModelProvider, ModelResponse, TokenUsage, ToolCall, ToolDefinition};
use mh_policy::{PolicyConfig, PolicyEngine};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::{broadcast, Mutex};
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

mod s03;
mod budget_m4;
mod storage_m3;
mod steering_m5;
mod local_fallback_m1;

struct MockDevice {
    screen_idx: AtomicUsize,
    fail_observe: bool,
}

#[async_trait]
impl DeviceBackend for MockDevice {
    async fn device_info(&self) -> Result<DeviceInfo> {
        Ok(DeviceInfo {
            model: "Pixel Test".into(),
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
        Ok(vec!["com.android.settings".into()])
    }

    async fn observe(&self, _capture_screenshot: bool) -> Result<UiSnapshot> {
        if self.fail_observe {
            anyhow::bail!("screen is locked/off");
        }
        let idx = self.screen_idx.load(Ordering::SeqCst);
        let text = if idx == 0 {
            "关于手机"
        } else {
            "Android 版本 16"
        };
        Ok(UiSnapshot {
            foreground_package: "com.android.settings".into(),
            foreground_activity: ".Settings".into(),
            screen: ScreenSize::default(),
            display_id: 0,
            rotation: 0,
            screen_on: true,
            screen_locked: false,
            keyboard_visible: false,
            nodes: vec![UiNode {
                id: 1,
                class_short: "TextView".into(),
                text: text.into(),
                content_desc: String::new(),
                resource_id: "title".into(),
                bounds: Bounds {
                    left: 100,
                    top: 200,
                    right: 900,
                    bottom: 300,
                },
                norm_bounds: [93, 83, 833, 125],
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
            state_hash: format!("hash_{}", idx),
            capture_ms: 5,
            screenshot_png: None,
            screenshot_mime: None,
            som_annotated: false,
            som_marks: Vec::new(),
        })
    }

    async fn execute_action(&self, _action: &GuiAction, _snap: &UiSnapshot) -> Result<String> {
        self.screen_idx.fetch_add(1, Ordering::SeqCst);
        Ok("ok".into())
    }

    async fn run_shell(&self, _cmd: &str, _as_root: bool) -> Result<String> {
        Ok(String::new())
    }
}

struct MockModel {
    turn: AtomicUsize,
}

#[async_trait]
impl ModelProvider for MockModel {
    fn model_name(&self) -> &str {
        "mock-deepseek"
    }

    async fn chat(
        &self,
        _messages: &[ChatMessage],
        _tools: &[ToolDefinition],
    ) -> Result<ModelResponse> {
        let t = self.turn.fetch_add(1, Ordering::SeqCst);
        let tc = if t == 0 {
            ToolCall {
                id: "call_1".into(),
                kind: "function".into(),
                function: FunctionCall {
                    name: "tap".into(),
                    arguments: r#"{"element_id":1}"#.into(),
                },
            }
        } else {
            ToolCall {
                id: format!("call_{}", t + 1),
                kind: "function".into(),
                function: FunctionCall {
                    name: "done".into(),
                    arguments: r#"{"summary":"当前设备为 Android 版本 16"}"#.into(),
                },
            }
        };
        Ok(ModelResponse {
            content: None,
            reasoning_content: Some("检查系统版本".into()),
            tool_calls: vec![tc],
            usage: TokenUsage {
                prompt_tokens: 500,
                completion_tokens: 40,
                total_tokens: 540,
                prompt_cache_hit_tokens: if t == 0 { 0 } else { 420 },
                prompt_cache_miss_tokens: if t == 0 { 500 } else { 80 },
            },
        })
    }
}

#[tokio::test]
async fn executes_end_to_end_gui_loop_multi_turn_and_audit() {
    let tmp = std::env::temp_dir().join(format!("mh_test_{}", Uuid::new_v4()));
    let store = TrajectoryStore::new(&tmp);
    let (tx, _rx) = broadcast::channel(64);
    let runner = AgentRunner::new(
        AgentConfig {
            settle_delay_ms: 0,
            capture_screenshots: false,
            ..Default::default()
        },
        Arc::new(MockDevice {
            screen_idx: AtomicUsize::new(0),
            fail_observe: false,
        }),
        Arc::new(MockModel {
            turn: AtomicUsize::new(0),
        }),
        Arc::new(PolicyEngine::new(PolicyConfig::default())),
        store.clone(),
        Arc::new(ApprovalBroker::new()),
        tx,
    );

    let res1 = runner
        .run("查看安卓版本", CancellationToken::new())
        .await
        .unwrap();
    assert_eq!(res1.status, SessionStatus::Completed);
    assert_eq!(res1.total_steps, 2);

    // Multi-turn continuation in the SAME session!
    let res2 = runner
        .run_with_session("顺便再确认一下", Some(&res1.session_id), CancellationToken::new())
        .await
        .unwrap();
    assert_eq!(res2.session_id, res1.session_id);
    assert_eq!(res2.status, SessionStatus::Completed);
    assert_eq!(res2.total_steps, 3);

    let audit = store.audit_session(&res1.session_id).await.unwrap();
    assert_eq!(audit.total_steps, 3);
    assert!(audit.cache_hit_percent > 50.0);

    let _ = std::fs::remove_dir_all(&tmp);
}

#[tokio::test]
async fn emits_session_finished_even_when_initial_observe_fails() {
    let tmp = std::env::temp_dir().join(format!("mh_test_fail_{}", Uuid::new_v4()));
    let store = TrajectoryStore::new(&tmp);
    let (tx, _rx) = broadcast::channel(64);
    let runner = AgentRunner::new(
        AgentConfig {
            settle_delay_ms: 0,
            capture_screenshots: false,
            include_shell_tool: false,
            ..Default::default()
        },
        Arc::new(MockDevice {
            screen_idx: AtomicUsize::new(0),
            fail_observe: true,
        }),
        Arc::new(MockModel {
            turn: AtomicUsize::new(0),
        }),
        Arc::new(PolicyEngine::new(PolicyConfig::default())),
        store.clone(),
        Arc::new(ApprovalBroker::new()),
        tx,
    );

    let res = runner
        .run("打开设置", CancellationToken::new())
        .await
        .unwrap();
    assert_eq!(res.status, SessionStatus::Failed);
    let meta = store.read_meta(&res.session_id).await.unwrap();
    assert_eq!(meta.status, SessionStatus::Failed);
    let events = store.load_events(&res.session_id).await.unwrap();
    assert!(events
        .iter()
        .any(|e| matches!(e.event, HarnessEvent::SessionFinished { .. })));

    let _ = std::fs::remove_dir_all(&tmp);
}

#[test]
fn compacts_old_screen_observations_when_over_budget() {
    let mut msgs = vec![ChatMessage::system("sys"), ChatMessage::user("goal")];
    for i in 0..12 {
        msgs.push(ChatMessage::assistant(
            None,
            None,
            Some(vec![ToolCall {
                id: format!("c{}", i),
                kind: "function".into(),
                function: FunctionCall {
                    name: "tap".into(),
                    arguments: r#"{"element_id":1}"#.into(),
                },
            }]),
        ));
        msgs.push(ChatMessage::tool_result(
            format!("c{}", i),
            format!(
                "Result: ok\n\nUpdated Screen State:\n<screen_observation>\n[Screen] 1080x2400 | App: pkg/.Act\n{}\n</screen_observation>",
                "[1] TextView \"long text item\"\n".repeat(40)
            ),
        ));
    }
    let outcome =
        crate::compaction::compact_messages_deterministic(&mut msgs, 2000, 8, false).unwrap();
    assert!(outcome.compacted_messages >= 4);
    assert!(outcome.saved_chars > 2000);
    assert_eq!(msgs[0].content.as_ref().unwrap().as_text(), Some("sys"));
    assert_valid_tool_call_sequence(&msgs);
}

struct StepMockModel {
    turn: AtomicUsize,
    done_on_turn: usize,
}

#[async_trait]
impl ModelProvider for StepMockModel {
    fn model_name(&self) -> &str {
        "mock-step-model"
    }

    async fn chat(
        &self,
        _messages: &[ChatMessage],
        _tools: &[ToolDefinition],
    ) -> Result<ModelResponse> {
        let t = self.turn.fetch_add(1, Ordering::SeqCst);
        let tc = if t >= self.done_on_turn {
            ToolCall {
                id: format!("call_done_{}", t),
                kind: "function".into(),
                function: FunctionCall {
                    name: "done".into(),
                    arguments: r#"{"summary":"已完成全部步骤"}"#.into(),
                },
            }
        } else {
            ToolCall {
                id: format!("call_tap_{}", t),
                kind: "function".into(),
                function: FunctionCall {
                    name: "tap".into(),
                    arguments: r#"{"element_id":1}"#.into(),
                },
            }
        };
        Ok(ModelResponse {
            content: None,
            reasoning_content: None,
            tool_calls: vec![tc],
            usage: TokenUsage {
                prompt_tokens: 100,
                completion_tokens: 20,
                total_tokens: 120,
                prompt_cache_hit_tokens: 0,
                prompt_cache_miss_tokens: 100,
            },
        })
    }
}

#[tokio::test]
async fn pauses_with_chinese_notice_at_max_steps_and_continues_session() {
    let tmp = std::env::temp_dir().join(format!("mh_test_pause_{}", Uuid::new_v4()));
    let store = TrajectoryStore::new(&tmp);
    let (tx, _rx) = broadcast::channel(64);
    let runner = AgentRunner::new(
        AgentConfig {
            max_steps: 2,
            settle_delay_ms: 0,
            capture_screenshots: false,
            ..Default::default()
        },
        Arc::new(MockDevice {
            screen_idx: AtomicUsize::new(0),
            fail_observe: false,
        }),
        Arc::new(StepMockModel {
            turn: AtomicUsize::new(0),
            done_on_turn: 3,
        }),
        Arc::new(PolicyEngine::new(PolicyConfig::default())),
        store.clone(),
        Arc::new(ApprovalBroker::new()),
        tx,
    );

    let res1 = runner
        .run("执行多步任务", CancellationToken::new())
        .await
        .unwrap();
    assert_eq!(res1.status, SessionStatus::MaxStepsReached);
    assert_eq!(res1.total_steps, 2);
    assert!(res1.summary.contains("已达到"));
    assert!(!res1.summary.contains("reached max_steps"));

    let res2 = runner
        .run_with_session("继续执行", Some(&res1.session_id), CancellationToken::new())
        .await
        .unwrap();
    assert_eq!(res2.session_id, res1.session_id);
    assert_eq!(res2.status, SessionStatus::Completed);
    assert_eq!(res2.total_steps, 4);

    let _ = std::fs::remove_dir_all(&tmp);
}

#[tokio::test]
async fn unlimited_max_steps_zero_runs_past_60_steps() {
    let tmp = std::env::temp_dir().join(format!("mh_test_unlim_{}", Uuid::new_v4()));
    let store = TrajectoryStore::new(&tmp);
    let (tx, _rx) = broadcast::channel(128);
    let runner = AgentRunner::new(
        AgentConfig {
            max_steps: 0,
            settle_delay_ms: 0,
            capture_screenshots: false,
            stuck_threshold: 999,
            ..Default::default()
        },
        Arc::new(MockDevice {
            screen_idx: AtomicUsize::new(0),
            fail_observe: false,
        }),
        Arc::new(StepMockModel {
            turn: AtomicUsize::new(0),
            done_on_turn: 64,
        }),
        Arc::new(PolicyEngine::new(PolicyConfig::default())),
        store,
        Arc::new(ApprovalBroker::new()),
        tx,
    );

    let res = runner
        .run("执行超长任务", CancellationToken::new())
        .await
        .unwrap();
    assert_eq!(res.status, SessionStatus::Completed);
    assert_eq!(res.total_steps, 65);

    let _ = std::fs::remove_dir_all(&tmp);
}

fn assert_valid_tool_call_sequence(messages: &[ChatMessage]) {
    let mut i = 0;
    while i < messages.len() {
        let m = &messages[i];
        if m.role == "assistant" {
            if let Some(ref tcs) = m.tool_calls {
                assert!(
                    !tcs.is_empty(),
                    "assistant message at {} has empty tool_calls vec",
                    i
                );
                let expected: Vec<&str> = tcs.iter().map(|tc| tc.id.as_str()).collect();
                let mut got = Vec::new();
                let mut j = i + 1;
                while j < messages.len() && messages[j].role == "tool" {
                    got.push(
                        messages[j]
                            .tool_call_id
                            .as_deref()
                            .expect("tool message missing tool_call_id"),
                    );
                    j += 1;
                }
                assert_eq!(
                    got, expected,
                    "assistant tool_calls at {} must be immediately followed by matching tool messages",
                    i
                );
                i = j;
                continue;
            }
        }
        assert_ne!(m.role, "tool", "orphaned tool message at {}", i);
        i += 1;
    }
}

struct ValidatingDoneModel {
    multi_done: bool,
}

#[async_trait]
impl ModelProvider for ValidatingDoneModel {
    fn model_name(&self) -> &str {
        "mock-validating"
    }

    async fn chat(
        &self,
        messages: &[ChatMessage],
        _tools: &[ToolDefinition],
    ) -> Result<ModelResponse> {
        assert_valid_tool_call_sequence(messages);
        let tool_calls = if self.multi_done {
            vec![
                ToolCall {
                    id: "call_done_1".into(),
                    kind: "function".into(),
                    function: FunctionCall {
                        name: "done".into(),
                        arguments: r#"{"summary":"done first"}"#.into(),
                    },
                },
                ToolCall {
                    id: "call_trailing_2".into(),
                    kind: "function".into(),
                    function: FunctionCall {
                        name: "wait".into(),
                        arguments: r#"{"ms":100}"#.into(),
                    },
                },
            ]
        } else {
            vec![ToolCall {
                id: "call_done_only".into(),
                kind: "function".into(),
                function: FunctionCall {
                    name: "done".into(),
                    arguments: r#"{"summary":"recovered"}"#.into(),
                },
            }]
        };
        Ok(ModelResponse {
            content: None,
            reasoning_content: None,
            tool_calls,
            usage: TokenUsage::default(),
        })
    }
}

#[tokio::test]
async fn multi_tool_call_with_done_closes_all_sibling_tool_calls() {
    let tmp = std::env::temp_dir().join(format!("mh_test_multi_done_{}", Uuid::new_v4()));
    let store = TrajectoryStore::new(&tmp);
    let (tx, _rx) = broadcast::channel(64);
    let runner = AgentRunner::new(
        AgentConfig {
            settle_delay_ms: 0,
            capture_screenshots: false,
            ..Default::default()
        },
        Arc::new(MockDevice {
            screen_idx: AtomicUsize::new(0),
            fail_observe: false,
        }),
        Arc::new(ValidatingDoneModel { multi_done: true }),
        Arc::new(PolicyEngine::new(PolicyConfig::default())),
        store.clone(),
        Arc::new(ApprovalBroker::new()),
        tx,
    );

    let res1 = runner
        .run("多工具测试", CancellationToken::new())
        .await
        .unwrap();
    assert_eq!(res1.status, SessionStatus::Completed);

    let state = store.load_conversation_state(&res1.session_id).await.unwrap();
    assert_valid_tool_call_sequence(&state.messages);

    // Follow-up turn must pass strict validation without HTTP 400
    let res2 = runner
        .run_with_session("?", Some(&res1.session_id), CancellationToken::new())
        .await
        .unwrap();
    assert_eq!(res2.status, SessionStatus::Completed);

    let _ = std::fs::remove_dir_all(&tmp);
}

#[tokio::test]
async fn recovers_corrupted_legacy_checkpoint_on_continuation() {
    let tmp = std::env::temp_dir().join(format!("mh_test_recover_{}", Uuid::new_v4()));
    let store = TrajectoryStore::new(&tmp);
    let sid = "20261202_120000_corrupt1";
    let now = Utc::now();
    store
        .init_session(&SessionMeta {
            session_id: sid.into(),
            task: "旧任务".into(),
            model: "deepseek-chat".into(),
            status: SessionStatus::Cancelled,
            summary: "任务已取消".into(),
            created_at: now,
            updated_at: now,
            turns: 1,
            total_steps: 1,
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

    // Simulate legacy corrupted state.json with dangling assistant(tool_calls)
    store
        .save_conversation_state(&ConversationState {
            session_id: sid.into(),
            turns: 1,
            total_steps: 1,
            total_prompt_tokens: 0,
            total_cache_hit_tokens: 0,
            total_completion_tokens: 0,
            messages: vec![
                ChatMessage::system("sys"),
                ChatMessage::user("旧任务"),
                ChatMessage::assistant(
                    None,
                    None,
                    Some(vec![ToolCall {
                        id: "call_dangling_1".into(),
                        kind: "function".into(),
                        function: FunctionCall {
                            name: "tap".into(),
                            arguments: r#"{"element_id":1}"#.into(),
                        },
                    }]),
                ),
            ],
        })
        .await
        .unwrap();

    let (tx, _rx) = broadcast::channel(64);
    let runner = AgentRunner::new(
        AgentConfig {
            settle_delay_ms: 0,
            capture_screenshots: false,
            ..Default::default()
        },
        Arc::new(MockDevice {
            screen_idx: AtomicUsize::new(0),
            fail_observe: false,
        }),
        Arc::new(ValidatingDoneModel { multi_done: false }),
        Arc::new(PolicyEngine::new(PolicyConfig::default())),
        store.clone(),
        Arc::new(ApprovalBroker::new()),
        tx,
    );

    let res = runner
        .run_with_session("?", Some(sid), CancellationToken::new())
        .await
        .unwrap();
    assert_eq!(res.status, SessionStatus::Completed);

    let repaired = store.load_conversation_state(sid).await.unwrap();
    assert_valid_tool_call_sequence(&repaired.messages);

    let _ = std::fs::remove_dir_all(&tmp);
}

struct HugeSystemDevice;

#[async_trait]
impl DeviceBackend for HugeSystemDevice {
    async fn device_info(&self) -> Result<DeviceInfo> {
        Ok(DeviceInfo {
            model: "Pixel Spill".into(),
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
        Ok(vec!["com.example.shop".into()])
    }

    async fn observe(&self, _capture_screenshot: bool) -> Result<UiSnapshot> {
        Ok(UiSnapshot {
            foreground_package: "com.example.shop".into(),
            foreground_activity: ".Main".into(),
            screen: ScreenSize::default(),
            display_id: 0,
            rotation: 0,
            screen_on: true,
            screen_locked: false,
            keyboard_visible: false,
            nodes: Vec::new(),
            state_hash: "shop_1".into(),
            capture_ms: 3,
            screenshot_png: None,
            screenshot_mime: None,
            som_annotated: false,
            som_marks: Vec::new(),
        })
    }

    async fn execute_action(&self, action: &GuiAction, _snap: &UiSnapshot) -> Result<String> {
        if let GuiAction::ProbeSystem { .. } = action {
            let mut dump = String::new();
            for i in 1..=120 {
                dump.push_str(&format!(
                    "line_{:03}: {} hardware info\n",
                    i,
                    if i == 77 {
                        "NEEDLE_FUEL_GAUGE_SOH_96"
                    } else {
                        "cpu_policy_freq"
                    }
                ));
            }
            return Ok(dump);
        }
        Ok("ok".into())
    }

    async fn run_shell(&self, _cmd: &str, _as_root: bool) -> Result<String> {
        Ok(String::new())
    }
}

struct SpillMemoryForkModel {
    step: AtomicUsize,
    saw_spill_needle: Arc<Mutex<bool>>,
    saw_memory_in_turn2: Arc<Mutex<bool>>,
}

#[async_trait]
impl ModelProvider for SpillMemoryForkModel {
    fn model_name(&self) -> &str {
        "mock-dsh-model"
    }

    async fn chat(
        &self,
        messages: &[ChatMessage],
        tools: &[ToolDefinition],
    ) -> Result<ModelResponse> {
        assert_valid_tool_call_sequence(messages);
        // In GuiMinimal profile, probe_system is NOT exposed, whereas in Full it is
        assert!(tools.iter().any(|t| t.function.name == "read_spilled_output"));
        assert!(tools.iter().any(|t| t.function.name == "memory_save"));

        let t = self.step.fetch_add(1, Ordering::SeqCst);
        let last_text = messages
            .last()
            .and_then(|m| m.content.as_ref())
            .map(|c| c.combined_text())
            .unwrap_or_default();

        let tc = match t {
            0 => ToolCall {
                id: "c_probe".into(),
                kind: "function".into(),
                function: FunctionCall {
                    name: "probe_system".into(),
                    arguments: r#"{"scope":"all"}"#.into(),
                },
            },
            1 => {
                assert!(last_text.contains("[Spilled Output: id=spill_s001_00"));
                ToolCall {
                    id: "c_read_spill".into(),
                    kind: "function".into(),
                    function: FunctionCall {
                        name: "read_spilled_output".into(),
                        arguments: r#"{"spill_id":"spill_s001_00","query":"NEEDLE_FUEL_GAUGE"}"#.into(),
                    },
                }
            }
            2 => {
                if last_text.contains("NEEDLE_FUEL_GAUGE_SOH_96") {
                    *self.saw_spill_needle.lock().await = true;
                }
                ToolCall {
                    id: "c_mem_save".into(),
                    kind: "function".into(),
                    function: FunctionCall {
                        name: "memory_save".into(),
                        arguments: r#"{"category":"device","key":"Battery SOH","content":"SOH=96% on Snapdragon","tags":["battery"]}"#.into(),
                    },
                }
            }
            3 => ToolCall {
                id: "c_done_1".into(),
                kind: "function".into(),
                function: FunctionCall {
                    name: "done".into(),
                    arguments: r#"{"summary":"已记录电池健康并检验溢出日志"}"#.into(),
                },
            },
            _ => {
                if last_text.contains("SOH=96% on Snapdragon") {
                    *self.saw_memory_in_turn2.lock().await = true;
                }
                ToolCall {
                    id: format!("c_done_{}", t),
                    kind: "function".into(),
                    function: FunctionCall {
                        name: "done".into(),
                        arguments: r#"{"summary":"分支继续完成"}"#.into(),
                    },
                }
            }
        };

        Ok(ModelResponse {
            content: None,
            reasoning_content: None,
            tool_calls: vec![tc],
            usage: TokenUsage::default(),
        })
    }
}

#[tokio::test]
async fn end_to_end_spill_memory_checkpoints_and_session_fork() {
    let tmp = std::env::temp_dir().join(format!("mh_test_dsh_{}", Uuid::new_v4()));
    let store = TrajectoryStore::new(&tmp);
    let mem = MemoryStore::new(tmp.join("memory"));
    let (tx, _rx) = broadcast::channel(64);
    let saw_needle = Arc::new(Mutex::new(false));
    let saw_mem_turn2 = Arc::new(Mutex::new(false));

    let runner = AgentRunner::new(
        AgentConfig {
            settle_delay_ms: 0,
            capture_screenshots: false,
            max_inline_tool_chars: 1000,
            enable_memory: true,
            ..Default::default()
        },
        Arc::new(HugeSystemDevice),
        Arc::new(SpillMemoryForkModel {
            step: AtomicUsize::new(0),
            saw_spill_needle: saw_needle.clone(),
            saw_memory_in_turn2: saw_mem_turn2.clone(),
        }),
        Arc::new(PolicyEngine::new(PolicyConfig::default())),
        store.clone(),
        Arc::new(ApprovalBroker::new()),
        tx,
    )
    .with_memory(mem.clone());

    let res1 = runner
        .run("检查电池健康并记住结论", CancellationToken::new())
        .await
        .unwrap();
    assert_eq!(res1.status, SessionStatus::Completed);
    assert_eq!(res1.total_steps, 4);
    assert!(*saw_needle.lock().await);

    let audit = store.audit_session(&res1.session_id).await.unwrap();
    assert_eq!(audit.spilled_outputs, 1);

    let cp_steps = store.list_checkpoint_steps(&res1.session_id).await.unwrap();
    assert_eq!(cp_steps, vec![1, 2, 3, 4]);

    // Fork from step 2 and continue!
    let forked = store.fork_session(&res1.session_id, Some(2)).await.unwrap();
    assert_eq!(forked.forked_from_step, Some(2));

    let res2 = runner
        .run_with_session("从分叉步骤继续验证记忆", Some(&forked.session_id), CancellationToken::new())
        .await
        .unwrap();
    assert_eq!(res2.session_id, forked.session_id);
    assert_eq!(res2.status, SessionStatus::Completed);
    assert_eq!(res2.total_steps, 3);
    assert!(*saw_mem_turn2.lock().await);

    let _ = std::fs::remove_dir_all(&tmp);
}

struct Phase2MockModel {
    step: AtomicUsize,
}

#[async_trait]
impl ModelProvider for Phase2MockModel {
    fn model_name(&self) -> &str {
        "mock-phase2"
    }

    async fn chat(
        &self,
        messages: &[ChatMessage],
        _tools: &[ToolDefinition],
    ) -> Result<ModelResponse> {
        assert_valid_tool_call_sequence(messages);
        let t = self.step.fetch_add(1, Ordering::SeqCst);
        let tc = match t {
            0 => ToolCall {
                id: "p2_todo".into(),
                kind: "function".into(),
                function: FunctionCall {
                    name: "update_todo".into(),
                    arguments: r#"{"items":[{"id":"1","title":"确认方案","status":"in_progress"},{"id":"2","title":"应用规则","status":"pending"}]}"#.into(),
                },
            },
            1 => ToolCall {
                id: "p2_ask".into(),
                kind: "function".into(),
                function: FunctionCall {
                    name: "ask_user".into(),
                    arguments: r#"{"reason":"选择调试方式","options":["仅日志追踪","修改返回值"]}"#.into(),
                },
            },
            2 => ToolCall {
                id: "p2_rule1".into(),
                kind: "function".into(),
                function: FunctionCall {
                    name: "pilot_rules".into(),
                    arguments: r#"{"operation":"upsert","package_name":"com.example.shop","rule_json":"{}"}"#.into(),
                },
            },
            3 => ToolCall {
                id: "p2_rule2".into(),
                kind: "function".into(),
                function: FunctionCall {
                    name: "pilot_rules".into(),
                    arguments: r#"{"operation":"toggle","package_name":"com.example.shop","rule_id":"r1","enabled":true}"#.into(),
                },
            },
            _ => ToolCall {
                id: "p2_done".into(),
                kind: "function".into(),
                function: FunctionCall {
                    name: "done".into(),
                    arguments: r#"{"summary":"规则已配置完成","action_cards":[{"label":"查看日志","prompt":"读取最新 Hook 日志","kind":"primary"}]}"#.into(),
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

#[tokio::test]
async fn phase2_todo_options_session_scope_and_action_cards() {
    let tmp = std::env::temp_dir().join(format!("mh_test_p2_{}", Uuid::new_v4()));
    let store = TrajectoryStore::new(&tmp);
    let approvals = Arc::new(ApprovalBroker::new());
    let (tx, mut rx) = broadcast::channel::<TimestampedEvent>(128);

    let approvals_bg = approvals.clone();
    let auto_responder = tokio::spawn(async move {
        let mut policy_prompts = 0usize;
        while let Ok(ev) = rx.recv().await {
            if let HarnessEvent::ApprovalRequested {
                request_id,
                kind,
                options,
                scope_key,
                ..
            } = ev.event
            {
                if kind == "ask_user" {
                    assert_eq!(options, vec!["仅日志追踪", "修改返回值"]);
                    approvals_bg
                        .resolve(
                            &request_id,
                            ApprovalOutcome {
                                approved: true,
                                note: Some("仅日志追踪".into()),
                                allow_session_scope: false,
                            },
                        )
                        .await;
                } else if kind == "policy" {
                    policy_prompts += 1;
                    assert_eq!(scope_key.as_deref(), Some("pilot_rules:com.example.shop"));
                    approvals_bg
                        .resolve(
                            &request_id,
                            ApprovalOutcome {
                                approved: true,
                                note: None,
                                allow_session_scope: true,
                            },
                        )
                        .await;
                }
            } else if matches!(ev.event, HarnessEvent::SessionFinished { .. }) {
                break;
            }
        }
        policy_prompts
    });

    let runner = AgentRunner::new(
        AgentConfig {
            settle_delay_ms: 0,
            capture_screenshots: false,
            ..Default::default()
        },
        Arc::new(HugeSystemDevice),
        Arc::new(Phase2MockModel {
            step: AtomicUsize::new(0),
        }),
        Arc::new(PolicyEngine::new(PolicyConfig::default())),
        store.clone(),
        approvals,
        tx,
    );

    let res = runner
        .run("调试商店应用", CancellationToken::new())
        .await
        .unwrap();
    assert_eq!(res.status, SessionStatus::Completed);
    assert_eq!(res.total_steps, 5);

    let prompts = auto_responder.await.unwrap();
    // Second pilot_rules call on same package was auto-allowed without prompting again!
    assert_eq!(prompts, 1);

    let events = store.load_events(&res.session_id).await.unwrap();
    assert!(events.iter().any(|e| matches!(
        &e.event,
        HarnessEvent::TodoUpdated {
            completed: 0,
            total: 2,
            active_title: Some(t),
            ..
        } if t == "确认方案"
    )));
    assert!(events.iter().any(|e| matches!(
        &e.event,
        HarnessEvent::SessionFinished { action_cards, .. } if action_cards.len() == 1 && action_cards[0].label == "查看日志"
    )));

    let _ = std::fs::remove_dir_all(&tmp);
}

struct Phase3MockModel {
    step: AtomicUsize,
    vdisplay_calls: Arc<AtomicUsize>,
}

#[async_trait]
impl ModelProvider for Phase3MockModel {
    fn model_name(&self) -> &str {
        "mock-phase3"
    }

    async fn chat(
        &self,
        messages: &[ChatMessage],
        tools: &[ToolDefinition],
    ) -> Result<ModelResponse> {
        assert_valid_tool_call_sequence(messages);
        let is_subagent = !tools.iter().any(|t| t.function.name == "delegate_subagent");
        if is_subagent {
            return Ok(ModelResponse {
                content: None,
                reasoning_content: None,
                tool_calls: vec![ToolCall {
                    id: "sub_done".into(),
                    kind: "function".into(),
                    function: FunctionCall {
                        name: "done".into(),
                        arguments: r#"{"summary":"子代理后台虚拟屏任务完成"}"#.into(),
                    },
                }],
                usage: TokenUsage::default(),
            });
        }

        let t = self.step.fetch_add(1, Ordering::SeqCst);
        let last_text = messages
            .last()
            .and_then(|m| m.content.as_ref())
            .map(|c| c.combined_text())
            .unwrap_or_default();

        let tc = match t {
            0 => ToolCall {
                id: "p3_job_start".into(),
                kind: "function".into(),
                function: FunctionCall {
                    name: "job_start".into(),
                    arguments: r#"{"kind":"forensics","label":"功耗体检","focus":"power"}"#.into(),
                },
            },
            1 => {
                let jid = last_text
                    .split("job_")
                    .nth(1)
                    .and_then(|s| s.split(|c: char| !c.is_ascii_alphanumeric()).next())
                    .map(|h| format!("job_{}", h))
                    .unwrap_or_default();
                ToolCall {
                    id: "p3_job_wait".into(),
                    kind: "function".into(),
                    function: FunctionCall {
                        name: "job_status".into(),
                        arguments: format!(r#"{{"job_id":"{}","wait_secs":5}}"#, jid),
                    },
                }
            }
            2 => ToolCall {
                id: "p3_subagent".into(),
                kind: "function".into(),
                function: FunctionCall {
                    name: "delegate_subagent".into(),
                    arguments: r#"{"goal":"在虚拟屏中快速检查设置","profile":"gui_minimal","virtual_display":true,"max_steps":4}"#.into(),
                },
            },
            _ => {
                assert!(last_text.contains("子代理后台虚拟屏任务完成"));
                assert_eq!(self.vdisplay_calls.load(Ordering::SeqCst), 1);
                ToolCall {
                    id: "p3_done".into(),
                    kind: "function".into(),
                    function: FunctionCall {
                        name: "done".into(),
                        arguments: r#"{"summary":"后台任务与子代理协同完成"}"#.into(),
                    },
                }
            }
        };
        Ok(ModelResponse {
            content: None,
            reasoning_content: None,
            tool_calls: vec![tc],
            usage: TokenUsage::default(),
        })
    }
}

struct VDisplayMockDevice {
    vdisplay_calls: Arc<AtomicUsize>,
}

#[async_trait]
impl DeviceBackend for VDisplayMockDevice {
    async fn device_info(&self) -> Result<DeviceInfo> {
        HugeSystemDevice.device_info().await
    }
    async fn list_packages(&self) -> Result<Vec<String>> {
        HugeSystemDevice.list_packages().await
    }
    async fn observe(&self, capture_screenshot: bool) -> Result<UiSnapshot> {
        HugeSystemDevice.observe(capture_screenshot).await
    }
    async fn execute_action(&self, action: &GuiAction, snap: &UiSnapshot) -> Result<String> {
        HugeSystemDevice.execute_action(action, snap).await
    }
    async fn run_shell(&self, cmd: &str, as_root: bool) -> Result<String> {
        HugeSystemDevice.run_shell(cmd, as_root).await
    }
    async fn virtual_display_control(
        &self,
        operation: &str,
        _width: Option<u32>,
        _height: Option<u32>,
        _dpi: Option<u32>,
    ) -> Result<serde_json::Value> {
        if operation == "use_virtual" {
            self.vdisplay_calls.fetch_add(1, Ordering::SeqCst);
        }
        Ok(serde_json::json!({ "ok": true, "active": true, "display_id": 2 }))
    }
}

#[tokio::test]
async fn phase3_jobs_and_subagent_with_virtual_display() {
    let tmp = std::env::temp_dir().join(format!("mh_test_p3_{}", Uuid::new_v4()));
    let store = TrajectoryStore::new(&tmp);
    let (tx, _rx) = broadcast::channel(128);
    let vd_calls = Arc::new(AtomicUsize::new(0));

    let runner = AgentRunner::new(
        AgentConfig {
            settle_delay_ms: 0,
            capture_screenshots: false,
            ..Default::default()
        },
        Arc::new(VDisplayMockDevice {
            vdisplay_calls: vd_calls.clone(),
        }),
        Arc::new(Phase3MockModel {
            step: AtomicUsize::new(0),
            vdisplay_calls: vd_calls.clone(),
        }),
        Arc::new(PolicyEngine::new(PolicyConfig::default())),
        store.clone(),
        Arc::new(ApprovalBroker::new()),
        tx,
    );

    let res = runner
        .run("后台跑功耗体检并派子代理处理虚拟屏", CancellationToken::new())
        .await
        .unwrap();
    assert_eq!(res.status, SessionStatus::Completed);
    assert_eq!(res.total_steps, 4);

    let events = store.load_events(&res.session_id).await.unwrap();
    assert!(events
        .iter()
        .any(|e| matches!(e.event, HarnessEvent::SubagentEvent { .. })));

    let _ = std::fs::remove_dir_all(&tmp);
}

struct CountingObserveDevice {
    observe_calls: Arc<AtomicUsize>,
    action_calls: Arc<AtomicUsize>,
    vdisplay_calls: Arc<AtomicUsize>,
}

#[async_trait]
impl DeviceBackend for CountingObserveDevice {
    async fn device_info(&self) -> Result<DeviceInfo> {
        Ok(DeviceInfo {
            model: "Pixel M1".into(),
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
        Ok(vec!["com.android.settings".into()])
    }

    async fn observe(&self, _capture_screenshot: bool) -> Result<UiSnapshot> {
        let n = self.observe_calls.fetch_add(1, Ordering::SeqCst);
        Ok(UiSnapshot {
            foreground_package: "com.android.settings".into(),
            foreground_activity: ".Settings".into(),
            screen: ScreenSize::default(),
            display_id: 0,
            rotation: 0,
            screen_on: true,
            screen_locked: false,
            keyboard_visible: false,
            nodes: vec![UiNode {
                id: 1,
                class_short: "TextView".into(),
                text: "关于手机".into(),
                content_desc: String::new(),
                resource_id: "title".into(),
                bounds: Bounds {
                    left: 100,
                    top: 200,
                    right: 900,
                    bottom: 300,
                },
                norm_bounds: [93, 83, 833, 125],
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
            state_hash: format!("m1_hash_{}", n),
            capture_ms: 4,
            screenshot_png: None,
            screenshot_mime: None,
            som_annotated: false,
            som_marks: Vec::new(),
        })
    }

    async fn execute_action(&self, _action: &GuiAction, _snap: &UiSnapshot) -> Result<String> {
        self.action_calls.fetch_add(1, Ordering::SeqCst);
        Ok("executed".into())
    }

    async fn run_shell(&self, _cmd: &str, _as_root: bool) -> Result<String> {
        Ok("shell_ok".into())
    }

    async fn virtual_display_control(
        &self,
        operation: &str,
        _width: Option<u32>,
        _height: Option<u32>,
        _dpi: Option<u32>,
    ) -> Result<serde_json::Value> {
        if operation == "use_virtual" {
            self.vdisplay_calls.fetch_add(1, Ordering::SeqCst);
        }
        Ok(serde_json::json!({ "ok": true, "active": true, "display_id": 2 }))
    }
}

struct PlainAnswerModel {
    answer: String,
    saw_unobserved_notice: Arc<Mutex<bool>>,
}

#[async_trait]
impl ModelProvider for PlainAnswerModel {
    fn model_name(&self) -> &str {
        "m1-plain-mock"
    }

    async fn chat(
        &self,
        messages: &[ChatMessage],
        _tools: &[ToolDefinition],
    ) -> Result<ModelResponse> {
        let saw_notice = messages.iter().any(|m| {
            m.content
                .as_ref()
                .and_then(|c| c.as_text())
                .is_some_and(|c| c.contains("当前尚未抓取手机屏幕") || c.contains("observe_screen"))
        });
        *self.saw_unobserved_notice.lock().await = saw_notice;
        Ok(ModelResponse {
            content: Some(self.answer.clone()),
            reasoning_content: None,
            tool_calls: vec![],
            usage: TokenUsage::default(),
        })
    }
}

struct ObserveThenTapModel {
    step: AtomicUsize,
}

#[async_trait]
impl ModelProvider for ObserveThenTapModel {
    fn model_name(&self) -> &str {
        "m1-observe-tap-mock"
    }

    async fn chat(
        &self,
        messages: &[ChatMessage],
        tools: &[ToolDefinition],
    ) -> Result<ModelResponse> {
        let s = self.step.fetch_add(1, Ordering::SeqCst);
        let has_observe_tool = tools.iter().any(|t| t.function.name == "observe_screen");
        assert!(has_observe_tool, "observe_screen tool must be exposed");
        let tc = match s {
            0 => ToolCall {
                id: "m1_obs_0".into(),
                kind: "function".into(),
                function: FunctionCall {
                    name: "observe_screen".into(),
                    arguments: r#"{"reason":"check current page"}"#.into(),
                },
            },
            1 => {
                let last_tool = messages
                    .iter()
                    .rev()
                    .find(|m| m.role == "tool")
                    .and_then(|m| m.content.as_ref().and_then(|c| c.as_text()))
                    .unwrap_or("");
                assert!(
                    last_tool.contains("关于手机"),
                    "expected observe_screen output to include UI tree, got: {}",
                    last_tool
                );
                ToolCall {
                    id: "m1_tap_1".into(),
                    kind: "function".into(),
                    function: FunctionCall {
                        name: "tap".into(),
                        arguments: r#"{"element_id":1}"#.into(),
                    },
                }
            }
            _ => ToolCall {
                id: "m1_done_2".into(),
                kind: "function".into(),
                function: FunctionCall {
                    name: "done".into(),
                    arguments: r#"{"summary":"已按需看屏并点击完成"}"#.into(),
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

struct SteerCheckModel {
    step: AtomicUsize,
    steer_tx: Arc<Mutex<Option<tokio::sync::mpsc::UnboundedSender<String>>>>,
    saw_steer: Arc<Mutex<bool>>,
}

#[async_trait]
impl ModelProvider for SteerCheckModel {
    fn model_name(&self) -> &str {
        "m1-steer-mock"
    }

    async fn chat(
        &self,
        messages: &[ChatMessage],
        _tools: &[ToolDefinition],
    ) -> Result<ModelResponse> {
        let s = self.step.fetch_add(1, Ordering::SeqCst);
        if s == 0 {
            if let Some(tx) = self.steer_tx.lock().await.take() {
                let _ = tx.send("改搜北京明天天气".to_string());
            }
            return Ok(ModelResponse {
                content: None,
                reasoning_content: None,
                tool_calls: vec![ToolCall {
                    id: "m1_wait_0".into(),
                    kind: "function".into(),
                    function: FunctionCall {
                        name: "wait".into(),
                        arguments: r#"{"ms":1}"#.into(),
                    },
                }],
                usage: TokenUsage::default(),
            });
        }
        let steered = messages.iter().any(|m| {
            m.role == "user"
                && m.content
                    .as_ref()
                    .and_then(|c| c.as_text())
                    .is_some_and(|c| c.contains("[User Steering Mid-Run]") && c.contains("改搜北京明天天气"))
        });
        *self.saw_steer.lock().await = steered;
        Ok(ModelResponse {
            content: Some("已按插话改为处理北京明天天气".into()),
            reasoning_content: None,
            tool_calls: vec![],
            usage: TokenUsage::default(),
        })
    }
}

struct GuiAutoThenDoneModel {
    step: AtomicUsize,
}

#[async_trait]
impl ModelProvider for GuiAutoThenDoneModel {
    fn model_name(&self) -> &str {
        "m1-gui-auto-mock"
    }

    async fn chat(
        &self,
        _messages: &[ChatMessage],
        _tools: &[ToolDefinition],
    ) -> Result<ModelResponse> {
        let s = self.step.fetch_add(1, Ordering::SeqCst);
        let tc = match s {
            0 => ToolCall {
                id: "m1_launch".into(),
                kind: "function".into(),
                function: FunctionCall {
                    name: "launch_app".into(),
                    arguments: r#"{"query":"com.android.settings"}"#.into(),
                },
            },
            _ => ToolCall {
                id: "m1_done".into(),
                kind: "function".into(),
                function: FunctionCall {
                    name: "done".into(),
                    arguments: r#"{"summary":"done"}"#.into(),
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

#[tokio::test]
async fn m1_assistant_lazy_direct_completion_skips_observe() {
    let tmp = std::env::temp_dir().join(format!("mh_m1_lazy_{}", Uuid::new_v4()));
    let store = TrajectoryStore::new(&tmp);
    let (tx, _rx) = broadcast::channel(64);
    let obs_calls = Arc::new(AtomicUsize::new(0));
    let saw_notice = Arc::new(Mutex::new(false));

    let runner = AgentRunner::new(
        AgentConfig {
            profile: HarnessProfile::Assistant,
            observe_mode: ObserveMode::Auto,
            settle_delay_ms: 0,
            capture_screenshots: false,
            ..Default::default()
        },
        Arc::new(CountingObserveDevice {
            observe_calls: obs_calls.clone(),
            action_calls: Arc::new(AtomicUsize::new(0)),
            vdisplay_calls: Arc::new(AtomicUsize::new(0)),
        }),
        Arc::new(PlainAnswerModel {
            answer: "MinHarness 是你的手机终端助手。".into(),
            saw_unobserved_notice: saw_notice.clone(),
        }),
        Arc::new(PolicyEngine::new(PolicyConfig::default())),
        store,
        Arc::new(ApprovalBroker::new()),
        tx,
    );

    let res = runner
        .run("简单介绍一下你自己", CancellationToken::new())
        .await
        .unwrap();
    assert_eq!(res.status, SessionStatus::Completed);
    assert_eq!(res.summary, "MinHarness 是你的手机终端助手。");
    assert_eq!(obs_calls.load(Ordering::SeqCst), 0);
    assert!(*saw_notice.lock().await);

    let _ = std::fs::remove_dir_all(&tmp);
}

#[tokio::test]
async fn m1_assistant_observe_screen_then_tap_works() {
    let tmp = std::env::temp_dir().join(format!("mh_m1_obs_tap_{}", Uuid::new_v4()));
    let store = TrajectoryStore::new(&tmp);
    let (tx, _rx) = broadcast::channel(64);
    let obs_calls = Arc::new(AtomicUsize::new(0));
    let act_calls = Arc::new(AtomicUsize::new(0));

    let runner = AgentRunner::new(
        AgentConfig {
            profile: HarnessProfile::Assistant,
            observe_mode: ObserveMode::Lazy,
            settle_delay_ms: 0,
            capture_screenshots: false,
            ..Default::default()
        },
        Arc::new(CountingObserveDevice {
            observe_calls: obs_calls.clone(),
            action_calls: act_calls.clone(),
            vdisplay_calls: Arc::new(AtomicUsize::new(0)),
        }),
        Arc::new(ObserveThenTapModel {
            step: AtomicUsize::new(0),
        }),
        Arc::new(PolicyEngine::new(PolicyConfig::default())),
        store,
        Arc::new(ApprovalBroker::new()),
        tx,
    );

    let res = runner
        .run("帮我看一眼当前屏幕并点关于手机", CancellationToken::new())
        .await
        .unwrap();
    assert_eq!(res.status, SessionStatus::Completed);
    // 1 explicit observe_screen call + 1 automatic post-tap screen refresh
    assert_eq!(obs_calls.load(Ordering::SeqCst), 2);
    assert_eq!(act_calls.load(Ordering::SeqCst), 1);

    let _ = std::fs::remove_dir_all(&tmp);
}

#[tokio::test]
async fn m1_assistant_auto_observes_after_gui_action() {
    let tmp = std::env::temp_dir().join(format!("mh_m1_auto_gui_{}", Uuid::new_v4()));
    let store = TrajectoryStore::new(&tmp);
    let (tx, _rx) = broadcast::channel(64);
    let obs_calls = Arc::new(AtomicUsize::new(0));

    let runner = AgentRunner::new(
        AgentConfig {
            profile: HarnessProfile::Assistant,
            observe_mode: ObserveMode::Auto,
            settle_delay_ms: 0,
            capture_screenshots: false,
            ..Default::default()
        },
        Arc::new(CountingObserveDevice {
            observe_calls: obs_calls.clone(),
            action_calls: Arc::new(AtomicUsize::new(0)),
            vdisplay_calls: Arc::new(AtomicUsize::new(0)),
        }),
        Arc::new(GuiAutoThenDoneModel {
            step: AtomicUsize::new(0),
        }),
        Arc::new(PolicyEngine::new(PolicyConfig::default())),
        store,
        Arc::new(ApprovalBroker::new()),
        tx,
    );

    let res = runner
        .run("打开系统设置", CancellationToken::new())
        .await
        .unwrap();
    assert_eq!(res.status, SessionStatus::Completed);
    // Initial turn skipped observe (0), then launch_app mutated GUI -> step 2 auto-observed once!
    assert_eq!(obs_calls.load(Ordering::SeqCst), 1);

    let _ = std::fs::remove_dir_all(&tmp);
}

#[tokio::test]
async fn m1_user_steer_injected_mid_run_and_recorded() {
    let tmp = std::env::temp_dir().join(format!("mh_m1_steer_{}", Uuid::new_v4()));
    let store = TrajectoryStore::new(&tmp);
    let (tx, _rx) = broadcast::channel(64);
    let (steer_tx, steer_rx) = tokio::sync::mpsc::unbounded_channel();
    let saw_steer = Arc::new(Mutex::new(false));

    let runner = AgentRunner::new(
        AgentConfig {
            profile: HarnessProfile::Assistant,
            observe_mode: ObserveMode::Lazy,
            settle_delay_ms: 0,
            capture_screenshots: false,
            ..Default::default()
        },
        Arc::new(CountingObserveDevice {
            observe_calls: Arc::new(AtomicUsize::new(0)),
            action_calls: Arc::new(AtomicUsize::new(0)),
            vdisplay_calls: Arc::new(AtomicUsize::new(0)),
        }),
        Arc::new(SteerCheckModel {
            step: AtomicUsize::new(0),
            steer_tx: Arc::new(Mutex::new(Some(steer_tx))),
            saw_steer: saw_steer.clone(),
        }),
        Arc::new(PolicyEngine::new(PolicyConfig::default())),
        store.clone(),
        Arc::new(ApprovalBroker::new()),
        tx,
    );

    let res = runner
        .run_with_options_and_steer(
            "帮我查天气",
            RunOptions::default(),
            Some(steer_rx),
            CancellationToken::new(),
        )
        .await
        .unwrap();
    assert_eq!(res.status, SessionStatus::Completed);
    assert!(*saw_steer.lock().await);

    let events = store.load_events(&res.session_id).await.unwrap();
    assert!(events.iter().any(|e| matches!(
        &e.event,
        HarnessEvent::UserSteered { text, .. } if text == "改搜北京明天天气"
    )));

    let _ = std::fs::remove_dir_all(&tmp);
}

#[tokio::test]
async fn m1_virtual_display_with_concurrent_assistant_chat_no_deadlock() {
    let tmp = std::env::temp_dir().join(format!("mh_m1_conc_{}", Uuid::new_v4()));
    let store = TrajectoryStore::new(&tmp);
    let (tx, _rx) = broadcast::channel(64);
    let locks = DeviceResourceLocks::default();
    let vd_calls = Arc::new(AtomicUsize::new(0));

    let gui_runner = AgentRunner::new(
        AgentConfig {
            profile: HarnessProfile::Full,
            settle_delay_ms: 0,
            capture_screenshots: false,
            ..Default::default()
        },
        Arc::new(CountingObserveDevice {
            observe_calls: Arc::new(AtomicUsize::new(0)),
            action_calls: Arc::new(AtomicUsize::new(0)),
            vdisplay_calls: vd_calls.clone(),
        }),
        Arc::new(GuiAutoThenDoneModel {
            step: AtomicUsize::new(0),
        }),
        Arc::new(PolicyEngine::new(PolicyConfig::default())),
        store.clone(),
        Arc::new(ApprovalBroker::new()),
        tx.clone(),
    )
    .with_resource_locks(locks.clone());

    let chat_runner = AgentRunner::new(
        AgentConfig {
            profile: HarnessProfile::Assistant,
            observe_mode: ObserveMode::Auto,
            settle_delay_ms: 0,
            capture_screenshots: false,
            ..Default::default()
        },
        Arc::new(CountingObserveDevice {
            observe_calls: Arc::new(AtomicUsize::new(0)),
            action_calls: Arc::new(AtomicUsize::new(0)),
            vdisplay_calls: vd_calls.clone(),
        }),
        Arc::new(PlainAnswerModel {
            answer: "并发问答没被阻塞".into(),
            saw_unobserved_notice: Arc::new(Mutex::new(false)),
        }),
        Arc::new(PolicyEngine::new(PolicyConfig::default())),
        store,
        Arc::new(ApprovalBroker::new()),
        tx,
    )
    .with_resource_locks(locks);

    let (gui_res, chat_res) = tokio::join!(
        gui_runner.run_with_options(
            "后台开个虚拟屏打开设置",
            RunOptions {
                virtual_display: true,
                ..Default::default()
            },
            CancellationToken::new(),
        ),
        chat_runner.run("顺便回答一个日常问题", CancellationToken::new()),
    );

    assert_eq!(gui_res.unwrap().status, SessionStatus::Completed);
    let chat = chat_res.unwrap();
    assert_eq!(chat.status, SessionStatus::Completed);
    assert_eq!(chat.summary, "并发问答没被阻塞");
    assert_eq!(vd_calls.load(Ordering::SeqCst), 1);

    let _ = std::fs::remove_dir_all(&tmp);
}

#[test]
fn m1_observe_mode_parse_and_roundtrip() {
    assert_eq!(ObserveMode::parse("auto"), Some(ObserveMode::Auto));
    assert_eq!(ObserveMode::parse("always"), Some(ObserveMode::Always));
    assert_eq!(ObserveMode::parse("eager"), Some(ObserveMode::Always));
    assert_eq!(ObserveMode::parse("lazy"), Some(ObserveMode::Lazy));
    assert_eq!(ObserveMode::parse("on_demand"), Some(ObserveMode::Lazy));
    assert_eq!(ObserveMode::parse("unknown"), None);
    assert_eq!(ObserveMode::Auto.as_str(), "auto");
    assert_eq!(ObserveMode::Always.as_str(), "always");
    assert_eq!(ObserveMode::Lazy.as_str(), "lazy");
}

struct PrivacyAppDevice {
    pkg: String,
    node_text: String,
}

#[async_trait]
impl DeviceBackend for PrivacyAppDevice {
    async fn device_info(&self) -> Result<DeviceInfo> {
        Ok(DeviceInfo {
            model: "Pixel Privacy".into(),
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
    async fn list_packages(&self) -> Result<Vec<String>> {
        Ok(vec![self.pkg.clone()])
    }
    async fn observe(&self, _capture_screenshot: bool) -> Result<UiSnapshot> {
        Ok(UiSnapshot {
            foreground_package: self.pkg.clone(),
            foreground_activity: ".VaultActivity".into(),
            screen: ScreenSize::default(),
            display_id: 0,
            rotation: 0,
            screen_on: true,
            screen_locked: false,
            keyboard_visible: false,
            nodes: vec![UiNode {
                id: 1,
                class_short: "TextView".into(),
                text: self.node_text.clone(),
                content_desc: String::new(),
                resource_id: "secret".into(),
                bounds: Bounds {
                    left: 10,
                    top: 10,
                    right: 200,
                    bottom: 60,
                },
                norm_bounds: [9, 4, 185, 25],
                clickable: false,
                long_clickable: false,
                scrollable: false,
                checkable: false,
                checked: false,
                editable: false,
                focused: false,
                password: false,
                enabled: true,
            }],
            state_hash: "priv_hash_raw".into(),
            capture_ms: 3,
            screenshot_png: Some(vec![0x89, b'P', b'N', b'G', 1, 2, 3, 4]),
            screenshot_mime: Some("image/png".into()),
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

struct CaptureSeenTextModel {
    seen_texts: Arc<Mutex<Vec<String>>>,
}

#[async_trait]
impl ModelProvider for CaptureSeenTextModel {
    fn model_name(&self) -> &str {
        "m2-capture-seen-mock"
    }
    async fn chat(
        &self,
        messages: &[ChatMessage],
        _tools: &[ToolDefinition],
    ) -> Result<ModelResponse> {
        let joined: String = messages
            .iter()
            .filter_map(|m| m.content.as_ref().map(|c| c.combined_text()))
            .collect::<Vec<_>>()
            .join("\n---\n");
        self.seen_texts.lock().await.push(joined);
        Ok(ModelResponse {
            content: None,
            reasoning_content: None,
            tool_calls: vec![ToolCall {
                id: "m2_done_seen".into(),
                kind: "function".into(),
                function: FunctionCall {
                    name: "done".into(),
                    arguments: r#"{"summary":"已完成安全检查"}"#.into(),
                },
            }],
            usage: TokenUsage::default(),
        })
    }
}

struct WebFetchSsrfAgentModel {
    step: AtomicUsize,
    saw_blocked: Arc<Mutex<bool>>,
}

#[async_trait]
impl ModelProvider for WebFetchSsrfAgentModel {
    fn model_name(&self) -> &str {
        "m2-ssrf-mock"
    }
    async fn chat(
        &self,
        messages: &[ChatMessage],
        tools: &[ToolDefinition],
    ) -> Result<ModelResponse> {
        assert!(tools.iter().any(|t| t.function.name == "web_fetch"));
        assert!(tools.iter().any(|t| t.function.name == "web_search"));
        let s = self.step.fetch_add(1, Ordering::SeqCst);
        if s == 0 {
            return Ok(ModelResponse {
                content: None,
                reasoning_content: None,
                tool_calls: vec![ToolCall {
                    id: "m2_wf_ssrf".into(),
                    kind: "function".into(),
                    function: FunctionCall {
                        name: "web_fetch".into(),
                        arguments: r#"{"url":"http://127.0.0.1:18080/api/config"}"#.into(),
                    },
                }],
                usage: TokenUsage::default(),
            });
        }
        let tool_msg = messages
            .iter()
            .rev()
            .find(|m| m.role == "tool")
            .and_then(|m| m.content.as_ref().and_then(|c| c.as_text()))
            .unwrap_or("");
        if tool_msg.contains("Blocked") && tool_msg.contains("SSRF") {
            *self.saw_blocked.lock().await = true;
        }
        Ok(ModelResponse {
            content: Some("内网抓取已被策略拦截".into()),
            reasoning_content: None,
            tool_calls: vec![],
            usage: TokenUsage::default(),
        })
    }
}

#[tokio::test]
async fn m2_privacy_blocked_package_blocks_ui_tree_and_screenshot() {
    let tmp = std::env::temp_dir().join(format!("mh_m2_priv_{}", Uuid::new_v4()));
    let store = TrajectoryStore::new(&tmp);
    let (tx, _rx) = broadcast::channel(32);
    let seen = Arc::new(Mutex::new(Vec::new()));

    let runner = AgentRunner::new(
        AgentConfig {
            profile: HarnessProfile::Full,
            capture_screenshots: true,
            settle_delay_ms: 0,
            ..Default::default()
        },
        Arc::new(PrivacyAppDevice {
            pkg: "com.agilebits.onepassword".into(),
            node_text: "MasterVaultSecret=XYZ987".into(),
        }),
        Arc::new(CaptureSeenTextModel {
            seen_texts: seen.clone(),
        }),
        Arc::new(PolicyEngine::new(PolicyConfig::default())),
        store.clone(),
        Arc::new(ApprovalBroker::new()),
        tx,
    );

    let res = runner
        .run("读取当前屏幕密码", CancellationToken::new())
        .await
        .unwrap();
    assert_eq!(res.status, SessionStatus::Completed);

    let prompt_seen = seen.lock().await.join("\n");
    assert!(!prompt_seen.contains("MasterVaultSecret"), "leaked={}", prompt_seen);
    assert!(prompt_seen.contains("Privacy Guard Active"));

    let events = store.load_events(&res.session_id).await.unwrap();
    for ev in &events {
        if let HarnessEvent::StepObserved {
            ui_text,
            screenshot_file,
            node_count,
            ..
        } = &ev.event
        {
            assert!(!ui_text.contains("MasterVaultSecret"));
            assert_eq!(*node_count, 0);
            assert!(screenshot_file.is_none());
        }
    }
    let _ = std::fs::remove_dir_all(&tmp);
}

#[tokio::test]
async fn m2_redact_pii_before_llm_sanitizes_screen_secrets() {
    let tmp = std::env::temp_dir().join(format!("mh_m2_pii_{}", Uuid::new_v4()));
    let store = TrajectoryStore::new(&tmp);
    let (tx, _rx) = broadcast::channel(32);
    let seen = Arc::new(Mutex::new(Vec::new()));

    let runner = AgentRunner::new(
        AgentConfig {
            profile: HarnessProfile::Full,
            capture_screenshots: false,
            settle_delay_ms: 0,
            ..Default::default()
        },
        Arc::new(PrivacyAppDevice {
            pkg: "com.android.messaging".into(),
            node_text: "验证码 654321，密钥 sk-secret12345678".into(),
        }),
        Arc::new(CaptureSeenTextModel {
            seen_texts: seen.clone(),
        }),
        Arc::new(PolicyEngine::new(PolicyConfig {
            redact_pii_before_llm: true,
            ..Default::default()
        })),
        store,
        Arc::new(ApprovalBroker::new()),
        tx,
    );

    let res = runner.run("看下短信内容", CancellationToken::new()).await.unwrap();
    assert_eq!(res.status, SessionStatus::Completed);
    let prompt_seen = seen.lock().await.join("\n");
    assert!(!prompt_seen.contains("654321"), "leaked OTP={}", prompt_seen);
    assert!(!prompt_seen.contains("secret12345678"), "leaked key={}", prompt_seen);
    assert!(prompt_seen.contains("[REDACTED_CODE]"));
    assert!(prompt_seen.contains("sk-[REDACTED]"));

    let _ = std::fs::remove_dir_all(&tmp);
}

#[tokio::test]
async fn m2_web_fetch_ssrf_blocked_in_agent_loop() {
    let tmp = std::env::temp_dir().join(format!("mh_m2_wf_{}", Uuid::new_v4()));
    let store = TrajectoryStore::new(&tmp);
    let (tx, _rx) = broadcast::channel(32);
    let saw_blocked = Arc::new(Mutex::new(false));

    let runner = AgentRunner::new(
        AgentConfig {
            profile: HarnessProfile::Assistant,
            observe_mode: ObserveMode::Lazy,
            settle_delay_ms: 0,
            capture_screenshots: false,
            ..Default::default()
        },
        Arc::new(PrivacyAppDevice {
            pkg: "com.android.settings".into(),
            node_text: "ok".into(),
        }),
        Arc::new(WebFetchSsrfAgentModel {
            step: AtomicUsize::new(0),
            saw_blocked: saw_blocked.clone(),
        }),
        Arc::new(PolicyEngine::new(mh_policy::PolicyConfig {
            mode: mh_policy::PolicyMode::FullAuto,
            ..Default::default()
        })),
        store,
        Arc::new(ApprovalBroker::new()),
        tx,
    );

    let res = runner
        .run("抓取本地接口 http://127.0.0.1:18080/api/config", CancellationToken::new())
        .await
        .unwrap();
    assert_eq!(res.status, SessionStatus::Completed);
    assert!(*saw_blocked.lock().await);

    let _ = std::fs::remove_dir_all(&tmp);
}

struct M3CaptureModel {
    name: String,
    fail_with_error: Option<String>,
    called_count: Arc<AtomicUsize>,
    saw_parts: Arc<Mutex<bool>>,
    saw_spill: Arc<Mutex<bool>>,
    sys_msg_was_text: Arc<Mutex<bool>>,
}

#[async_trait]
impl ModelProvider for M3CaptureModel {
    fn model_name(&self) -> &str {
        &self.name
    }

    async fn chat(
        &self,
        messages: &[ChatMessage],
        _tools: &[ToolDefinition],
    ) -> Result<ModelResponse> {
        self.called_count.fetch_add(1, Ordering::SeqCst);
        if let Some(ref err_msg) = self.fail_with_error {
            anyhow::bail!("{}", err_msg);
        }
        if let Some(m0) = messages.first() {
            *self.sys_msg_was_text.lock().await =
                m0.role == "system" && matches!(m0.content, Some(mh_model::MessageContent::Text(_)));
        }
        let has_parts = messages.iter().any(|m| {
            m.role == "user"
                && matches!(
                    &m.content,
                    Some(mh_model::MessageContent::Parts(parts))
                        if parts.iter().any(|p| matches!(p, mh_model::ContentPart::ImageUrl { .. }))
                )
        });
        *self.saw_parts.lock().await = has_parts;
        let has_spill = messages.iter().any(|m| {
            m.content
                .as_ref()
                .map(|c| c.combined_text())
                .is_some_and(|t| t.contains("spill_id=") || t.contains("read_spilled_output"))
        });
        *self.saw_spill.lock().await = has_spill;
        Ok(ModelResponse {
            content: Some(format!("answered by {}", self.name)),
            reasoning_content: None,
            tool_calls: vec![],
            usage: TokenUsage::default(),
        })
    }
}

#[tokio::test]
async fn m3_image_attachment_builds_multimodal_user_parts_and_saves_file() {
    let tmp = std::env::temp_dir().join(format!("mh_m3_img_{}", Uuid::new_v4()));
    let store = TrajectoryStore::new(&tmp);
    let (tx, _rx) = broadcast::channel(32);
    let called = Arc::new(AtomicUsize::new(0));
    let saw_parts = Arc::new(Mutex::new(false));
    let sys_text = Arc::new(Mutex::new(false));

    let runner = AgentRunner::new(
        AgentConfig {
            profile: HarnessProfile::Assistant,
            observe_mode: ObserveMode::Lazy,
            settle_delay_ms: 0,
            ..Default::default()
        },
        Arc::new(CountingObserveDevice {
            observe_calls: Arc::new(AtomicUsize::new(0)),
            action_calls: Arc::new(AtomicUsize::new(0)),
            vdisplay_calls: Arc::new(AtomicUsize::new(0)),
        }),
        Arc::new(M3CaptureModel {
            name: "gpt-6.1-sol".into(),
            fail_with_error: None,
            called_count: called.clone(),
            saw_parts: saw_parts.clone(),
            saw_spill: Arc::new(Mutex::new(false)),
            sys_msg_was_text: sys_text.clone(),
        }),
        Arc::new(PolicyEngine::new(PolicyConfig::default())),
        store.clone(),
        Arc::new(ApprovalBroker::new()),
        tx,
    );

    let res = runner
        .run_with_options(
            "帮我看看这张图",
            RunOptions {
                attachments: vec![TaskAttachment {
                    name: "receipt.png".into(),
                    mime_type: "image/png".into(),
                    data_base64: Some("iVBORw0KGgo=".into()),
                    text_content: None,
                }],
                ..Default::default()
            },
            CancellationToken::new(),
        )
        .await
        .unwrap();

    assert_eq!(res.status, SessionStatus::Completed);
    assert_eq!(called.load(Ordering::SeqCst), 1);
    assert!(*saw_parts.lock().await);
    assert!(*sys_text.lock().await);
    let saved_path = store
        .session_dir(&res.session_id)
        .join("attachments")
        .join("0_receipt.png");
    assert!(saved_path.exists(), "missing {:?}", saved_path);

    let _ = std::fs::remove_dir_all(&tmp);
}

#[tokio::test]
async fn m3_text_attachment_saves_and_spills_when_oversized() {
    let tmp = std::env::temp_dir().join(format!("mh_m3_txt_{}", Uuid::new_v4()));
    let store = TrajectoryStore::new(&tmp);
    let (tx, _rx) = broadcast::channel(32);
    let saw_spill = Arc::new(Mutex::new(false));

    let runner = AgentRunner::new(
        AgentConfig {
            profile: HarnessProfile::Assistant,
            observe_mode: ObserveMode::Lazy,
            max_inline_tool_chars: 1000,
            settle_delay_ms: 0,
            ..Default::default()
        },
        Arc::new(CountingObserveDevice {
            observe_calls: Arc::new(AtomicUsize::new(0)),
            action_calls: Arc::new(AtomicUsize::new(0)),
            vdisplay_calls: Arc::new(AtomicUsize::new(0)),
        }),
        Arc::new(M3CaptureModel {
            name: "deepseek-v4-flash".into(),
            fail_with_error: None,
            called_count: Arc::new(AtomicUsize::new(0)),
            saw_parts: Arc::new(Mutex::new(false)),
            saw_spill: saw_spill.clone(),
            sys_msg_was_text: Arc::new(Mutex::new(false)),
        }),
        Arc::new(PolicyEngine::new(PolicyConfig::default())),
        store.clone(),
        Arc::new(ApprovalBroker::new()),
        tx,
    );

    let big_log = (0..220)
        .map(|i| format!("01-01 12:00:00.{} W LogTag: crash stack frame {}\n", i, i))
        .collect::<String>();
    let res = runner
        .run_with_options(
            "分析这份日志原因",
            RunOptions {
                attachments: vec![TaskAttachment {
                    name: "../evil/crash.log".into(),
                    mime_type: "text/plain".into(),
                    data_base64: None,
                    text_content: Some(big_log),
                }],
                ..Default::default()
            },
            CancellationToken::new(),
        )
        .await
        .unwrap();

    assert_eq!(res.status, SessionStatus::Completed);
    assert!(*saw_spill.lock().await);
    let att_dir = store.session_dir(&res.session_id).join("attachments");
    let entries: Vec<_> = std::fs::read_dir(&att_dir)
        .unwrap()
        .filter_map(|e| e.ok())
        .collect();
    assert_eq!(entries.len(), 1);
    assert!(!entries[0].file_name().to_string_lossy().contains(".."));

    let _ = std::fs::remove_dir_all(&tmp);
}

#[tokio::test]
async fn m3_vision_model_auto_routes_when_primary_model_is_text_only() {
    let tmp = std::env::temp_dir().join(format!("mh_m3_vis_{}", Uuid::new_v4()));
    let store = TrajectoryStore::new(&tmp);
    let (tx, _rx) = broadcast::channel(32);
    let primary_calls = Arc::new(AtomicUsize::new(0));
    let vision_calls = Arc::new(AtomicUsize::new(0));
    let saw_parts = Arc::new(Mutex::new(false));
    let seen_spec = Arc::new(Mutex::new(String::new()));

    let vision_calls_c = vision_calls.clone();
    let saw_parts_c = saw_parts.clone();
    let seen_spec_c = seen_spec.clone();
    let factory: crate::ModelFactory = Arc::new(move |spec: &str| {
        if let Ok(mut g) = seen_spec_c.try_lock() {
            *g = spec.to_string();
        }
        Ok(Arc::new(M3CaptureModel {
            name: "gpt-5.4".into(),
            fail_with_error: None,
            called_count: vision_calls_c.clone(),
            saw_parts: saw_parts_c.clone(),
            saw_spill: Arc::new(Mutex::new(false)),
            sys_msg_was_text: Arc::new(Mutex::new(false)),
        }))
    });

    let runner = AgentRunner::new(
        AgentConfig {
            profile: HarnessProfile::Assistant,
            observe_mode: ObserveMode::Lazy,
            vision_model: "openai:gpt-5.4".into(),
            settle_delay_ms: 0,
            ..Default::default()
        },
        Arc::new(CountingObserveDevice {
            observe_calls: Arc::new(AtomicUsize::new(0)),
            action_calls: Arc::new(AtomicUsize::new(0)),
            vdisplay_calls: Arc::new(AtomicUsize::new(0)),
        }),
        Arc::new(M3CaptureModel {
            name: "deepseek-v4-flash".into(),
            fail_with_error: None,
            called_count: primary_calls.clone(),
            saw_parts: Arc::new(Mutex::new(false)),
            saw_spill: Arc::new(Mutex::new(false)),
            sys_msg_was_text: Arc::new(Mutex::new(false)),
        }),
        Arc::new(PolicyEngine::new(PolicyConfig::default())),
        store,
        Arc::new(ApprovalBroker::new()),
        tx,
    )
    .with_model_factory(factory);

    let res = runner
        .run_with_options(
            "提取图中金额",
            RunOptions {
                attachments: vec![TaskAttachment {
                    name: "bill.jpg".into(),
                    mime_type: "image/jpeg".into(),
                    data_base64: Some("/9j/4AAQ".into()),
                    text_content: None,
                }],
                ..Default::default()
            },
            CancellationToken::new(),
        )
        .await
        .unwrap();

    assert_eq!(res.status, SessionStatus::Completed);
    assert_eq!(res.summary, "answered by gpt-5.4");
    assert_eq!(primary_calls.load(Ordering::SeqCst), 0);
    assert_eq!(vision_calls.load(Ordering::SeqCst), 1);
    assert!(*saw_parts.lock().await);
    assert_eq!(seen_spec.lock().await.as_str(), "openai:gpt-5.4");

    let _ = std::fs::remove_dir_all(&tmp);
}

#[tokio::test]
async fn m3_vision_model_runtime_error_fallback_retries_vision_model() {
    let tmp = std::env::temp_dir().join(format!("mh_m3_fb_{}", Uuid::new_v4()));
    let store = TrajectoryStore::new(&tmp);
    let (tx, _rx) = broadcast::channel(32);
    let primary_calls = Arc::new(AtomicUsize::new(0));
    let vision_calls = Arc::new(AtomicUsize::new(0));
    let saw_parts = Arc::new(Mutex::new(false));

    let vision_calls_c = vision_calls.clone();
    let saw_parts_c = saw_parts.clone();
    let factory: crate::ModelFactory = Arc::new(move |_spec: &str| {
        Ok(Arc::new(M3CaptureModel {
            name: "gemini-2.5-pro".into(),
            fail_with_error: None,
            called_count: vision_calls_c.clone(),
            saw_parts: saw_parts_c.clone(),
            saw_spill: Arc::new(Mutex::new(false)),
            sys_msg_was_text: Arc::new(Mutex::new(false)),
        }))
    });

    let runner = AgentRunner::new(
        AgentConfig {
            profile: HarnessProfile::Assistant,
            observe_mode: ObserveMode::Lazy,
            vision_model: "gemini-2.5-pro".into(),
            settle_delay_ms: 0,
            ..Default::default()
        },
        Arc::new(CountingObserveDevice {
            observe_calls: Arc::new(AtomicUsize::new(0)),
            action_calls: Arc::new(AtomicUsize::new(0)),
            vdisplay_calls: Arc::new(AtomicUsize::new(0)),
        }),
        Arc::new(M3CaptureModel {
            name: "custom-multimodal-model".into(),
            fail_with_error: Some("image input unsupported on this endpoint".into()),
            called_count: primary_calls.clone(),
            saw_parts: Arc::new(Mutex::new(false)),
            saw_spill: Arc::new(Mutex::new(false)),
            sys_msg_was_text: Arc::new(Mutex::new(false)),
        }),
        Arc::new(PolicyEngine::new(PolicyConfig::default())),
        store,
        Arc::new(ApprovalBroker::new()),
        tx,
    )
    .with_model_factory(factory);

    let res = runner
        .run_with_options(
            "看看图里有什么",
            RunOptions {
                attachments: vec![TaskAttachment {
                    name: "img.png".into(),
                    mime_type: "image/png".into(),
                    data_base64: Some("AAAA".into()),
                    text_content: None,
                }],
                ..Default::default()
            },
            CancellationToken::new(),
        )
        .await
        .unwrap();

    assert_eq!(res.status, SessionStatus::Completed);
    assert_eq!(res.summary, "answered by gemini-2.5-pro");
    assert_eq!(primary_calls.load(Ordering::SeqCst), 1);
    assert_eq!(vision_calls.load(Ordering::SeqCst), 1);
    assert!(*saw_parts.lock().await);

    let _ = std::fs::remove_dir_all(&tmp);
}

#[test]
fn m3_model_likely_supports_vision_heuristic() {
    assert!(!crate::model_likely_supports_vision("deepseek-v4-flash"));
    assert!(!crate::model_likely_supports_vision("deepseek-chat"));
    assert!(!crate::model_likely_supports_vision("deepseek-reasoner"));
    assert!(crate::model_likely_supports_vision("deepseek-vl2"));
    assert!(crate::model_likely_supports_vision("gpt-4o"));
    assert!(crate::model_likely_supports_vision("gpt-5.4"));
    assert!(crate::model_likely_supports_vision("gpt-6.1-sol"));
    assert!(crate::model_likely_supports_vision("claude-sonnet-5-5"));
    assert!(crate::model_likely_supports_vision("gemini-2.5-pro"));
    assert!(crate::model_likely_supports_vision("qwen-vl-max"));
    assert!(!crate::model_likely_supports_vision(""));
}

enum DisplaySetup {
    Ready,
    Error,
    Zero,
    Inactive,
    Pending(Arc<tokio::sync::Notify>),
}

struct DualScreenBarrierDevice {
    setup: Mutex<DisplaySetup>,
    barrier: Arc<tokio::sync::Barrier>,
    observed_targets: Arc<Mutex<Vec<mh_android::DisplayTarget>>>,
    acted_targets: Arc<Mutex<Vec<(mh_android::DisplayTarget, String)>>>,
}

#[async_trait]
impl DeviceBackend for DualScreenBarrierDevice {
    async fn device_info(&self) -> Result<DeviceInfo> {
        HugeSystemDevice.device_info().await
    }
    async fn list_packages(&self) -> Result<Vec<String>> {
        HugeSystemDevice.list_packages().await
    }
    async fn observe(&self, capture_screenshot: bool) -> Result<UiSnapshot> {
        self.observe_on(mh_android::DisplayTarget::Main, capture_screenshot)
            .await
    }
    async fn observe_on(
        &self,
        target: mh_android::DisplayTarget,
        _capture_screenshot: bool,
    ) -> Result<UiSnapshot> {
        self.observed_targets.lock().await.push(target);
        if self.observed_targets.lock().await.len() <= 2 {
            // Both Main & VirtualDisplay initial observations must reach this barrier concurrently.
            let _ = tokio::time::timeout(Duration::from_secs(3), self.barrier.wait()).await;
        }
        Ok(UiSnapshot {
            foreground_package: if target.is_virtual() {
                "com.android.settings".into()
            } else {
                "com.android.launcher".into()
            },
            foreground_activity: ".Main".into(),
            screen: ScreenSize::default(),
            display_id: target.display_id(),
            rotation: 0,
            screen_on: true,
            screen_locked: false,
            keyboard_visible: false,
            nodes: vec![],
            state_hash: format!("hash_disp_{}", target.display_id()),
            capture_ms: 2,
            screenshot_png: None,
            screenshot_mime: None,
            som_annotated: false,
            som_marks: Vec::new(),
        })
    }
    async fn execute_action(&self, action: &GuiAction, snap: &UiSnapshot) -> Result<String> {
        self.execute_action_on(mh_android::DisplayTarget::Main, action, snap)
            .await
    }
    async fn execute_action_on(
        &self,
        target: mh_android::DisplayTarget,
        action: &GuiAction,
        _snap: &UiSnapshot,
    ) -> Result<String> {
        self.acted_targets
            .lock()
            .await
            .push((target, action.action_signature()));
        Ok(format!("acted_on_{}", target.display_id()))
    }
    async fn run_shell(&self, _cmd: &str, _as_root: bool) -> Result<String> {
        Ok(String::new())
    }
    async fn ensure_virtual_display(
        &self,
        _width: Option<u32>,
        _height: Option<u32>,
        _dpi: Option<u32>,
    ) -> Result<mh_android::VirtualDisplayInfo> {
        // Only the first attempt is faulted. A retry must get the same lock and succeed.
        let setup = std::mem::replace(&mut *self.setup.lock().await, DisplaySetup::Ready);
        let (active, display_id) = match setup {
            DisplaySetup::Ready => (true, 2),
            DisplaySetup::Error => anyhow::bail!("mock backend failure"),
            DisplaySetup::Zero => (true, 0),
            DisplaySetup::Inactive => (false, 2),
            DisplaySetup::Pending(entered) => {
                entered.notify_one();
                std::future::pending().await
            }
        };
        Ok(mh_android::VirtualDisplayInfo {
            active,
            display_id,
            width: 1080,
            height: 2400,
            dpi: 420,
            flags: 0,
            tier: 1,
        })
    }
}

struct TapThenDoneModel {
    step: AtomicUsize,
}

#[async_trait]
impl ModelProvider for TapThenDoneModel {
    fn model_name(&self) -> &str {
        "mock-tap-then-done"
    }
    async fn chat(
        &self,
        _messages: &[ChatMessage],
        _tools: &[ToolDefinition],
    ) -> Result<ModelResponse> {
        let cur = self.step.fetch_add(1, Ordering::SeqCst);
        let tc = if cur == 0 {
            ToolCall {
                id: "tap_1".into(),
                kind: "function".into(),
                function: FunctionCall {
                    name: "tap".into(),
                    arguments: r#"{"x":500,"y":500}"#.into(),
                },
            }
        } else {
            ToolCall {
                id: "done_1".into(),
                kind: "function".into(),
                function: FunctionCall {
                    name: "done".into(),
                    arguments: r#"{"summary":"dual screen ok"}"#.into(),
                },
            }
        };
        Ok(ModelResponse {
            content: None,
            reasoning_content: None,
            tool_calls: vec![tc],
            usage: TokenUsage::default(),
        })
    }
}

#[tokio::test]
async fn m1_virtual_start_error() {
    check_virtual_start(DisplaySetup::Error, false).await;
}

#[tokio::test]
async fn m1_virtual_start_zero() {
    check_virtual_start(DisplaySetup::Zero, false).await;
}

#[tokio::test]
async fn m1_virtual_start_inactive() {
    check_virtual_start(DisplaySetup::Inactive, false).await;
}

#[tokio::test]
async fn m1_virtual_start_cancel_creating() {
    check_virtual_start(DisplaySetup::Pending(Arc::default()), false).await;
}

#[tokio::test]
async fn m1_virtual_start_cancel_waiting() {
    check_virtual_start(DisplaySetup::Ready, true).await;
}

async fn check_virtual_start(setup: DisplaySetup, cancel_waiter: bool) {
    let tmp = std::env::temp_dir().join(format!("mh_start_{}", Uuid::new_v4()));
    let store = TrajectoryStore::new(&tmp);
    let locks = DeviceResourceLocks::default();
    let cancel = CancellationToken::new();
    let expected = match &setup {
        DisplaySetup::Pending(entered) => {
            let entered = entered.clone();
            let token = cancel.clone();
            tokio::spawn(async move {
                entered.notified().await;
                token.cancel();
            });
            SessionStatus::Cancelled
        }
        DisplaySetup::Ready => SessionStatus::Cancelled,
        _ => SessionStatus::Failed,
    };
    let device = Arc::new(DualScreenBarrierDevice {
        setup: Mutex::new(setup),
        barrier: Arc::new(tokio::sync::Barrier::new(1)),
        observed_targets: Arc::default(),
        acted_targets: Arc::default(),
    });
    let model = Arc::new(TapThenDoneModel {
        step: AtomicUsize::new(0),
    });
    let (tx, mut events) = broadcast::channel(32);
    let runner = AgentRunner::new(
        AgentConfig {
            profile: HarnessProfile::Full,
            settle_delay_ms: 0,
            capture_screenshots: false,
            ..Default::default()
        },
        device.clone(),
        model.clone(),
        Arc::new(PolicyEngine::new(PolicyConfig::default())),
        store.clone(),
        Arc::new(ApprovalBroker::new()),
        tx,
    )
    .with_resource_locks(locks.clone());
    let run = |token| {
        tokio::time::timeout(
            Duration::from_secs(3),
            runner.run_with_options(
                "后台任务",
                RunOptions {
                    virtual_display: true,
                    ..Default::default()
                },
                token,
            ),
        )
    };
    let held = if cancel_waiter {
        let guard = locks.virtual_display_lock.lock().await;
        let token = cancel.clone();
        let mut started = events.resubscribe();
        tokio::spawn(async move {
            if let Ok(event) = started.recv().await {
                assert!(matches!(event.event, HarnessEvent::SessionStarted { .. }));
                token.cancel();
            }
        });
        Some(guard)
    } else {
        None
    };
    let result = run(cancel).await.unwrap().unwrap();
    drop(held);
    assert_eq!(device.observed_targets.lock().await.as_slice(), &[]);
    assert!(device.acted_targets.lock().await.is_empty());
    assert_eq!(model.step.load(Ordering::SeqCst), 0);
    assert_eq!(result.status, expected);
    assert!(result.summary.contains("虚拟屏"));
    assert_eq!(result.total_steps, 0);
    assert!(matches!(
        events.try_recv().unwrap().event,
        HarnessEvent::SessionStarted { .. }
    ));
    assert!(matches!(
        events.try_recv().unwrap().event,
        HarnessEvent::SessionFinished { status, .. } if status == expected
    ));
    assert_eq!(
        store.read_meta(&result.session_id).await.unwrap().status,
        expected
    );

    assert_eq!(
        run(CancellationToken::new()).await.unwrap().unwrap().status,
        SessionStatus::Completed
    );
    let observations = device.observed_targets.lock().await;
    assert!(!observations.is_empty());
    assert!(observations.iter().all(|t| *t == DisplayTarget::Virtual(2)));
    let actions = device.acted_targets.lock().await;
    assert_eq!(actions.len(), 1);
    assert_eq!(actions[0].0, DisplayTarget::Virtual(2));
    let _ = std::fs::remove_dir_all(tmp);
}

#[tokio::test]
async fn m1_v06_main_and_virtual_display_true_concurrency() {
    let tmp = std::env::temp_dir().join(format!("mh_m1_v06_dual_{}", Uuid::new_v4()));
    let store = TrajectoryStore::new(&tmp);
    let (tx, _rx) = broadcast::channel(64);
    let locks = DeviceResourceLocks::default();
    let observed = Arc::new(Mutex::new(Vec::new()));
    let acted = Arc::new(Mutex::new(Vec::new()));
    let device = Arc::new(DualScreenBarrierDevice {
        setup: Mutex::new(DisplaySetup::Ready),
        barrier: Arc::new(tokio::sync::Barrier::new(2)),
        observed_targets: observed.clone(),
        acted_targets: acted.clone(),
    });

    let make_runner = || {
        AgentRunner::new(
            AgentConfig {
                profile: HarnessProfile::Full,
                settle_delay_ms: 0,
                capture_screenshots: false,
                ..Default::default()
            },
            device.clone(),
            Arc::new(TapThenDoneModel {
                step: AtomicUsize::new(0),
            }),
            Arc::new(PolicyEngine::new(PolicyConfig::default())),
            store.clone(),
            Arc::new(ApprovalBroker::new()),
            tx.clone(),
        )
        .with_resource_locks(locks.clone())
    };

    let runner_main = make_runner();
    let runner_vd = make_runner();
    let (main_res, vd_res) = tokio::time::timeout(
        Duration::from_secs(4),
        async {
            tokio::join!(
                runner_main.run("主屏任务", CancellationToken::new()),
                runner_vd.run_with_options(
                    "虚拟屏后台任务",
                    RunOptions {
                        virtual_display: true,
                        ..Default::default()
                    },
                    CancellationToken::new(),
                ),
            )
        },
    )
    .await
    .expect("dual-screen GUI tasks must not deadlock on cross-screen lock");

    assert_eq!(main_res.unwrap().status, SessionStatus::Completed);
    assert_eq!(vd_res.unwrap().status, SessionStatus::Completed);

    let obs = observed.lock().await;
    assert!(obs.contains(&mh_android::DisplayTarget::Main));
    assert!(obs.contains(&mh_android::DisplayTarget::Virtual(2)));
    let acts = acted.lock().await;
    assert!(acts
        .iter()
        .any(|(t, _)| *t == mh_android::DisplayTarget::Main));
    assert!(acts
        .iter()
        .any(|(t, _)| *t == mh_android::DisplayTarget::Virtual(2)));

    let _ = std::fs::remove_dir_all(&tmp);
}

struct ClipboardSerialDevice {
    clip_in_flight: Arc<AtomicUsize>,
    max_clip_in_flight: Arc<AtomicUsize>,
}

#[async_trait]
impl DeviceBackend for ClipboardSerialDevice {
    async fn device_info(&self) -> Result<DeviceInfo> {
        HugeSystemDevice.device_info().await
    }
    async fn list_packages(&self) -> Result<Vec<String>> {
        HugeSystemDevice.list_packages().await
    }
    async fn observe(&self, capture_screenshot: bool) -> Result<UiSnapshot> {
        self.observe_on(mh_android::DisplayTarget::Main, capture_screenshot)
            .await
    }
    async fn observe_on(
        &self,
        target: mh_android::DisplayTarget,
        _capture_screenshot: bool,
    ) -> Result<UiSnapshot> {
        Ok(UiSnapshot {
            foreground_package: "com.example.editor".into(),
            foreground_activity: ".Main".into(),
            screen: ScreenSize::default(),
            display_id: target.display_id(),
            rotation: 0,
            screen_on: true,
            screen_locked: false,
            keyboard_visible: false,
            nodes: vec![],
            state_hash: format!("clip_hash_{}", target.display_id()),
            capture_ms: 1,
            screenshot_png: None,
            screenshot_mime: None,
            som_annotated: false,
            som_marks: Vec::new(),
        })
    }
    async fn execute_action(&self, action: &GuiAction, snap: &UiSnapshot) -> Result<String> {
        self.execute_action_on(mh_android::DisplayTarget::Main, action, snap)
            .await
    }
    async fn execute_action_on(
        &self,
        _target: mh_android::DisplayTarget,
        action: &GuiAction,
        _snap: &UiSnapshot,
    ) -> Result<String> {
        if matches!(action, GuiAction::TypeText { .. }) {
            let now_in = self.clip_in_flight.fetch_add(1, Ordering::SeqCst) + 1;
            self.max_clip_in_flight.fetch_max(now_in, Ordering::SeqCst);
            tokio::time::sleep(Duration::from_millis(40)).await;
            self.clip_in_flight.fetch_sub(1, Ordering::SeqCst);
        }
        Ok("typed".into())
    }
    async fn run_shell(&self, _cmd: &str, _as_root: bool) -> Result<String> {
        Ok(String::new())
    }
    async fn ensure_virtual_display(
        &self,
        _width: Option<u32>,
        _height: Option<u32>,
        _dpi: Option<u32>,
    ) -> Result<mh_android::VirtualDisplayInfo> {
        Ok(mh_android::VirtualDisplayInfo {
            active: true,
            display_id: 2,
            width: 1080,
            height: 2400,
            dpi: 420,
            flags: 0,
            tier: 1,
        })
    }
}

struct TypeThenDoneModel {
    step: AtomicUsize,
}

#[async_trait]
impl ModelProvider for TypeThenDoneModel {
    fn model_name(&self) -> &str {
        "mock-type-then-done"
    }
    async fn chat(
        &self,
        _messages: &[ChatMessage],
        _tools: &[ToolDefinition],
    ) -> Result<ModelResponse> {
        let cur = self.step.fetch_add(1, Ordering::SeqCst);
        let tc = if cur == 0 {
            ToolCall {
                id: "type_1".into(),
                kind: "function".into(),
                function: FunctionCall {
                    name: "type_text".into(),
                    arguments: r#"{"text":"你好世界","clear_first":false,"press_enter":false}"#
                        .into(),
                },
            }
        } else {
            ToolCall {
                id: "done_type".into(),
                kind: "function".into(),
                function: FunctionCall {
                    name: "done".into(),
                    arguments: r#"{"summary":"typed ok"}"#.into(),
                },
            }
        };
        Ok(ModelResponse {
            content: None,
            reasoning_content: None,
            tool_calls: vec![tc],
            usage: TokenUsage::default(),
        })
    }
}

#[tokio::test]
async fn m1_v06_clipboard_lock_serializes_dual_screen_paste() {
    let tmp = std::env::temp_dir().join(format!("mh_m1_v06_clip_{}", Uuid::new_v4()));
    let store = TrajectoryStore::new(&tmp);
    let (tx, _rx) = broadcast::channel(64);
    let locks = DeviceResourceLocks::default();
    let max_in_flight = Arc::new(AtomicUsize::new(0));
    let device = Arc::new(ClipboardSerialDevice {
        clip_in_flight: Arc::new(AtomicUsize::new(0)),
        max_clip_in_flight: max_in_flight.clone(),
    });

    let make_runner = || {
        AgentRunner::new(
            AgentConfig {
                profile: HarnessProfile::Full,
                settle_delay_ms: 0,
                capture_screenshots: false,
                ..Default::default()
            },
            device.clone(),
            Arc::new(TypeThenDoneModel {
                step: AtomicUsize::new(0),
            }),
            Arc::new(PolicyEngine::new(PolicyConfig::default())),
            store.clone(),
            Arc::new(ApprovalBroker::new()),
            tx.clone(),
        )
        .with_resource_locks(locks.clone())
    };

    let runner_main = make_runner();
    let runner_vd = make_runner();
    let (r1, r2) = tokio::join!(
        runner_main.run("主屏输入中文", CancellationToken::new()),
        runner_vd.run_with_options(
            "虚拟屏输入中文",
            RunOptions {
                virtual_display: true,
                ..Default::default()
            },
            CancellationToken::new(),
        ),
    );
    assert_eq!(r1.unwrap().status, SessionStatus::Completed);
    assert_eq!(r2.unwrap().status, SessionStatus::Completed);
    assert_eq!(max_in_flight.load(Ordering::SeqCst), 1);

    let _ = std::fs::remove_dir_all(&tmp);
}

struct CollisionAgentDevice;

#[async_trait]
impl DeviceBackend for CollisionAgentDevice {
    async fn device_info(&self) -> Result<DeviceInfo> {
        HugeSystemDevice.device_info().await
    }
    async fn list_packages(&self) -> Result<Vec<String>> {
        Ok(vec!["com.tencent.mm".into()])
    }
    async fn observe(&self, capture_screenshot: bool) -> Result<UiSnapshot> {
        self.observe_on(mh_android::DisplayTarget::Main, capture_screenshot)
            .await
    }
    async fn observe_on(
        &self,
        target: mh_android::DisplayTarget,
        _capture_screenshot: bool,
    ) -> Result<UiSnapshot> {
        Ok(UiSnapshot {
            foreground_package: if target.is_virtual() {
                "virtual_display".into()
            } else {
                "com.tencent.mm".into()
            },
            foreground_activity: ".ui.LauncherUI".into(),
            screen: ScreenSize::default(),
            display_id: target.display_id(),
            rotation: 0,
            screen_on: true,
            screen_locked: false,
            keyboard_visible: false,
            nodes: vec![],
            state_hash: "col".into(),
            capture_ms: 1,
            screenshot_png: None,
            screenshot_mime: None,
            som_annotated: false,
            som_marks: Vec::new(),
        })
    }
    async fn execute_action(&self, action: &GuiAction, snap: &UiSnapshot) -> Result<String> {
        self.execute_action_on(mh_android::DisplayTarget::Main, action, snap)
            .await
    }
    async fn execute_action_on(
        &self,
        target: mh_android::DisplayTarget,
        action: &GuiAction,
        _snap: &UiSnapshot,
    ) -> Result<String> {
        if target.is_virtual() {
            if let GuiAction::LaunchApp { query } = action {
                if query.contains("com.tencent.mm") {
                    anyhow::bail!(
                        "foreground collision: package 'com.tencent.mm' is currently active on Main Display (display 0)"
                    );
                }
            }
        }
        Ok("ok".into())
    }
    async fn run_shell(&self, _cmd: &str, _as_root: bool) -> Result<String> {
        Ok(String::new())
    }
    async fn ensure_virtual_display(
        &self,
        _width: Option<u32>,
        _height: Option<u32>,
        _dpi: Option<u32>,
    ) -> Result<mh_android::VirtualDisplayInfo> {
        Ok(mh_android::VirtualDisplayInfo {
            active: true,
            display_id: 2,
            width: 1080,
            height: 2400,
            dpi: 420,
            flags: 0,
            tier: 1,
        })
    }
}

struct CollisionLaunchModel {
    step: AtomicUsize,
}

#[async_trait]
impl ModelProvider for CollisionLaunchModel {
    fn model_name(&self) -> &str {
        "mock-collision"
    }
    async fn chat(
        &self,
        messages: &[ChatMessage],
        _tools: &[ToolDefinition],
    ) -> Result<ModelResponse> {
        let cur = self.step.fetch_add(1, Ordering::SeqCst);
        let tc = if cur == 0 {
            ToolCall {
                id: "launch_1".into(),
                kind: "function".into(),
                function: FunctionCall {
                    name: "launch_app".into(),
                    arguments: r#"{"query":"com.tencent.mm"}"#.into(),
                },
            }
        } else {
            let last = messages
                .last()
                .and_then(|m| m.content.as_ref())
                .and_then(|c| c.as_text())
                .unwrap_or_default();
            assert!(
                last.contains("foreground collision"),
                "expected collision warning in tool result, got: {}",
                last
            );
            ToolCall {
                id: "fail_1".into(),
                kind: "function".into(),
                function: FunctionCall {
                    name: "fail".into(),
                    arguments: r#"{"reason":"微信正在主屏使用中，已避免抢屏"}"#.into(),
                },
            }
        };
        Ok(ModelResponse {
            content: None,
            reasoning_content: None,
            tool_calls: vec![tc],
            usage: TokenUsage::default(),
        })
    }
}

#[tokio::test]
async fn m1_v06_virtual_display_launch_blocks_same_package_foreground_collision() {
    let tmp = std::env::temp_dir().join(format!("mh_m1_v06_col_{}", Uuid::new_v4()));
    let store = TrajectoryStore::new(&tmp);
    let (tx, _rx) = broadcast::channel(64);
    let runner = AgentRunner::new(
        AgentConfig {
            profile: HarnessProfile::Full,
            settle_delay_ms: 0,
            capture_screenshots: false,
            ..Default::default()
        },
        Arc::new(CollisionAgentDevice),
        Arc::new(CollisionLaunchModel {
            step: AtomicUsize::new(0),
        }),
        Arc::new(PolicyEngine::new(PolicyConfig::default())),
        store,
        Arc::new(ApprovalBroker::new()),
        tx,
    );

    let res = runner
        .run_with_options(
            "后台打开微信",
            RunOptions {
                virtual_display: true,
                ..Default::default()
            },
            CancellationToken::new(),
        )
        .await
        .unwrap();
    assert_eq!(res.status, SessionStatus::Failed);
    assert!(res.summary.contains("主屏"));

    let _ = std::fs::remove_dir_all(&tmp);
}

#[tokio::test]
async fn m4_v06_approval_broker_times_out_and_auto_denies() {
    let broker = ApprovalBroker::new();
    let cancel = CancellationToken::new();
    let outcome = broker
        .request_with_timeout(
            PendingApproval {
                request_id: "req_timeout_1".into(),
                session_id: "sess_bg_1".into(),
                step: 1,
                kind: "policy".into(),
                action: GuiAction::WakeScreen,
                reason: "Background approval timeout test".into(),
                risk: Some(RiskLevel::High),
                options: Vec::new(),
                scope_key: None,
            },
            &cancel,
            Some(std::time::Duration::from_millis(80)),
        )
        .await
        .expect("timed-out request returns auto-denied outcome");

    assert!(!outcome.approved);
    assert!(outcome
        .note
        .as_deref()
        .unwrap_or("")
        .contains("timed out"));
    assert!(broker.list_pending().await.is_empty());
}

struct M1SomMockDevice {
    som_calls: Arc<AtomicUsize>,
    step_phase: Arc<AtomicUsize>,
    privacy_pkg_mode: Arc<std::sync::atomic::AtomicBool>,
}

#[async_trait]
impl DeviceBackend for M1SomMockDevice {
    async fn device_info(&self) -> Result<DeviceInfo> {
        HugeSystemDevice.device_info().await
    }
    async fn list_packages(&self) -> Result<Vec<String>> {
        Ok(vec!["com.example.canvas".into(), "com.icbc".into()])
    }
    async fn observe(&self, capture_screenshot: bool) -> Result<UiSnapshot> {
        self.observe_on(mh_android::DisplayTarget::Main, capture_screenshot)
            .await
    }
    async fn observe_on(
        &self,
        _target: mh_android::DisplayTarget,
        capture_screenshot: bool,
    ) -> Result<UiSnapshot> {
        let is_priv = self.privacy_pkg_mode.load(Ordering::SeqCst);
        let phase = self.step_phase.load(Ordering::SeqCst);
        let pkg = if is_priv {
            "com.icbc"
        } else {
            "com.example.canvas"
        };
        let screen = ScreenSize {
            width: 1080,
            height: 2400,
        };
        let nodes = vec![UiNode {
            id: 1,
            class_short: "Button".into(),
            text: if phase == 0 { "打开菜单" } else { "图标按钮" }.into(),
            content_desc: String::new(),
            resource_id: "btn_1".into(),
            bounds: Bounds {
                left: 440,
                top: 200,
                right: 640,
                bottom: 300,
            },
            norm_bounds: [407, 83, 593, 125],
            clickable: true,
            long_clickable: false,
            scrollable: false,
            checkable: false,
            checked: false,
            editable: false,
            focused: false,
            password: false,
            enabled: true,
        }];
        Ok(UiSnapshot {
            foreground_package: pkg.into(),
            foreground_activity: ".Main".into(),
            screen,
            display_id: 0,
            rotation: 0,
            screen_on: true,
            screen_locked: false,
            keyboard_visible: false,
            nodes,
            state_hash: format!("m1_h_{}_{}", pkg, phase),
            capture_ms: 4,
            screenshot_png: if capture_screenshot {
                Some(vec![0x89, b'P', b'N', b'G', 1, 2, 3, 4])
            } else {
                None
            },
            screenshot_mime: if capture_screenshot {
                Some("image/png".into())
            } else {
                None
            },
            som_annotated: false,
            som_marks: Vec::new(),
        })
    }
    async fn observe_som_on(&self, target: mh_android::DisplayTarget) -> Result<UiSnapshot> {
        self.som_calls.fetch_add(1, Ordering::SeqCst);
        let mut snap = self.observe_on(target, true).await?;
        snap.som_marks = mh_android::select_som_marks(&snap.nodes, snap.screen);
        snap.som_annotated = !snap.som_marks.is_empty();
        snap.screenshot_png = Some(vec![0xFF, 0xD8, 0xFF, 0xE0, 0x53, 0x4F, 0x4D]);
        snap.screenshot_mime = Some("image/jpeg".into());
        Ok(snap)
    }
    async fn execute_action(&self, _action: &GuiAction, _snap: &UiSnapshot) -> Result<String> {
        self.step_phase.fetch_add(1, Ordering::SeqCst);
        Ok("ok".into())
    }
    async fn run_shell(&self, _cmd: &str, _as_root: bool) -> Result<String> {
        Ok(String::new())
    }
}

struct M1RoleModel {
    role_tag: &'static str,
    name: &'static str,
    log: Arc<Mutex<Vec<(String, String, bool, bool, bool)>>>,
    calls: Arc<AtomicUsize>,
}

#[async_trait]
impl ModelProvider for M1RoleModel {
    fn model_name(&self) -> &str {
        self.name
    }
    async fn chat(
        &self,
        messages: &[ChatMessage],
        _tools: &[ToolDefinition],
    ) -> Result<ModelResponse> {
        let idx = self.calls.fetch_add(1, Ordering::SeqCst);
        let sys_text = messages
            .first()
            .and_then(|m| m.content.as_ref())
            .and_then(|c| c.as_text())
            .unwrap_or_default()
            .to_string();
        let any_foreign_reasoning = messages
            .iter()
            .any(|m| m.role == "assistant" && m.reasoning_content.is_some());
        let any_image_parts = messages.iter().any(|m| {
            matches!(
                &m.content,
                Some(mh_model::MessageContent::Parts(parts))
                    if parts.iter().any(|p| matches!(p, mh_model::ContentPart::ImageUrl { .. }))
            )
        });
        let saw_som_prompt = messages.iter().any(|m| {
            m.content
                .as_ref()
                .map(|c| c.combined_text().contains("Set-of-Mark SoM Screenshot"))
                .unwrap_or(false)
        });
        self.log.lock().await.push((
            self.role_tag.to_string(),
            sys_text,
            any_foreign_reasoning,
            any_image_parts,
            saw_som_prompt,
        ));

        let (reasoning, tc) = match self.role_tag {
            "planner" => (
                Some("planner deep thought".to_string()),
                ToolCall {
                    id: format!("p_{}", idx),
                    kind: "function".into(),
                    function: FunctionCall {
                        name: "tap".into(),
                        arguments: r#"{"element_id":1}"#.into(),
                    },
                },
            ),
            "executor" if idx == 0 => (
                None,
                ToolCall {
                    id: "e_vis".into(),
                    kind: "function".into(),
                    function: FunctionCall {
                        name: "inspect_screen_visual".into(),
                        arguments: r#"{"reason":"识别图标"}"#.into(),
                    },
                },
            ),
            "vision" => (
                Some("vision eye reasoning".to_string()),
                ToolCall {
                    id: "v_tap".into(),
                    kind: "function".into(),
                    function: FunctionCall {
                        name: "tap_element".into(),
                        arguments: r#"{"mark_id":1}"#.into(),
                    },
                },
            ),
            _ => (
                None,
                ToolCall {
                    id: format!("e_done_{}", idx),
                    kind: "function".into(),
                    function: FunctionCall {
                        name: "done".into(),
                        arguments: r#"{"summary":"异构路由与SoM协同完成"}"#.into(),
                    },
                },
            ),
        };
        Ok(ModelResponse {
            content: None,
            reasoning_content: reasoning,
            tool_calls: vec![tc],
            usage: TokenUsage {
                prompt_tokens: 100,
                completion_tokens: 20,
                total_tokens: 120,
                prompt_cache_hit_tokens: 80,
                prompt_cache_miss_tokens: 20,
            },
        })
    }
}

#[tokio::test]
async fn m1_heterogeneous_routing_e2e_preserves_kv_prefix_and_records_role_stats() {
    let tmp = std::env::temp_dir().join(format!("mh_m1_route_e2e_{}", Uuid::new_v4()));
    let store = TrajectoryStore::new(&tmp);
    let (tx, mut rx) = broadcast::channel(64);
    let log = Arc::new(Mutex::new(Vec::new()));
    let planner_calls = Arc::new(AtomicUsize::new(0));
    let executor_calls = Arc::new(AtomicUsize::new(0));
    let vision_calls = Arc::new(AtomicUsize::new(0));
    let som_calls = Arc::new(AtomicUsize::new(0));

    let log_c = log.clone();
    let p_c = planner_calls.clone();
    let e_c = executor_calls.clone();
    let v_c = vision_calls.clone();
    let factory: crate::ModelFactory = Arc::new(move |spec: &str| {
        if spec.contains("v4-pro") {
            Ok(Arc::new(M1RoleModel {
                role_tag: "planner",
                name: "deepseek-v4-pro",
                log: log_c.clone(),
                calls: p_c.clone(),
            }))
        } else if spec.contains("flash") {
            Ok(Arc::new(M1RoleModel {
                role_tag: "executor",
                name: "deepseek-flash",
                log: log_c.clone(),
                calls: e_c.clone(),
            }))
        } else {
            Ok(Arc::new(M1RoleModel {
                role_tag: "vision",
                name: "gemini-4-neon",
                log: log_c.clone(),
                calls: v_c.clone(),
            }))
        }
    });

    let runner = AgentRunner::new(
        AgentConfig {
            profile: HarnessProfile::Full,
            observe_mode: ObserveMode::Always,
            enable_vision: false,
            enable_som_overlay: true,
            planner_model: "deepseek:deepseek-v4-pro".into(),
            executor_model: "deepseek:deepseek-flash".into(),
            vision_model: "gemini:gemini-4-neon".into(),
            settle_delay_ms: 0,
            stuck_threshold: 4,
            ..Default::default()
        },
        Arc::new(M1SomMockDevice {
            som_calls: som_calls.clone(),
            step_phase: Arc::new(AtomicUsize::new(0)),
            privacy_pkg_mode: Arc::new(std::sync::atomic::AtomicBool::new(false)),
        }),
        Arc::new(M1RoleModel {
            role_tag: "primary",
            name: "deepseek-flash",
            log: log.clone(),
            calls: Arc::new(AtomicUsize::new(0)),
        }),
        Arc::new(PolicyEngine::new(PolicyConfig::default())),
        store.clone(),
        Arc::new(ApprovalBroker::new()),
        tx,
    )
    .with_model_factory(factory);

    let res = runner
        .run("用异构快慢路由完成带视觉标注的任务", CancellationToken::new())
        .await
        .unwrap();
    assert_eq!(res.status, SessionStatus::Completed);
    assert_eq!(res.total_steps, 4);
    assert_eq!(planner_calls.load(Ordering::SeqCst), 1);
    assert_eq!(executor_calls.load(Ordering::SeqCst), 2);
    assert_eq!(vision_calls.load(Ordering::SeqCst), 1);
    assert_eq!(som_calls.load(Ordering::SeqCst), 1);

    let entries = log.lock().await;
    assert_eq!(entries.len(), 4);
    let sys0 = &entries[0].1;
    assert!(entries.iter().all(|e| &e.1 == sys0), "KV prefix messages[0] must remain identical across roles");
    // Step 2 (executor) must NOT see planner's foreign reasoning_content
    assert_eq!(entries[1].0, "executor");
    assert!(!entries[1].2, "foreign reasoning_content must be stripped across model switch");
    // Step 3 (vision) must see SoM screenshot & image parts
    assert_eq!(entries[2].0, "vision");
    assert!(entries[2].3, "vision model must receive ImageUrl parts");
    assert!(entries[2].4, "vision model must receive Set-of-Mark prompt");
    // Step 4 (executor) must NOT receive ImageUrl parts or vision reasoning
    assert_eq!(entries[3].0, "executor");
    assert!(!entries[3].2, "vision reasoning_content must be stripped for executor");
    assert!(!entries[3].3, "historical image must be stripped for text-only executor");

    let meta = store.read_meta(&res.session_id).await.unwrap();
    assert_eq!(meta.role_call_counts.get("planner"), Some(&1));
    assert_eq!(meta.role_call_counts.get("executor"), Some(&2));
    assert_eq!(meta.role_call_counts.get("vision"), Some(&1));

    let audit = store.audit_session(&res.session_id).await.unwrap();
    assert_eq!(audit.role_call_counts.get("planner"), Some(&1));
    assert_eq!(audit.role_call_counts.get("executor"), Some(&2));
    assert_eq!(audit.role_call_counts.get("vision"), Some(&1));

    let mut roles_emitted = Vec::new();
    while let Ok(ev) = rx.try_recv() {
        if let HarnessEvent::ModelResponded { model_role, .. } = ev.event {
            if let Some(r) = model_role {
                roles_emitted.push(r);
            }
        }
    }
    assert_eq!(
        roles_emitted,
        vec![
            ModelRole::Planner,
            ModelRole::Executor,
            ModelRole::Vision,
            ModelRole::Executor,
        ]
    );

    let _ = std::fs::remove_dir_all(&tmp);
}

#[tokio::test]
async fn m1_som_auto_fallback_and_privacy_block_on_inspect_visual() {
    let tmp = std::env::temp_dir().join(format!("mh_m1_som_priv_{}", Uuid::new_v4()));
    let store = TrajectoryStore::new(&tmp);
    let (tx, _rx) = broadcast::channel(64);
    let som_calls = Arc::new(AtomicUsize::new(0));
    let priv_mode = Arc::new(std::sync::atomic::AtomicBool::new(false));

    struct VisOnlyModel {
        step: AtomicUsize,
        priv_mode: Arc<std::sync::atomic::AtomicBool>,
        saw_auto_som: Arc<Mutex<bool>>,
        saw_priv_blocked: Arc<Mutex<bool>>,
    }

    #[async_trait]
    impl ModelProvider for VisOnlyModel {
        fn model_name(&self) -> &str {
            "gemini-4-neon"
        }
        async fn chat(
            &self,
            messages: &[ChatMessage],
            _tools: &[ToolDefinition],
        ) -> Result<ModelResponse> {
            let s = self.step.fetch_add(1, Ordering::SeqCst);
            if s == 1 {
                // After step 0 tap, sparse tree (1 node <= 3) should auto-attach SoM image!
                let has_som = messages.iter().any(|m| {
                    m.content
                        .as_ref()
                        .map(|c| c.combined_text().contains("Set-of-Mark SoM Screenshot"))
                        .unwrap_or(false)
                });
                *self.saw_auto_som.lock().await = has_som;
                self.priv_mode.store(true, Ordering::SeqCst);
                return Ok(ModelResponse {
                    content: None,
                    reasoning_content: None,
                    tool_calls: vec![ToolCall {
                        id: "vis_priv".into(),
                        kind: "function".into(),
                        function: FunctionCall {
                            name: "inspect_screen_visual".into(),
                            arguments: r#"{"reason":"check bank"}"#.into(),
                        },
                    }],
                    usage: TokenUsage::default(),
                });
            } else if s == 2 {
                // Step 1's inspect_screen_visual hit privacy_blocked package -> must NOT attach image after last assistant
                let last_assistant = messages.iter().rposition(|m| m.role == "assistant").unwrap();
                let leaked_img = messages[last_assistant + 1..].iter().any(|m| {
                    matches!(
                        &m.content,
                        Some(mh_model::MessageContent::Parts(parts))
                            if parts.iter().any(|p| matches!(p, mh_model::ContentPart::ImageUrl { .. }))
                    )
                });
                assert!(!leaked_img, "privacy-blocked app must never attach screenshot to LLM");
                let blocked_note = messages[last_assistant + 1..].iter().any(|m| {
                    m.content
                        .as_ref()
                        .and_then(|c| c.as_text())
                        .map(|t| t.contains("Privacy guard blocked"))
                        .unwrap_or(false)
                });
                *self.saw_priv_blocked.lock().await = blocked_note;
                return Ok(ModelResponse {
                    content: None,
                    reasoning_content: None,
                    tool_calls: vec![ToolCall {
                        id: "done_priv".into(),
                        kind: "function".into(),
                        function: FunctionCall {
                            name: "done".into(),
                            arguments: r#"{"summary":"blocked safely"}"#.into(),
                        },
                    }],
                    usage: TokenUsage::default(),
                });
            }
            Ok(ModelResponse {
                content: None,
                reasoning_content: None,
                tool_calls: vec![ToolCall {
                    id: "tap_0".into(),
                    kind: "function".into(),
                    function: FunctionCall {
                        name: "tap".into(),
                        arguments: r#"{"element_id":1}"#.into(),
                    },
                }],
                usage: TokenUsage::default(),
            })
        }
    }

    let saw_auto_som = Arc::new(Mutex::new(false));
    let saw_priv_blocked = Arc::new(Mutex::new(false));

    let runner = AgentRunner::new(
        AgentConfig {
            profile: HarnessProfile::Full,
            observe_mode: ObserveMode::Always,
            enable_vision: true,
            enable_som_overlay: true,
            settle_delay_ms: 0,
            ..Default::default()
        },
        Arc::new(M1SomMockDevice {
            som_calls: som_calls.clone(),
            step_phase: Arc::new(AtomicUsize::new(0)),
            privacy_pkg_mode: priv_mode.clone(),
        }),
        Arc::new(VisOnlyModel {
            step: AtomicUsize::new(0),
            priv_mode: priv_mode.clone(),
            saw_auto_som: saw_auto_som.clone(),
            saw_priv_blocked: saw_priv_blocked.clone(),
        }),
        Arc::new(PolicyEngine::new(PolicyConfig::default())),
        store,
        Arc::new(ApprovalBroker::new()),
        tx,
    );

    let res = runner
        .run("测试稀疏节点自动 SoM 与隐私阻断", CancellationToken::new())
        .await
        .unwrap();
    assert_eq!(res.status, SessionStatus::Completed);
    assert!(*saw_auto_som.lock().await, "sparse screen should auto-upgrade to SoM");
    assert!(*saw_priv_blocked.lock().await, "privacy-blocked inspect_visual must return guard message");
    assert!(som_calls.load(Ordering::SeqCst) >= 1);

    let _ = std::fs::remove_dir_all(&tmp);
}

#[tokio::test]
async fn m2_agent_ssh_list_spill_and_session_scope_approval_flow() {
    use crate::ssh_hosts::{SshExecResult, SshHostConfig, SshHostStore, SshTransport};
    use std::time::Duration;

    struct AgentMockSshTransport;

    #[async_trait]
    impl SshTransport for AgentMockSshTransport {
        async fn exec(
            &self,
            host: &SshHostConfig,
            command: &str,
            _timeout: Duration,
        ) -> Result<SshExecResult> {
            if command.contains("journalctl") {
                let mut big = String::new();
                for i in 1..=80 {
                    big.push_str(&format!(
                        "line_{:03}: [nas] service log payload {}\n",
                        i,
                        "X".repeat(24)
                    ));
                }
                return Ok(SshExecResult {
                    host_id: host.id.clone(),
                    exit_code: 0,
                    stdout: big,
                    stderr: String::new(),
                    duration_ms: 15,
                    timed_out: false,
                });
            }
            Ok(SshExecResult {
                host_id: host.id.clone(),
                exit_code: 0,
                stdout: format!("ssh_ok:{}:{}", host.id, command),
                stderr: String::new(),
                duration_ms: 10,
                timed_out: false,
            })
        }
    }

    struct SshScenarioModel {
        step: AtomicUsize,
        spill_id_holder: Arc<Mutex<Option<String>>>,
        saw_middle_line: Arc<Mutex<bool>>,
        saw_write_approved_output: Arc<Mutex<bool>>,
        saw_destructive_blocked: Arc<Mutex<bool>>,
    }

    #[async_trait]
    impl ModelProvider for SshScenarioModel {
        fn model_name(&self) -> &str {
            "m2-ssh-scenario-mock"
        }

        async fn chat(
            &self,
            messages: &[ChatMessage],
            _tools: &[ToolDefinition],
        ) -> Result<ModelResponse> {
            let s = self.step.fetch_add(1, Ordering::SeqCst);
            let last_tool_text = messages
                .iter()
                .rev()
                .find(|m| m.role == "tool")
                .and_then(|m| m.content.as_ref())
                .map(|c| c.combined_text())
                .unwrap_or_default();

            let tc = match s {
                0 => ToolCall {
                    id: "ssh_1_list".into(),
                    kind: "function".into(),
                    function: FunctionCall {
                        name: "ssh_list_hosts".into(),
                        arguments: r#"{"group":"nas"}"#.into(),
                    },
                },
                1 => {
                    assert!(last_tool_text.contains("nas_main"));
                    ToolCall {
                        id: "ssh_2_journal".into(),
                        kind: "function".into(),
                        function: FunctionCall {
                            name: "ssh_exec".into(),
                            arguments: r#"{"host_id":"nas_main","command":"journalctl -n 80","purpose":"读取 NAS 日志"}"#.into(),
                        },
                    }
                }
                2 => {
                    // Should have spilled! Extract spill_id from inline preview
                    let sid = last_tool_text
                        .split("spill_id=\"")
                        .nth(1)
                        .and_then(|r| r.split('"').next())
                        .unwrap_or("")
                        .to_string();
                    assert!(!sid.is_empty(), "expected spill_id in: {}", last_tool_text);
                    *self.spill_id_holder.lock().await = Some(sid.clone());
                    ToolCall {
                        id: "ssh_3_read_spill".into(),
                        kind: "function".into(),
                        function: FunctionCall {
                            name: "read_spilled_output".into(),
                            arguments: serde_json::json!({
                                "spill_id": sid,
                                "start_line": 40,
                                "max_lines": 5
                            })
                            .to_string(),
                        },
                    }
                }
                3 => {
                    *self.saw_middle_line.lock().await = last_tool_text.contains("line_042:");
                    // Second readonly command on same host should auto-approve via session scope!
                    ToolCall {
                        id: "ssh_4_df".into(),
                        kind: "function".into(),
                        function: FunctionCall {
                            name: "ssh_exec".into(),
                            arguments: r#"{"host_id":"nas_main","command":"df -h","purpose":"检查磁盘容量"}"#.into(),
                        },
                    }
                }
                4 => {
                    assert!(last_tool_text.contains("ssh_ok:nas_main:df -h"));
                    // Write command must NOT reuse ssh_readonly scope -> requires separate approval
                    ToolCall {
                        id: "ssh_5_write".into(),
                        kind: "function".into(),
                        function: FunctionCall {
                            name: "ssh_exec".into(),
                            arguments: r#"{"host_id":"nas_main","command":"systemctl restart nginx","purpose":"重启 nginx 服务"}"#.into(),
                        },
                    }
                }
                5 => {
                    *self.saw_write_approved_output.lock().await =
                        last_tool_text.contains("ssh_ok:nas_main:systemctl restart nginx");
                    // Destructive command must be blocked by PolicyDecision::Deny
                    ToolCall {
                        id: "ssh_6_evil".into(),
                        kind: "function".into(),
                        function: FunctionCall {
                            name: "ssh_exec".into(),
                            arguments: r#"{"host_id":"nas_main","command":"zpool destroy tank","purpose":"test block"}"#.into(),
                        },
                    }
                }
                _ => {
                    *self.saw_destructive_blocked.lock().await =
                        last_tool_text.contains("BLOCKED by safety policy");
                    ToolCall {
                        id: "ssh_7_done".into(),
                        kind: "function".into(),
                        function: FunctionCall {
                            name: "done".into(),
                            arguments: r#"{"summary":"SSH 协同与审计验证通过"}"#.into(),
                        },
                    }
                }
            };

            Ok(ModelResponse {
                content: None,
                reasoning_content: None,
                tool_calls: vec![tc],
                usage: TokenUsage::default(),
            })
        }
    }

    let tmp = std::env::temp_dir().join(format!("mh_m2_ssh_agent_{}", Uuid::new_v4()));
    let store = TrajectoryStore::new(&tmp);
    let ssh_store = SshHostStore::with_transport(tmp.join("ssh_hosts"), Arc::new(AgentMockSshTransport));
    ssh_store
        .upsert_host(SshHostConfig {
            id: "nas_main".into(),
            name: "Home NAS".into(),
            host: "192.168.1.50".into(),
            port: 22,
            user: "admin".into(),
            identity_file: "/data/local/tmp/id_ed25519".into(),
            verify_host_key: true,
            known_hosts_file: String::new(),
            group: "nas".into(),
            enabled: true,
            tags: vec!["docker".into()],
            timeout_secs: 20,
            description: "Synology NAS".into(),
        })
        .await
        .unwrap();

    let approvals = Arc::new(ApprovalBroker::new());
    let (tx, mut rx) = broadcast::channel::<TimestampedEvent>(128);
    let saw_middle_line = Arc::new(Mutex::new(false));
    let saw_write_approved_output = Arc::new(Mutex::new(false));
    let saw_destructive_blocked = Arc::new(Mutex::new(false));

    let appr_handler = approvals.clone();
    let seen_scopes = Arc::new(Mutex::new(Vec::<Option<String>>::new()));
    let seen_scopes_c = seen_scopes.clone();
    let driver = tokio::spawn(async move {
        while let Ok(ev) = rx.recv().await {
            if let HarnessEvent::ApprovalRequested {
                request_id,
                scope_key,
                ..
            } = ev.event
            {
                seen_scopes_c.lock().await.push(scope_key.clone());
                let allow_scope = scope_key.is_some();
                let _ = appr_handler
                    .resolve(
                        &request_id,
                        ApprovalOutcome {
                            approved: true,
                            note: None,
                            allow_session_scope: allow_scope,
                        },
                    )
                    .await;
            }
        }
    });

    let runner = AgentRunner::new(
        AgentConfig {
            profile: HarnessProfile::Assistant,
            observe_mode: ObserveMode::Lazy,
            max_inline_tool_chars: 700,
            settle_delay_ms: 0,
            ..Default::default()
        },
        Arc::new(CountingObserveDevice {
            observe_calls: Arc::new(AtomicUsize::new(0)),
            action_calls: Arc::new(AtomicUsize::new(0)),
            vdisplay_calls: Arc::new(AtomicUsize::new(0)),
        }),
        Arc::new(SshScenarioModel {
            step: AtomicUsize::new(0),
            spill_id_holder: Arc::new(Mutex::new(None)),
            saw_middle_line: saw_middle_line.clone(),
            saw_write_approved_output: saw_write_approved_output.clone(),
            saw_destructive_blocked: saw_destructive_blocked.clone(),
        }),
        Arc::new(PolicyEngine::new(PolicyConfig::default())),
        store,
        approvals,
        tx,
    )
    .with_ssh_hosts(ssh_store);

    let res = runner
        .run("检查 NAS 日志并重启 nginx", CancellationToken::new())
        .await
        .unwrap();
    driver.abort();

    assert_eq!(res.status, SessionStatus::Completed);
    assert!(*saw_middle_line.lock().await);
    assert!(*saw_write_approved_output.lock().await);
    assert!(*saw_destructive_blocked.lock().await);

    // Exactly 2 approvals requested:
    // 1) journalctl -> Some("ssh_readonly:nas_main"), which auto-allowed subsequent `df -h`
    // 2) systemctl restart nginx -> None (must confirm per-call; zpool destroy was hard-denied)
    let scopes = seen_scopes.lock().await.clone();
    assert_eq!(
        scopes,
        vec![Some("ssh_readonly:nas_main".to_string()), None]
    );

    let _ = std::fs::remove_dir_all(&tmp);
}
