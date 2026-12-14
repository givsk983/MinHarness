use super::*;
use std::sync::Mutex as StdMutex;

fn new_incoming(id: &str, text: &str, persist: bool) -> Incoming<String> {
    Incoming {
        id: id.into(),
        payload: text.into(),
        persist,
    }
}

fn test_dir() -> PathBuf {
    std::env::temp_dir().join(format!("mh_m5_inbox_{}", uuid::Uuid::new_v4()))
}

#[tokio::test]
async fn matrix_retries_first_cursor_without_repeating_bootstrap() -> Result<()> {
    let dir = test_dir();
    let manager = ChannelManager::new(dir.clone());
    let inbox = &manager.store.inbox;
    inbox
        .db(|db| {
            Ok(db.execute_batch(
                "CREATE TRIGGER fail_boot BEFORE INSERT ON poll_cursor
         BEGIN SELECT RAISE(ABORT, 'bootstrap storage failure'); END;",
            )?)
        })
        .await?;
    let cancel = CancellationToken::new();
    let calls = StdMutex::new(Vec::new());
    let polling = manager.run_polling(
        "mx",
        ChannelKind::Matrix,
        &cancel,
        |cursor| {
            let mut seen = calls.lock().unwrap();
            seen.push(cursor);
            if seen.len() == 2 {
                cancel.cancel();
            }
            std::future::ready(Ok((Some("first".into()), Vec::<Incoming<String>>::new())))
        },
        |_| std::future::ready(()),
    );
    let repair = async {
        loop {
            if manager
                .runtime
                .read()
                .await
                .get("mx")
                .is_some_and(|s| s.status == "error")
            {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        inbox
            .db(|db| Ok(db.execute_batch("DROP TRIGGER fail_boot;")?))
            .await
            .unwrap();
    };
    tokio::time::timeout(Duration::from_secs(6), async {
        tokio::join!(polling, repair);
    })
    .await?;
    std::fs::remove_dir_all(dir)?;
    assert_eq!(calls.into_inner().unwrap(), [None, Some("first".into())]);
    Ok(())
}

#[tokio::test]
async fn telegram_single_dispatch_survives_restart_and_duplicate_update() -> Result<()> {
    let dir = test_dir();
    let kind = ChannelKind::Telegram;
    let manager = ChannelManager::new(dir.clone());
    let inbox = &manager.store.inbox;
    inbox
        .receive("tg", kind, "501", &[new_incoming("500", "/status", true)])
        .await?;
    assert_eq!(manager.poll_cursor("tg", kind).await?, None);
    drop(manager);

    let manager = ChannelManager::new(dir.clone());
    let inbox = &manager.store.inbox;
    let cancel = CancellationToken::new();
    let calls = StdMutex::new(Vec::new());
    let dispatch = |payload: String| {
        calls.lock().unwrap().push(payload);
        std::future::ready(())
    };
    let batch = inbox.pending("tg", kind).await?.unwrap();
    manager
        .drain_inbox("tg", kind, batch, vec![], &cancel, dispatch)
        .await?;
    assert_eq!(
        manager.poll_cursor("tg", kind).await?.as_deref(),
        Some("501")
    );
    inbox
        .receive("tg", kind, "501", &[new_incoming("500", "/status", true)])
        .await?;
    let duplicate = inbox.pending("tg", kind).await?.unwrap();
    manager
        .drain_inbox("tg", kind, duplicate, vec![], &cancel, dispatch)
        .await?;
    assert_eq!(calls.into_inner().unwrap(), ["/status"]);
    std::fs::remove_dir_all(dir)?;
    Ok(())
}

#[tokio::test]
async fn matrix_restart_preserves_done_and_uncertain_and_dispatches_batch_tail() -> Result<()> {
    let dir = test_dir();
    let kind = ChannelKind::Matrix;
    let manager = ChannelManager::new(dir.clone());
    let inbox = &manager.store.inbox;
    inbox
        .receive::<String>("mx", kind, "bootstrap", &[])
        .await?;
    inbox.commit("mx", kind).await?;
    inbox
        .receive(
            "mx",
            kind,
            "b2",
            &[
                new_incoming("$finished", "finished", true),
                new_incoming("$interrupted", "interrupted", true),
                new_incoming("$tail", "tail", true),
            ],
        )
        .await?;
    inbox
        .transition("mx", kind, "$finished", "received", "dispatching")
        .await?;
    inbox
        .transition("mx", kind, "$finished", "dispatching", "done")
        .await?;
    inbox
        .transition("mx", kind, "$interrupted", "received", "dispatching")
        .await?;
    assert!(inbox.commit("mx", kind).await.is_err());
    assert_eq!(
        manager.poll_cursor("mx", kind).await?.as_deref(),
        Some("bootstrap")
    );
    drop(manager);

    let manager = ChannelManager::new(dir.clone());
    let inbox = &manager.store.inbox;
    let batch = inbox.pending("mx", kind).await?.unwrap();
    let calls = StdMutex::new(Vec::new());
    let dispatch = |payload: String| {
        calls.lock().unwrap().push(payload);
        std::future::ready(())
    };
    let cancel = CancellationToken::new();
    manager
        .drain_inbox("mx", kind, batch, vec![], &cancel, dispatch)
        .await?;
    assert_eq!(
        manager.poll_cursor("mx", kind).await?.as_deref(),
        Some("b2")
    );
    assert_eq!(
        inbox.last_uncertain("mx", kind).await?.as_deref(),
        Some("$interrupted")
    );
    inbox
        .receive(
            "mx",
            kind,
            "b3",
            &[
                new_incoming("$finished", "duplicate", true),
                new_incoming("$interrupted", "duplicate", true),
                new_incoming("$tail", "duplicate", true),
            ],
        )
        .await?;
    let batch = inbox.pending("mx", kind).await?.unwrap();
    manager
        .drain_inbox("mx", kind, batch, vec![], &cancel, dispatch)
        .await?;
    assert_eq!(calls.into_inner().unwrap(), ["tail"]);
    std::fs::remove_dir_all(dir)?;
    Ok(())
}

#[tokio::test]
async fn failed_sql_write_rolls_back_batch_and_sensitive_body_requires_redelivery() -> Result<()> {
    let dir = test_dir();
    let kind = ChannelKind::Telegram;
    let manager = ChannelManager::new(dir.clone());
    let inbox = &manager.store.inbox;
    inbox
        .db(|db| {
            db.execute_batch(
                "CREATE TRIGGER fail_receipt BEFORE INSERT ON poll_message
             WHEN NEW.source_id = '502' BEGIN SELECT RAISE(ABORT, 'test write failure'); END;",
            )?;
            Ok(())
        })
        .await?;
    let updates = || {
        vec![
            new_incoming("501", "/status", true),
            new_incoming("502", "private", false),
        ]
    };
    assert!(inbox.receive("tg", kind, "503", &updates()).await.is_err());
    assert!(inbox.pending::<String>("tg", kind).await?.is_none());
    assert!(manager.poll_cursor("tg", kind).await?.is_none());
    inbox
        .db(|db| Ok(db.execute_batch("DROP TRIGGER fail_receipt;")?))
        .await?;
    inbox.receive("tg", kind, "503", &updates()).await?;
    drop(manager);

    let manager = ChannelManager::new(dir.clone());
    let inbox = &manager.store.inbox;
    let batch = inbox.pending("tg", kind).await?.unwrap();
    assert!(batch.needs_source());
    assert!(batch.entries[1].payload.is_none());
    let calls = StdMutex::new(Vec::new());
    let dispatch = |payload: String| {
        calls.lock().unwrap().push(payload);
        std::future::ready(())
    };
    let cancel = CancellationToken::new();
    assert!(manager
        .drain_inbox("tg", kind, batch, vec![], &cancel, dispatch)
        .await
        .is_err());
    assert!(manager.poll_cursor("tg", kind).await?.is_none());
    let batch = inbox.pending("tg", kind).await?.unwrap();
    manager
        .drain_inbox("tg", kind, batch, updates(), &cancel, dispatch)
        .await?;
    assert_eq!(
        manager.poll_cursor("tg", kind).await?.as_deref(),
        Some("503")
    );
    assert_eq!(calls.into_inner().unwrap(), ["/status", "private"]);
    std::fs::remove_dir_all(dir)?;
    Ok(())
}

#[tokio::test]
async fn failed_cursor_commit_preserves_completed_receipt_and_legacy_position() -> Result<()> {
    let dir = test_dir();
    std::fs::create_dir_all(&dir)?;
    std::fs::write(dir.join("cursors.json"), br#"{"tg":"500"}"#)?;
    let manager = ChannelManager::new(dir.clone());
    let inbox = &manager.store.inbox;
    let kind = ChannelKind::Telegram;
    assert_eq!(
        manager.poll_cursor("tg", kind).await?.as_deref(),
        Some("500")
    );
    inbox
        .receive("tg", kind, "501", &[new_incoming("500", "/status", true)])
        .await?;
    inbox
        .db(|db| {
            db.execute_batch(
                "CREATE TRIGGER fail_commit BEFORE UPDATE OF committed ON poll_cursor
             BEGIN SELECT RAISE(ABORT, 'test cursor failure'); END;",
            )?;
            Ok(())
        })
        .await?;
    let batch = inbox.pending("tg", kind).await?.unwrap();
    let cancel = CancellationToken::new();
    let disk_error = manager
        .drain_inbox("tg", kind, batch, vec![], &cancel, |body: String| {
            assert_eq!(body, "/status");
            std::future::ready(())
        })
        .await;
    assert!(disk_error.is_err());
    assert_eq!(
        manager.poll_cursor("tg", kind).await?.as_deref(),
        Some("500")
    );
    drop(manager);

    let manager = ChannelManager::new(dir.clone());
    let inbox = &manager.store.inbox;
    inbox
        .db(|db| Ok(db.execute_batch("DROP TRIGGER fail_commit;")?))
        .await?;
    let batch = inbox.pending("tg", kind).await?.unwrap();
    manager
        .drain_inbox("tg", kind, batch, vec![], &cancel, |_: String| async {
            panic!("completed message dispatched again")
        })
        .await?;
    assert_eq!(
        manager.poll_cursor("tg", kind).await?.as_deref(),
        Some("501")
    );
    std::fs::remove_dir_all(dir)?;
    Ok(())
}
