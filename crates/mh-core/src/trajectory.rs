use crate::events::{HarnessEvent, SessionStatus, TimestampedEvent};
use anyhow::{Context, Result};
use chrono::{DateTime, Utc};
use mh_model::ChatMessage;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use tokio::fs::{self, OpenOptions};
use tokio::io::AsyncWriteExt;

fn default_turns() -> u32 {
    1
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SessionMeta {
    pub session_id: String,
    pub task: String,
    pub model: String,
    pub status: SessionStatus,
    pub summary: String,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
    #[serde(default = "default_turns")]
    pub turns: u32,
    pub total_steps: u32,
    pub total_prompt_tokens: u64,
    pub total_cache_hit_tokens: u64,
    pub total_completion_tokens: u64,
}

/// Persisted conversation checkpoint for multi-turn follow-up chat & crash recovery.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ConversationState {
    pub session_id: String,
    pub turns: u32,
    pub total_steps: u32,
    pub total_prompt_tokens: u64,
    pub total_cache_hit_tokens: u64,
    pub total_completion_tokens: u64,
    pub messages: Vec<ChatMessage>,
}

/// Offline trajectory audit & benchmark summary (Eval Harness primitive).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TrajectoryAudit {
    pub session_id: String,
    pub status: SessionStatus,
    pub total_steps: u32,
    pub observations: usize,
    pub avg_capture_ms: u64,
    pub model_calls: usize,
    pub avg_model_latency_ms: u64,
    pub failed_actions: usize,
    pub stuck_warnings: usize,
    pub total_prompt_tokens: u64,
    pub total_cache_hit_tokens: u64,
    pub cache_hit_percent: f64,
    pub total_completion_tokens: u64,
}

/// Append-only JSONL trajectory recorder with atomic metadata, checkpoints, and retention governance.
#[derive(Debug, Clone)]
pub struct TrajectoryStore {
    root_dir: PathBuf,
}

impl TrajectoryStore {
    pub fn new(root_dir: impl AsRef<Path>) -> Self {
        Self {
            root_dir: root_dir.as_ref().to_path_buf(),
        }
    }

    pub fn session_dir(&self, session_id: &str) -> PathBuf {
        self.root_dir.join(sanitize_id(session_id))
    }

    pub async fn init_session(&self, meta: &SessionMeta) -> Result<()> {
        let dir = self.session_dir(&meta.session_id);
        fs::create_dir_all(&dir)
            .await
            .with_context(|| format!("failed to create trajectory dir {}", dir.display()))?;
        self.write_meta(meta).await
    }

    /// Atomic write via temp file + rename so crashes never corrupt `meta.json`.
    pub async fn write_meta(&self, meta: &SessionMeta) -> Result<()> {
        let dir = self.session_dir(&meta.session_id);
        fs::create_dir_all(&dir).await?;
        let tmp_path = dir.join("meta.json.tmp");
        let path = dir.join("meta.json");
        let data = serde_json::to_vec_pretty(meta)?;
        fs::write(&tmp_path, data)
            .await
            .with_context(|| format!("failed to write {}", tmp_path.display()))?;
        fs::rename(&tmp_path, &path)
            .await
            .with_context(|| format!("failed to commit {}", path.display()))
    }

    pub async fn read_meta(&self, session_id: &str) -> Result<SessionMeta> {
        let path = self.session_dir(session_id).join("meta.json");
        let bytes = fs::read(&path)
            .await
            .with_context(|| format!("failed to read {}", path.display()))?;
        serde_json::from_slice(&bytes)
            .with_context(|| format!("failed to parse {}", path.display()))
    }

    pub async fn save_conversation_state(&self, state: &ConversationState) -> Result<()> {
        let dir = self.session_dir(&state.session_id);
        fs::create_dir_all(&dir).await?;
        let tmp_path = dir.join("state.json.tmp");
        let path = dir.join("state.json");
        let data = serde_json::to_vec(state)?;
        fs::write(&tmp_path, data).await?;
        fs::rename(&tmp_path, &path).await?;
        Ok(())
    }

    pub async fn load_conversation_state(&self, session_id: &str) -> Result<ConversationState> {
        let path = self.session_dir(session_id).join("state.json");
        let bytes = fs::read(&path)
            .await
            .with_context(|| format!("conversation checkpoint not found for {}", session_id))?;
        serde_json::from_slice(&bytes)
            .with_context(|| format!("failed to parse conversation state for {}", session_id))
    }

    pub async fn append_event(&self, ev: &TimestampedEvent) -> Result<()> {
        if !ev.event.should_persist() {
            return Ok(());
        }
        let dir = self.session_dir(&ev.session_id);
        fs::create_dir_all(&dir).await?;
        let path = dir.join("events.jsonl");
        let mut line = serde_json::to_string(ev)?;
        line.push('\n');

        let mut file = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&path)
            .await
            .with_context(|| format!("failed to open {}", path.display()))?;
        file.write_all(line.as_bytes()).await?;
        Ok(())
    }

    pub async fn save_screenshot(
        &self,
        session_id: &str,
        step: u32,
        png_bytes: &[u8],
    ) -> Result<String> {
        self.save_screenshot_ext(session_id, step, 0, png_bytes, "image/png")
            .await
    }

    pub async fn save_screenshot_ext(
        &self,
        session_id: &str,
        step: u32,
        sub_idx: u32,
        bytes: &[u8],
        mime: &str,
    ) -> Result<String> {
        let ext = if mime.contains("jpeg") || mime.contains("jpg") {
            "jpg"
        } else {
            "png"
        };
        let file_name = if sub_idx == 0 {
            format!("step_{:03}.{}", step, ext)
        } else {
            format!("step_{:03}_{:02}.{}", step, sub_idx, ext)
        };
        let path = self.session_dir(session_id).join(&file_name);
        fs::write(&path, bytes)
            .await
            .with_context(|| format!("failed to save screenshot {}", path.display()))?;
        Ok(file_name)
    }

    pub async fn read_screenshot(
        &self,
        session_id: &str,
        file_name: &str,
    ) -> Result<(Vec<u8>, &'static str)> {
        let safe_file = Path::new(file_name)
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("invalid");
        let path = self.session_dir(session_id).join(safe_file);
        let bytes = fs::read(&path)
            .await
            .with_context(|| format!("screenshot not found: {}", path.display()))?;
        let mime = if safe_file.ends_with(".jpg") || safe_file.ends_with(".jpeg") {
            "image/jpeg"
        } else {
            "image/png"
        };
        Ok((bytes, mime))
    }

    pub async fn delete_session(&self, session_id: &str) -> Result<bool> {
        let clean = sanitize_id(session_id);
        if clean.is_empty() {
            return Ok(false);
        }
        let dir = self.root_dir.join(clean);
        if !dir.exists() {
            return Ok(false);
        }
        fs::remove_dir_all(&dir)
            .await
            .with_context(|| format!("failed to delete session dir {}", dir.display()))?;
        Ok(true)
    }

    /// Enforce disk & session-count retention policy (keeps newest sessions first).
    pub async fn prune_sessions(
        &self,
        max_sessions: usize,
        max_total_bytes: u64,
    ) -> Result<(usize, u64)> {
        let sessions = self.list_sessions().await?;
        let mut deleted = 0usize;
        let mut freed = 0u64;
        let mut running_bytes = 0u64;

        for (idx, meta) in sessions.iter().enumerate() {
            let dir = self.session_dir(&meta.session_id);
            let dir_size = compute_dir_size(&dir).await;
            let over_count = max_sessions > 0 && idx >= max_sessions;
            let over_bytes = max_total_bytes > 0 && (running_bytes + dir_size > max_total_bytes) && idx > 0;
            if over_count || over_bytes {
                if fs::remove_dir_all(&dir).await.is_ok() {
                    deleted += 1;
                    freed += dir_size;
                }
            } else {
                running_bytes += dir_size;
            }
        }
        Ok((deleted, freed))
    }

    pub async fn list_sessions(&self) -> Result<Vec<SessionMeta>> {
        if !self.root_dir.exists() {
            return Ok(Vec::new());
        }
        let mut out = Vec::new();
        let mut rd = fs::read_dir(&self.root_dir).await?;
        while let Some(entry) = rd.next_entry().await? {
            if !entry.file_type().await?.is_dir() {
                continue;
            }
            let meta_path = entry.path().join("meta.json");
            if let Ok(bytes) = fs::read(&meta_path).await {
                if let Ok(meta) = serde_json::from_slice::<SessionMeta>(&bytes) {
                    out.push(meta);
                }
            }
        }
        out.sort_by(|a, b| b.updated_at.cmp(&a.updated_at));
        Ok(out)
    }

    pub async fn load_events(&self, session_id: &str) -> Result<Vec<TimestampedEvent>> {
        let path = self.session_dir(session_id).join("events.jsonl");
        if !path.exists() {
            return Ok(Vec::new());
        }
        let text = fs::read_to_string(&path).await?;
        let mut events = Vec::new();
        for line in text.lines() {
            let trimmed = line.trim();
            if trimmed.is_empty() {
                continue;
            }
            if let Ok(ev) = serde_json::from_str::<TimestampedEvent>(trimmed) {
                events.push(ev);
            }
        }
        Ok(events)
    }

    /// Compute structured eval/benchmark statistics for a recorded trajectory.
    pub async fn audit_session(&self, session_id: &str) -> Result<TrajectoryAudit> {
        let meta = self.read_meta(session_id).await?;
        let events = self.load_events(session_id).await?;

        let mut observations = 0usize;
        let mut capture_sum = 0u64;
        let mut model_calls = 0usize;
        let mut model_latency_sum = 0u64;
        let mut failed_actions = 0usize;
        let mut stuck_warnings = 0usize;

        for ev in &events {
            match &ev.event {
                HarnessEvent::StepObserved { capture_ms, .. } => {
                    observations += 1;
                    capture_sum += *capture_ms;
                }
                HarnessEvent::ModelResponded { latency_ms, .. } => {
                    model_calls += 1;
                    model_latency_sum += *latency_ms;
                }
                HarnessEvent::ActionExecuted { ok, .. } if !*ok => {
                    failed_actions += 1;
                }
                HarnessEvent::StuckWarning { .. } => {
                    stuck_warnings += 1;
                }
                _ => {}
            }
        }

        let cache_hit_percent = if meta.total_prompt_tokens > 0 {
            (meta.total_cache_hit_tokens as f64 / meta.total_prompt_tokens as f64) * 100.0
        } else {
            0.0
        };

        Ok(TrajectoryAudit {
            session_id: meta.session_id,
            status: meta.status,
            total_steps: meta.total_steps,
            observations,
            avg_capture_ms: if observations > 0 {
                capture_sum / observations as u64
            } else {
                0
            },
            model_calls,
            avg_model_latency_ms: if model_calls > 0 {
                model_latency_sum / model_calls as u64
            } else {
                0
            },
            failed_actions,
            stuck_warnings,
            total_prompt_tokens: meta.total_prompt_tokens,
            total_cache_hit_tokens: meta.total_cache_hit_tokens,
            cache_hit_percent,
            total_completion_tokens: meta.total_completion_tokens,
        })
    }

    pub fn make_event(session_id: &str, event: HarnessEvent) -> TimestampedEvent {
        TimestampedEvent {
            ts: Utc::now(),
            session_id: session_id.to_string(),
            event,
        }
    }
}

async fn compute_dir_size(dir: &Path) -> u64 {
    let mut total = 0u64;
    let Ok(mut rd) = fs::read_dir(dir).await else {
        return 0;
    };
    while let Ok(Some(entry)) = rd.next_entry().await {
        if let Ok(meta) = entry.metadata().await {
            if meta.is_file() {
                total += meta.len();
            }
        }
    }
    total
}

fn sanitize_id(s: &str) -> String {
    s.chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'))
        .collect()
}
