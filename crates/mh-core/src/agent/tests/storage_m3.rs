use super::*;
use std::{fs, io::Write, time::Instant};

struct Fixture(TrajectoryStore);
impl Fixture {
    fn new() -> Self {
        Self(TrajectoryStore::new(
            std::env::temp_dir().join(format!("mh_m3_{}", Uuid::new_v4())),
        ))
    }
    fn runner(&self) -> AgentRunner {
        AgentRunner::new(
            AgentConfig {
                settle_delay_ms: 0,
                capture_screenshots: false,
                max_context_chars: 0,
                max_sessions: 0,
                ..Default::default()
            },
            Arc::new(HugeSystemDevice),
            Arc::new(MockModel {
                turn: AtomicUsize::new(1),
            }),
            Arc::new(PolicyEngine::new(PolicyConfig::default())),
            self.0.clone(),
            Arc::new(ApprovalBroker::new()),
            broadcast::channel(64).0,
        )
    }
    async fn start(&self, sid: &str) {
        self.runner()
            .run_with_options("original", options(sid, false), CancellationToken::new())
            .await
            .unwrap();
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(self.0.root_dir());
    }
}
fn options(sid: &str, resume: bool) -> RunOptions {
    RunOptions {
        continue_session_id: resume.then(|| sid.into()),
        session_id_override: Some(sid.into()),
        ..Default::default()
    }
}

async fn approval(keep: usize, bytes: u64) {
    let f = Fixture::new();
    f.start("old").await;
    let store = &f.0;
    let dir = store.session_dir("old");
    store.save_screenshot("old", 1, b"image").await.unwrap();
    let spills = crate::spill::SpillStore::new(store.root_dir());
    let spill = spills
        .maybe_spill("old", 1, 0, "mock", &"abc".repeat(500), 200)
        .await
        .unwrap()
        .unwrap();
    let saved = fs::read(dir.join("state.json")).unwrap();
    let mut runner = f.runner();
    runner.model = Arc::new(Phase2MockModel {
        step: AtomicUsize::new(1),
    });
    let mut rx = runner.events_tx.subscribe();
    let cancel = CancellationToken::new();
    let token = cancel.clone();
    let handle =
        tokio::spawn(async move { runner.run_with_session("ask", Some("old"), token).await });
    tokio::time::timeout(Duration::from_secs(5), async {
        while !matches!(
            rx.recv().await.unwrap().event,
            HarnessEvent::ApprovalRequested { .. }
        ) {}
    })
    .await
    .unwrap();
    let mut other = f.runner();
    other.cfg.max_sessions = keep;
    let mut second = f.runner();
    second.cfg.max_sessions = keep;
    let (a, b) = tokio::join!(
        other.run("other", CancellationToken::new()),
        second.run("another", CancellationToken::new())
    );
    a.unwrap();
    b.unwrap();
    let independent = TrajectoryStore::new(store.root_dir());
    independent.prune_sessions(keep, bytes).await.unwrap();
    assert!(dir.exists(), "active session removed");
    assert_eq!(fs::read(dir.join("state.json")).unwrap(), saved);
    assert_eq!(fs::read(dir.join("step_001.png")).unwrap(), b"image");
    assert!(spills
        .read_slice("old", &spill.spill_id, None, Some(1), Some(1))
        .await
        .is_ok());
    assert!(independent.delete_session("old").await.is_err());
    cancel.cancel();
    handle.await.unwrap().unwrap();
    let mut meta = store.read_meta("old").await.unwrap();
    meta.status = SessionStatus::Running;
    meta.updated_at -= chrono::Duration::days(1);
    store.write_meta(&meta).await.unwrap();
    independent.prune_sessions(keep, bytes).await.unwrap();
    assert!(!dir.exists(), "abandoned Running record pinned forever");
}
#[tokio::test]
async fn active_count() {
    approval(1, 0).await
}
#[tokio::test]
async fn active_bytes() {
    approval(0, 1).await
}

#[tokio::test]
async fn reject_unrecoverable() {
    for bad in [
        "state.json",
        "meta.json",
        "missing",
        "missing_meta",
        "wrong_meta",
        "io",
        "wrong_id",
        "empty",
    ] {
        let f = Fixture::new();
        f.start("saved").await;
        let dir = f.0.session_dir("saved");
        if bad != "io" {
            fs::remove_file(dir.join("checkpoints.jsonl")).unwrap();
        }
        let path = dir.join("state.json");
        match bad {
            "missing" => fs::remove_file(&path).unwrap(),
            "missing_meta" => fs::remove_file(dir.join("meta.json")).unwrap(),
            "wrong_meta" => {
                let mut meta = f.0.read_meta("saved").await.unwrap();
                meta.session_id = "other".into();
                fs::write(dir.join("meta.json"), serde_json::to_vec(&meta).unwrap()).unwrap();
            }
            "io" => {
                fs::remove_file(&path).unwrap();
                fs::create_dir(&path).unwrap();
            }
            "wrong_id" | "empty" => {
                let mut s = f.0.load_conversation_state("saved").await.unwrap();
                if bad == "empty" {
                    s.messages.clear()
                } else {
                    s.session_id = "other".into()
                }
                fs::write(&path, serde_json::to_vec(&s).unwrap()).unwrap();
            }
            _ => fs::write(dir.join(bad), b"{").unwrap(),
        }
        let before =
            ["meta.json", "state.json", "events.jsonl"].map(|p| fs::read(dir.join(p)).ok());
        let result = f
            .runner()
            .run_with_options(
                "overwrite",
                options("saved", true),
                CancellationToken::new(),
            )
            .await;
        assert!(result.is_err(), "{bad}");
        assert_eq!(
            before,
            ["meta.json", "state.json", "events.jsonl"].map(|p| fs::read(dir.join(p)).ok())
        );
    }
}

#[tokio::test]
async fn recover_latest() {
    for missing in [false, true] {
        let f = Fixture::new();
        f.start("saved").await;
        let dir = f.0.session_dir("saved");
        let state = dir.join("state.json");
        if missing {
            fs::remove_file(&state).unwrap()
        } else {
            fs::write(&state, b"{").unwrap()
        }
        let log = dir.join("checkpoints.jsonl");
        fs::OpenOptions::new()
            .append(true)
            .open(&log)
            .unwrap()
            .write_all(b"{\"step\":2,\"\xf0\x9f")
            .unwrap();
        let r = f
            .runner()
            .run_with_options("next", options("saved", true), CancellationToken::new())
            .await
            .unwrap();
        assert_eq!((r.total_steps, r.total_prompt_tokens), (2, 1000));
        let state = f.0.load_conversation_state("saved").await.unwrap();
        assert_eq!(state.turns, 2);
        assert!(serde_json::to_string(&state).unwrap().contains("original"));
        assert_eq!(
            f.0.list_checkpoint_steps("saved").await.unwrap(),
            vec![1, 2]
        );
    }
}

#[tokio::test]
async fn report_commit_error() {
    let f = Fixture::new();
    f.start("saved").await;
    let dir = f.0.session_dir("saved");
    fs::create_dir(dir.join("state.json.tmp")).unwrap();
    let before = fs::read(dir.join("state.json")).unwrap();
    assert!(f
        .runner()
        .run_with_session("next", Some("saved"), CancellationToken::new())
        .await
        .is_err());
    assert_eq!(before, fs::read(dir.join("state.json")).unwrap());
    assert_ne!(
        f.0.read_meta("saved").await.unwrap().status,
        SessionStatus::Completed
    );
}

#[tokio::test]
async fn interrupted_before_response_and_failed_writes() {
    for blocked in ["checkpoints.jsonl", "events.jsonl", "meta.json.tmp"] {
        let f = Fixture::new();
        f.start("saved").await;
        let mut meta = f.0.read_meta("saved").await.unwrap();
        meta.turns += 1;
        meta.status = SessionStatus::Running;
        f.0.write_meta(&meta).await.unwrap();
        let session = f.0.prepare_session("saved".into(), true).await.unwrap();
        assert!(serde_json::to_string(&session.history.as_ref().unwrap().1)
            .unwrap()
            .contains("original"));
        let path = f.0.session_dir("saved").join(blocked);
        if path.exists() {
            fs::remove_file(&path).unwrap();
        }
        fs::create_dir(path).unwrap();
        let result = f
            .runner()
            .run_prepared(
                session,
                "next",
                options("saved", true),
                None,
                CancellationToken::new(),
            )
            .await;
        assert!(result.is_err(), "{blocked}");
        assert_ne!(
            f.0.read_meta("saved").await.unwrap().status,
            SessionStatus::Completed
        );
    }
}

struct Fixed(AtomicUsize);
#[async_trait]
impl ModelProvider for Fixed {
    fn model_name(&self) -> &str {
        "fixed"
    }
    async fn chat(&self, _: &[ChatMessage], _: &[ToolDefinition]) -> Result<ModelResponse> {
        let n = self.0.fetch_add(1, Ordering::SeqCst);
        Ok(ModelResponse {
            content: Some("x".repeat(512)),
            reasoning_content: None,
            usage: TokenUsage::default(),
            tool_calls: vec![ToolCall {
                id: format!("call_{n:04}"),
                kind: "function".into(),
                function: FunctionCall {
                    name: "update_todo".into(),
                    arguments: r#"{"items":[{"id":"1","title":"fixed","status":"in_progress"}]}"#
                        .into(),
                },
            }],
        })
    }
}

#[tokio::test]
async fn checkpoint_growth() {
    let mut sizes = Vec::new();
    for n in [10, 50, 100] {
        let f = Fixture::new();
        let mut runner = f.runner();
        runner.model = Arc::new(Fixed(AtomicUsize::new(0)));
        runner.cfg.max_steps = n;
        runner.cfg.observe_mode = ObserveMode::Lazy;
        let r = runner
            .run("measure", CancellationToken::new())
            .await
            .unwrap();
        let sid = &r.session_id;
        assert_eq!(r.total_steps, n);
        let store = &f.0;
        let path = store.session_dir(sid).join("checkpoints.jsonl");
        let log = fs::read(&path).unwrap();
        let records: Vec<_> = log
            .split_inclusive(|b| *b == b'\n')
            .filter(|l| l.len() > 1)
            .collect();
        assert_eq!(records.len(), n as usize);
        let size = log.len();
        let mut times = Vec::new();
        let state = store.load_conversation_state(sid).await.unwrap();
        for _ in 0..5 {
            let now = Instant::now();
            let fork = store.fork_session(sid, Some(n)).await.unwrap();
            times.push(now.elapsed().as_micros());
            let restored = store
                .load_conversation_state(&fork.session_id)
                .await
                .unwrap();
            assert_eq!(
                serde_json::to_vec(&state.messages).unwrap(),
                serde_json::to_vec(&restored.messages).unwrap()
            );
        }
        times.sort();
        println!(
            "M3 n={n} log={size} last={} fork_us={} state={}",
            records.last().unwrap().len(),
            times[2],
            fs::metadata(store.session_dir(sid).join("state.json"))
                .unwrap()
                .len()
        );
        sizes.push(size);
    }
    assert!(sizes[2] < 3 * sizes[1], "{sizes:?}");
}

#[tokio::test]
async fn reservation_survives_prune_before_turn_started() {
    let f = Fixture::new();
    f.start("saved").await;
    let mut old = f.0.read_meta("saved").await.unwrap();
    old.updated_at -= chrono::Duration::days(1);
    f.0.write_meta(&old).await.unwrap();
    f.start("newer").await;
    let other = TrajectoryStore::new(f.0.root_dir());
    let resume = f.0.prepare_session("saved".into(), true).await.unwrap();
    assert!(other.prepare_session("saved".into(), true).await.is_err());
    assert_eq!(other.prune_sessions(1, 0).await.unwrap().0, 0);
    assert_eq!(
        other.read_meta("saved").await.unwrap().status,
        SessionStatus::Completed
    );
    let result = f
        .runner()
        .run_prepared(
            resume,
            "next",
            options("saved", true),
            None,
            CancellationToken::new(),
        )
        .await
        .unwrap();
    assert_eq!(result.total_steps, 2);
    assert!(other.prepare_session("saved".into(), false).await.is_err());
    assert!(other.prepare_session("missing".into(), true).await.is_err());
    assert!(!other.session_dir("missing").exists());
    assert!(other
        .prepare_session("../saved".into(), true)
        .await
        .is_err());
    assert_eq!(other.prune_sessions(1, 0).await.unwrap().0, 1);
    assert_eq!(other.read_meta("saved").await.unwrap().turns, 2);
}

#[tokio::test]
async fn legacy_delta_gap_and_rebase() {
    use crate::trajectory::{CheckpointWriter, StepCheckpoint};
    let f = Fixture::new();
    f.start("saved").await;
    let store = &f.0;
    let path = store.session_dir("saved").join("checkpoints.jsonl");
    let mut cp = StepCheckpoint {
        step: 1,
        turn: 1,
        saved_at: Utc::now(),
        messages: vec![ChatMessage::system("sys"), ChatMessage::user("legacy")],
    };
    // No trailing newline, as with a legacy copy interrupted before the final LF.
    let legacy = serde_json::to_vec(&cp).unwrap();
    fs::write(&path, &legacy).unwrap();
    let mut writer = CheckpointWriter::default();
    for step in 2..=6 {
        cp.step = step;
        if step == 5 {
            cp.messages.truncate(1);
        }
        cp.messages
            .push(ChatMessage::user(format!("turn {step} sk-M3private")));
        writer.append(store, "saved", cp.clone()).await.unwrap();
    }
    let bytes = fs::read_to_string(&path).unwrap();
    assert!(bytes.as_bytes().starts_with(&legacy));
    assert!(!bytes.contains("M3private"));
    let steps = store.load_step_checkpoints("saved").await.unwrap();
    assert_eq!(
        steps.iter().map(|s| s.messages.len()).collect::<Vec<_>>(),
        [2, 3, 4, 5, 2, 3]
    );
    for cp in &steps {
        let fork = store.fork_session("saved", Some(cp.step)).await.unwrap();
        assert_eq!(
            store
                .load_conversation_state(&fork.session_id)
                .await
                .unwrap()
                .messages,
            cp.messages
        );
    }
    let mut lines = bytes.lines().collect::<Vec<_>>();
    assert!(lines[2].starts_with('['));
    assert!(serde_json::from_str::<StepCheckpoint>(lines[2]).is_err());
    lines[2] = "{";
    fs::write(&path, lines.join("\n")).unwrap();
    assert_eq!(
        store.list_checkpoint_steps("saved").await.unwrap(),
        [1, 2, 5, 6]
    );
    assert_eq!(
        store
            .fork_session("saved", Some(4))
            .await
            .unwrap()
            .total_steps,
        2
    );
}

#[tokio::test]
async fn compaction_and_stale_state() {
    let f = Fixture::new();
    let mut runner = f.runner();
    runner.model = Arc::new(Fixed(AtomicUsize::new(0)));
    runner.cfg.max_steps = 10;
    runner.cfg.observe_mode = ObserveMode::Lazy;
    let store = &f.0;
    let id = runner
        .run("compact", CancellationToken::new())
        .await
        .unwrap()
        .session_id;
    let before = store.load_conversation_state(&id).await.unwrap();
    assert!(crate::compact_session_state(store, None, &id)
        .await
        .unwrap()
        .is_some());
    let after = store.load_conversation_state(&id).await.unwrap();
    assert_eq!(after.messages[0], before.messages[0]);
    assert_ne!(after.messages, before.messages);
    assert_valid_tool_call_sequence(&after.messages);
    assert_eq!(store.list_checkpoint_steps(&id).await.unwrap().len(), 10);
    let fork = store.fork_session(&id, Some(10)).await.unwrap();
    assert_eq!(
        store
            .load_conversation_state(&fork.session_id)
            .await
            .unwrap()
            .messages,
        after.messages
    );
    let mut stale = before;
    stale.total_steps = 1;
    store.save_conversation_state(&stale).await.unwrap();
    let recovered = store.prepare_session(id, true).await.unwrap();
    assert_eq!(recovered.history.unwrap().1, after.messages);
}

#[tokio::test]
async fn interrupted_delta_and_stale_meta() {
    let f = Fixture::new();
    let mut runner = f.runner();
    runner.model = Arc::new(Fixed(AtomicUsize::new(0)));
    runner.cfg.max_steps = 4;
    let store = &f.0;
    let sid = runner
        .run("interrupt", CancellationToken::new())
        .await
        .unwrap()
        .session_id;
    let dir = store.session_dir(&sid);
    let log = dir.join("checkpoints.jsonl");
    let expected = store.load_step_checkpoints(&sid).await.unwrap()[2]
        .messages
        .clone();
    let len = fs::metadata(&log).unwrap().len();
    fs::OpenOptions::new()
        .write(true)
        .open(log)
        .unwrap()
        .set_len(len - 12)
        .unwrap();
    fs::remove_file(dir.join("state.json")).unwrap();
    let mut meta = store.read_meta(&sid).await.unwrap();
    assert!(store.prepare_session(sid.clone(), true).await.is_err());
    meta.status = SessionStatus::Running;
    store.write_meta(&meta).await.unwrap();
    let recovered = store.prepare_session(sid, true).await.unwrap();
    let (meta, msgs) = recovered.history.unwrap();
    assert_eq!(meta.total_steps, 4);
    assert_eq!(msgs, expected);
}
