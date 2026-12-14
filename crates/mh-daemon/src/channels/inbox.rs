use super::{ChannelKind, ChannelManager};
use anyhow::{anyhow, ensure, Context, Result};
use rusqlite::{params, Connection, OptionalExtension};
use serde::{de::DeserializeOwned, Serialize};
use std::{collections::HashMap, future::Future, path::PathBuf, sync::Arc, time::Duration};
use tokio::sync::Mutex;
use tokio_util::sync::CancellationToken;

#[cfg(test)]
mod tests;

pub(super) struct Inbox {
    path: PathBuf,
    lock: Arc<Mutex<()>>,
}

pub(super) struct Incoming<T> {
    pub id: String,
    pub payload: T,
    // Leave credentials and other sensitive material at the upstream source.
    pub persist: bool,
}

pub(super) struct PendingBatch<T> {
    entries: Vec<Pending<T>>,
}

struct Pending<T> {
    id: String,
    payload: Option<T>,
    interrupted: bool,
}

impl<T> PendingBatch<T> {
    pub fn needs_source(&self) -> bool {
        self.entries
            .iter()
            .any(|item| !item.interrupted && item.payload.is_none())
    }
}

impl Inbox {
    pub fn new(dir: PathBuf) -> Self {
        Self {
            path: dir.join("inbox.sqlite3"),
            lock: Arc::new(Mutex::new(())),
        }
    }

    async fn db<T: Send + 'static>(
        &self,
        action: impl FnOnce(&mut Connection) -> Result<T> + Send + 'static,
    ) -> Result<T> {
        let lock = self.lock.clone().lock_owned().await;
        let path = self.path.clone();
        tokio::task::spawn_blocking(move || {
            let _lock = lock;
            std::fs::create_dir_all(path.parent().context("missing inbox directory")?)?;
            let mut conn = Connection::open(path)?;
            conn.execute_batch(
                "PRAGMA secure_delete = ON;
                 CREATE TABLE IF NOT EXISTS poll_cursor (
                    channel TEXT NOT NULL, kind TEXT NOT NULL, committed TEXT, pending TEXT,
                    PRIMARY KEY (channel, kind)
                 );
                 CREATE TABLE IF NOT EXISTS poll_message (
                    seq INTEGER PRIMARY KEY, channel TEXT NOT NULL, kind TEXT NOT NULL,
                    source_id TEXT NOT NULL, phase TEXT NOT NULL, body BLOB,
                    UNIQUE (channel, kind, source_id)
                 );
                 CREATE INDEX IF NOT EXISTS poll_active ON poll_message (channel, kind, seq)
                    WHERE phase IN ('received', 'dispatching', 'uncertain');",
            )?;
            action(&mut conn)
        })
        .await
        .context("inbox storage task failed")?
    }

    pub async fn cursor(&self, channel: &str, kind: ChannelKind) -> Result<Option<String>> {
        let channel = channel.to_owned();
        self.db(move |db| {
            Ok(db
                .query_row(
                    "SELECT committed FROM poll_cursor WHERE channel = ?1 AND kind = ?2",
                    params![channel, kind.as_str()],
                    |row| row.get::<_, Option<String>>(0),
                )
                .optional()?
                .flatten())
        })
        .await
    }

    pub async fn receive<T: Serialize>(
        &self,
        channel: &str,
        kind: ChannelKind,
        next: &str,
        messages: &[Incoming<T>],
    ) -> Result<()> {
        let channel = channel.to_owned();
        let next = next.to_owned();
        let mut rows = Vec::with_capacity(messages.len());
        for item in messages {
            let body = if item.persist {
                Some(serde_json::to_vec(&item.payload)?)
            } else {
                None
            };
            rows.push((item.id.clone(), body));
        }
        self.db(move |db| {
            let tx = db.transaction()?;
            let changed = tx.execute(
                "INSERT INTO poll_cursor (channel, kind, pending) VALUES (?1, ?2, ?3)
                 ON CONFLICT (channel, kind) DO UPDATE SET pending = excluded.pending
                 WHERE poll_cursor.pending IS NULL",
                params![channel, kind.as_str(), next],
            )?;
            ensure!(
                changed == 1,
                "an earlier inbound batch still needs processing"
            );
            for (id, body) in rows {
                tx.execute(
                    "INSERT INTO poll_message (channel, kind, source_id, phase, body)
                     VALUES (?1, ?2, ?3, 'received', ?4)
                     ON CONFLICT (channel, kind, source_id) DO NOTHING",
                    params![channel, kind.as_str(), id, body],
                )?;
            }
            Ok(tx.commit()?)
        })
        .await
    }

    pub async fn pending<T: DeserializeOwned + Send + 'static>(
        &self,
        channel: &str,
        kind: ChannelKind,
    ) -> Result<Option<PendingBatch<T>>> {
        let channel = channel.to_owned();
        self.db(move |db| {
            let next = db
                .query_row(
                    "SELECT pending FROM poll_cursor WHERE channel = ?1 AND kind = ?2",
                    params![channel, kind.as_str()],
                    |row| row.get::<_, Option<String>>(0),
                )
                .optional()?
                .flatten();
            if next.is_none() {
                return Ok(None);
            }
            let mut stmt = db.prepare(
                "SELECT source_id, phase, body FROM poll_message
                 WHERE channel = ?1 AND kind = ?2 AND phase IN ('received', 'dispatching')
                 ORDER BY seq",
            )?;
            let mut rows = stmt.query(params![channel, kind.as_str()])?;
            let mut entries = Vec::new();
            while let Some(row) = rows.next()? {
                let interrupted = row.get::<_, String>(1)? == "dispatching";
                let body: Option<Vec<u8>> = row.get(2)?;
                entries.push(Pending {
                    id: row.get(0)?,
                    payload: body.as_deref().map(serde_json::from_slice).transpose()?,
                    interrupted,
                });
            }
            Ok(Some(PendingBatch { entries }))
        })
        .await
    }

    async fn transition(
        &self,
        channel: &str,
        kind: ChannelKind,
        id: &str,
        from: &'static str,
        to: &'static str,
    ) -> Result<()> {
        let (channel, id) = (channel.to_owned(), id.to_owned());
        self.db(move |db| {
            let changed = db.execute(
                "UPDATE poll_message SET phase = ?5, body = NULL
                 WHERE channel = ?1 AND kind = ?2 AND source_id = ?3 AND phase = ?4",
                params![channel, kind.as_str(), id, from, to],
            )?;
            ensure!(changed == 1, "inbound receipt changed during dispatch");
            Ok(())
        })
        .await
    }

    pub async fn commit(&self, channel: &str, kind: ChannelKind) -> Result<()> {
        let channel = channel.to_owned();
        self.db(move |db| {
            let changed = db.execute(
                "UPDATE poll_cursor SET committed = pending, pending = NULL
                 WHERE channel = ?1 AND kind = ?2 AND pending IS NOT NULL AND NOT EXISTS (
                    SELECT 1 FROM poll_message
                    WHERE channel = ?1 AND kind = ?2 AND phase IN ('received', 'dispatching')
                 )",
                params![channel, kind.as_str()],
            )?;
            ensure!(changed == 1, "inbound batch still has pending messages");
            Ok(())
        })
        .await
    }

    pub async fn last_uncertain(&self, channel: &str, kind: ChannelKind) -> Result<Option<String>> {
        let channel = channel.to_owned();
        self.db(move |db| {
            Ok(db
                .query_row(
                    "SELECT source_id FROM poll_message WHERE channel = ?1 AND kind = ?2
             AND phase = 'uncertain' ORDER BY seq DESC LIMIT 1",
                    params![channel, kind.as_str()],
                    |row| row.get(0),
                )
                .optional()?)
        })
        .await
    }

    pub async fn delete_channel(&self, channel: &str) -> Result<()> {
        if !tokio::fs::try_exists(&self.path).await? {
            return Ok(());
        }
        let channel = channel.to_owned();
        self.db(move |db| {
            let tx = db.transaction()?;
            tx.execute("DELETE FROM poll_message WHERE channel = ?1", [&channel])?;
            tx.execute("DELETE FROM poll_cursor WHERE channel = ?1", [&channel])?;
            Ok(tx.commit()?)
        })
        .await
    }
}

impl ChannelManager {
    pub(super) async fn run_polling<T, Poll, Dispatch>(
        &self,
        channel: &str,
        kind: ChannelKind,
        cancel: &CancellationToken,
        mut fetch: impl FnMut(Option<String>) -> Poll,
        mut dispatch: impl FnMut(T) -> Dispatch,
    ) where
        T: Serialize + DeserializeOwned + Send + 'static,
        Poll: Future<Output = Result<(Option<String>, Vec<Incoming<T>>)>>,
        Dispatch: Future<Output = ()>,
    {
        let inbox = &self.store.inbox;
        let mut restore_status = true;
        // Retain the original response on write failure. Repeating a Matrix
        // bootstrap would skip events that arrived during the backoff.
        let mut awaiting_write = None;
        let mut backoff = 1;
        while !cancel.is_cancelled() {
            let result = async {
                if restore_status {
                    if let Some(id) = inbox.last_uncertain(channel, kind).await? {
                        self.record_uncertain(channel, id).await;
                    }
                    restore_status = false;
                }
                let pending = inbox.pending::<T>(channel, kind).await?;
                if let Some(batch) = pending {
                    awaiting_write = None;
                    let replay = if batch.needs_source() {
                        let cursor = self.poll_cursor(channel, kind).await?;
                        tokio::select! {
                            _ = cancel.cancelled() => return Ok(()),
                            response = fetch(cursor) => response?.1,
                        }
                    } else {
                        Vec::new()
                    };
                    self.drain_inbox(channel, kind, batch, replay, cancel, &mut dispatch)
                        .await?;
                } else {
                    if awaiting_write.is_none() {
                        let cursor = self.poll_cursor(channel, kind).await?;
                        let (next, incoming) = tokio::select! {
                            _ = cancel.cancelled() => return Ok(()),
                            response = fetch(cursor) => response?,
                        };
                        awaiting_write = next.map(|next| (next, incoming));
                    }
                    if let Some((next, incoming)) = &awaiting_write {
                        inbox.receive(channel, kind, next, incoming).await?;
                        let (_, incoming) =
                            awaiting_write.take().context("missing fetched batch")?;
                        let batch = inbox
                            .pending(channel, kind)
                            .await?
                            .context("missing received batch")?;
                        self.drain_inbox(channel, kind, batch, incoming, cancel, &mut dispatch)
                            .await?;
                    }
                }
                Ok::<_, anyhow::Error>(())
            }
            .await;
            match result {
                Ok(()) => {
                    backoff = 1;
                    if !cancel.is_cancelled() {
                        self.set_runtime_running(channel).await;
                    }
                }
                Err(err) => {
                    tracing::warn!(channel_id = channel, error = %err, "channel polling paused");
                    self.set_runtime_error(channel, err.to_string()).await;
                    tokio::select! {
                        _ = cancel.cancelled() => break,
                        _ = tokio::time::sleep(Duration::from_secs(backoff)) => {}
                    }
                    backoff = (backoff * 2).min(30);
                }
            }
        }
    }

    pub(super) async fn poll_cursor(
        &self,
        channel: &str,
        kind: ChannelKind,
    ) -> Result<Option<String>> {
        if let Some(cursor) = self.store.inbox.cursor(channel, kind).await? {
            return Ok(Some(cursor));
        }
        self.store.get_cursor(channel).await
    }

    pub(super) async fn drain_inbox<T, F>(
        &self,
        channel: &str,
        kind: ChannelKind,
        batch: PendingBatch<T>,
        replay: Vec<Incoming<T>>,
        cancel: &CancellationToken,
        mut dispatch: impl FnMut(T) -> F,
    ) -> Result<()>
    where
        F: Future<Output = ()>,
    {
        let mut replay: HashMap<_, _> = replay
            .into_iter()
            .map(|item| (item.id, item.payload))
            .collect();
        let inbox = &self.store.inbox;
        for item in batch.entries {
            if cancel.is_cancelled() {
                return Ok(());
            }
            if item.interrupted {
                inbox
                    .transition(channel, kind, &item.id, "dispatching", "uncertain")
                    .await?;
                self.record_uncertain(channel, item.id).await;
                continue;
            }
            let payload = item
                .payload
                .or_else(|| replay.remove(&item.id))
                .ok_or_else(|| {
                    anyhow!(
                        "inbound message {} is awaiting upstream redelivery",
                        item.id
                    )
                })?;
            inbox
                .transition(channel, kind, &item.id, "received", "dispatching")
                .await?;
            dispatch(payload).await;
            inbox
                .transition(channel, kind, &item.id, "dispatching", "done")
                .await?;
        }
        inbox.commit(channel, kind).await
    }

    pub(super) async fn record_uncertain(&self, channel: &str, id: String) {
        tracing::warn!(channel_id = channel, source_id = %id, "inbound dispatch interrupted; outcome uncertain, inspect session before retrying");
        self.runtime
            .write()
            .await
            .entry(channel.to_owned())
            .or_default()
            .last_uncertain_inbound_id = Some(id);
    }
}
