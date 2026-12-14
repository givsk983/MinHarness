use crate::events::{HarnessEvent, TimestampedEvent};
use crate::spill::take_head_chars;
use crate::trajectory::TrajectoryStore;
use anyhow::{anyhow, Result};
use chrono::{DateTime, Utc};
use mh_android::{DeviceBackend, GuiAction, UiSnapshot};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::sync::Arc;
use tokio::sync::{broadcast, Notify, RwLock};
use tokio::time::{timeout, Duration};
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

const MAX_RUNNING_JOBS: usize = 4;
const MAX_RETAINED_FINISHED_JOBS: usize = 20;
const MAX_JOB_OUTPUT_CHARS: usize = 256 * 1024;

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum JobState {
    Running,
    Completed,
    Failed,
    Cancelled,
}

impl JobState {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Running => "running",
            Self::Completed => "completed",
            Self::Failed => "failed",
            Self::Cancelled => "cancelled",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct JobSnapshot {
    pub job_id: String,
    pub kind: String,
    pub label: String,
    pub status: JobState,
    pub started_at: DateTime<Utc>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub finished_at: Option<DateTime<Utc>>,
    pub output: String,
}

struct ManagedJob {
    snapshot: JobSnapshot,
    cancel: CancellationToken,
    notify: Arc<Notify>,
}

/// Asynchronous background job manager (`@deepseek-ai/dsh-jobs` style) for long-running
/// APK builds, logcat checks, forensics sampling, or shell commands.
#[derive(Clone, Default)]
pub struct JobManager {
    inner: Arc<RwLock<HashMap<String, ManagedJob>>>,
}

impl JobManager {
    pub fn new() -> Self {
        Self::default()
    }

    pub async fn start_job(
        &self,
        kind: String,
        label: String,
        device: Arc<dyn DeviceBackend>,
        inner_action: GuiAction,
        snap: UiSnapshot,
        parent_cancel: &CancellationToken,
        event_sink: Option<(broadcast::Sender<TimestampedEvent>, String)>,
    ) -> Result<JobSnapshot> {
        {
            let guard = self.inner.read().await;
            let active = guard
                .values()
                .filter(|j| j.snapshot.status == JobState::Running)
                .count();
            if active >= MAX_RUNNING_JOBS {
                return Err(anyhow!(
                    "background job limit reached ({} active jobs); wait for or cancel an existing job first",
                    MAX_RUNNING_JOBS
                ));
            }
        }

        let job_id = format!("job_{}", &Uuid::new_v4().simple().to_string()[..8]);
        let child_cancel = parent_cancel.child_token();
        let notify = Arc::new(Notify::new());
        let initial = JobSnapshot {
            job_id: job_id.clone(),
            kind: kind.clone(),
            label: label.clone(),
            status: JobState::Running,
            started_at: Utc::now(),
            finished_at: None,
            output: String::new(),
        };

        {
            let mut guard = self.inner.write().await;
            guard.insert(
                job_id.clone(),
                ManagedJob {
                    snapshot: initial.clone(),
                    cancel: child_cancel.clone(),
                    notify: notify.clone(),
                },
            );
            prune_finished_locked(&mut guard);
        }

        if let Some((ref tx, ref sid)) = event_sink {
            let _ = tx.send(TrajectoryStore::make_event(
                sid,
                HarnessEvent::JobUpdated {
                    job_id: job_id.clone(),
                    kind: kind.clone(),
                    label: label.clone(),
                    status: "running".to_string(),
                    output_preview: String::new(),
                },
            ));
        }

        let inner_map = self.inner.clone();
        let jid = job_id.clone();
        tokio::spawn(async move {
            let (final_state, raw_output) = tokio::select! {
                _ = child_cancel.cancelled() => (JobState::Cancelled, "Background job cancelled.".to_string()),
                res = device.execute_action(&inner_action, &snap) => match res {
                    Ok(out) => (JobState::Completed, out),
                    Err(err) => (JobState::Failed, format!("Background job error: {}", err)),
                }
            };

            let bounded_output = if raw_output.chars().count() > MAX_JOB_OUTPUT_CHARS {
                format!(
                    "{}\n...[output capped at {} chars]...",
                    take_head_chars(&raw_output, MAX_JOB_OUTPUT_CHARS),
                    MAX_JOB_OUTPUT_CHARS
                )
            } else {
                raw_output
            };

            let preview = take_head_chars(&mh_policy::redact_record_text(bounded_output.trim()), 220).to_string();
            {
                let mut guard = inner_map.write().await;
                if let Some(entry) = guard.get_mut(&jid) {
                    entry.snapshot.status = final_state;
                    entry.snapshot.finished_at = Some(Utc::now());
                    entry.snapshot.output = bounded_output;
                }
            }
            notify.notify_waiters();

            if let Some((tx, sid)) = event_sink {
                let _ = tx.send(TrajectoryStore::make_event(
                    &sid,
                    HarnessEvent::JobUpdated {
                        job_id: jid,
                        kind,
                        label,
                        status: final_state.as_str().to_string(),
                        output_preview: preview,
                    },
                ));
            }
        });

        Ok(initial)
    }

    pub async fn status(
        &self,
        job_id: Option<&str>,
        wait_secs: Option<u64>,
        cancel: &CancellationToken,
    ) -> Result<Vec<JobSnapshot>> {
        if let Some(id) = job_id.map(str::trim).filter(|s| !s.is_empty()) {
            let wait = wait_secs.unwrap_or(0).min(30);
            if wait > 0 {
                let notify_opt = {
                    let guard = self.inner.read().await;
                    let entry = guard
                        .get(id)
                        .ok_or_else(|| anyhow!("background job '{}' not found", id))?;
                    if entry.snapshot.status == JobState::Running {
                        Some(entry.notify.clone())
                    } else {
                        None
                    }
                };
                if let Some(notify) = notify_opt {
                    let _ = tokio::select! {
                        _ = cancel.cancelled() => (),
                        _ = timeout(Duration::from_secs(wait), notify.notified()) => (),
                    };
                }
            }

            let guard = self.inner.read().await;
            let entry = guard
                .get(id)
                .ok_or_else(|| anyhow!("background job '{}' not found", id))?;
            return Ok(vec![entry.snapshot.clone()]);
        }

        Ok(self.list().await)
    }

    pub async fn cancel(&self, job_id: &str) -> Result<bool> {
        let trimmed = job_id.trim();
        let mut guard = self.inner.write().await;
        let Some(entry) = guard.get_mut(trimmed) else {
            return Ok(false);
        };
        if entry.snapshot.status == JobState::Running {
            entry.cancel.cancel();
            entry.snapshot.status = JobState::Cancelled;
            entry.snapshot.finished_at = Some(Utc::now());
            entry.notify.notify_waiters();
            return Ok(true);
        }
        Ok(false)
    }

    pub async fn list(&self) -> Vec<JobSnapshot> {
        let guard = self.inner.read().await;
        let mut items: Vec<JobSnapshot> = guard.values().map(|j| j.snapshot.clone()).collect();
        items.sort_by(|a, b| b.started_at.cmp(&a.started_at));
        items
    }
}

fn prune_finished_locked(map: &mut HashMap<String, ManagedJob>) {
    let mut finished: Vec<(String, DateTime<Utc>)> = map
        .iter()
        .filter(|(_, j)| j.snapshot.status != JobState::Running)
        .map(|(k, j)| (k.clone(), j.snapshot.started_at))
        .collect();
    if finished.len() <= MAX_RETAINED_FINISHED_JOBS {
        return;
    }
    finished.sort_by(|a, b| b.1.cmp(&a.1));
    for (old_id, _) in finished.into_iter().skip(MAX_RETAINED_FINISHED_JOBS) {
        map.remove(&old_id);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use async_trait::async_trait;
    use mh_android::{DeviceInfo, ScreenSize};

    struct SlowMockDevice {
        delay_ms: u64,
    }

    #[async_trait]
    impl DeviceBackend for SlowMockDevice {
        async fn device_info(&self) -> Result<DeviceInfo> {
            Ok(DeviceInfo {
                model: "Mock".into(),
                android_version: "16".into(),
                sdk_int: 36,
                abi: "arm64-v8a".into(),
                screen: ScreenSize::default(),
                is_root_available: true,
                transport: "mock".into(),
                dex_bridge_active: false,
                active_display_id: 0,
            })
        }

        async fn list_packages(&self) -> Result<Vec<String>> {
            Ok(vec![])
        }

        async fn observe(&self, _capture_screenshot: bool) -> Result<UiSnapshot> {
            Ok(UiSnapshot::empty_unavailable("mock"))
        }

        async fn execute_action(&self, action: &GuiAction, _snap: &UiSnapshot) -> Result<String> {
            tokio::time::sleep(Duration::from_millis(self.delay_ms)).await;
            Ok(format!("finished:{:?}", action.action_signature()))
        }

        async fn run_shell(&self, _cmd: &str, _as_root: bool) -> Result<String> {
            Ok(String::new())
        }
    }

    #[tokio::test]
    async fn runs_waits_lists_and_cancels_background_jobs() {
        let mgr = JobManager::new();
        let cancel = CancellationToken::new();
        let dev: Arc<dyn DeviceBackend> = Arc::new(SlowMockDevice { delay_ms: 40 });
        let snap = UiSnapshot::empty_unavailable("mock");

        let started = mgr
            .start_job(
                "forensics".into(),
                "power check".into(),
                dev.clone(),
                GuiAction::ProbeForensics {
                    focus: "power".into(),
                    package_name: None,
                    sample_secs: Some(1),
                },
                snap.clone(),
                &cancel,
                None,
            )
            .await
            .unwrap();
        assert_eq!(started.status, JobState::Running);

        let waited = mgr
            .status(Some(&started.job_id), Some(2), &cancel)
            .await
            .unwrap();
        assert_eq!(waited[0].status, JobState::Completed);
        assert!(waited[0].output.contains("forensics:power"));

        let slow_dev: Arc<dyn DeviceBackend> = Arc::new(SlowMockDevice { delay_ms: 5000 });
        let job2 = mgr
            .start_job(
                "shell".into(),
                "long shell".into(),
                slow_dev,
                GuiAction::Shell {
                    command: "sleep 5".into(),
                    as_root: false,
                    purpose: Some("test".into()),
                },
                snap,
                &cancel,
                None,
            )
            .await
            .unwrap();
        assert!(mgr.cancel(&job2.job_id).await.unwrap());
        let after = mgr.status(Some(&job2.job_id), None, &cancel).await.unwrap();
        assert_eq!(after[0].status, JobState::Cancelled);
        assert_eq!(mgr.list().await.len(), 2);
    }
}
