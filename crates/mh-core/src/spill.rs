use anyhow::{anyhow, Context, Result};
use std::path::{Path, PathBuf};
use tokio::fs;

/// Summary returned when an oversized tool output is spilled to session disk storage.
#[derive(Debug, Clone)]
pub struct SpillSummary {
    pub spill_id: String,
    pub tool_name: String,
    pub total_chars: usize,
    pub total_lines: usize,
    pub inline_text: String,
}

/// Session-scoped spill storage inspired by `@deepseek-ai/dsh-spill`.
/// Keeps huge system/reverse-engineering/logcat outputs out of the main prompt
/// while letting the model query slices or search keywords on demand.
#[derive(Debug, Clone)]
pub struct SpillStore {
    root_dir: PathBuf,
}

impl SpillStore {
    pub fn new(root_dir: impl AsRef<Path>) -> Self {
        Self {
            root_dir: root_dir.as_ref().to_path_buf(),
        }
    }

    pub fn spills_dir(&self, session_id: &str) -> PathBuf {
        self.root_dir.join(sanitize_id(session_id)).join("spills")
    }

    /// Persist `raw_text` if its char count exceeds `max_inline_chars` (0 disables spilling).
    pub async fn maybe_spill(
        &self,
        session_id: &str,
        step: u32,
        seq: u32,
        tool_name: &str,
        raw_text: &str,
        max_inline_chars: usize,
    ) -> Result<Option<SpillSummary>> {
        if max_inline_chars == 0 {
            return Ok(None);
        }
        let total_chars = raw_text.chars().count();
        if total_chars <= max_inline_chars {
            return Ok(None);
        }

        let dir = self.spills_dir(session_id);
        fs::create_dir_all(&dir)
            .await
            .with_context(|| format!("failed to create spill dir {}", dir.display()))?;

        let spill_id = format!("spill_s{:03}_{:02}", step, seq);
        let path = dir.join(format!("{}.txt", spill_id));
        let tmp_path = dir.join(format!("{}.txt.tmp", spill_id));
        fs::write(&tmp_path, mh_policy::redact_record_text(raw_text))
            .await
            .with_context(|| format!("failed to write spill temp {}", tmp_path.display()))?;
        fs::rename(&tmp_path, &path)
            .await
            .with_context(|| format!("failed to commit spill file {}", path.display()))?;

        let total_lines = raw_text.lines().count().max(1);
        let mut head_limit = (max_inline_chars * 3 / 5).clamp(400, 2600);
        let mut tail_limit = (max_inline_chars / 3).clamp(300, 1600);
        if head_limit + tail_limit >= total_chars {
            head_limit = total_chars / 2;
            tail_limit = total_chars / 3;
        }

        let head = take_head_chars(raw_text, head_limit);
        let tail = take_tail_chars(raw_text, tail_limit);
        let omitted = total_chars.saturating_sub(head.chars().count() + tail.chars().count());

        let inline_text = format!(
            "[Spilled Output: id={spill_id} | tool={tool_name} | {total_lines} lines | {total_chars} chars]\n\
Full output saved to session spill storage to keep context compact and protect KV prefix cache.\n\
Call `read_spilled_output(spill_id=\"{spill_id}\", query=\"...\", start_line=1, max_lines=120)` to inspect any section or search by keyword.\n\n\
--- HEAD PREVIEW ---\n\
{head}\n\n\
--- ... ({omitted} chars omitted) ... ---\n\n\
--- TAIL PREVIEW ---\n\
{tail}",
        );

        Ok(Some(SpillSummary {
            spill_id,
            tool_name: tool_name.to_string(),
            total_chars,
            total_lines,
            inline_text,
        }))
    }

    /// Read a line slice or perform a case-insensitive keyword search inside a spilled output file.
    pub async fn read_slice(
        &self,
        session_id: &str,
        spill_id: &str,
        query: Option<&str>,
        start_line: Option<usize>,
        max_lines: Option<usize>,
    ) -> Result<String> {
        let trimmed = spill_id.trim();
        let clean = sanitize_id(trimmed);
        if clean.is_empty() || clean != trimmed || trimmed.contains("..") {
            return Err(anyhow!("invalid spill_id '{}'", spill_id));
        }

        let path = self.spills_dir(session_id).join(format!("{}.txt", clean));
        let text = fs::read_to_string(&path)
            .await
            .with_context(|| format!("spilled output '{}' not found", clean))?;

        let all_lines: Vec<&str> = text.lines().collect();
        let total_lines = all_lines.len();
        let limit = max_lines.unwrap_or(120).clamp(1, 400);

        if let Some(q) = query.map(str::trim).filter(|s| !s.is_empty()) {
            let q_lower = q.to_lowercase();
            let mut total_matches = 0usize;
            let mut matched_lines = Vec::new();
            for (idx, line) in all_lines.iter().enumerate() {
                if line.to_lowercase().contains(&q_lower) {
                    total_matches += 1;
                    if matched_lines.len() < limit {
                        matched_lines.push(format!("L{}: {}", idx + 1, line));
                    }
                }
            }
            if matched_lines.is_empty() {
                return Ok(format!(
                    "[Spill Search: id={} | query=\"{}\" | 0 matches across {} lines]",
                    clean, q, total_lines
                ));
            }
            let shown = matched_lines.len();
            return Ok(format!(
                "[Spill Search: id={} | query=\"{}\" | showing {} of {} matches ({} total lines)]\n{}",
                clean,
                q,
                shown,
                total_matches,
                total_lines,
                matched_lines.join("\n")
            ));
        }

        if total_lines == 0 {
            return Ok(format!("[Spill Slice: id={} | empty file]", clean));
        }

        let start_1 = start_line.unwrap_or(1).max(1);
        let start_idx = start_1.saturating_sub(1);
        if start_idx >= total_lines {
            return Ok(format!(
                "[Spill Slice: id={} | requested start_line={} past EOF ({} total lines)]",
                clean, start_1, total_lines
            ));
        }

        let end_idx = (start_idx + limit).min(total_lines);
        let body: String = all_lines[start_idx..end_idx]
            .iter()
            .enumerate()
            .map(|(offset, line)| format!("L{}: {}", start_idx + offset + 1, line))
            .collect::<Vec<_>>()
            .join("\n");

        Ok(format!(
            "[Spill Slice: id={} | lines {}..{} of {}]\n{}",
            clean,
            start_idx + 1,
            end_idx,
            total_lines,
            body
        ))
    }

    /// Copy spilled outputs when forking a session so the forked branch keeps spill access.
    pub async fn copy_spills_to_session(
        &self,
        src_session_id: &str,
        dst_session_id: &str,
    ) -> Result<usize> {
        let src_dir = self.spills_dir(src_session_id);
        if !src_dir.exists() {
            return Ok(0);
        }
        let dst_dir = self.spills_dir(dst_session_id);
        let mut copied = 0usize;
        let mut rd = fs::read_dir(&src_dir).await?;
        while let Some(entry) = rd.next_entry().await? {
            if !entry.file_type().await?.is_file() {
                continue;
            }
            let name = entry.file_name();
            let name_str = name.to_string_lossy();
            if !name_str.ends_with(".txt") {
                continue;
            }
            if copied == 0 {
                fs::create_dir_all(&dst_dir).await?;
            }
            let text = fs::read_to_string(entry.path()).await?;
            fs::write(dst_dir.join(&name), mh_policy::redact_record_text(&text)).await?;
            copied += 1;
        }
        Ok(copied)
    }
}

/// Find the largest valid UTF-8 char boundary at or below `max_bytes`.
pub fn floor_char_boundary(s: &str, max_bytes: usize) -> usize {
    if max_bytes >= s.len() {
        return s.len();
    }
    let mut idx = max_bytes;
    while idx > 0 && !s.is_char_boundary(idx) {
        idx -= 1;
    }
    idx
}

pub fn take_head_chars(s: &str, max_chars: usize) -> &str {
    if max_chars == 0 {
        return "";
    }
    match s.char_indices().nth(max_chars) {
        Some((byte_idx, _)) => &s[..byte_idx],
        None => s,
    }
}

pub fn take_tail_chars(s: &str, max_chars: usize) -> &str {
    if max_chars == 0 {
        return "";
    }
    let total = s.chars().count();
    if total <= max_chars {
        return s;
    }
    let skip = total - max_chars;
    match s.char_indices().nth(skip) {
        Some((byte_idx, _)) => &s[byte_idx..],
        None => s,
    }
}

fn sanitize_id(s: &str) -> String {
    s.chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use uuid::Uuid;

    #[tokio::test]
    async fn spills_utf8_content_and_reads_slices_and_queries() {
        let tmp = std::env::temp_dir().join(format!("mh_spill_test_{}", Uuid::new_v4()));
        let store = SpillStore::new(&tmp);
        let sid = "sess_1";

        let mut big = String::new();
        for i in 1..=250 {
            big.push_str(&format!(
                "第{}行: com.demo.Class{} method_{} token_check_结果={}\n",
                i,
                i,
                i,
                if i == 137 { "TARGET_SECRET_XREF" } else { "ok" }
            ));
        }

        let summary = store
            .maybe_spill(sid, 4, 0, "pilot_analyze_apk", &big, 1500)
            .await
            .unwrap()
            .expect("should spill oversized text");
        assert_eq!(summary.spill_id, "spill_s004_00");
        assert_eq!(summary.total_lines, 250);
        assert!(summary.inline_text.contains("--- HEAD PREVIEW ---"));
        assert!(summary.inline_text.contains("--- TAIL PREVIEW ---"));
        assert!(summary.inline_text.contains("read_spilled_output"));

        let slice = store
            .read_slice(sid, &summary.spill_id, None, Some(135), Some(5))
            .await
            .unwrap();
        assert!(slice.contains("lines 135..139 of 250"));
        assert!(slice.contains("L137:"));
        assert!(slice.contains("TARGET_SECRET_XREF"));

        let search = store
            .read_slice(sid, &summary.spill_id, Some("target_secret_xref"), None, None)
            .await
            .unwrap();
        assert!(search.contains("showing 1 of 1 matches"));
        assert!(search.contains("L137:"));

        assert!(store
            .read_slice(sid, "../secrets", None, None, None)
            .await
            .is_err());

        let copied = store.copy_spills_to_session(sid, "sess_forked").await.unwrap();
        assert_eq!(copied, 1);
        let forked_search = store
            .read_slice("sess_forked", &summary.spill_id, Some("TARGET_SECRET"), None, None)
            .await
            .unwrap();
        assert!(forked_search.contains("L137:"));

        let small = store
            .maybe_spill(sid, 5, 0, "shell", "short output", 1500)
            .await
            .unwrap();
        assert!(small.is_none());

        let _ = std::fs::remove_dir_all(&tmp);
    }
}
