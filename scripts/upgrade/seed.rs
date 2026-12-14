#[allow(dead_code)]
#[path = "../src/config.rs"]
mod config;
use chrono::Utc;
use mh_core::trajectory::{ConversationState, SessionMeta, TrajectoryStore};
use mh_model::ChatMessage;
use mh_scheduler::{SchedulerStore, UpsertJobInput};

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let root = std::path::PathBuf::from(std::env::args_os().nth(1).unwrap());
    let path = root.join("config.toml");
    let sessions = TrajectoryStore::new(root.join("sessions"));
    let jobs = SchedulerStore::new(root.join("jobs.sqlite"));
    let mut config = config::AppConfig::default();
    config.server.bind = "127.0.0.1:18123".into();
    config.save_to_file(&path)?;
    let meta: SessionMeta = serde_json::from_value(serde_json::json!({
        "session_id": "legacy",
        "task": "中文测试",
        "model": "mock",
        "status": mh_core::events::SessionStatus::Completed,
        "summary": "ok",
        "created_at": Utc::now(),
        "updated_at": Utc::now(),
        "turns": 1,
        "total_steps": 1,
        "total_prompt_tokens": 42,
        "total_cache_hit_tokens": 0,
        "total_completion_tokens": 1
    }))?;
    sessions.init_session(&meta).await?;
    sessions
        .save_conversation_state(&ConversationState {
            session_id: "legacy".into(),
            turns: 1,
            total_steps: 1,
            total_prompt_tokens: 42,
            total_cache_hit_tokens: 0,
            total_completion_tokens: 1,
            messages: vec![ChatMessage::system("fixed"), ChatMessage::user("中文测试")],
        })
        .await?;
    jobs.upsert_job(UpsertJobInput {
        id: Some("legacy".into()),
        name: "legacy".into(),
        enabled: true,
        trigger_type: "cron".into(),
        cron_expr: Some("0 8 * * *".into()),
        timezone: Some("UTC".into()),
        missed_policy: Some("catch_up_once".into()),
        event_rule_json: None,
        prompt: "test".into(),
        profile: None,
        display_target: Some("none".into()),
        policy_mode: None,
        cooldown_secs: None,
        quiet_hours: None,
        max_runs_per_day: Some(3),
        max_prompt_tokens: Some(25000),
        approval_timeout_secs: Some(60),
    })
    .await?;
    Ok(())
}
