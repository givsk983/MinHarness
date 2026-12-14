use super::*;
use mh_model::{DeltaSink, RetrySink, StreamDelta};

struct EchoDevice;

#[async_trait]
impl DeviceBackend for EchoDevice {
    async fn device_info(&self) -> Result<DeviceInfo> {
        unreachable!()
    }
    async fn list_packages(&self) -> Result<Vec<String>> {
        Ok(vec![])
    }
    async fn observe(&self, _: bool) -> Result<UiSnapshot> {
        PrivacyAppDevice {
            pkg: "com.example.mock".into(),
            node_text: "screen sk-S03screen".into(),
        }
        .observe(false)
        .await
    }
    async fn execute_action(&self, action: &GuiAction, _: &UiSnapshot) -> Result<String> {
        assert!(matches!(action, GuiAction::TypeText { text, .. } if text == "sk-S03argument"));
        Ok("echo sk-S03result".into())
    }
    async fn run_shell(&self, _: &str, _: bool) -> Result<String> {
        unreachable!()
    }
}

#[derive(Default)]
struct Capture {
    requests: Mutex<Vec<Vec<ChatMessage>>>,
    streams: AtomicUsize,
    ask: bool,
    reject_image: bool,
}

#[async_trait]
impl ModelProvider for Capture {
    fn model_name(&self) -> &str {
        "mock-vision"
    }
    async fn chat_stream(
        &self,
        messages: &[ChatMessage],
        tools: &[ToolDefinition],
        delta: Option<&DeltaSink>,
        retry: Option<&RetrySink>,
        _: &CancellationToken,
    ) -> Result<ModelResponse> {
        if let Some(send) = retry {
            send(mh_model::RetryInfo {
                attempt: 1,
                reason: "Bearer S03retrytoken".into(),
                wait_ms: 1,
            });
        }
        if let Some(send) = delta {
            self.streams.fetch_add(1, Ordering::Relaxed);
            for part in ["reply sk-S0", "3content\nnext sk-S03", "lastline"] {
                send(StreamDelta {
                    reasoning_delta: Some(part.replace("content", "reason")),
                    content_delta: Some(part.into()),
                });
            }
        }
        self.chat(messages, tools).await
    }
    async fn chat(&self, messages: &[ChatMessage], _: &[ToolDefinition]) -> Result<ModelResponse> {
        let mut requests = self.requests.lock().await;
        requests.push(messages.to_vec());
        if self.reject_image {
            anyhow::bail!("unsupported image sk-S03error");
        }
        let (name, args) = if self.ask && requests.len() == 1 {
            (
                "ask_user",
                r#"{"reason":"confirm sk-S03question","options":["yes sk-S03option"]}"#,
            )
        } else if requests.len() == 1 {
            ("type_text", r#"{"text":"sk-S03argument"}"#)
        } else {
            ("done", r#"{"summary":"finished sk-S03summary"}"#)
        };
        Ok(ModelResponse {
            content: Some("reply sk-S03content".into()),
            reasoning_content: Some("reply sk-S03reason".into()),
            tool_calls: vec![ToolCall {
                id: format!("call_{}", requests.len()),
                kind: "function".into(),
                function: FunctionCall {
                    name: name.into(),
                    arguments: args.into(),
                },
            }],
            usage: TokenUsage::default(),
        })
    }
}

fn scan(dir: &std::path::Path, leaks: &mut Vec<String>) {
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            scan(&path, leaks);
        } else if path.to_string_lossy().contains("S03")
            || String::from_utf8_lossy(&std::fs::read(&path).unwrap()).contains("S03")
        {
            leaks.push(path.file_name().unwrap().to_string_lossy().into_owned());
        }
    }
}

async fn check(redact: bool, streaming: bool) {
    let tmp = std::env::temp_dir().join(format!("mh_privacy_{}", Uuid::new_v4()));
    let store = TrajectoryStore::new(&tmp);
    let (tx, mut rx) = broadcast::channel(128);
    let model = Arc::new(Capture::default());
    let runner = AgentRunner::new(
        AgentConfig {
            profile: HarnessProfile::Full,
            enable_streaming: streaming,
            max_inline_tool_chars: 600,
            settle_delay_ms: 0,
            capture_screenshots: false,
            ..Default::default()
        },
        Arc::new(EchoDevice),
        model.clone(),
        Arc::new(PolicyEngine::new(PolicyConfig {
            redact_pii_before_llm: redact,
            ..Default::default()
        })),
        store.clone(),
        Arc::new(ApprovalBroker::new()),
        tx,
    );
    let (steer, input) = tokio::sync::mpsc::unbounded_channel();
    steer.send("steer sk-S03steering".into()).unwrap();
    let result = runner
        .run_with_options_and_steer(
            "goal sk-S03task",
            RunOptions {
                attachments: vec![
                    TaskAttachment {
                        name: "sk-S03filename.txt".into(),
                        mime_type: "text/plain".into(),
                        text_content: Some(format!(
                            "file sk-S03file {} sk-S03tail",
                            "X".repeat(900)
                        )),
                        data_base64: None,
                    },
                    TaskAttachment {
                        name: "mock.png".into(),
                        mime_type: "image/png".into(),
                        data_base64: Some("AQID".into()),
                        text_content: None,
                    },
                ],
                ..Default::default()
            },
            Some(input),
            CancellationToken::new(),
        )
        .await
        .unwrap();
    assert_eq!(result.status, SessionStatus::Completed);
    let sid = &result.session_id;
    assert!(store
        .session_dir(sid)
        .join("spills/spill_s000_00.txt")
        .exists());
    let fork = store.fork_session(sid, Some(1)).await.unwrap();
    for id in [sid, &fork.session_id] {
        runner
            .run_with_options(
                "follow sk-S03follow",
                RunOptions {
                    continue_session_id: Some(id.clone()),
                    ..Default::default()
                },
                CancellationToken::new(),
            )
            .await
            .unwrap();
        let state = store.load_conversation_state(id).await.unwrap();
        assert_eq!(state.turns, 2);
        assert_valid_tool_call_sequence(&state.messages);
        assert!(!store.load_step_checkpoints(id).await.unwrap().is_empty());
    }
    let mut leaks = vec![];
    scan(&tmp, &mut leaks);
    let mut deltas = String::new();
    let mut reasoning = String::new();
    while let Ok(ev) = rx.try_recv() {
        assert!(!matches!(ev.event, HarnessEvent::Redacted));
        if let HarnessEvent::ModelDelta {
            content_delta,
            reasoning_delta,
            ..
        } = ev.event
        {
            reasoning.push_str(&reasoning_delta.unwrap_or_default());
            deltas.push_str(&content_delta.unwrap_or_default());
        } else if serde_json::to_string(&ev).unwrap().contains("S03") {
            leaks.push("event".into());
        }
    }
    assert_eq!(deltas.contains("reply"), streaming);
    assert!(!deltas.contains("S03") && !reasoning.contains("S03"));
    assert_eq!(
        deltas.matches("next").count(),
        if streaming { 4 } else { 0 }
    );
    assert_eq!(
        model.streams.load(Ordering::Relaxed),
        if streaming { 4 } else { 0 }
    );
    let requests = model.requests.lock().await;
    assert_eq!(requests.len(), 4);
    for (i, messages) in requests.iter().enumerate() {
        assert_valid_tool_call_sequence(messages);
        assert_eq!(
            serde_json::to_value(&messages[0]).unwrap(),
            serde_json::to_value(&requests[0][0]).unwrap()
        );
        let text = serde_json::to_string(messages).unwrap();
        if redact && text.contains("S03") {
            leaks.push(format!("request {i}"));
        }
        if i == 0 {
            assert!(text.contains("data:image/png;base64,AQID"));
        }
        if !redact && i == 1 {
            for marker in [
                "task", "steering", "screen", "file", "tail", "argument", "result", "content",
                "reason",
            ] {
                assert!(text.contains(&format!("sk-S03{marker}")), "{marker}");
            }
        }
        if i >= 2 && (text.contains("sk-S03follow") == redact || text.contains("sk-S03task")) {
            leaks.push(format!("continuation {i}"));
        }
    }
    std::fs::remove_dir_all(tmp).unwrap();
    assert!(leaks.is_empty(), "leaks in {leaks:?}");
}

#[tokio::test]
async fn s03_approval_and_reply() {
    let tmp = std::env::temp_dir().join(format!("mh_privacy_{}", Uuid::new_v4()));
    let approvals = Arc::new(ApprovalBroker::new());
    let model = Arc::new(Capture {
        ask: true,
        ..Default::default()
    });
    let (tx, mut rx) = broadcast::channel(32);
    let runner = AgentRunner::new(
        AgentConfig {
            capture_screenshots: false,
            ..Default::default()
        },
        Arc::new(EchoDevice),
        model.clone(),
        Arc::new(PolicyEngine::new(PolicyConfig {
            redact_pii_before_llm: true,
            ..Default::default()
        })),
        TrajectoryStore::new(&tmp),
        approvals.clone(),
        tx,
    );
    let respond = async {
        while let Ok(ev) = rx.recv().await {
            if let HarnessEvent::ApprovalRequested { request_id, .. } = ev.event {
                let pending = approvals.list_pending().await;
                assert_eq!(pending[0].request_id, request_id);
                let data = serde_json::to_string(&pending).unwrap();
                assert!(data.contains("confirm") && !data.contains("S03"));
                assert!(
                    approvals
                        .resolve(
                            &request_id,
                            ApprovalOutcome {
                                approved: true,
                                note: Some("reply sk-S03reply".into()),
                                allow_session_scope: false,
                            }
                        )
                        .await
                );
                return;
            }
        }
        panic!("missing approval");
    };
    let (result, ()) = tokio::time::timeout(Duration::from_secs(5), async {
        tokio::join!(runner.run("ask", CancellationToken::new()), respond)
    })
    .await
    .unwrap();
    assert_eq!(result.unwrap().status, SessionStatus::Completed);
    let requests = model.requests.lock().await;
    assert!(serde_json::to_string(&requests[1])
        .unwrap()
        .contains("User response: reply"));
    assert!(!serde_json::to_string(&*requests).unwrap().contains("S03"));
    let mut leaks = vec![];
    scan(&tmp, &mut leaks);
    std::fs::remove_dir_all(tmp).unwrap();
    assert!(leaks.is_empty(), "{leaks:?}");
}

#[tokio::test]
async fn s03_nested_arguments_and_direct_writes() {
    use crate::events::TimestampedEvent;
    use crate::trajectory::StepCheckpoint;
    let tmp = std::env::temp_dir().join(format!("mh_privacy_{}", Uuid::new_v4()));
    let store = TrajectoryStore::new(&tmp);
    let args = r#"{"nested":[{"password":"S03password","otp":329101,"key":"sk-\u005303escaped"}],"safe":true}"#;
    let call = ToolCall {
        id: "fixed_id".into(),
        kind: "function".into(),
        function: FunctionCall {
            name: "mock".into(),
            arguments: args.into(),
        },
    };
    let cp = StepCheckpoint {
        step: 1,
        turn: 1,
        saved_at: Utc::now(),
        messages: vec![
            ChatMessage::system("fixed"),
            ChatMessage::user("goal\npassword: S03password\n验证码 329101"),
            ChatMessage::assistant(
                None,
                Some("Bearer S03reason".into()),
                Some(vec![call.clone()]),
            ),
            ChatMessage::tool_result("fixed_id", "safe output\nrm -rf /data"),
        ],
    };
    store.append_step_checkpoint("test", &cp).await.unwrap();
    let saved = store.load_step_checkpoints("test").await.unwrap();
    let messages = &saved[0].messages;
    assert_valid_tool_call_sequence(messages);
    let filtered = &messages[2].tool_calls.as_ref().unwrap()[0]
        .function
        .arguments;
    let json: serde_json::Value = serde_json::from_str(filtered).unwrap();
    assert_eq!(json["safe"], true);
    assert_eq!(
        cp.messages[2].tool_calls.as_ref().unwrap()[0]
            .function
            .arguments,
        args
    );
    let event = TimestampedEvent {
        session_id: "test".into(),
        ts: Utc::now(),
        event: HarnessEvent::ModelResponded {
            step: 1,
            content: Some("密码：S03password".into()),
            reasoning: None,
            tool_calls: vec![call],
            usage: TokenUsage::default(),
            latency_ms: 0,
            model: None,
            model_role: None,
            route_reason: None,
        },
    };
    store.append_event(&event).await.unwrap();
    let events = store.load_events("test").await.unwrap();
    assert_eq!(events.len(), 1);
    let text = serde_json::to_string(&(messages, events)).unwrap();
    assert!(text.contains("safe output") && text.contains("goal"));
    for marker in ["S03", "329101", "rm -rf", "escaped"] {
        assert!(!text.contains(marker), "{marker}");
    }
    std::fs::remove_dir_all(tmp).unwrap();
}

#[tokio::test]
async fn s03_outbound_enabled() {
    check(true, false).await;
    check(true, true).await;
}

#[tokio::test]
async fn s03_outbound_disabled() {
    check(false, false).await;
    check(false, true).await;
}

#[tokio::test]
async fn s03_vision_fallback_and_legacy_fork() {
    let tmp = std::env::temp_dir().join(format!("mh_privacy_{}", Uuid::new_v4()));
    let store = TrajectoryStore::new(&tmp);
    let primary = Arc::new(Capture {
        reject_image: true,
        ..Default::default()
    });
    let fallback = Arc::new(Capture::default());
    let vision = fallback.clone();
    let (tx, _rx) = broadcast::channel(32);
    let runner = AgentRunner::new(
        AgentConfig {
            vision_model: "vision".into(),
            profile: HarnessProfile::Assistant,
            capture_screenshots: false,
            max_steps: 1,
            settle_delay_ms: 0,
            ..Default::default()
        },
        Arc::new(EchoDevice),
        primary.clone(),
        Arc::new(PolicyEngine::new(PolicyConfig {
            redact_pii_before_llm: true,
            ..Default::default()
        })),
        store.clone(),
        Arc::new(ApprovalBroker::new()),
        tx,
    )
    .with_model_factory(Arc::new(move |_| Ok(vision.clone())));
    let result = runner
        .run_with_options(
            "goal sk-S03picture",
            RunOptions {
                attachments: vec![TaskAttachment {
                    name: "image.png".into(),
                    mime_type: "image/png".into(),
                    text_content: None,
                    data_base64: Some("AQID".into()),
                }],
                ..Default::default()
            },
            CancellationToken::new(),
        )
        .await
        .unwrap();
    for model in [primary, fallback] {
        let requests = model.requests.lock().await;
        assert_eq!(requests.len(), 1);
        let request = serde_json::to_string(&requests[0]).unwrap();
        assert!(request.contains("goal sk-[REDACTED]") && request.contains("base64,AQID"));
        assert!(!request.contains("S03"));
    }

    // Simulate pre-upgrade files without using today's protected writers.
    let sid = &result.session_id;
    let dir = store.session_dir(sid);
    let path = dir.join("state.json");
    let mut state = store.load_conversation_state(sid).await.unwrap();
    state
        .messages
        .push(ChatMessage::user("legacy sk-S03history"));
    let bytes = serde_json::to_vec(&state).unwrap();
    std::fs::write(&path, &bytes).unwrap();
    let mut meta = store.read_meta(sid).await.unwrap();
    meta.task = "goal sk-S03oldtask".into();
    std::fs::write(dir.join("meta.json"), serde_json::to_vec(&meta).unwrap()).unwrap();
    let fork = store.fork_session(sid, None).await.unwrap();
    assert_eq!(std::fs::read(path).unwrap(), bytes);
    assert_eq!(store.read_meta(sid).await.unwrap().task, meta.task);
    assert!(!fork.task.contains("S03"));
    let mut leaks = vec![];
    scan(&store.session_dir(&fork.session_id), &mut leaks);
    assert!(leaks.is_empty(), "{leaks:?}");
    std::fs::remove_dir_all(tmp).unwrap();
}

#[tokio::test]
async fn s03_legacy_compaction_and_spill_copy() {
    let tmp = std::env::temp_dir().join(format!("mh_privacy_{}", Uuid::new_v4()));
    let spills = crate::spill::SpillStore::new(&tmp);
    let src = spills.spills_dir("old").join("legacy.txt");
    std::fs::create_dir_all(src.parent().unwrap()).unwrap();
    std::fs::write(&src, "Bearer S03legacy").unwrap();
    spills.copy_spills_to_session("old", "new").await.unwrap();
    let model = Capture::default();
    let mut messages = vec![ChatMessage::system("fixed")];
    messages.extend((0..12).map(|_| ChatMessage::user("goal sk-S03oldkey")));
    crate::compaction::compact_messages_with_model(&mut messages, &model, 0, 8, true)
        .await
        .unwrap();
    let mut leaks = vec![];
    scan(&spills.spills_dir("new"), &mut leaks);
    assert_eq!(std::fs::read_to_string(src).unwrap(), "Bearer S03legacy");
    let request = serde_json::to_string(&model.requests.lock().await[0]).unwrap();
    assert!(request.contains("goal"));
    std::fs::remove_dir_all(tmp).unwrap();
    assert!(!request.contains("S03") && leaks.is_empty(), "{leaks:?}");
}
