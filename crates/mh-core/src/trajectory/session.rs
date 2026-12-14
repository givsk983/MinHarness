use super::*;
use std::fs::File;
use std::io::ErrorKind;

/// Hold the OS lock from before reading state until the run has finished,
/// including waits for displays, approvals and model responses. Process exit
/// releases it even if the metadata still says Running.
pub struct PreparedSession {
    pub(crate) id: String,
    pub(crate) history: Option<(SessionMeta, Vec<ChatMessage>)>,
    pub(crate) lock: File,
}

pub(super) fn valid_history(messages: &[ChatMessage]) -> bool {
    messages.first().is_some_and(|m| {
        m.role == "system" && m.content.as_ref().is_some_and(|c| c.approx_len() > 0)
    }) && valid_tail(&messages[1..])
}

pub(super) fn valid_tail(messages: &[ChatMessage]) -> bool {
    messages
        .iter()
        .all(|m| matches!(m.role.as_str(), "assistant" | "user" | "tool"))
}

impl TrajectoryStore {
    pub(crate) fn lock_session(&self, sid: &str, create: bool) -> Result<File> {
        anyhow::ensure!(
            !sid.is_empty() && sanitize_id(sid) == sid,
            "invalid session id"
        );
        let dir = self.session_dir(sid);
        if create {
            std::fs::create_dir_all(&self.root_dir)?;
            std::fs::create_dir(&dir).context("cannot create new session directory")?;
        }
        anyhow::ensure!(
            dir.symlink_metadata()?.is_dir(),
            "invalid session directory"
        );
        let mut options = File::options();
        options.create(true).truncate(false).read(true).write(true);
        // Windows cannot rename a directory containing an open handle.
        // Keep the lock beside the directory and unlink on last close.
        #[cfg(windows)]
        let file = {
            use std::os::windows::fs::OpenOptionsExt;
            const FILE_FLAG_DELETE_ON_CLOSE: u32 = 0x04000000;
            options
                .custom_flags(FILE_FLAG_DELETE_ON_CLOSE)
                .open(self.root_dir.join(format!(".{sid}.lock")))?
        };
        #[cfg(not(windows))]
        let file = options.open(dir.join(".lock"))?;
        file.try_lock()
            .context("session busy or lock unavailable")?;
        Ok(file)
    }

    pub async fn prepare_session(&self, id: String, resume: bool) -> Result<PreparedSession> {
        let lock = self
            .lock_session(&id, !resume)
            .context("会话目录不可用或会话正在使用")?;
        let history = if resume {
            let meta = self
                .read_meta(&id)
                .await
                .context("会话元数据缺失、损坏或不可读")?;
            let messages = self.restore(&meta).await?;
            Some((meta, messages))
        } else {
            None
        };
        Ok(PreparedSession { id, history, lock })
    }

    pub(crate) async fn restore(&self, meta: &SessionMeta) -> Result<Vec<ChatMessage>> {
        let sid = &meta.session_id;
        let path = self.session_dir(sid).join("state.json");
        match fs::read(path).await {
            Ok(bytes) => {
                if let Ok(state) = serde_json::from_slice::<ConversationState>(&bytes) {
                    // Crash between TurnStarted and the first model response:
                    // the previous turn is still the last committed step.
                    let previous = meta.status == SessionStatus::Running
                        && state.turns.checked_add(1) == Some(meta.turns);
                    if state.session_id == *sid
                        && state.turns > 0
                        && (state.turns == meta.turns || previous)
                        && state.total_steps == meta.total_steps
                        && state.total_prompt_tokens == meta.total_prompt_tokens
                        && state.total_cache_hit_tokens == meta.total_cache_hit_tokens
                        && state.total_completion_tokens == meta.total_completion_tokens
                        && valid_history(&state.messages)
                    {
                        return Ok(state.messages);
                    }
                }
            }
            Err(e) if e.kind() == ErrorKind::NotFound => {}
            Err(e) => return Err(e).context("读取会话状态失败"),
        }
        // A response can update Running metadata before its tools finish.
        // Never rewind counters or reuse step numbers for interrupted work.
        let cp = self
            .checkpoint_at(sid, meta.total_steps)
            .await
            .context("会话状态缺失或损坏，无法读取完整检查点")?;
        anyhow::ensure!(
            cp.turn == meta.turns
                && (cp.step == meta.total_steps
                    || (meta.status == SessionStatus::Running
                        && cp.step.checked_add(1) == Some(meta.total_steps))),
            "会话检查点与元数据不一致"
        );
        Ok(cp.messages)
    }

    pub(super) async fn remove_locked(
        &self,
        sid: &str,
        expected: Option<DateTime<Utc>>,
    ) -> Result<bool> {
        let lock = self.lock_session(sid, false)?;
        // A resumed task may already have finished since the retention scan.
        if let Some(ts) = expected {
            if self.read_meta(sid).await?.updated_at != ts {
                return Ok(false);
            }
        }
        // Detach the directory before unlinking its lock file.
        let tombstone = self.root_dir.join(format!(".prune-{}", Uuid::new_v4()));
        fs::rename(self.session_dir(sid), &tombstone).await?;
        drop(lock);
        fs::remove_dir_all(tombstone).await?;
        Ok(true)
    }
}
