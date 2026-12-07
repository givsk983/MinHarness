use crate::spill::take_head_chars;
use anyhow::{anyhow, Context, Result};
use chrono::{DateTime, TimeZone, Utc};
use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use tokio::sync::Mutex;

const MAX_MEMORY_ENTRIES: usize = 500;
const MAX_MEMORY_CONTENT_CHARS: usize = 2000;
const STALE_NOTE_ARCHIVE_DAYS: i64 = 60;
const HALF_LIFE_PREF_APP_DAYS: f64 = 90.0;
const HALF_LIFE_NOTE_DAYS: f64 = 30.0;

fn default_importance() -> f32 {
    1.0
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Hash, Default)]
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
    #[serde(default = "default_importance")]
    pub importance: f32,
    #[serde(default)]
    pub pinned: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_accessed_at: Option<DateTime<Utc>>,
    #[serde(default)]
    pub archived: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub merged_into: Option<String>,
}

#[derive(Debug, Clone, Default)]
pub struct SaveMemoryInput {
    pub category: MemoryCategory,
    pub key: String,
    pub content: String,
    pub tags: Vec<String>,
    pub source_session_id: Option<String>,
    pub importance: Option<f32>,
    pub pinned: Option<bool>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq, Eq)]
pub struct MemoryMaintenanceReport {
    pub deduplicated: usize,
    pub archived_stale: usize,
    pub active_count: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq, Eq)]
pub struct ConsolidationResult {
    pub saved_count: usize,
    pub archived_count: usize,
    #[serde(default)]
    pub rejected: Vec<String>,
}

/// Persistent Device & App Second-Brain Memory Store backed by SQLite WAL + FTS5 (`memory.db`).
/// Automatically migrates legacy `memories.json` atomically into `memory.db` on first use.
#[derive(Debug, Clone)]
pub struct MemoryStore {
    db_path: PathBuf,
    legacy_json_path: PathBuf,
    lock: Arc<Mutex<()>>,
}

impl MemoryStore {
    pub fn new(memory_dir: impl AsRef<Path>) -> Self {
        let dir = memory_dir.as_ref();
        Self {
            db_path: dir.join("memory.db"),
            legacy_json_path: dir.join("memories.json"),
            lock: Arc::new(Mutex::new(())),
        }
    }

    pub fn file_path(&self) -> &Path {
        &self.db_path
    }

    pub fn legacy_file_path(&self) -> &Path {
        &self.legacy_json_path
    }

    async fn run_db<F, T>(&self, f: F) -> Result<T>
    where
        F: FnOnce(&mut Connection) -> Result<T> + Send + 'static,
        T: Send + 'static,
    {
        let _guard = self.lock.clone().lock_owned().await;
        let db_path = self.db_path.clone();
        let legacy_path = self.legacy_json_path.clone();
        tokio::task::spawn_blocking(move || {
            let mut conn = open_and_init_db(&db_path, &legacy_path)?;
            f(&mut conn)
        })
        .await
        .map_err(|e| anyhow!("memory db worker failed: {}", e))?
    }

    pub async fn list(
        &self,
        category: Option<MemoryCategory>,
        query: Option<&str>,
    ) -> Result<Vec<MemoryEntry>> {
        let query_owned = query.map(str::trim).filter(|s| !s.is_empty()).map(String::from);
        self.run_db(move |conn| list_sync(conn, category, query_owned.as_deref()))
            .await
    }

    pub async fn list_for_consolidation(&self, max_items: usize) -> Result<Vec<MemoryEntry>> {
        self.run_db(move |conn| {
            let mut stmt = conn.prepare(
                "SELECT id, category, key, content, tags_json, source_session_id,
                        importance, pinned, hit_count, created_at, updated_at,
                        last_accessed_at, archived, merged_into
                 FROM memories
                 WHERE archived = 0 AND category != 'device'
                 ORDER BY updated_at DESC
                 LIMIT ?1",
            )?;
            let rows = stmt.query_map(params![max_items as i64], row_to_entry)?;
            let mut out = Vec::new();
            for r in rows {
                out.push(r?);
            }
            Ok(out)
        })
        .await
    }

    pub async fn upsert(&self, input: SaveMemoryInput) -> Result<MemoryEntry> {
        let now = ms_to_utc(Utc::now().timestamp_millis());
        self.run_db(move |conn| upsert_sync(conn, input, now))
            .await
    }

    pub async fn delete(&self, id_or_key: &str) -> Result<bool> {
        let needle = id_or_key.trim().to_string();
        if needle.is_empty() {
            return Ok(false);
        }
        self.run_db(move |conn| {
            let needle_lower = needle.to_lowercase();
            let changed = conn.execute(
                "DELETE FROM memories WHERE id = ?1 OR LOWER(key) = ?2",
                params![needle, needle_lower],
            )?;
            Ok(changed > 0)
        })
        .await
    }

    /// Retrieve core Device/pinned facts + FTS5-matched memories scored with BM25, `hit_count`
    /// reinforcement, and per-category time decay, incrementing `hit_count` & `last_accessed_at`
    /// for returned entries.
    pub async fn match_for_task(&self, task: &str, max_items: usize) -> Vec<MemoryEntry> {
        self.match_for_task_at(task, max_items, Utc::now()).await
    }

    pub async fn match_for_task_at(
        &self,
        task: &str,
        max_items: usize,
        now: DateTime<Utc>,
    ) -> Vec<MemoryEntry> {
        if max_items == 0 {
            return Vec::new();
        }
        let now = ms_to_utc(now.timestamp_millis());
        let task_owned = task.to_string();
        self.run_db(move |conn| match_for_task_sync(conn, &task_owned, max_items, now))
            .await
            .unwrap_or_default()
    }

    /// Tier-1 zero-token local maintenance: deduplicate same-key active memories, archive unpinned
    /// stale Notes (`hit_count == 0` and untouched > 60 days), and optimize the FTS5 index.
    pub async fn maintain(
        &self,
        now_override: Option<DateTime<Utc>>,
        dry_run: bool,
    ) -> Result<MemoryMaintenanceReport> {
        let now = now_override.unwrap_or_else(Utc::now);
        self.run_db(move |conn| maintain_sync(conn, now, dry_run))
            .await
    }

    /// Tier-2 consolidation commit: validates every consolidated entry through `mh-policy`
    /// (`audit_persisted_text`) before persisting, then archives merged source IDs safely.
    pub async fn apply_consolidation(
        &self,
        merged: Vec<SaveMemoryInput>,
        archive_ids: Vec<(String, Option<String>)>,
        dry_run: bool,
    ) -> Result<ConsolidationResult> {
        let now = ms_to_utc(Utc::now().timestamp_millis());
        self.run_db(move |conn| apply_consolidation_sync(conn, merged, archive_ids, dry_run, now))
            .await
    }
}

fn open_and_init_db(db_path: &Path, legacy_json_path: &Path) -> Result<Connection> {
    if let Some(parent) = db_path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let mut conn = Connection::open(db_path)
        .with_context(|| format!("failed to open SQLite memory db {}", db_path.display()))?;
    conn.execute_batch(
        "PRAGMA journal_mode = WAL;
         PRAGMA synchronous = NORMAL;
         PRAGMA busy_timeout = 5000;
         CREATE TABLE IF NOT EXISTS memory_meta (
             k TEXT PRIMARY KEY,
             v TEXT NOT NULL
         );
         CREATE TABLE IF NOT EXISTS memories (
             rowid INTEGER PRIMARY KEY AUTOINCREMENT,
             id TEXT NOT NULL UNIQUE,
             category TEXT NOT NULL,
             key TEXT NOT NULL,
             content TEXT NOT NULL,
             tags_json TEXT NOT NULL DEFAULT '[]',
             source_session_id TEXT,
             importance REAL NOT NULL DEFAULT 1.0,
             pinned INTEGER NOT NULL DEFAULT 0,
             hit_count INTEGER NOT NULL DEFAULT 0,
             created_at INTEGER NOT NULL,
             updated_at INTEGER NOT NULL,
             last_accessed_at INTEGER NOT NULL,
             archived INTEGER NOT NULL DEFAULT 0,
             merged_into TEXT,
             search_key TEXT NOT NULL DEFAULT '',
             search_tags TEXT NOT NULL DEFAULT '',
             search_content TEXT NOT NULL DEFAULT ''
         );
         CREATE INDEX IF NOT EXISTS idx_memories_active_cat_updated
             ON memories(archived, category, updated_at DESC);
         CREATE VIRTUAL TABLE IF NOT EXISTS memories_fts USING fts5(
             search_key,
             search_tags,
             search_content,
             content='memories',
             content_rowid='rowid',
             tokenize='unicode61 remove_diacritics 2'
         );
         CREATE TRIGGER IF NOT EXISTS memories_ai AFTER INSERT ON memories BEGIN
             INSERT INTO memories_fts(rowid, search_key, search_tags, search_content)
             VALUES (new.rowid, new.search_key, new.search_tags, new.search_content);
         END;
         CREATE TRIGGER IF NOT EXISTS memories_ad AFTER DELETE ON memories BEGIN
             INSERT INTO memories_fts(memories_fts, rowid, search_key, search_tags, search_content)
             VALUES ('delete', old.rowid, old.search_key, old.search_tags, old.search_content);
         END;
         CREATE TRIGGER IF NOT EXISTS memories_au AFTER UPDATE ON memories BEGIN
             INSERT INTO memories_fts(memories_fts, rowid, search_key, search_tags, search_content)
             VALUES ('delete', old.rowid, old.search_key, old.search_tags, old.search_content);
             INSERT INTO memories_fts(rowid, search_key, search_tags, search_content)
             VALUES (new.rowid, new.search_key, new.search_tags, new.search_content);
         END;",
    )?;

    maybe_migrate_legacy_json(&mut conn, legacy_json_path)?;
    Ok(conn)
}

fn maybe_migrate_legacy_json(conn: &mut Connection, legacy_json_path: &Path) -> Result<()> {
    let migrated: Option<String> = conn
        .query_row(
            "SELECT v FROM memory_meta WHERE k = 'migrated_json_v1'",
            [],
            |row| row.get(0),
        )
        .optional()?;
    if migrated.as_deref() == Some("1") || !legacy_json_path.exists() {
        return Ok(());
    }

    let bytes = std::fs::read(legacy_json_path)
        .with_context(|| format!("failed to read legacy {}", legacy_json_path.display()))?;
    let legacy_entries: Vec<MemoryEntry> = if bytes.is_empty() {
        Vec::new()
    } else {
        serde_json::from_slice(&bytes)
            .with_context(|| format!("failed to parse legacy {}", legacy_json_path.display()))?
    };

    let tx = conn.transaction()?;
    for entry in legacy_entries {
        let clean_tags = normalize_tags(entry.tags);
        let tags_json = serde_json::to_string(&clean_tags)?;
        let search_key = build_search_tokens(&entry.key);
        let search_tags = build_search_tokens(&clean_tags.join(" "));
        let search_content = build_search_tokens(&entry.content);
        let created_ms = entry.created_at.timestamp_millis();
        let updated_ms = entry.updated_at.timestamp_millis();
        let accessed_ms = entry
            .last_accessed_at
            .unwrap_or(entry.updated_at)
            .timestamp_millis();
        let importance = if entry.importance <= 0.0 {
            1.0
        } else {
            entry.importance.clamp(0.2, 5.0)
        };
        tx.execute(
            "INSERT OR IGNORE INTO memories (
                id, category, key, content, tags_json, source_session_id,
                importance, pinned, hit_count, created_at, updated_at, last_accessed_at,
                archived, merged_into, search_key, search_tags, search_content
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17)",
            params![
                entry.id,
                entry.category.as_str(),
                entry.key,
                entry.content,
                tags_json,
                entry.source_session_id,
                importance as f64,
                if entry.pinned { 1i64 } else { 0i64 },
                entry.hit_count as i64,
                created_ms,
                updated_ms,
                accessed_ms,
                if entry.archived { 1i64 } else { 0i64 },
                entry.merged_into,
                search_key,
                search_tags,
                search_content,
            ],
        )?;
    }
    tx.execute(
        "INSERT OR REPLACE INTO memory_meta (k, v) VALUES ('migrated_json_v1', '1')",
        [],
    )?;
    tx.commit()?;

    let bak_path = legacy_json_path.with_extension("json.migrated.bak");
    if let Err(err) = std::fs::rename(legacy_json_path, &bak_path) {
        tracing::warn!(
            error = %err,
            path = %legacy_json_path.display(),
            "failed to rename migrated legacy memories.json"
        );
    }
    Ok(())
}

fn upsert_sync(
    conn: &mut Connection,
    input: SaveMemoryInput,
    now: DateTime<Utc>,
) -> Result<MemoryEntry> {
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

    let clean_tags = normalize_tags(input.tags);
    let target_id = make_memory_id(input.category, &key);
    let key_lower = key.to_lowercase();
    let cat_str = input.category.as_str();
    let now_ms = now.timestamp_millis();

    let existing: Option<MemoryEntry> = conn
        .query_row(
            "SELECT id, category, key, content, tags_json, source_session_id,
                    importance, pinned, hit_count, created_at, updated_at,
                    last_accessed_at, archived, merged_into
             FROM memories
             WHERE id = ?1 OR (category = ?2 AND LOWER(key) = ?3)
             ORDER BY archived ASC, updated_at DESC
             LIMIT 1",
            params![target_id, cat_str, key_lower],
            row_to_entry,
        )
        .optional()?;

    let tx = conn.transaction()?;
    let saved = if let Some(prev) = existing {
        let final_tags = if clean_tags.is_empty() {
            prev.tags.clone()
        } else {
            clean_tags
        };
        let final_source = input
            .source_session_id
            .or_else(|| prev.source_session_id.clone());
        let final_imp = input
            .importance
            .unwrap_or(prev.importance)
            .clamp(0.2, 5.0);
        let final_pinned = input.pinned.unwrap_or(prev.pinned);
        let tags_json = serde_json::to_string(&final_tags)?;
        let search_key = build_search_tokens(&key);
        let search_tags = build_search_tokens(&final_tags.join(" "));
        let search_content = build_search_tokens(&content);

        tx.execute(
            "UPDATE memories
             SET key = ?1, content = ?2, tags_json = ?3, source_session_id = ?4,
                 importance = ?5, pinned = ?6, updated_at = ?7, last_accessed_at = ?7,
                 archived = 0, merged_into = NULL,
                 search_key = ?8, search_tags = ?9, search_content = ?10
             WHERE id = ?11",
            params![
                key,
                content,
                tags_json,
                final_source,
                final_imp as f64,
                if final_pinned { 1i64 } else { 0i64 },
                now_ms,
                search_key,
                search_tags,
                search_content,
                prev.id,
            ],
        )?;

        MemoryEntry {
            id: prev.id,
            category: input.category,
            key,
            content,
            tags: final_tags,
            source_session_id: final_source,
            created_at: prev.created_at,
            updated_at: now,
            hit_count: prev.hit_count,
            importance: final_imp,
            pinned: final_pinned,
            last_accessed_at: Some(now),
            archived: false,
            merged_into: None,
        }
    } else {
        let final_imp = input.importance.unwrap_or(1.0).clamp(0.2, 5.0);
        let final_pinned = input.pinned.unwrap_or(false);
        let tags_json = serde_json::to_string(&clean_tags)?;
        let search_key = build_search_tokens(&key);
        let search_tags = build_search_tokens(&clean_tags.join(" "));
        let search_content = build_search_tokens(&content);

        tx.execute(
            "INSERT INTO memories (
                id, category, key, content, tags_json, source_session_id,
                importance, pinned, hit_count, created_at, updated_at, last_accessed_at,
                archived, merged_into, search_key, search_tags, search_content
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, 0, ?9, ?9, ?9, 0, NULL, ?10, ?11, ?12)",
            params![
                target_id,
                cat_str,
                key,
                content,
                tags_json,
                input.source_session_id,
                final_imp as f64,
                if final_pinned { 1i64 } else { 0i64 },
                now_ms,
                search_key,
                search_tags,
                search_content,
            ],
        )?;

        // Enforce active cap while preserving pinned and core Device entries first.
        tx.execute(
            "UPDATE memories
             SET archived = 1
             WHERE id IN (
                 SELECT id FROM memories
                 WHERE archived = 0
                 ORDER BY pinned DESC, (CASE WHEN category = 'device' THEN 1 ELSE 0 END) DESC,
                          hit_count DESC, last_accessed_at DESC, updated_at DESC
                 LIMIT -1 OFFSET ?1
             )",
            params![MAX_MEMORY_ENTRIES as i64],
        )?;

        MemoryEntry {
            id: target_id,
            category: input.category,
            key,
            content,
            tags: clean_tags,
            source_session_id: input.source_session_id,
            created_at: now,
            updated_at: now,
            hit_count: 0,
            importance: final_imp,
            pinned: final_pinned,
            last_accessed_at: Some(now),
            archived: false,
            merged_into: None,
        }
    };

    tx.commit()?;
    Ok(saved)
}

fn list_sync(
    conn: &Connection,
    category: Option<MemoryCategory>,
    query: Option<&str>,
) -> Result<Vec<MemoryEntry>> {
    if let Some(q) = query {
        if let Some(fts_q) = build_fts5_or_query(q, 16) {
            let entries = match category {
                Some(cat) => {
                    let mut stmt = conn.prepare(
                        "SELECT m.id, m.category, m.key, m.content, m.tags_json, m.source_session_id,
                                m.importance, m.pinned, m.hit_count, m.created_at, m.updated_at,
                                m.last_accessed_at, m.archived, m.merged_into
                         FROM memories m
                         JOIN memories_fts ON memories_fts.rowid = m.rowid
                         WHERE m.archived = 0 AND m.category = ?1 AND memories_fts MATCH ?2
                         ORDER BY bm25(memories_fts, 3.0, 2.0, 1.0) ASC, m.updated_at DESC",
                    )?;
                    let rows = stmt.query_map(params![cat.as_str(), fts_q], row_to_entry)?;
                    rows.collect::<std::result::Result<Vec<_>, _>>()?
                }
                None => {
                    let mut stmt = conn.prepare(
                        "SELECT m.id, m.category, m.key, m.content, m.tags_json, m.source_session_id,
                                m.importance, m.pinned, m.hit_count, m.created_at, m.updated_at,
                                m.last_accessed_at, m.archived, m.merged_into
                         FROM memories m
                         JOIN memories_fts ON memories_fts.rowid = m.rowid
                         WHERE m.archived = 0 AND memories_fts MATCH ?1
                         ORDER BY bm25(memories_fts, 3.0, 2.0, 1.0) ASC, m.updated_at DESC",
                    )?;
                    let rows = stmt.query_map(params![fts_q], row_to_entry)?;
                    rows.collect::<std::result::Result<Vec<_>, _>>()?
                }
            };
            if !entries.is_empty() {
                return Ok(entries);
            }
        }

        // Substring fallback (e.g. searching partial ASCII or punctuation)
        let like_pat = format!("%{}%", q.to_lowercase());
        return match category {
            Some(cat) => {
                let mut stmt = conn.prepare(
                    "SELECT id, category, key, content, tags_json, source_session_id,
                            importance, pinned, hit_count, created_at, updated_at,
                            last_accessed_at, archived, merged_into
                     FROM memories
                     WHERE archived = 0 AND category = ?1
                       AND (LOWER(id) LIKE ?2 OR LOWER(key) LIKE ?2 OR LOWER(content) LIKE ?2 OR LOWER(tags_json) LIKE ?2)
                     ORDER BY updated_at DESC",
                )?;
                let rows = stmt.query_map(params![cat.as_str(), like_pat], row_to_entry)?;
                Ok(rows.collect::<std::result::Result<Vec<_>, _>>()?)
            }
            None => {
                let mut stmt = conn.prepare(
                    "SELECT id, category, key, content, tags_json, source_session_id,
                            importance, pinned, hit_count, created_at, updated_at,
                            last_accessed_at, archived, merged_into
                     FROM memories
                     WHERE archived = 0
                       AND (LOWER(id) LIKE ?1 OR LOWER(key) LIKE ?1 OR LOWER(content) LIKE ?1 OR LOWER(tags_json) LIKE ?1)
                     ORDER BY updated_at DESC",
                )?;
                let rows = stmt.query_map(params![like_pat], row_to_entry)?;
                Ok(rows.collect::<std::result::Result<Vec<_>, _>>()?)
            }
        };
    }

    match category {
        Some(cat) => {
            let mut stmt = conn.prepare(
                "SELECT id, category, key, content, tags_json, source_session_id,
                        importance, pinned, hit_count, created_at, updated_at,
                        last_accessed_at, archived, merged_into
                 FROM memories
                 WHERE archived = 0 AND category = ?1
                 ORDER BY updated_at DESC",
            )?;
            let rows = stmt.query_map(params![cat.as_str()], row_to_entry)?;
            Ok(rows.collect::<std::result::Result<Vec<_>, _>>()?)
        }
        None => {
            let mut stmt = conn.prepare(
                "SELECT id, category, key, content, tags_json, source_session_id,
                        importance, pinned, hit_count, created_at, updated_at,
                        last_accessed_at, archived, merged_into
                 FROM memories
                 WHERE archived = 0
                 ORDER BY updated_at DESC",
            )?;
            let rows = stmt.query_map([], row_to_entry)?;
            Ok(rows.collect::<std::result::Result<Vec<_>, _>>()?)
        }
    }
}

fn match_for_task_sync(
    conn: &mut Connection,
    task: &str,
    max_items: usize,
    now: DateTime<Utc>,
) -> Result<Vec<MemoryEntry>> {
    let mut picked: Vec<MemoryEntry> = Vec::with_capacity(max_items);
    let mut seen_ids: HashSet<String> = HashSet::new();

    // 1. Always reserve up to 3 core Device or pinned memories (zero time decay).
    let core_cap = max_items.min(3);
    {
        let mut stmt = conn.prepare(
            "SELECT id, category, key, content, tags_json, source_session_id,
                    importance, pinned, hit_count, created_at, updated_at,
                    last_accessed_at, archived, merged_into
             FROM memories
             WHERE archived = 0 AND (category = 'device' OR pinned = 1)
             ORDER BY pinned DESC, importance DESC, updated_at DESC
             LIMIT ?1",
        )?;
        let rows = stmt.query_map(params![core_cap as i64], row_to_entry)?;
        for r in rows {
            let e = r?;
            if seen_ids.insert(e.id.clone()) {
                picked.push(e);
            }
        }
    }

    // 2. FTS5 BM25 + hit_count frequency reinforcement + per-category exponential decay.
    if picked.len() < max_items {
        if let Some(fts_q) = build_fts5_or_query(task, 24) {
            let mut stmt = conn.prepare(
                "SELECT m.id, m.category, m.key, m.content, m.tags_json, m.source_session_id,
                        m.importance, m.pinned, m.hit_count, m.created_at, m.updated_at,
                        m.last_accessed_at, m.archived, m.merged_into,
                        bm25(memories_fts, 3.0, 2.0, 1.0) AS raw_bm25
                 FROM memories m
                 JOIN memories_fts ON memories_fts.rowid = m.rowid
                 WHERE m.archived = 0 AND memories_fts MATCH ?1
                 ORDER BY raw_bm25 ASC, m.updated_at DESC
                 LIMIT 64",
            )?;
            let now_ms = now.timestamp_millis();
            let rows = stmt.query_map(params![fts_q], |row| {
                let entry = row_to_entry(row)?;
                let raw_bm25: f64 = row.get(14)?;
                Ok((entry, raw_bm25))
            })?;

            let mut scored: Vec<(f64, MemoryEntry)> = Vec::new();
            for item in rows {
                let (entry, raw_bm25) = item?;
                if seen_ids.contains(&entry.id) {
                    continue;
                }
                let final_score = compute_relevance_score(&entry, raw_bm25, now_ms);
                scored.push((final_score, entry));
            }

            scored.sort_by(|a, b| {
                b.0.total_cmp(&a.0)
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
        }
    }

    // 3. Persist real hit_count + last_accessed_at updates inside one atomic transaction.
    if !picked.is_empty() {
        let now_ms = now.timestamp_millis();
        let tx = conn.transaction()?;
        for entry in &mut picked {
            tx.execute(
                "UPDATE memories
                 SET hit_count = hit_count + 1, last_accessed_at = ?1
                 WHERE id = ?2",
                params![now_ms, entry.id],
            )?;
            entry.hit_count = entry.hit_count.saturating_add(1);
            entry.last_accessed_at = Some(now);
        }
        tx.commit()?;
    }

    Ok(picked)
}

fn compute_relevance_score(entry: &MemoryEntry, raw_bm25: f64, now_ms: i64) -> f64 {
    // SQLite FTS5 bm25() returns negative scores where more negative = stronger match.
    let bm25_rel = (-raw_bm25).max(0.05) + 1.0;
    let freq_boost = 1.0 + 0.15 * (1.0 + entry.hit_count as f64).ln();
    let accessed_ms = entry
        .last_accessed_at
        .unwrap_or(entry.updated_at)
        .timestamp_millis();
    let days_elapsed = ((now_ms - accessed_ms).max(0) as f64) / 86_400_000.0;
    let decay = if entry.pinned || entry.category == MemoryCategory::Device {
        1.0
    } else {
        let half_life = match entry.category {
            MemoryCategory::Preference | MemoryCategory::App => HALF_LIFE_PREF_APP_DAYS,
            MemoryCategory::Note => HALF_LIFE_NOTE_DAYS,
            MemoryCategory::Device => 36_500.0,
        };
        (-std::f64::consts::LN_2 * days_elapsed / half_life).exp()
    };
    let cat_boost = if entry.category == MemoryCategory::Preference {
        1.15
    } else {
        1.0
    };
    let imp = (entry.importance as f64).clamp(0.2, 5.0);
    bm25_rel * freq_boost * decay * imp * cat_boost
}

fn maintain_sync(
    conn: &mut Connection,
    now: DateTime<Utc>,
    dry_run: bool,
) -> Result<MemoryMaintenanceReport> {
    let active: Vec<MemoryEntry> = {
        let mut stmt = conn.prepare(
            "SELECT id, category, key, content, tags_json, source_session_id,
                    importance, pinned, hit_count, created_at, updated_at,
                    last_accessed_at, archived, merged_into
             FROM memories
             WHERE archived = 0
             ORDER BY pinned DESC, updated_at DESC",
        )?;
        let rows = stmt.query_map([], row_to_entry)?;
        rows.collect::<std::result::Result<Vec<_>, _>>()?
    };

    // Group active entries by (category, lowercase key) to deduplicate collisions cleanly.
    let mut groups: HashMap<(String, String), Vec<MemoryEntry>> = HashMap::new();
    for entry in &active {
        groups
            .entry((entry.category.as_str().to_string(), entry.key.trim().to_lowercase()))
            .or_default()
            .push(entry.clone());
    }

    let mut dup_archives: Vec<(String, String)> = Vec::new();
    let mut winner_hit_bonus: Vec<(String, u32)> = Vec::new();
    let mut duplicate_loser_ids: HashSet<String> = HashSet::new();

    for (_, mut list) in groups {
        if list.len() <= 1 {
            continue;
        }
        list.sort_by(|a, b| {
            b.pinned
                .cmp(&a.pinned)
                .then_with(|| b.updated_at.cmp(&a.updated_at))
        });
        let winner = &list[0];
        let mut bonus = 0u32;
        for loser in &list[1..] {
            bonus = bonus.saturating_add(loser.hit_count);
            dup_archives.push((loser.id.clone(), winner.id.clone()));
            duplicate_loser_ids.insert(loser.id.clone());
        }
        if bonus > 0 {
            winner_hit_bonus.push((winner.id.clone(), bonus));
        }
    }

    let stale_cutoff = now - chrono::Duration::days(STALE_NOTE_ARCHIVE_DAYS);
    let mut stale_ids: Vec<String> = Vec::new();
    for entry in &active {
        if duplicate_loser_ids.contains(&entry.id) {
            continue;
        }
        let accessed = entry.last_accessed_at.unwrap_or(entry.updated_at);
        if entry.category == MemoryCategory::Note
            && !entry.pinned
            && entry.hit_count == 0
            && accessed < stale_cutoff
        {
            stale_ids.push(entry.id.clone());
        }
    }

    let deduplicated = dup_archives.len();
    let archived_stale = stale_ids.len();

    if !dry_run && (!dup_archives.is_empty() || !stale_ids.is_empty()) {
        let tx = conn.transaction()?;
        for (winner_id, bonus) in winner_hit_bonus {
            tx.execute(
                "UPDATE memories SET hit_count = hit_count + ?1 WHERE id = ?2",
                params![bonus as i64, winner_id],
            )?;
        }
        for (loser_id, winner_id) in dup_archives {
            tx.execute(
                "UPDATE memories SET archived = 1, merged_into = ?1 WHERE id = ?2",
                params![winner_id, loser_id],
            )?;
        }
        for stale_id in stale_ids {
            tx.execute(
                "UPDATE memories SET archived = 1 WHERE id = ?1",
                params![stale_id],
            )?;
        }
        tx.commit()?;
    }

    if !dry_run {
        conn.execute(
            "INSERT INTO memories_fts(memories_fts) VALUES('optimize')",
            [],
        )?;
    }

    let active_count: usize = if dry_run {
        active.len().saturating_sub(deduplicated + archived_stale)
    } else {
        let count: i64 = conn.query_row(
            "SELECT COUNT(*) FROM memories WHERE archived = 0",
            [],
            |row| row.get(0),
        )?;
        count.max(0) as usize
    };

    Ok(MemoryMaintenanceReport {
        deduplicated,
        archived_stale,
        active_count,
    })
}

fn apply_consolidation_sync(
    conn: &mut Connection,
    merged: Vec<SaveMemoryInput>,
    archive_ids: Vec<(String, Option<String>)>,
    dry_run: bool,
    now: DateTime<Utc>,
) -> Result<ConsolidationResult> {
    let mut accepted: Vec<SaveMemoryInput> = Vec::new();
    let mut rejected: Vec<String> = Vec::new();

    for item in merged {
        if item.key.trim().is_empty() || item.content.trim().is_empty() {
            rejected.push("empty key or content".to_string());
            continue;
        }
        if let Some(violation) = mh_policy::audit_persisted_text(&item.content)
            .or_else(|| mh_policy::audit_persisted_text(&item.key))
        {
            rejected.push(format!("{}: {}", item.key.trim(), violation));
            continue;
        }
        accepted.push(item);
    }

    if dry_run {
        return Ok(ConsolidationResult {
            saved_count: accepted.len(),
            archived_count: archive_ids.len(),
            rejected,
        });
    }

    let mut saved_count = 0usize;
    for item in accepted {
        if upsert_sync(conn, item, now).is_ok() {
            saved_count += 1;
        }
    }

    let mut archived_count = 0usize;
    if !archive_ids.is_empty() {
        let tx = conn.transaction()?;
        for (id, merged_into) in archive_ids {
            let changed = tx.execute(
                "UPDATE memories
                 SET archived = 1, merged_into = COALESCE(?1, merged_into)
                 WHERE id = ?2 AND archived = 0 AND pinned = 0 AND category != 'device'",
                params![merged_into, id.trim()],
            )?;
            archived_count += changed;
        }
        tx.commit()?;
    }

    Ok(ConsolidationResult {
        saved_count,
        archived_count,
        rejected,
    })
}

fn row_to_entry(row: &rusqlite::Row<'_>) -> rusqlite::Result<MemoryEntry> {
    let cat_raw: String = row.get(1)?;
    let tags_json: String = row.get(4)?;
    let tags: Vec<String> = serde_json::from_str(&tags_json).unwrap_or_default();
    let importance: f64 = row.get(6)?;
    let pinned: i64 = row.get(7)?;
    let hit_count: i64 = row.get(8)?;
    let created_ms: i64 = row.get(9)?;
    let updated_ms: i64 = row.get(10)?;
    let accessed_ms: i64 = row.get(11)?;
    let archived: i64 = row.get(12)?;

    Ok(MemoryEntry {
        id: row.get(0)?,
        category: MemoryCategory::parse(&cat_raw),
        key: row.get(2)?,
        content: row.get(3)?,
        tags,
        source_session_id: row.get(5)?,
        created_at: ms_to_utc(created_ms),
        updated_at: ms_to_utc(updated_ms),
        hit_count: hit_count.max(0) as u32,
        importance: importance as f32,
        pinned: pinned != 0,
        last_accessed_at: Some(ms_to_utc(accessed_ms)),
        archived: archived != 0,
        merged_into: row.get(13)?,
    })
}

fn ms_to_utc(ms: i64) -> DateTime<Utc> {
    Utc.timestamp_millis_opt(ms)
        .single()
        .unwrap_or_else(Utc::now)
}

fn normalize_tags(tags: Vec<String>) -> Vec<String> {
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    for t in tags {
        let clean = t.trim().to_string();
        if !clean.is_empty() && seen.insert(clean.to_lowercase()) {
            out.push(clean);
        }
    }
    out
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

fn is_cjk(c: char) -> bool {
    matches!(
        c as u32,
        0x4E00..=0x9FFF | 0x3400..=0x4DBF | 0xF900..=0xFAFF
    )
}

/// Hybrid tokenizer for SQLite FTS5 (`unicode61`): emits ASCII tokens (including camelCase sub-parts)
/// and CJK 2-gram + 3-gram tokens so 2-character Chinese terms ("微信", "蓝牙", "电量") recall cleanly.
pub(crate) fn tokenize_for_search(text: &str, max_tokens: usize) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();

    let chars: Vec<char> = text.chars().collect();
    let mut i = 0;
    while i < chars.len() && out.len() < max_tokens {
        let ch = chars[i];
        if ch.is_ascii_alphanumeric() {
            let start = i;
            while i < chars.len() && chars[i].is_ascii_alphanumeric() {
                i += 1;
            }
            let raw: String = chars[start..i].iter().collect();
            let low = raw.to_ascii_lowercase();
            if low.len() >= 2 {
                push_search_token(&mut out, &mut seen, max_tokens, low.clone());
                // Also split camelCase subwords (e.g. PriceCalc -> price, calc) for intuitive search.
                for sw in split_camel_case(&raw) {
                    if sw.len() >= 2 && sw != low {
                        push_search_token(&mut out, &mut seen, max_tokens, sw);
                    }
                }
            }
        } else if is_cjk(ch) {
            let start = i;
            while i < chars.len() && is_cjk(chars[i]) {
                i += 1;
            }
            let run = &chars[start..i];
            if run.len() == 1 {
                push_search_token(&mut out, &mut seen, max_tokens, run[0].to_string());
            } else {
                for win in run.windows(2) {
                    push_search_token(&mut out, &mut seen, max_tokens, win.iter().collect());
                }
                for win in run.windows(3) {
                    push_search_token(&mut out, &mut seen, max_tokens, win.iter().collect());
                }
            }
        } else {
            i += 1;
        }
    }

    out
}

fn push_search_token(
    out: &mut Vec<String>,
    seen: &mut HashSet<String>,
    max_tokens: usize,
    tok: String,
) {
    if out.len() < max_tokens && !tok.is_empty() && seen.insert(tok.clone()) {
        out.push(tok);
    }
}

fn split_camel_case(raw: &str) -> Vec<String> {
    let mut parts = Vec::new();
    let mut cur = String::new();
    let mut prev_lower = false;
    for ch in raw.chars() {
        if ch.is_ascii_uppercase() && prev_lower && !cur.is_empty() {
            parts.push(cur.to_ascii_lowercase());
            cur.clear();
        }
        prev_lower = ch.is_ascii_lowercase() || ch.is_ascii_digit();
        cur.push(ch);
    }
    if !cur.is_empty() {
        parts.push(cur.to_ascii_lowercase());
    }
    parts
}

fn build_search_tokens(text: &str) -> String {
    tokenize_for_search(text, 512).join(" ")
}

fn build_fts5_or_query(text: &str, max_tokens: usize) -> Option<String> {
    let tokens = tokenize_for_search(text, max_tokens);
    if tokens.is_empty() {
        None
    } else {
        Some(
            tokens
                .into_iter()
                .map(|t| format!("\"{}\"", t))
                .collect::<Vec<_>>()
                .join(" OR "),
        )
    }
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
                ..Default::default()
            })
            .await
            .unwrap();
        let dev2 = store
            .upsert(SaveMemoryInput {
                category: MemoryCategory::Device,
                key: "屏幕分辨率".into(),
                content: "1264x2780 @ 120Hz".into(),
                tags: vec!["display".into()],
                ..Default::default()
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
                ..Default::default()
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
                ..Default::default()
            })
            .await
            .unwrap();

        let pref = store
            .upsert(SaveMemoryInput {
                category: MemoryCategory::Preference,
                key: "默认打字速度".into(),
                content: "KVM 打字使用 char_delay_ms=40".into(),
                tags: vec!["kvm".into()],
                ..Default::default()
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

    #[tokio::test]
    async fn m2_v06_migrates_legacy_json_atomically_and_backs_up() {
        let tmp = std::env::temp_dir().join(format!("mh_mem_mig_{}", Uuid::new_v4()));
        std::fs::create_dir_all(&tmp).unwrap();
        let legacy_path = tmp.join("memories.json");
        let now = Utc::now();
        let legacy = serde_json::json!([
            {
                "id": "device_soc",
                "category": "device",
                "key": "soc",
                "content": "Snapdragon 8 Gen 3 KernelSU",
                "tags": ["arm64"],
                "created_at": now,
                "updated_at": now,
                "hit_count": 4
            },
            {
                "id": "note_wifi",
                "category": "note",
                "key": "公司WiFi",
                "content": "5GHz 会议室网络稳定",
                "tags": ["wifi"],
                "created_at": now,
                "updated_at": now,
                "hit_count": 2
            }
        ]);
        std::fs::write(&legacy_path, serde_json::to_vec_pretty(&legacy).unwrap()).unwrap();

        let store = MemoryStore::new(&tmp);
        let list = store.list(None, None).await.unwrap();
        assert_eq!(list.len(), 2);
        assert!(store.file_path().exists(), "memory.db should exist");
        assert!(!legacy_path.exists(), "memories.json should be moved to bak");
        assert!(tmp.join("memories.json.migrated.bak").exists());

        let hits = store.list(None, Some("会议室")).await.unwrap();
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].hit_count, 2);

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[tokio::test]
    async fn m2_v06_fts5_cjk_two_char_and_multi_char_recall() {
        let tmp = std::env::temp_dir().join(format!("mh_mem_cjk_{}", Uuid::new_v4()));
        let store = MemoryStore::new(&tmp);

        store
            .upsert(SaveMemoryInput {
                category: MemoryCategory::App,
                key: "微信语音".into(),
                content: "微信收到未读消息时保持静音".into(),
                tags: vec!["社交".into()],
                ..Default::default()
            })
            .await
            .unwrap();
        store
            .upsert(SaveMemoryInput {
                category: MemoryCategory::Preference,
                key: "蓝牙耳机".into(),
                content: "连接车载蓝牙后自动降低媒体音量".into(),
                tags: vec!["音频".into()],
                ..Default::default()
            })
            .await
            .unwrap();

        let wx = store.list(None, Some("微信")).await.unwrap();
        assert_eq!(wx.len(), 1);
        assert_eq!(wx[0].key, "微信语音");

        let bt = store.list(None, Some("蓝牙")).await.unwrap();
        assert_eq!(bt.len(), 1);
        assert_eq!(bt[0].key, "蓝牙耳机");

        let matched = store.match_for_task("帮我查一下微信未读通知", 5).await;
        assert!(matched.iter().any(|m| m.key == "微信语音"));

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[tokio::test]
    async fn m2_v06_hit_count_reinforcement_and_time_decay_ordering() {
        let tmp = std::env::temp_dir().join(format!("mh_mem_decay_{}", Uuid::new_v4()));
        let store = MemoryStore::new(&tmp);
        let now = Utc::now();

        let old_note = store
            .upsert(SaveMemoryInput {
                category: MemoryCategory::Note,
                key: "旧笔记测试标签".into(),
                content: "测试关键词 alpha_benchmark 记录".into(),
                ..Default::default()
            })
            .await
            .unwrap();
        let fresh_hot_note = store
            .upsert(SaveMemoryInput {
                category: MemoryCategory::Note,
                key: "新高频笔记标签".into(),
                content: "测试关键词 alpha_benchmark 记录".into(),
                ..Default::default()
            })
            .await
            .unwrap();
        let pinned_old = store
            .upsert(SaveMemoryInput {
                category: MemoryCategory::Note,
                key: "置顶长期事实".into(),
                content: "测试关键词 alpha_benchmark 置顶记录".into(),
                pinned: Some(true),
                ..Default::default()
            })
            .await
            .unwrap();

        let old_ms = (now - chrono::Duration::days(120)).timestamp_millis();
        store
            .run_db(move |conn| {
                conn.execute(
                    "UPDATE memories SET created_at = ?1, updated_at = ?1, last_accessed_at = ?1, hit_count = 0 WHERE id = ?2",
                    params![old_ms, old_note.id],
                )?;
                conn.execute(
                    "UPDATE memories SET hit_count = 20 WHERE id = ?1",
                    params![fresh_hot_note.id],
                )?;
                conn.execute(
                    "UPDATE memories SET created_at = ?1, updated_at = ?1, last_accessed_at = ?1 WHERE id = ?2",
                    params![old_ms, pinned_old.id],
                )?;
                Ok(())
            })
            .await
            .unwrap();

        let matched = store
            .match_for_task_at("请查找 alpha_benchmark 相关记忆", 3, now)
            .await;
        // Pinned entry is reserved first regardless of 120-day age
        assert_eq!(matched[0].key, "置顶长期事实");
        // Fresh high-hit entry outranks 120-day decayed entry
        assert_eq!(matched[1].key, "新高频笔记标签");
        // Returned memories got real hit_count increment persisted
        assert!(matched[1].hit_count >= 21);

        let fresh_after = store
            .list(None, Some("新高频笔记标签"))
            .await
            .unwrap();
        assert_eq!(fresh_after[0].hit_count, 21);

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[tokio::test]
    async fn m2_v06_maintenance_archives_stale_notes_and_consolidation_blocks_secrets() {
        let tmp = std::env::temp_dir().join(format!("mh_mem_maint_{}", Uuid::new_v4()));
        let store = MemoryStore::new(&tmp);
        let now = Utc::now();

        let stale = store
            .upsert(SaveMemoryInput {
                category: MemoryCategory::Note,
                key: "陈旧零命中笔记".into(),
                content: "两个月前随手记的一次性备注".into(),
                ..Default::default()
            })
            .await
            .unwrap();
        let pinned_stale = store
            .upsert(SaveMemoryInput {
                category: MemoryCategory::Note,
                key: "重要长期置顶备注".into(),
                content: "永久保留不要归档".into(),
                pinned: Some(true),
                ..Default::default()
            })
            .await
            .unwrap();

        let old_ms = (now - chrono::Duration::days(90)).timestamp_millis();
        store
            .run_db(move |conn| {
                conn.execute(
                    "UPDATE memories SET updated_at = ?1, last_accessed_at = ?1 WHERE id IN (?2, ?3)",
                    params![old_ms, stale.id, pinned_stale.id],
                )?;
                Ok(())
            })
            .await
            .unwrap();

        let report = store.maintain(Some(now), false).await.unwrap();
        assert_eq!(report.archived_stale, 1);
        assert_eq!(report.active_count, 1);
        let remaining = store.list(None, None).await.unwrap();
        assert_eq!(remaining[0].key, "重要长期置顶备注");

        // Consolidation rejects poisoned secret / destructive content via mh-policy audit
        let cons = store
            .apply_consolidation(
                vec![
                    SaveMemoryInput {
                        category: MemoryCategory::Preference,
                        key: "api_secret".into(),
                        content: "my key is sk-proj-1234567890abcdef1234567890".into(),
                        ..Default::default()
                    },
                    SaveMemoryInput {
                        category: MemoryCategory::Preference,
                        key: "工作流偏好".into(),
                        content: "晚间定时总结放在虚拟屏静默执行".into(),
                        ..Default::default()
                    },
                ],
                vec![],
                false,
            )
            .await
            .unwrap();
        assert_eq!(cons.saved_count, 1);
        assert_eq!(cons.rejected.len(), 1);
        assert!(store
            .list(None, Some("api_secret"))
            .await
            .unwrap()
            .is_empty());
        assert_eq!(
            store.list(None, Some("虚拟屏")).await.unwrap().len(),
            1
        );

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn m6_memory_category_aliases_and_search_tokenizer_edge_cases() {
        assert_eq!(MemoryCategory::parse("hardware"), MemoryCategory::Device);
        assert_eq!(MemoryCategory::parse("pkg"), MemoryCategory::App);
        assert_eq!(MemoryCategory::parse("habit"), MemoryCategory::Preference);
        assert_eq!(MemoryCategory::parse("unknown_cat"), MemoryCategory::Note);

        // Single CJK + camelCase splitting + deduplication + token cap
        let toks = tokenize_for_search("茶 PriceCalc priceCalc 微信聊天", 64);
        assert!(toks.contains(&"茶".to_string()));
        assert!(toks.contains(&"price".to_string()));
        assert!(toks.contains(&"calc".to_string()));
        assert!(toks.contains(&"微信".to_string()));
        assert!(toks.contains(&"微信聊".to_string()));
        let unique: HashSet<&String> = toks.iter().collect();
        assert_eq!(unique.len(), toks.len());

        let capped = tokenize_for_search("alpha beta gamma delta epsilon zeta", 3);
        assert_eq!(capped.len(), 3);
    }

    #[tokio::test]
    async fn m6_memory_consolidation_dry_run_and_pinned_device_archive_immunity() {
        let tmp = std::env::temp_dir().join(format!("mh_mem_imm_{}", Uuid::new_v4()));
        let store = MemoryStore::new(&tmp);

        let dev = store
            .upsert(SaveMemoryInput {
                category: MemoryCategory::Device,
                key: "chipset".into(),
                content: "SM8650".into(),
                ..Default::default()
            })
            .await
            .unwrap();
        let pinned_note = store
            .upsert(SaveMemoryInput {
                category: MemoryCategory::Note,
                key: "pinned_rule".into(),
                content: "Keep me pinned".into(),
                pinned: Some(true),
                ..Default::default()
            })
            .await
            .unwrap();
        let frag_note = store
            .upsert(SaveMemoryInput {
                category: MemoryCategory::Note,
                key: "frag_1".into(),
                content: "Temporary fragment".into(),
                pinned: Some(false),
                ..Default::default()
            })
            .await
            .unwrap();

        // Dry run counts valid inputs & candidate archives without modifying DB
        let dry = store
            .apply_consolidation(
                vec![SaveMemoryInput {
                    category: MemoryCategory::Note,
                    key: "merged_summary".into(),
                    content: "Consolidated summary".into(),
                    ..Default::default()
                }],
                vec![
                    (dev.id.clone(), None),
                    (pinned_note.id.clone(), None),
                    (frag_note.id.clone(), None),
                ],
                true,
            )
            .await
            .unwrap();
        assert_eq!(dry.saved_count, 1);
        assert_eq!(store.list(None, None).await.unwrap().len(), 3);

        // Real consolidation saves new summary and archives ONLY unpinned non-device note
        let applied = store
            .apply_consolidation(
                vec![SaveMemoryInput {
                    category: MemoryCategory::Note,
                    key: "merged_summary".into(),
                    content: "Consolidated summary".into(),
                    ..Default::default()
                }],
                vec![
                    (dev.id.clone(), Some("summary".into())),
                    (pinned_note.id.clone(), Some("summary".into())),
                    (frag_note.id.clone(), Some("summary".into())),
                ],
                false,
            )
            .await
            .unwrap();
        assert_eq!(applied.saved_count, 1);
        assert_eq!(applied.archived_count, 1);
        let active_ids: Vec<String> = store
            .list(None, None)
            .await
            .unwrap()
            .into_iter()
            .map(|m| m.id)
            .collect();
        assert!(active_ids.contains(&dev.id));
        assert!(active_ids.contains(&pinned_note.id));
        assert!(!active_ids.contains(&frag_note.id));

        let _ = std::fs::remove_dir_all(&tmp);
    }
}
