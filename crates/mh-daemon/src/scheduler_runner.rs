use crate::web::{spawn_agent_task, StartTaskParams, WebState};
use axum::http::StatusCode;
use chrono::Utc;
use mh_core::{events::HarnessEvent, HarnessProfile, ObserveMode, SessionStatus, TrajectoryStore};
use mh_policy::PolicyMode;
use mh_scheduler::{
    sleep_until_alarm, spawn_system_sentinel_watcher, ScheduledJob, SentinelEvalReport,
    SentinelEvent,
};
use serde::Serialize;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;
use tracing::{info, warn};

#[derive(Debug, Clone, Serialize)]
pub struct SentinelDispatchSummary {
    pub matched_count: usize,
    pub matched_job_ids: Vec<String>,
    pub dropped_reason: Option<String>,
    pub skipped_guards: Vec<String>,
}

/// Spawn the persistent Cron alarm loop (using Linux `timerfd` when available)
/// and the zero-polling Netlink USB / `/sys` battery sentinel watcher.
pub fn spawn_scheduler_loops(state: Arc<WebState>, cancel: CancellationToken) {
    let st_cron = state.clone();
    let cancel_cron = cancel.clone();
    tokio::spawn(async move {
        loop {
            if cancel_cron.is_cancelled() {
                break;
            }
            if let Err(err) = run_due_cron_tick(&st_cron).await {
                warn!(error = %err, "scheduler cron tick failed");
            }
            let sleep_dur = match st_cron.scheduler.next_cron_wake_time().await {
                Ok(Some(next_dt)) => {
                    let diff_ms = (next_dt - Utc::now()).num_milliseconds();
                    if diff_ms <= 0 {
                        Duration::from_millis(200)
                    } else {
                        Duration::from_millis((diff_ms as u64).min(300_000))
                    }
                }
                _ => Duration::from_secs(300),
            };
            sleep_until_alarm(sleep_dur, &st_cron.scheduler_notify, &cancel_cron).await;
        }
    });

    let (ev_tx, mut ev_rx) = mpsc::unbounded_channel::<SentinelEvent>();
    let _watcher = spawn_system_sentinel_watcher(ev_tx, cancel.clone());
    tokio::spawn(async move {
        loop {
            tokio::select! {
                _ = cancel.cancelled() => break,
                maybe_ev = ev_rx.recv() => {
                    let Some(ev) = maybe_ev else { break; };
                    if let Err(err) = handle_sentinel_event(&state, ev).await {
                        warn!(error = %err, "sentinel event dispatch failed");
                    }
                }
            }
        }
    });
}

/// Claim and launch all Cron jobs due at the current timestamp.
pub async fn run_due_cron_tick(state: &Arc<WebState>) -> anyhow::Result<usize> {
    let now = Utc::now();
    let claimed = state.scheduler.claim_due_cron_jobs(now, None).await?;
    let count = claimed.len();
    for job in claimed {
        let st = state.clone();
        tokio::spawn(async move {
            execute_scheduled_job(st, job, "cron", "scheduled", String::new()).await;
        });
    }
    Ok(count)
}

/// Evaluate a local sentinel event strictly at 0 LLM tokens; launch matched jobs only.
pub async fn handle_sentinel_event(
    state: &Arc<WebState>,
    ev: SentinelEvent,
) -> anyhow::Result<SentinelDispatchSummary> {
    let jobs = state.scheduler.list_jobs().await?;
    let privacy = state
        .cfg
        .read()
        .await
        .policy
        .privacy_blocked_packages
        .clone();
    let now = Utc::now();
    let report = state.sentinel_eval.evaluate(&jobs, &ev, &privacy, now);
    dispatch_sentinel_matches(state, ev, now, report).await
}

pub(crate) async fn dispatch_sentinel_matches(
    state: &Arc<WebState>,
    ev: SentinelEvent,
    now: chrono::DateTime<Utc>,
    mut report: SentinelEvalReport,
) -> anyhow::Result<SentinelDispatchSummary> {
    if report.matched.is_empty() {
        return Ok(SentinelDispatchSummary {
            matched_count: 0,
            matched_job_ids: Vec::new(),
            dropped_reason: report.dropped_reason,
            skipped_guards: report.skipped_guards,
        });
    }

    let payload_str = serde_json::to_string(&ev).unwrap_or_default();
    let source = ev.trigger_type().as_str().to_string();
    let mut ids = Vec::with_capacity(report.matched.len());

    for m in report.matched {
        let job = match state.scheduler.claim_event_job(&m.job, now).await {
            Ok(Some(job)) => job,
            Ok(None) => {
                report
                    .skipped_guards
                    .push(format!("{}:claim_rejected", m.job.id));
                continue;
            }
            Err(err) => {
                warn!(job_id = %m.job.id, error = %err, "failed claiming event job");
                continue;
            }
        };
        ids.push(job.id.clone());
        let st = state.clone();
        let src = source.clone();
        let payload = payload_str.clone();
        let ctx = m.context_summary;
        tokio::spawn(async move {
            execute_scheduled_job(st, job, &src, &payload, ctx).await;
        });
    }

    Ok(SentinelDispatchSummary {
        matched_count: ids.len(),
        matched_job_ids: ids,
        dropped_reason: report.dropped_reason,
        skipped_guards: report.skipped_guards,
    })
}

async fn execute_scheduled_job(
    state: Arc<WebState>,
    job: ScheduledJob,
    trigger_source: &str,
    trigger_payload: &str,
    extra_ctx: String,
) {
    let run_id = match state
        .scheduler
        .record_run_start(&job.id, trigger_source, Some(trigger_payload))
        .await
    {
        Ok(id) => id,
        Err(err) => {
            warn!(job_id = %job.id, error = %err, "failed to record scheduler run_start");
            return;
        }
    };

    let task_prompt = if extra_ctx.trim().is_empty() {
        job.prompt.clone()
    } else {
        format!(
            "{}\n\n[Local Sentinel Trigger Context]\n{}",
            job.prompt, extra_ctx
        )
    };

    for attempt in 0..=2u8 {
        let global_mode = state.cfg.read().await.policy.mode;
        let effective_mode = cap_policy_mode(&job.policy_mode, global_mode);
        let virtual_display = job.display_target.eq_ignore_ascii_case("virtual");
        let observe_mode = if job.display_target.eq_ignore_ascii_case("none") {
            Some(ObserveMode::Lazy)
        } else {
            None
        };
        let profile = HarnessProfile::parse(&job.profile).or(Some(HarnessProfile::Assistant));

        info!(
            job_id = %job.id,
            run_id = %run_id,
            attempt,
            virtual_display,
            mode = ?effective_mode,
            "launching scheduled autonomy job"
        );

        match spawn_agent_task(
            &state,
            StartTaskParams {
                new_session_id: None,
                task: task_prompt.clone(),
                session_id: None,
                provider_id: None,
                model: None,
                reasoning_effort: None,
                mode: Some(effective_mode),
                max_steps: None,
                enable_vision: None,
                skill_ids: Vec::new(),
                practice_skill_id: None,
                virtual_display,
                profile,
                observe_mode,
                attachments: Vec::new(),
                max_prompt_tokens: Some(job.max_prompt_tokens),
                approval_timeout_secs: Some(job.approval_timeout_secs),
            },
        )
        .await
        {
            Err((StatusCode::CONFLICT, msg)) if attempt < 2 => {
                let _ = state
                    .scheduler
                    .update_job_last_status(&job.id, "deferred_collision")
                    .await;
                warn!(job_id = %job.id, reason = %msg, "scheduled job conflicted with active screen lane, retrying in 60s");
                tokio::time::sleep(Duration::from_secs(60)).await;
                continue;
            }
            Err((_, msg)) => {
                let _ = state
                    .scheduler
                    .record_run_finish(&run_id, None, "failed", None, 0, Some(&msg))
                    .await;
                let _ = state
                    .scheduler
                    .update_job_last_status(&job.id, "failed")
                    .await;
                broadcast_scheduler_update(&state, &job, "failed", &msg);
                state
                    .channels
                    .dispatch_proactive_report(
                        &state,
                        &job.id,
                        &job.name,
                        trigger_source,
                        "failed",
                        &msg,
                        None,
                    )
                    .await;
                return;
            }
            Ok((sid_slot, join_handle)) => {
                let _ = join_handle.await;
                let sid = sid_slot.read().await.clone();
                let (status_str, summary, tokens_used) = if let Some(ref s) = sid {
                    match state.store.read_meta(s).await {
                        Ok(meta) => {
                            let st = match meta.status {
                                SessionStatus::Completed => "completed",
                                SessionStatus::Cancelled => "cancelled",
                                SessionStatus::MaxStepsReached => "max_steps",
                                SessionStatus::Failed | SessionStatus::Running => "failed",
                            };
                            (
                                st,
                                meta.summary,
                                meta.total_prompt_tokens + meta.total_completion_tokens,
                            )
                        }
                        Err(_) => ("failed", "session metadata unavailable".to_string(), 0),
                    }
                } else {
                    ("failed", "session did not initialize".to_string(), 0)
                };

                if attempt < 2
                    && summary
                        .to_ascii_lowercase()
                        .contains("foreground collision:")
                {
                    let _ = state
                        .scheduler
                        .update_job_last_status(&job.id, "deferred_collision")
                        .await;
                    tokio::time::sleep(Duration::from_secs(60)).await;
                    continue;
                }

                let err_opt = (status_str == "failed").then_some(summary.as_str());
                let _ = state
                    .scheduler
                    .record_run_finish(
                        &run_id,
                        sid.as_deref(),
                        status_str,
                        Some(&summary),
                        tokens_used,
                        err_opt,
                    )
                    .await;
                let _ = state
                    .scheduler
                    .update_job_last_status(&job.id, status_str)
                    .await;
                broadcast_scheduler_update(&state, &job, status_str, &summary);
                state
                    .channels
                    .dispatch_proactive_report(
                        &state,
                        &job.id,
                        &job.name,
                        trigger_source,
                        status_str,
                        &summary,
                        sid.as_deref(),
                    )
                    .await;
                return;
            }
        }
    }
}

fn broadcast_scheduler_update(state: &WebState, job: &ScheduledJob, status: &str, summary: &str) {
    let preview: String = summary.chars().take(160).collect();
    let _ = state.events_tx.send(TrajectoryStore::make_event(
        &job.id,
        HarnessEvent::JobUpdated {
            job_id: job.id.clone(),
            kind: "scheduler".to_string(),
            label: job.name.clone(),
            status: status.to_string(),
            output_preview: preview,
        },
    ));
}

fn cap_policy_mode(job_mode_raw: &str, global: PolicyMode) -> PolicyMode {
    let requested = match job_mode_raw.trim().to_ascii_lowercase().as_str() {
        "observe_only" => PolicyMode::ObserveOnly,
        "full_auto" => PolicyMode::FullAuto,
        _ => PolicyMode::SafeGui,
    };
    let rank = |m: PolicyMode| -> u8 {
        match m {
            PolicyMode::ObserveOnly => 0,
            PolicyMode::SafeGui => 1,
            PolicyMode::FullAuto => 2,
        }
    };
    if rank(requested) <= rank(global) {
        requested
    } else {
        global
    }
}
