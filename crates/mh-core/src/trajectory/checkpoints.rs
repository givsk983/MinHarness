use super::*;
use std::io::{BufRead, BufReader, ErrorKind};

/// A full record is the original JSON object. An array is an append to the
/// preceding step in the same turn. Legacy readers skip arrays, so a suffix
/// can never be mistaken for a complete conversation.
type Delta = (u32, u32, DateTime<Utc>, usize, Vec<ChatMessage>);

#[derive(Default)]
pub(crate) struct CheckpointWriter {
    previous: Option<StepCheckpoint>,
}

impl CheckpointWriter {
    pub(crate) async fn append(
        &mut self,
        store: &TrajectoryStore,
        sid: &str,
        cp: StepCheckpoint,
    ) -> Result<()> {
        // Geometric snapshots bound total snapshot bytes for fixed-size
        // additions. Reset on a new turn, a gap, or any prefix rewrite.
        let base = self.previous.as_ref().filter(|prev| {
            !(cp.step >= 16 && cp.step.is_power_of_two())
                && prev.step.checked_add(1) == Some(cp.step)
                && prev.turn == cp.turn
                && cp.messages.starts_with(&prev.messages)
        });
        let path = store.session_dir(sid).join("checkpoints.jsonl");
        let mut line = Vec::new();
        if let Some(prev) = base {
            let len = prev.messages.len();
            let mut tail = cp.messages[len..].to_vec();
            filter_messages(&mut tail, true);
            serde_json::to_writer(&mut line, &(cp.step, cp.turn, cp.saved_at, len, tail))?;
        } else {
            // Separate a torn final line without rewriting any prior bytes.
            if self.previous.is_none() && path.try_exists()? {
                use std::io::{Read, Seek, SeekFrom};
                let mut file = std::fs::File::open(&path)?;
                if file.metadata()?.len() > 0 {
                    file.seek(SeekFrom::End(-1))?;
                    let mut last = [0];
                    file.read_exact(&mut last)?;
                    if last[0] != b'\n' {
                        line.push(b'\n');
                    }
                }
            }
            let mut safe = cp.clone();
            filter_messages(&mut safe.messages, true);
            serde_json::to_writer(&mut line, &safe)?;
        }
        line.push(b'\n');
        let mut file = OpenOptions::new()
            .create(true)
            .append(true)
            .open(path)
            .await?;
        file.write_all(&line).await?;
        file.flush().await?;
        self.previous = Some(cp);
        Ok(())
    }
}

#[derive(Default)]
struct Scan {
    latest: Option<StepCheckpoint>,
    steps: Vec<u32>,
    all: Vec<StepCheckpoint>,
}

impl TrajectoryStore {
    /// Standalone writers always establish an independent snapshot.
    pub async fn append_step_checkpoint(&self, sid: &str, cp: &StepCheckpoint) -> Result<()> {
        fs::create_dir_all(self.session_dir(sid)).await?;
        CheckpointWriter::default()
            .append(self, sid, cp.clone())
            .await
    }

    // Keep only the current conversation unless the caller explicitly
    // requests every materialized checkpoint. Never bridge a corrupt line.
    async fn scan(&self, sid: &str, target: u32, collect_all: bool) -> Result<Scan> {
        let path = self.session_dir(sid).join("checkpoints.jsonl");
        tokio::task::spawn_blocking(move || -> Result<Scan> {
            let mut out = Scan::default();
            let file = match std::fs::File::open(path) {
                Ok(file) => file,
                Err(e) if e.kind() == ErrorKind::NotFound => return Ok(out),
                Err(e) => return Err(e.into()),
            };
            let mut connected = false;
            for line in BufReader::new(file).split(b'\n') {
                let line = line?;
                let line = line.trim_ascii();
                if line.is_empty() {
                    continue;
                }
                if line[0] == b'[' {
                    if !connected {
                        continue;
                    }
                    connected = false;
                    let Ok((step, turn, saved_at, len, tail)) =
                        serde_json::from_slice::<Delta>(line)
                    else {
                        continue;
                    };
                    let Some(cp) = &mut out.latest else { continue };
                    if step > target
                        || cp.step.checked_add(1) != Some(step)
                        || cp.turn != turn
                        || cp.messages.len() != len
                        || !session::valid_tail(&tail)
                    {
                        continue;
                    }
                    cp.step = step;
                    cp.saved_at = saved_at;
                    cp.messages.extend(tail);
                } else {
                    connected = false;
                    let Ok(cp) = serde_json::from_slice::<StepCheckpoint>(line) else {
                        continue;
                    };
                    if cp.step > target
                        || cp.step == 0
                        || cp.turn == 0
                        || !valid_history(&cp.messages)
                    {
                        continue;
                    }
                    out.latest = Some(cp);
                }
                connected = true;
                if let Some(cp) = &out.latest {
                    out.steps.push(cp.step);
                    if collect_all {
                        out.all.push(cp.clone());
                    }
                }
            }
            Ok(out)
        })
        .await?
    }

    pub(super) async fn checkpoint_at(&self, sid: &str, step: u32) -> Result<StepCheckpoint> {
        self.scan(sid, step, false)
            .await?
            .latest
            .ok_or_else(|| anyhow!("no complete checkpoint at or before step {step}"))
    }

    pub async fn load_step_checkpoints(&self, sid: &str) -> Result<Vec<StepCheckpoint>> {
        Ok(self.scan(sid, u32::MAX, true).await?.all)
    }

    pub async fn list_checkpoint_steps(&self, sid: &str) -> Result<Vec<u32>> {
        let mut steps = self.scan(sid, u32::MAX, false).await?.steps;
        steps.sort_unstable();
        steps.dedup();
        Ok(steps)
    }
}
