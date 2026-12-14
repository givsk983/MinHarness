use super::*;
use tokio::sync::mpsc;

#[derive(Clone, Copy)]
enum Exit {
    InitFailure,
    Direct,
    Done,
    Cancelled,
    Continue,
}

struct EndingModel {
    exit: Exit,
    first: Mutex<Option<(mpsc::UnboundedSender<SteerMessage>, SteerMessage)>>,
    cancel: CancellationToken,
}

#[async_trait]
impl ModelProvider for EndingModel {
    fn model_name(&self) -> &str {
        "steering-m5"
    }

    async fn chat(&self, messages: &[ChatMessage], _: &[ToolDefinition]) -> Result<ModelResponse> {
        let mut content = Some("finished".into());
        let mut tool_calls = Vec::new();
        if let Some((sender, input)) = self.first.lock().await.take() {
            assert!(sender.send(input).is_ok());
            match self.exit {
                Exit::Cancelled => {
                    self.cancel.cancel();
                    anyhow::bail!("cancelled");
                }
                Exit::Done | Exit::Continue => {
                    let (name, args) = if matches!(self.exit, Exit::Done) {
                        ("done", r#"{"summary":"finished"}"#)
                    } else {
                        ("wait", r#"{"ms":1}"#)
                    };
                    tool_calls.push(ToolCall {
                        id: "step_one".into(),
                        kind: "function".into(),
                        function: FunctionCall {
                            name: name.into(),
                            arguments: args.into(),
                        },
                    });
                    content = None;
                }
                Exit::Direct => {}
                Exit::InitFailure => panic!("initialization should have failed"),
            }
        } else {
            assert!(messages.iter().any(|message| message
                .content
                .as_ref()
                .and_then(|content| content.as_text())
                .is_some_and(|text| text.contains("change course"))));
        }
        Ok(ModelResponse {
            content,
            reasoning_content: None,
            tool_calls,
            usage: TokenUsage::default(),
        })
    }
}

async fn verify_outcome(exit: Exit, applied: bool, status: SessionStatus) {
    let tmp = std::env::temp_dir().join(format!("mh_m5_steer_{}", Uuid::new_v4()));
    let store = TrajectoryStore::new(&tmp);
    let (events, _) = broadcast::channel(32);
    let (sender, receiver) = mpsc::unbounded_channel();
    let (input, outcome) = SteerMessage::tracked("change course".into(), "receipt-m5".into());
    let cancel = CancellationToken::new();
    let fail_init = matches!(exit, Exit::InitFailure);
    let first = if fail_init {
        assert!(sender.send(input).is_ok());
        None
    } else {
        Some((sender.clone(), input))
    };
    let runner = AgentRunner::new(
        AgentConfig {
            profile: HarnessProfile::Assistant,
            observe_mode: if fail_init {
                ObserveMode::Always
            } else {
                ObserveMode::Lazy
            },
            include_shell_tool: false,
            settle_delay_ms: 0,
            capture_screenshots: false,
            ..Default::default()
        },
        Arc::new(MockDevice {
            screen_idx: AtomicUsize::new(0),
            fail_observe: fail_init,
        }),
        Arc::new(EndingModel {
            exit,
            first: Mutex::new(first),
            cancel: cancel.clone(),
        }),
        Arc::new(PolicyEngine::new(PolicyConfig::default())),
        store.clone(),
        Arc::new(ApprovalBroker::new()),
        events,
    );
    let session = store
        .prepare_session("steering-m5".into(), false)
        .await
        .unwrap();
    let result = runner
        .run_prepared_with_steer_receipts(session, "start", RunOptions::default(), receiver, cancel)
        .await
        .unwrap();
    assert_eq!(result.status, status);
    assert_eq!(outcome.await.unwrap(), applied);
    assert!(sender.send("too late".into()).is_err());

    let events = store.load_events(&result.session_id).await.unwrap();
    let receipts: Vec<_> = events
        .iter()
        .filter_map(|event| match &event.event {
            HarnessEvent::UserSteered {
                steer_id: Some(id), ..
            } => Some((id.as_str(), true)),
            HarnessEvent::SteerUndelivered { steer_id } => Some((steer_id.as_str(), false)),
            _ => None,
        })
        .collect();
    assert_eq!(receipts, [("receipt-m5", applied)]);
    assert!(matches!(
        events.last().unwrap().event,
        HarnessEvent::SessionFinished { .. }
    ));
    std::fs::remove_dir_all(tmp).unwrap();
}

#[tokio::test]
async fn initialization_failure_records_queued_steer_before_finish() {
    verify_outcome(Exit::InitFailure, false, SessionStatus::Failed).await;
}

#[tokio::test]
async fn direct_reply_closes_unconsumed_steer() {
    verify_outcome(Exit::Direct, false, SessionStatus::Completed).await;
}

#[tokio::test]
async fn terminal_tool_closes_unconsumed_steer() {
    verify_outcome(Exit::Done, false, SessionStatus::Completed).await;
}

#[tokio::test]
async fn cancellation_closes_unconsumed_steer() {
    verify_outcome(Exit::Cancelled, false, SessionStatus::Cancelled).await;
}

#[tokio::test]
async fn acknowledged_model_response_applies_steer_once() {
    verify_outcome(Exit::Continue, true, SessionStatus::Completed).await;
}
