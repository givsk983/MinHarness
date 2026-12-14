use super::*;

fn fixture(
    limit: u64,
    done_at: usize,
) -> (
    std::path::PathBuf,
    AgentRunner,
    Arc<StepMockModel>,
    TrajectoryStore,
) {
    let tmp = std::env::temp_dir().join(format!("mh_budget_{}", Uuid::new_v4()));
    let store = TrajectoryStore::new(&tmp);
    let model = Arc::new(StepMockModel {
        turn: AtomicUsize::new(0),
        done_on_turn: done_at,
    });
    let runner = AgentRunner::new(
        AgentConfig {
            max_prompt_tokens: limit,
            settle_delay_ms: 0,
            capture_screenshots: false,
            stuck_threshold: 99,
            ..Default::default()
        },
        Arc::new(MockDevice {
            screen_idx: AtomicUsize::new(0),
            fail_observe: false,
        }),
        model.clone(),
        Arc::new(PolicyEngine::new(PolicyConfig::default())),
        store.clone(),
        Arc::new(ApprovalBroker::new()),
        broadcast::channel(128).0,
    );
    (tmp, runner, model, store)
}

#[tokio::test]
async fn resume_after_overshoot_keeps_session_totals() {
    let (tmp, runner, model, store) = fixture(150, 3);
    // Each response reports 100 prompt tokens. The budget stops the next call.
    let first = runner.run("开始", CancellationToken::new()).await.unwrap();
    assert_eq!(first.status, SessionStatus::Failed);
    assert!(first.summary.contains("预算"));
    assert_eq!(first.total_prompt_tokens, 200);
    assert_eq!(model.turn.load(Ordering::SeqCst), 2);
    let second = runner
        .run_with_session("继续", Some(&first.session_id), CancellationToken::new())
        .await
        .unwrap();
    assert_eq!(second.status, SessionStatus::Completed);
    assert_eq!(model.turn.load(Ordering::SeqCst), 4);
    assert_eq!(second.total_prompt_tokens, 400);
    let meta = store.read_meta(&first.session_id).await.unwrap();
    assert_eq!((meta.turns, meta.total_steps), (2, 4));
    assert_eq!(
        (meta.total_prompt_tokens, meta.total_completion_tokens),
        (400, 80)
    );
    let _ = std::fs::remove_dir_all(tmp);
}

#[tokio::test]
async fn unlimited_and_scheduled_override() {
    for (global, limit, calls, status) in [
        (0, None, 11, SessionStatus::Completed),
        (100, Some(1000), 10, SessionStatus::Failed),
        (0, Some(1000), 10, SessionStatus::Failed),
    ] {
        let (tmp, runner, model, _) = fixture(global, 10);
        let opts = RunOptions {
            max_prompt_tokens: limit,
            ..Default::default()
        };
        let result = runner
            .run_with_options("执行", opts, CancellationToken::new())
            .await
            .unwrap();
        assert_eq!(result.status, status);
        assert_eq!(model.turn.load(Ordering::SeqCst), calls);
        assert_eq!(result.total_prompt_tokens, 100 * calls as u64);
        let _ = std::fs::remove_dir_all(tmp);
    }
}
