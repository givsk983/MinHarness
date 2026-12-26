#[allow(dead_code)]
#[path = "../src/config.rs"]
mod config;
#[allow(dead_code)]
#[path = "../src/local_llm.rs"]
mod local_llm;
use mh_core::trajectory::TrajectoryStore;
use mh_scheduler::SchedulerStore;
#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let root = std::path::PathBuf::from(std::env::args_os().nth(1).unwrap());
    let path = root.join("config.toml");
    let mut config = config::AppConfig::load(Some(&path))?;
    assert_eq!(config.server.bind, "127.0.0.1:18123");
    config.server.bind = "127.0.0.1:18124".into();
    config.save_to_file(&path)?;
    assert_eq!(
        config::AppConfig::load(Some(&path))?.server.bind,
        config.server.bind
    );
    let sessions = TrajectoryStore::new(root.join("sessions"));
    let _guard = sessions.prepare_session("legacy".into(), true).await?;
    let mut state = sessions.load_conversation_state("legacy").await?;
    assert_eq!(state.total_prompt_tokens, 42);
    assert_eq!(state.messages.len(), 2);
    let mut meta = sessions.read_meta("legacy").await?;
    assert_eq!(meta.task, "中文测试");
    state.messages.push(mh_model::ChatMessage::user("续聊"));
    state.turns += 1;
    meta.turns += 1;
    sessions.save_conversation_state(&state).await?;
    sessions.write_meta(&meta).await?;
    drop(_guard);
    let _reopened = sessions.prepare_session("legacy".into(), true).await?;
    assert_eq!(
        sessions
            .load_conversation_state("legacy")
            .await?
            .messages
            .len(),
        3
    );
    let jobs = SchedulerStore::new(root.join("jobs.sqlite"));
    let job = jobs.get_job("legacy").await?.unwrap();
    assert_eq!(job.max_prompt_tokens, 25000);
    let due = job.next_run_at.unwrap();
    assert_eq!(jobs.claim_due_cron_jobs(due, Some(0)).await?.len(), 1);
    assert!(jobs.claim_due_cron_jobs(due, Some(0)).await?.is_empty());
    assert_eq!(jobs.get_job("legacy").await?.unwrap().runs_today, 1);
    println!("Session, config and scheduler upgrade passed");
    Ok(())
}
