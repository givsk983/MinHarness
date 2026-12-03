use crate::spill::take_head_chars;
use anyhow::{anyhow, Context, Result};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use tokio::fs;
use tokio::sync::Mutex;

const MAX_MEMORY_ENTRIES: usize = 200;
const MAX_MEMORY_CONTENT_CHARS: usize = 2000;

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum MemoryCategory {
    Device,
    App,
    Preference,
    #[default]
    Note,
}

impl MemoryCategory {
    pub fn parse(raw: &str) -> Self {
        match raw.trim().to_ascii_lowercase().as_str() {
            "device" | "hw" | "hardware" | "system" | "ksu" => Self::Device,
            "app" | "pkg" | "package" | "hook" | "pilot" => Self::App,
            "preference" | "pref" | "user" | "habit" => Self::Preference,
            _ => Self::Note,
        }
    }

    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Device => "device",
            Self::App => "app",
            Self::Preference => "preference",
            Self::Note => "note",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MemoryEntry {
    pub id: String,
    pub category: MemoryCategory,
    pub key: String,
    pub content: String,
    #[serde(default)]
    pub tags: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_session_id: Option<String>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
    #[serde(default)]
    pub hit_count: u32,
}

#[derive(Debug, Clone)]
pub struct SaveMemoryInput {
    pub category: MemoryCategory,
    pub key: String,
    pub content: String,
    pub tags: Vec<String>,
    pub source_session_id: Option<String>,
}

/// Persistent Device & App Memory Store ("手机小本本"), persisted atomically as JSON.
#[derive(Debug, Clone)]
pub struct MemoryStore {
    file_path: PathBuf,
    lock: Arc<Mutex<()>>,
}

impl MemoryStore {
    pub fn new(memory_dir: impl AsRef<Path>) -> Self {
        Self {
            file_path: memory_dir.as_ref().join("memories.json"),
            lock: Arc::new(Mutex::new(())),
        }
    }

    pub fn file_path(&self) -> &Path {
        &self.file_path
    }

    async fn read_all_locked(&self) -> Result<Vec<MemoryEntry>> {
        if !self.file_path.exists() {
            return Ok(Vec::new());
        }
        let bytes = fs::read(&self.file_path)
            .await
            .with_context(|| format!("failed to read {}", self.file_path.display()))?;
        if bytes.is_empty() {
            return Ok(Vec::new());
        }
        let entries: Vec<MemoryEntry> = serde_json::from_slice(&bytes)
            .with_context(|| format!("failed to parse {}", self.file_path.display()))?;
        Ok(entries)
    }

    async fn write_all_locked(&self, entries: &[MemoryEntry]) -> Result<()> {
        if let Some(parent) = self.file_path.parent() {
            fs::create_dir_all(parent).await?;
        }
        let tmp_path = self.file_path.with_extension("json.tmp");
        let data = serde_json::to_vec_pretty(entries)?;
        fs::write(&tmp_path, data)
            .await
            .with_context(|| format!("failed to write {}", tmp_path.display()))?;
        fs::rename(&tmp_path, &self.file_path)
            .await
            .with_context(|| format!("failed to commit {}", self.file_path.display()))?;
        Ok(())
    }

    pub async fn list(
        &self,
        category: Option<MemoryCategory>,
        query: Option<&str>,
    ) -> Result<Vec<MemoryEntry>> {
        let _guard = self.lock.lock().await;
        let mut entries = self.read_all_locked().await?;
        if let Some(cat) = category {
            entries.retain(|e| e.category == cat);
        }
        if let Some(q) = query.map(str::trim).filter(|s| !s.is_empty()) {
            let ql = q.to_lowercase();
            entries.retain(|e| {
                e.id.to_lowercase().contains(&ql)
                    || e.key.to_lowercase().contains(&ql)
                    || e.content.to_lowercase().contains(&ql)
                    || e.tags.iter().any(|t| t.to_lowercase().contains(&ql))
            });
        }
        entries.sort_by(|a, b| b.updated_at.cmp(&a.updated_at));
        Ok(entries)
    }

    pub async fn upsert(&self, input: SaveMemoryInput) -> Result<MemoryEntry> {
        let key = input.key.trim().to_string();
        if key.is_empty() {
            return Err(anyhow!("memory key cannot be empty"));
        }
        let raw_content = input.content.trim();
        if raw_content.is_empty() {
            return Err(anyhow!("memory content cannot be empty"));
        }
        let content = if raw_content.chars().count() > MAX_MEMORY_CONTENT_CHARS {
            take_head_chars(raw_content, MAX_MEMORY_CONTENT_CHARS).to_string()
        } else {
            raw_content.to_string()
        };

        let mut tags: Vec<String> = Vec::new();
        let mut seen_tags = HashSet::new();
        for t in input.tags {
            let clean = t.trim().to_string();
            if !clean.is_empty() && seen_tags.insert(clean.to_lowercase()) {
                tags.push(clean);
            }
        }

        let target_id = make_memory_id(input.category, &key);
        let key_lower = key.to_lowercase();
        let now = Utc::now();

        let _guard = self.lock.lock().await;
        let mut entries = self.read_all_locked().await?;

        let saved = if let Some(existing) = entries.iter_mut().find(|e| {
            e.id == target_id || (e.category == input.category && e.key.to_lowercase() == key_lower)
        }) {
            existing.key = key;
            existing.content = content;
            if !tags.is_empty() {
                existing.tags = tags;
            }
            if input.source_session_id.is_some() {
                existing.source_session_id = input.source_session_id;
            }
            existing.updated_at = now;
            existing.clone()
        } else {
            let entry = MemoryEntry {
                id: target_id,
                category: input.category,
                key,
                content,
                tags,
                source_session_id: input.source_session_id,
                created_at: now,
                updated_at: now,
                hit_count: 0,
            };
            entries.push(entry.clone());
            if entries.len() > MAX_MEMORY_ENTRIES {
                entries.sort_by(|a, b| b.updated_at.cmp(&a.updated_at));
                entries.truncate(MAX_MEMORY_ENTRIES);
            }
            entry
        };

        self.write_all_locked(&entries).await?;
        Ok(saved)
    }

    pub async fn delete(&self, id_or_key: &str) -> Result<bool> {
        let needle = id_or_key.trim();
        if needle.is_empty() {
            return Ok(false);
        }
        let needle_lower = needle.to_lowercase();
        let _guard = self.lock.lock().await;
        let mut entries = self.read_all_locked().await?;
        let before = entries.len();
        entries.retain(|e| e.id != needle && e.key.to_lowercase() != needle_lower);
        if entries.len() == before {
            return Ok(false);
        }
        self.write_all_locked(&entries).await?;
        Ok(true)
    }

    /// Retrieve device facts + task-relevant app/preference/note memories without mutating disk.
    pub async fn match_for_task(&self, task: &str, max_items: usize) -> Vec<MemoryEntry> {
        if max_items == 0 {
            return Vec::new();
        }
        let Ok(mut all) = self.list(None, None).await else {
            return Vec::new();
        };
        if all.is_empty() {
            return Vec::new();
        }
        all.sort_by(|a, b| b.updated_at.cmp(&a.updated_at));

        let mut picked: Vec<MemoryEntry> = Vec::with_capacity(max_items);
        let mut seen_ids: HashSet<String> = HashSet::new();

        // Always include up to 3 core Device memories (hardware, Root/LSPosed, kernel facts).
        let device_cap = max_items.min(3);
        for e in all.iter().filter(|e| e.category == MemoryCategory::Device) {
            if picked.len() >= device_cap {
                break;
            }
            if seen_ids.insert(e.id.clone()) {
                picked.push(e.clone());
            }
        }

        if picked.len() >= max_items {
            return picked;
        }

        let task_lower = task.to_lowercase();
        let task_tokens = extract_match_tokens(&task_lower);
        let mut scored: Vec<(u32, MemoryEntry)> = all
            .into_iter()
            .filter(|e| !seen_ids.contains(&e.id))
            .filter_map(|e| {
                let score = score_entry(&e, &task_lower, &task_tokens);
                if score > 0 {
                    Some((score, e))
                } else {
                    None
                }
            })
            .collect();

        scored.sort_by(|a, b| {
            b.0.cmp(&a.0)
                .then_with(|| b.1.updated_at.cmp(&a.1.updated_at))
        });

        for (_, e) in scored {
            if picked.len() >= max_items {
                break;
            }
            if seen_ids.insert(e.id.clone()) {
                picked.push(e);
            }
        }

        picked
    }
}

/// Format matched memories for injection inside the turn user prompt (keeps `messages[0]` immutable for KV prefix cache).
pub fn render_for_turn_preamble(entries: &[MemoryEntry]) -> String {
    if entries.is_empty() {
        return String::new();
    }
    let mut out = String::from("\n\n[Device & Context Memory]:");
    for e in entries {
        out.push_str(&format!(
            "\n- [{} | {}] {} (id={})",
            e.category.as_str(),
            e.key,
            e.content.replace('\n', " "),
            e.id
        ));
    }
    out
}

fn make_memory_id(category: MemoryCategory, key: &str) -> String {
    let ascii_slug: String = key
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() {
                c.to_ascii_lowercase()
            } else {
                '_'
            }
        })
        .collect::<String>()
        .split('_')
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join("_");

    if ascii_slug.len() >= 3 && key.is_ascii() {
        let trimmed: String = ascii_slug.chars().take(36).collect();
        format!("{}_{}", category.as_str(), trimmed)
    } else {
        // Non-ASCII / Chinese keys get a deterministic FNV-1a hash suffix so they never collide.
        let hash = fnv1a_64(key.trim().to_lowercase().as_bytes());
        if ascii_slug.is_empty() {
            format!("{}_{:08x}", category.as_str(), (hash & 0xffff_ffff) as u32)
        } else {
            let prefix: String = ascii_slug.chars().take(20).collect();
            format!(
                "{}_{}_{:06x}",
                category.as_str(),
                prefix,
                (hash & 0xff_ffff) as u32
            )
        }
    }
}

fn fnv1a_64(bytes: &[u8]) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for &b in bytes {
        hash ^= b as u64;
        hash = hash.wrapping_mul(0x0100_0000_01b3);
    }
    hash
}

fn extract_match_tokens(s: &str) -> Vec<String> {
    s.split(|c: char| !c.is_alphanumeric() && !is_cjk(c))
        .filter(|tok| tok.chars().count() >= 2)
        .map(|tok| tok.to_string())
        .collect()
}

fn is_cjk(c: char) -> bool {
    matches!(c as u32, 0x4E00..=0x9FFF | 0x3400..=0x4DBF)
}

fn score_entry(entry: &MemoryEntry, task_lower: &str, task_tokens: &[String]) -> u32 {
    let mut score = 0u32;
    let key_lower = entry.key.to_lowercase();
    let content_lower = entry.content.to_lowercase();

    if key_lower.chars().count() >= 2 && task_lower.contains(&key_lower) {
        score += 12;
    }
    for tok in extract_match_tokens(&key_lower) {
        if task_lower.contains(&tok) {
            score += 6;
        }
        score += cjk_bigram_hits(&tok, task_lower) * 4;
    }

    for tag in &entry.tags {
        let tl = tag.trim().to_lowercase();
        if tl.chars().count() >= 2 && task_lower.contains(&tl) {
            score += 6;
        }
        score += cjk_bigram_hits(&tl, task_lower) * 3;
    }

    for tok in task_tokens {
        if key_lower.contains(tok) {
            score += 4;
        } else if content_lower.contains(tok) {
            score += 2;
        }
    }

    if score > 0 && entry.category == MemoryCategory::Preference {
        score += 1;
    }
    score
}

fn cjk_bigram_hits(needle: &str, haystack: &str) -> u32 {
    let chars: Vec<char> = needle.chars().filter(|c| is_cjk(*c)).collect();
    if chars.len() < 2 {
        return 0;
    }
    let mut hits = 0u32;
    let mut seen = HashSet::new();
    for pair in chars.windows(2) {
        let bg: String = pair.iter().collect();
        if seen.insert(bg.clone()) && haystack.contains(&bg) {
            hits += 1;
        }
    }
    hits.min(3)
}

#[cfg(test)]
mod tests {
    use super::*;
    use uuid::Uuid;

    #[tokio::test]
    async fn upserts_matches_searches_and_deletes_memories_atomically() {
        let tmp = std::env::temp_dir().join(format!("mh_mem_test_{}", Uuid::new_v4()));
        let store = MemoryStore::new(&tmp);

        let dev1 = store
            .upsert(SaveMemoryInput {
                category: MemoryCategory::Device,
                key: "硬件芯片与Root".into(),
                content: "骁龙8Gen3, KernelSU 1.0.2, ZygiskNext + LSPosed".into(),
                tags: vec!["soc".into(), "ksu".into()],
                source_session_id: Some("s1".into()),
            })
            .await
            .unwrap();
        let dev2 = store
            .upsert(SaveMemoryInput {
                category: MemoryCategory::Device,
                key: "屏幕分辨率".into(),
                content: "1264x2780 @ 120Hz".into(),
                tags: vec!["display".into()],
                source_session_id: None,
            })
            .await
            .unwrap();
        assert_ne!(dev1.id, dev2.id);

        // Updating same key preserves created_at and id
        let dev1_updated = store
            .upsert(SaveMemoryInput {
                category: MemoryCategory::Device,
                key: "硬件芯片与Root".into(),
                content: "骁龙8Gen3, KernelSU 1.0.3, LSPosed active".into(),
                tags: vec![],
                source_session_id: Some("s2".into()),
            })
            .await
            .unwrap();
        assert_eq!(dev1_updated.id, dev1.id);
        assert_eq!(dev1_updated.created_at, dev1.created_at);
        assert!(dev1_updated.content.contains("1.0.3"));

        store
            .upsert(SaveMemoryInput {
                category: MemoryCategory::App,
                key: "com.example.shop".into(),
                content: "关键类 com.example.shop.PriceCalc.getDiscount()".into(),
                tags: vec!["购物App".into(), "逆向".into()],
                source_session_id: None,
            })
            .await
            .unwrap();

        let pref = store
            .upsert(SaveMemoryInput {
                category: MemoryCategory::Preference,
                key: "默认打字速度".into(),
                content: "KVM 打字使用 char_delay_ms=40".into(),
                tags: vec!["kvm".into()],
                source_session_id: None,
            })
            .await
            .unwrap();
        assert!(pref.id.starts_with("preference_"));

        let matched = store
            .match_for_task("帮我在 com.example.shop 里排查价格逻辑", 6)
            .await;
        assert!(matched.iter().any(|m| m.id == dev1.id));
        assert!(matched.iter().any(|m| m.key == "com.example.shop"));
        assert!(!matched.iter().any(|m| m.id == pref.id));

        let preamble = render_for_turn_preamble(&matched);
        assert!(preamble.contains("[Device & Context Memory]:"));
        assert!(preamble.contains("PriceCalc"));

        let listed = store
            .list(Some(MemoryCategory::App), Some("PriceCalc"))
            .await
            .unwrap();
        assert_eq!(listed.len(), 1);

        assert!(store.delete(&pref.id).await.unwrap());
        assert!(!store.delete(&pref.id).await.unwrap());

        // Reload fresh instance from disk
        let reloaded = MemoryStore::new(&tmp);
        let all = reloaded.list(None, None).await.unwrap();
        assert_eq!(all.len(), 3);

        let _ = std::fs::remove_dir_all(&tmp);
    }
}
