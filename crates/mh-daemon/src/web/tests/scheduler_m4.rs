use super::*;
use crate::scheduler_runner::dispatch_sentinel_matches;
use chrono::{DateTime, Duration, TimeZone, Utc};
use mh_scheduler::{ScheduledJob, SentinelEvent};
use tokio::sync::Barrier;

async fn setup(cap: u32) -> (std::path::PathBuf, Arc<WebState>, ScheduledJob) {
    let tmp = std::env::temp_dir().join(format!("mh_m4_{}", uuid::Uuid::new_v4()));
    let state = WebState::new(
        AppConfig::default(),
        tmp.join("minharness.toml"),
        "test_token".into(),
        Arc::new(DummyDevice),
        TrajectoryStore::new(&tmp),
        SkillStore::new(tmp.join("skills")),
    );
    // DummyDevice rejects virtual display creation before any model call.
    let input = serde_json::from_value(serde_json::json!({
        "name": "fixture", "trigger_type": "notification", "prompt": "fixture",
        "timezone": "+08:00", "cooldown_secs": 30, "max_runs_per_day": cap,
        "display_target": "virtual"
    }))
    .unwrap();
    let job = state.scheduler.upsert_job(input).await.unwrap();
    (tmp, state, job)
}

fn event(key: &str) -> SentinelEvent {
    serde_json::from_value(serde_json::json!({
        "kind": "notification", "package": "example.test", "key": key
    }))
    .unwrap()
}

fn before_midnight() -> DateTime<Utc> {
    Utc.with_ymd_and_hms(2026, 12, 12, 15, 59, 45).unwrap()
}

async fn wait_for_runs(state: &WebState, id: &str, expected: usize) {
    tokio::time::timeout(std::time::Duration::from_secs(5), async {
        loop {
            let runs = state.scheduler.list_runs(Some(id), 10).await.unwrap();
            if runs.len() >= expected && runs.iter().all(|run| run.finished_at.is_some()) {
                assert_eq!(runs.len(), expected);
                assert!(runs.iter().all(|run| run.session_id.is_some()));
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn last_slot_has_one_launch() {
    let (tmp, state, job) = setup(1).await;
    let barrier = Barrier::new(2);
    let now = before_midnight();
    let race = |ev: SentinelEvent| async {
        let jobs = state.scheduler.list_jobs().await.unwrap();
        let report = state.sentinel_eval.evaluate(&jobs, &ev, &[], now);
        assert_eq!(report.matched.len(), 1);
        barrier.wait().await;
        dispatch_sentinel_matches(&state, ev, now, report)
            .await
            .unwrap()
    };
    let (a, b) = tokio::join!(race(event("A")), race(event("B")));
    let launches = a.matched_count + b.matched_count;
    let after = state.scheduler.get_job(&job.id).await.unwrap().unwrap();
    assert_eq!((after.runs_today, launches), (1, 1));
    assert_eq!(a.skipped_guards.len() + b.skipped_guards.len(), 1);
    wait_for_runs(&state, &job.id, 1).await;
    let _ = std::fs::remove_dir_all(tmp);
}

#[tokio::test]
async fn stale_match_after_disable_or_delete() {
    let (tmp, state, job) = setup(1).await;
    let now = before_midnight();
    for key in ["disable", "delete"] {
        let ev = event(key);
        let report = state
            .sentinel_eval
            .evaluate(std::slice::from_ref(&job), &ev, &[], now);
        assert_eq!(report.matched.len(), 1);
        if key == "disable" {
            state.scheduler.toggle_job(&job.id, false).await.unwrap();
        } else {
            assert!(state.scheduler.delete_job(&job.id).await.unwrap());
        }
        let result = dispatch_sentinel_matches(&state, ev, now, report)
            .await
            .unwrap();
        assert_eq!(result.matched_count, 0);
        assert!(result.matched_job_ids.is_empty());
        if key == "disable" {
            assert_eq!(
                state
                    .scheduler
                    .get_job(&job.id)
                    .await
                    .unwrap()
                    .unwrap()
                    .runs_today,
                0
            );
        }
    }
    assert!(state
        .scheduler
        .list_runs(Some(&job.id), 10)
        .await
        .unwrap()
        .is_empty());
    let _ = std::fs::remove_dir_all(tmp);
}

#[tokio::test]
async fn stale_snapshot_dedup_cap_and_midnight() {
    let (tmp, state, job) = setup(1).await;
    let start = before_midnight();
    // All evaluations deliberately use the original, unclaimed snapshot.
    for (key, seconds, accepted) in [
        ("A", 0, 1),
        ("A", 1, 0),
        ("B", 29, 0),
        ("C", 30, 1),
        ("D", 60, 0),
    ] {
        let ev = event(key);
        let now = start + Duration::seconds(seconds);
        let report = state
            .sentinel_eval
            .evaluate(std::slice::from_ref(&job), &ev, &[], now);
        if seconds == 1 {
            assert!(report.skipped_guards[0].ends_with(":dedup"));
        }
        let result = dispatch_sentinel_matches(&state, ev, now, report)
            .await
            .unwrap();
        assert_eq!(result.matched_count, accepted, "{key}");
        if accepted == 1 {
            wait_for_runs(&state, &job.id, if seconds == 0 { 1 } else { 2 }).await;
        }
    }
    let after = state.scheduler.get_job(&job.id).await.unwrap().unwrap();
    assert_eq!(after.runs_today_date.as_deref(), Some("2026-12-13"));
    assert_eq!(after.runs_today, 1);
    assert_eq!(after.last_run_at, Some(start + Duration::seconds(30)));
    let _ = std::fs::remove_dir_all(tmp);
}
