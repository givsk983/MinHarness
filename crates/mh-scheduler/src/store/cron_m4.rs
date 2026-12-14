use super::*;
use chrono::Duration;

async fn fixture(
    cooldown: u64,
    policy: &str,
    quiet: Option<&str>,
) -> (SchedulerStore, DateTime<Utc>) {
    let db = std::env::temp_dir().join(format!("mh_m4_{}.db", Uuid::new_v4()));
    let store = SchedulerStore::new(db);
    let input = serde_json::from_value(serde_json::json!({
        "id": "cron", "name": "cron", "trigger_type": "cron", "prompt": "fixture",
        "cron_expr": "* * * * *", "timezone": "+08:00", "cooldown_secs": cooldown,
        "missed_policy": policy, "quiet_hours": quiet
    }))
    .unwrap();
    let job = store.upsert_job(input).await.unwrap();
    assert_eq!(job.cooldown_secs, cooldown);
    let start = Utc.with_ymd_and_hms(2026, 12, 12, 15, 59, 0).unwrap();
    open_and_init(store.db_path())
        .unwrap()
        .execute(
            "UPDATE scheduled_jobs SET next_run_at = ?1 WHERE id = 'cron'",
            params![start.timestamp_millis()],
        )
        .unwrap();
    assert_eq!(
        store.claim_due_cron_jobs(start, None).await.unwrap().len(),
        1
    );
    (store, start)
}

async fn skipped(store: &SchedulerStore, start: DateTime<Utc>, now: DateTime<Utc>, reason: &str) {
    assert!(store
        .claim_due_cron_jobs(now, None)
        .await
        .unwrap()
        .is_empty());
    let after = store.get_job("cron").await.unwrap().unwrap();
    assert_eq!(after.last_status.as_deref(), Some(reason));
    assert_eq!(after.last_run_at, Some(start));
    assert_eq!(after.runs_today_date.as_deref(), Some("2026-12-12"));
    assert_eq!(after.runs_today, 1);
    let next = Some(now + Duration::minutes(1));
    assert_eq!(after.next_run_at, next);
    assert_eq!(store.next_cron_wake_time().await.unwrap(), next);
    assert!(store
        .claim_due_cron_jobs(now, None)
        .await
        .unwrap()
        .is_empty());
}

#[tokio::test]
async fn cooldown_across_midnight_and_exact_expiry() {
    let (store, start) = fixture(120, "skip", None).await;
    skipped(
        &store,
        start,
        start + Duration::minutes(1),
        "skipped_cooldown",
    )
    .await;
    let due = start + Duration::minutes(2);
    let jobs = store.claim_due_cron_jobs(due, None).await.unwrap();
    assert_eq!(jobs.len(), 1);
    assert_eq!(jobs[0].last_run_at, Some(due));
    assert_eq!(jobs[0].runs_today_date.as_deref(), Some("2026-12-13"));
    assert_eq!(jobs[0].runs_today, 1);
    assert_eq!(jobs[0].next_run_at, Some(due + Duration::minutes(1)));
    std::fs::remove_file(store.db_path()).unwrap();
}

#[tokio::test]
async fn missed_and_quiet_reasons_precede_cooldown() {
    for (policy, quiet, reason) in [
        ("skip", None, "missed_skipped"),
        ("catch_up_once", Some("00:00-01:00"), "skipped_quiet_hours"),
        ("catch_up_once", None, "skipped_cooldown"),
    ] {
        let (store, start) = fixture(300, policy, quiet).await;
        skipped(&store, start, start + Duration::minutes(3), reason).await;
        std::fs::remove_file(store.db_path()).unwrap();
    }
}

#[tokio::test]
async fn catch_up_once_at_or_after_expiry() {
    for cooldown in [0, 180] {
        let (store, start) = fixture(cooldown, "catch_up_once", None).await;
        let now = start + Duration::minutes(3);
        assert_eq!(store.claim_due_cron_jobs(now, None).await.unwrap().len(), 1);
        assert!(store
            .claim_due_cron_jobs(now, None)
            .await
            .unwrap()
            .is_empty());
        assert_eq!(
            store.next_cron_wake_time().await.unwrap(),
            Some(now + Duration::minutes(1))
        );
        std::fs::remove_file(store.db_path()).unwrap();
    }
}
