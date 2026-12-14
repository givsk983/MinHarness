use crate::cron::{evaluate_due_schedule, in_quiet_hours, resolve_tz_offset_secs, utc_to_fixed, CronSchedule, MissedPolicy};
use crate::sentinel::EventRule;
use anyhow::{anyhow, Context, Result};
use chrono::{DateTime, TimeZone, Timelike, Utc};
use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use uuid::Uuid;

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum TriggerType {
    Cron,
    Notification,
    Battery,
    Usb,
    Wifi,
}

impl TriggerType {
    pub fn parse(raw: &str) -> Result<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "cron" | "schedule" => Ok(Self::Cron),
            "notification" | "notif" => Ok(Self::Notification),
            "battery" | "power" => Ok(Self::Battery),
            "usb" => Ok(Self::Usb),
            "wifi" | "wi-fi" => Ok(Self::Wifi),
            other => Err(anyhow!(
                "unsupported trigger_type '{}' (expected cron | notification | battery | usb | wifi)",
                other
            )),
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Cron => "cron",
            Self::Notification => "notification",
            Self::Battery => "battery",
            Self::Usb => "usb",
            Self::Wifi => "wifi",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ScheduledJob {
    pub id: String,
    pub name: String,
    pub enabled: bool,
    pub trigger_type: TriggerType,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cron_expr: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub timezone: Option<String>,
    pub missed_policy: MissedPolicy,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub event_rule_json: Option<String>,
    pub prompt: String,
    pub profile: String,
    pub display_target: String,
    pub policy_mode: String,
    pub cooldown_secs: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub quiet_hours: Option<String>,
    pub max_runs_per_day: u32,
    pub max_prompt_tokens: u64,
    pub approval_timeout_secs: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next_run_at: Option<DateTime<Utc>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_run_at: Option<DateTime<Utc>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_status: Option<String>,
    pub runs_today: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub runs_today_date: Option<String>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

pub(crate) enum RunBlock {
    QuietHours,
    DailyCap,
    Cooldown,
}

impl ScheduledJob {
    /// The quota follows the job's local date. Cooldown spans midnight and
    /// also blocks stale events arriving before the latest committed run.
    pub(crate) fn next_run_count(
        &self,
        now: DateTime<Utc>,
        tz_offset: Option<i32>,
    ) -> Result<(String, u32), RunBlock> {
        let local = utc_to_fixed(now, tz_offset);
        if in_quiet_hours(self.quiet_hours.as_deref(), local.hour(), local.minute()) {
            return Err(RunBlock::QuietHours);
        }
        let date = local.date_naive().to_string();
        let runs = if self.runs_today_date.as_deref() == Some(date.as_str()) {
            self.runs_today
        } else {
            0
        };
        if runs >= self.max_runs_per_day {
            return Err(RunBlock::DailyCap);
        }
        if let Some(last) = self.last_run_at {
            let elapsed = (now - last).num_seconds();
            if self.cooldown_secs > 0 && (now < last || (elapsed as u64) < self.cooldown_secs) {
                return Err(RunBlock::Cooldown);
            }
        }
        Ok((date, runs + 1))
    }

    fn record_claim(
        &mut self,
        tx: &rusqlite::Transaction<'_>,
        now: DateTime<Utc>,
        date: String,
        runs: u32,
    ) -> Result<()> {
        let next_ms = self.next_run_at.map(|dt| dt.timestamp_millis());
        let changed = tx.execute(
            "UPDATE scheduled_jobs
             SET next_run_at = ?2, last_run_at = ?3, last_status = 'triggered',
                 runs_today = ?4, runs_today_date = ?5, updated_at = ?3
             WHERE id = ?1",
            params![self.id, next_ms, now.timestamp_millis(), runs, date],
        )?;
        anyhow::ensure!(changed == 1, "scheduler claim did not update one job");
        self.last_run_at = Some(now);
        self.updated_at = now;
        self.last_status = Some("triggered".into());
        self.runs_today = runs;
        self.runs_today_date = Some(date);
        Ok(())
    }
}

#[derive(Debug, Clone, Deserialize)]
pub struct UpsertJobInput {
    #[serde(default)]
    pub id: Option<String>,
    pub name: String,
    #[serde(default = "default_true")]
    pub enabled: bool,
    pub trigger_type: String,
    #[serde(default)]
    pub cron_expr: Option<String>,
    #[serde(default)]
    pub timezone: Option<String>,
    #[serde(default)]
    pub missed_policy: Option<String>,
    #[serde(default)]
    pub event_rule_json: Option<String>,
    pub prompt: String,
    #[serde(default)]
    pub profile: Option<String>,
    #[serde(default)]
    pub display_target: Option<String>,
    #[serde(default)]
    pub policy_mode: Option<String>,
    #[serde(default)]
    pub cooldown_secs: Option<u64>,
    #[serde(default)]
    pub quiet_hours: Option<String>,
    #[serde(default)]
    pub max_runs_per_day: Option<u32>,
    #[serde(default)]
    pub max_prompt_tokens: Option<u64>,
    #[serde(default)]
    pub approval_timeout_secs: Option<u64>,
}

fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct JobRunRecord {
    pub run_id: String,
    pub job_id: String,
    pub trigger_source: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trigger_payload: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_id: Option<String>,
    pub status: String,
    pub started_at: DateTime<Utc>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub finished_at: Option<DateTime<Utc>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub summary: Option<String>,
    pub tokens_used: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

#[derive(Clone)]
pub struct SchedulerStore {
    db_path: Arc<PathBuf>,
}

impl SchedulerStore {
    pub fn new(db_path: impl Into<PathBuf>) -> Self {
        Self {
            db_path: Arc::new(db_path.into()),
        }
    }

    pub fn db_path(&self) -> &Path {
        &self.db_path
    }

    async fn with_conn<T, F>(&self, f: F) -> Result<T>
    where
        T: Send + 'static,
        F: FnOnce(&mut Connection) -> Result<T> + Send + 'static,
    {
        let db_path = self.db_path.clone();
        tokio::task::spawn_blocking(move || {
            let mut conn = open_and_init(&db_path)?;
            f(&mut conn)
        })
        .await
        .map_err(|e| anyhow!("scheduler db worker failed: {}", e))?
    }

    pub async fn list_jobs(&self) -> Result<Vec<ScheduledJob>> {
        self.with_conn(|conn| list_jobs_sync(conn)).await
    }

    pub async fn get_job(&self, id: &str) -> Result<Option<ScheduledJob>> {
        let id = id.trim().to_string();
        self.with_conn(move |conn| get_job_sync(conn, &id)).await
    }

    pub async fn upsert_job(&self, input: UpsertJobInput) -> Result<ScheduledJob> {
        self.with_conn(move |conn| upsert_job_sync(conn, input))
            .await
    }

    pub async fn delete_job(&self, id: &str) -> Result<bool> {
        let id = id.trim().to_string();
        self.with_conn(move |conn| {
            let tx = conn.transaction()?;
            tx.execute("DELETE FROM job_runs WHERE job_id = ?1", params![id])?;
            let n = tx.execute("DELETE FROM scheduled_jobs WHERE id = ?1", params![id])?;
            tx.commit()?;
            Ok(n > 0)
        })
        .await
    }

    pub async fn toggle_job(&self, id: &str, enabled: bool) -> Result<ScheduledJob> {
        let id = id.trim().to_string();
        self.with_conn(move |conn| toggle_job_sync(conn, &id, enabled))
            .await
    }

    pub async fn next_cron_wake_time(&self) -> Result<Option<DateTime<Utc>>> {
        self.with_conn(|conn| {
            let ms: Option<i64> = conn
                .query_row(
                    "SELECT MIN(next_run_at) FROM scheduled_jobs WHERE enabled = 1 AND trigger_type = 'cron' AND next_run_at IS NOT NULL",
                    [],
                    |row| row.get(0),
                )
                .optional()?
                .flatten();
            Ok(ms.and_then(ms_to_utc))
        })
        .await
    }

    pub async fn claim_due_cron_jobs(
        &self,
        now_utc: DateTime<Utc>,
        default_tz_override: Option<i32>,
    ) -> Result<Vec<ScheduledJob>> {
        self.with_conn(move |conn| claim_due_cron_jobs_sync(conn, now_utc, default_tz_override))
            .await
    }

    /// A sentinel match is only a candidate. Serialize revalidation and charging
    /// across connections, then return the committed job to the sole launcher.
    pub async fn claim_event_job(
        &self,
        candidate: &ScheduledJob,
        now_utc: DateTime<Utc>,
    ) -> Result<Option<ScheduledJob>> {
        let id = candidate.id.clone();
        let trigger = candidate.trigger_type;
        let rule = candidate.event_rule_json.clone();
        self.with_conn(move |conn| {
            let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
            let Some(mut job) = get_job_sync(&tx, &id)? else {
                return Ok(None);
            };
            if !job.enabled
                || trigger == TriggerType::Cron
                || job.trigger_type != trigger
                || job.event_rule_json != rule
            {
                return Ok(None);
            }
            let tz = resolve_tz_offset_secs(job.timezone.as_deref());
            let Ok((date, runs)) = job.next_run_count(now_utc, tz) else {
                return Ok(None);
            };
            job.record_claim(&tx, now_utc, date, runs)?;
            tx.commit()?;
            Ok(Some(job))
        })
        .await
    }

    pub async fn update_job_last_status(&self, job_id: &str, status: &str) -> Result<()> {
        let job_id = job_id.to_string();
        let status = status.to_string();
        let now_ms = Utc::now().timestamp_millis();
        self.with_conn(move |conn| {
            conn.execute(
                "UPDATE scheduled_jobs SET last_status = ?2, updated_at = ?3 WHERE id = ?1",
                params![job_id, status, now_ms],
            )?;
            Ok(())
        })
        .await
    }

    pub async fn record_run_start(
        &self,
        job_id: &str,
        trigger_source: &str,
        trigger_payload: Option<&str>,
    ) -> Result<String> {
        let run_id = format!("run_{}", &Uuid::new_v4().to_string()[..12]);
        let run_id_ret = run_id.clone();
        let job_id = job_id.to_string();
        let trigger_source = trigger_source.to_string();
        let trigger_payload = trigger_payload.map(String::from);
        let started_ms = Utc::now().timestamp_millis();
        self.with_conn(move |conn| {
            conn.execute(
                "INSERT INTO job_runs (run_id, job_id, trigger_source, trigger_payload, status, started_at, tokens_used)
                 VALUES (?1, ?2, ?3, ?4, 'running', ?5, 0)",
                params![run_id, job_id, trigger_source, trigger_payload, started_ms],
            )?;
            Ok(run_id_ret)
        })
        .await
    }

    pub async fn record_run_finish(
        &self,
        run_id: &str,
        session_id: Option<&str>,
        status: &str,
        summary: Option<&str>,
        tokens_used: u64,
        error: Option<&str>,
    ) -> Result<()> {
        let run_id = run_id.to_string();
        let session_id = session_id.map(String::from);
        let status = status.to_string();
        let summary = summary.map(String::from);
        let error = error.map(String::from);
        let finished_ms = Utc::now().timestamp_millis();
        self.with_conn(move |conn| {
            conn.execute(
                "UPDATE job_runs
                 SET session_id = COALESCE(?2, session_id),
                     status = ?3,
                     finished_at = ?4,
                     summary = ?5,
                     tokens_used = ?6,
                     error = ?7
                 WHERE run_id = ?1",
                params![
                    run_id,
                    session_id,
                    status,
                    finished_ms,
                    summary,
                    tokens_used as i64,
                    error
                ],
            )?;
            Ok(())
        })
        .await
    }

    pub async fn list_runs(&self, job_id: Option<&str>, limit: usize) -> Result<Vec<JobRunRecord>> {
        let job_id = job_id.map(|s| s.trim().to_string()).filter(|s| !s.is_empty());
        let cap = limit.clamp(1, 200) as i64;
        self.with_conn(move |conn| {
            let mut out = Vec::new();
            if let Some(ref jid) = job_id {
                let mut stmt = conn.prepare(
                    "SELECT run_id, job_id, trigger_source, trigger_payload, session_id, status, started_at, finished_at, summary, tokens_used, error
                     FROM job_runs WHERE job_id = ?1 ORDER BY started_at DESC LIMIT ?2",
                )?;
                let rows = stmt.query_map(params![jid, cap], row_to_run)?;
                for r in rows {
                    out.push(r?);
                }
            } else {
                let mut stmt = conn.prepare(
                    "SELECT run_id, job_id, trigger_source, trigger_payload, session_id, status, started_at, finished_at, summary, tokens_used, error
                     FROM job_runs ORDER BY started_at DESC LIMIT ?1",
                )?;
                let rows = stmt.query_map(params![cap], row_to_run)?;
                for r in rows {
                    out.push(r?);
                }
            }
            Ok(out)
        })
        .await
    }
}

fn open_and_init(db_path: &Path) -> Result<Connection> {
    if let Some(parent) = db_path.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent)?;
        }
    }
    let conn = Connection::open(db_path)
        .with_context(|| format!("failed to open scheduler sqlite db {}", db_path.display()))?;
    conn.execute_batch(
        "PRAGMA journal_mode = WAL;
         PRAGMA synchronous = NORMAL;
         PRAGMA busy_timeout = 5000;
         CREATE TABLE IF NOT EXISTS scheduled_jobs (
             id TEXT PRIMARY KEY,
             name TEXT NOT NULL,
             enabled INTEGER NOT NULL DEFAULT 1,
             trigger_type TEXT NOT NULL,
             cron_expr TEXT,
             timezone TEXT,
             missed_policy TEXT NOT NULL DEFAULT 'skip',
             event_rule_json TEXT,
             prompt TEXT NOT NULL,
             profile TEXT NOT NULL DEFAULT 'assistant',
             display_target TEXT NOT NULL DEFAULT 'virtual',
             policy_mode TEXT NOT NULL DEFAULT 'safe_gui',
             cooldown_secs INTEGER NOT NULL DEFAULT 300,
             quiet_hours TEXT,
             max_runs_per_day INTEGER NOT NULL DEFAULT 10,
             max_prompt_tokens INTEGER NOT NULL DEFAULT 40000,
             approval_timeout_secs INTEGER NOT NULL DEFAULT 90,
             next_run_at INTEGER,
             last_run_at INTEGER,
             last_status TEXT,
             runs_today INTEGER NOT NULL DEFAULT 0,
             runs_today_date TEXT,
             created_at INTEGER NOT NULL,
             updated_at INTEGER NOT NULL
         );
         CREATE INDEX IF NOT EXISTS idx_jobs_due ON scheduled_jobs(enabled, trigger_type, next_run_at);
         CREATE TABLE IF NOT EXISTS job_runs (
             run_id TEXT PRIMARY KEY,
             job_id TEXT NOT NULL,
             trigger_source TEXT NOT NULL,
             trigger_payload TEXT,
             session_id TEXT,
             status TEXT NOT NULL,
             started_at INTEGER NOT NULL,
             finished_at INTEGER,
             summary TEXT,
             tokens_used INTEGER NOT NULL DEFAULT 0,
             error TEXT
         );
         CREATE INDEX IF NOT EXISTS idx_runs_job_time ON job_runs(job_id, started_at DESC);",
    )?;
    Ok(conn)
}

fn ms_to_utc(ms: i64) -> Option<DateTime<Utc>> {
    Utc.timestamp_millis_opt(ms).single()
}

fn row_to_job(row: &rusqlite::Row<'_>) -> rusqlite::Result<ScheduledJob> {
    let trig_raw: String = row.get(3)?;
    let trigger_type = TriggerType::parse(&trig_raw).unwrap_or(TriggerType::Cron);
    let missed_raw: Option<String> = row.get(6)?;
    let next_ms: Option<i64> = row.get(17)?;
    let last_ms: Option<i64> = row.get(18)?;
    let created_ms: i64 = row.get(22)?;
    let updated_ms: i64 = row.get(23)?;
    Ok(ScheduledJob {
        id: row.get(0)?,
        name: row.get(1)?,
        enabled: row.get::<_, i64>(2)? != 0,
        trigger_type,
        cron_expr: row.get(4)?,
        timezone: row.get(5)?,
        missed_policy: MissedPolicy::parse(missed_raw.as_deref()),
        event_rule_json: row.get(7)?,
        prompt: row.get(8)?,
        profile: row.get(9)?,
        display_target: row.get(10)?,
        policy_mode: row.get(11)?,
        cooldown_secs: row.get::<_, i64>(12)?.max(0) as u64,
        quiet_hours: row.get(13)?,
        max_runs_per_day: row.get::<_, i64>(14)?.max(1) as u32,
        max_prompt_tokens: row.get::<_, i64>(15)?.max(0) as u64,
        approval_timeout_secs: row.get::<_, i64>(16)?.max(15) as u64,
        next_run_at: next_ms.and_then(ms_to_utc),
        last_run_at: last_ms.and_then(ms_to_utc),
        last_status: row.get(19)?,
        runs_today: row.get::<_, i64>(20)?.max(0) as u32,
        runs_today_date: row.get(21)?,
        created_at: ms_to_utc(created_ms).unwrap_or_else(Utc::now),
        updated_at: ms_to_utc(updated_ms).unwrap_or_else(Utc::now),
    })
}

fn row_to_run(row: &rusqlite::Row<'_>) -> rusqlite::Result<JobRunRecord> {
    let started_ms: i64 = row.get(6)?;
    let finished_ms: Option<i64> = row.get(7)?;
    Ok(JobRunRecord {
        run_id: row.get(0)?,
        job_id: row.get(1)?,
        trigger_source: row.get(2)?,
        trigger_payload: row.get(3)?,
        session_id: row.get(4)?,
        status: row.get(5)?,
        started_at: ms_to_utc(started_ms).unwrap_or_else(Utc::now),
        finished_at: finished_ms.and_then(ms_to_utc),
        summary: row.get(8)?,
        tokens_used: row.get::<_, i64>(9)?.max(0) as u64,
        error: row.get(10)?,
    })
}

fn list_jobs_sync(conn: &Connection) -> Result<Vec<ScheduledJob>> {
    let mut stmt = conn.prepare(
        "SELECT id, name, enabled, trigger_type, cron_expr, timezone, missed_policy, event_rule_json,
                prompt, profile, display_target, policy_mode, cooldown_secs, quiet_hours,
                max_runs_per_day, max_prompt_tokens, approval_timeout_secs, next_run_at,
                last_run_at, last_status, runs_today, runs_today_date, created_at, updated_at
         FROM scheduled_jobs ORDER BY updated_at DESC",
    )?;
    let rows = stmt.query_map([], row_to_job)?;
    let mut out = Vec::new();
    for r in rows {
        out.push(r?);
    }
    Ok(out)
}

fn get_job_sync(conn: &Connection, id: &str) -> Result<Option<ScheduledJob>> {
    conn.query_row(
        "SELECT id, name, enabled, trigger_type, cron_expr, timezone, missed_policy, event_rule_json,
                prompt, profile, display_target, policy_mode, cooldown_secs, quiet_hours,
                max_runs_per_day, max_prompt_tokens, approval_timeout_secs, next_run_at,
                last_run_at, last_status, runs_today, runs_today_date, created_at, updated_at
         FROM scheduled_jobs WHERE id = ?1",
        params![id],
        row_to_job,
    )
    .optional()
    .map_err(Into::into)
}

fn normalize_display_target(raw: Option<&str>) -> &'static str {
    match raw.unwrap_or("virtual").trim().to_ascii_lowercase().as_str() {
        "none" | "headless" | "chat" | "assistant" => "none",
        "main" | "primary" => "main",
        _ => "virtual",
    }
}

fn normalize_policy_mode(raw: Option<&str>) -> &'static str {
    match raw.unwrap_or("safe_gui").trim().to_ascii_lowercase().as_str() {
        "observe_only" => "observe_only",
        "full_auto" => "full_auto",
        _ => "safe_gui",
    }
}

fn upsert_job_sync(conn: &mut Connection, input: UpsertJobInput) -> Result<ScheduledJob> {
    let name = input.name.trim();
    if name.is_empty() {
        return Err(anyhow!("scheduled job 'name' cannot be empty"));
    }
    let prompt = input.prompt.trim();
    if prompt.is_empty() {
        return Err(anyhow!("scheduled job 'prompt' cannot be empty"));
    }
    let trigger_type = TriggerType::parse(&input.trigger_type)?;
    let missed_policy = MissedPolicy::parse(input.missed_policy.as_deref());
    let tz_clean = input
        .timezone
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(String::from);
    let tz_offset = resolve_tz_offset_secs(tz_clean.as_deref());

    let mut cron_expr_clean = None;
    let mut next_run_at_ms: Option<i64> = None;
    let now_utc = Utc::now();

    if trigger_type == TriggerType::Cron {
        let raw_cron = input
            .cron_expr
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| anyhow!("cron trigger requires non-empty 'cron_expr'"))?;
        let sched = CronSchedule::parse(raw_cron)?;
        cron_expr_clean = Some(raw_cron.to_string());
        if input.enabled {
            next_run_at_ms = sched
                .next_after(now_utc, tz_offset)
                .map(|dt| dt.timestamp_millis());
        }
    }

    let event_rule_json = if trigger_type != TriggerType::Cron {
        let raw = input.event_rule_json.as_deref().unwrap_or("{}").trim();
        let rule_str = if raw.is_empty() { "{}" } else { raw };
        let parsed: EventRule = serde_json::from_str(rule_str)
            .with_context(|| format!("invalid event_rule_json: {}", rule_str))?;
        Some(serde_json::to_string(&parsed)?)
    } else {
        None
    };

    let cooldown_secs = match trigger_type {
        TriggerType::Cron => input.cooldown_secs.unwrap_or(60),
        _ => input.cooldown_secs.unwrap_or(300).max(10),
    };
    let max_runs_per_day = input.max_runs_per_day.unwrap_or(10).clamp(1, 200);
    let max_prompt_tokens = input.max_prompt_tokens.unwrap_or(40_000).clamp(1_000, 500_000);
    let approval_timeout_secs = input.approval_timeout_secs.unwrap_or(90).clamp(15, 600);
    let profile = input
        .profile
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("assistant")
        .to_string();
    let display_target = normalize_display_target(input.display_target.as_deref()).to_string();
    let policy_mode = normalize_policy_mode(input.policy_mode.as_deref()).to_string();
    let quiet_hours = input
        .quiet_hours
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(String::from);

    let now_ms = now_utc.timestamp_millis();
    let id = input
        .id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(String::from)
        .unwrap_or_else(|| format!("job_{}", &Uuid::new_v4().to_string()[..10]));

    let existing = get_job_sync(conn, &id)?;
    let created_ms = existing
        .as_ref()
        .map(|j| j.created_at.timestamp_millis())
        .unwrap_or(now_ms);
    let last_run_ms = existing
        .as_ref()
        .and_then(|j| j.last_run_at.map(|d| d.timestamp_millis()));
    let last_status = existing.as_ref().and_then(|j| j.last_status.clone());
    let runs_today = existing.as_ref().map(|j| j.runs_today).unwrap_or(0);
    let runs_today_date = existing.as_ref().and_then(|j| j.runs_today_date.clone());

    conn.execute(
        "INSERT INTO scheduled_jobs (
             id, name, enabled, trigger_type, cron_expr, timezone, missed_policy, event_rule_json,
             prompt, profile, display_target, policy_mode, cooldown_secs, quiet_hours,
             max_runs_per_day, max_prompt_tokens, approval_timeout_secs, next_run_at,
             last_run_at, last_status, runs_today, runs_today_date, created_at, updated_at
         ) VALUES (
             ?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8,
             ?9, ?10, ?11, ?12, ?13, ?14,
             ?15, ?16, ?17, ?18,
             ?19, ?20, ?21, ?22, ?23, ?24
         )
         ON CONFLICT(id) DO UPDATE SET
             name = excluded.name,
             enabled = excluded.enabled,
             trigger_type = excluded.trigger_type,
             cron_expr = excluded.cron_expr,
             timezone = excluded.timezone,
             missed_policy = excluded.missed_policy,
             event_rule_json = excluded.event_rule_json,
             prompt = excluded.prompt,
             profile = excluded.profile,
             display_target = excluded.display_target,
             policy_mode = excluded.policy_mode,
             cooldown_secs = excluded.cooldown_secs,
             quiet_hours = excluded.quiet_hours,
             max_runs_per_day = excluded.max_runs_per_day,
             max_prompt_tokens = excluded.max_prompt_tokens,
             approval_timeout_secs = excluded.approval_timeout_secs,
             next_run_at = excluded.next_run_at,
             updated_at = excluded.updated_at",
        params![
            id,
            name,
            if input.enabled { 1i64 } else { 0i64 },
            trigger_type.as_str(),
            cron_expr_clean,
            tz_clean,
            missed_policy.as_str(),
            event_rule_json,
            prompt,
            profile,
            display_target,
            policy_mode,
            cooldown_secs.min(i64::MAX as u64) as i64,
            quiet_hours,
            max_runs_per_day as i64,
            max_prompt_tokens as i64,
            approval_timeout_secs as i64,
            next_run_at_ms,
            last_run_ms,
            last_status,
            runs_today as i64,
            runs_today_date,
            created_ms,
            now_ms
        ],
    )?;

    get_job_sync(conn, &id)?.ok_or_else(|| anyhow!("failed to reload saved job '{}'", id))
}

fn toggle_job_sync(conn: &mut Connection, id: &str, enabled: bool) -> Result<ScheduledJob> {
    let job = get_job_sync(conn, id)?.ok_or_else(|| anyhow!("job '{}' not found", id))?;
    let now_utc = Utc::now();
    let now_ms = now_utc.timestamp_millis();
    let next_run_ms = if enabled && job.trigger_type == TriggerType::Cron {
        job.cron_expr
            .as_deref()
            .and_then(|e| CronSchedule::parse(e).ok())
            .and_then(|s| s.next_after(now_utc, resolve_tz_offset_secs(job.timezone.as_deref())))
            .map(|dt| dt.timestamp_millis())
    } else {
        None
    };

    conn.execute(
        "UPDATE scheduled_jobs SET enabled = ?2, next_run_at = ?3, updated_at = ?4 WHERE id = ?1",
        params![id, if enabled { 1i64 } else { 0i64 }, next_run_ms, now_ms],
    )?;
    get_job_sync(conn, id)?.ok_or_else(|| anyhow!("job '{}' disappeared", id))
}

fn claim_due_cron_jobs_sync(
    conn: &mut Connection,
    now_utc: DateTime<Utc>,
    default_tz_override: Option<i32>,
) -> Result<Vec<ScheduledJob>> {
    let now_ms = now_utc.timestamp_millis();
    let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    let due_candidates: Vec<ScheduledJob> = {
        let mut stmt = tx.prepare(
            "SELECT id, name, enabled, trigger_type, cron_expr, timezone, missed_policy, event_rule_json,
                    prompt, profile, display_target, policy_mode, cooldown_secs, quiet_hours,
                    max_runs_per_day, max_prompt_tokens, approval_timeout_secs, next_run_at,
                    last_run_at, last_status, runs_today, runs_today_date, created_at, updated_at
             FROM scheduled_jobs
             WHERE enabled = 1 AND trigger_type = 'cron' AND next_run_at IS NOT NULL AND next_run_at <= ?1",
        )?;
        let rows = stmt.query_map(params![now_ms], row_to_job)?;
        let mut v = Vec::new();
        for r in rows {
            v.push(r?);
        }
        v
    };

    let mut claimed = Vec::new();
    for mut job in due_candidates {
        let Some(scheduled_next) = job.next_run_at else {
            continue;
        };
        let Some(ref expr) = job.cron_expr else {
            continue;
        };
        let Ok(sched) = CronSchedule::parse(expr) else {
            continue;
        };
        let tz_offset = default_tz_override.or_else(|| resolve_tz_offset_secs(job.timezone.as_deref()));
        let (should_fire, new_next) =
            evaluate_due_schedule(scheduled_next, now_utc, job.missed_policy, &sched, tz_offset);
        let skip_status = match should_fire.then(|| job.next_run_count(now_utc, tz_offset)) {
            Some(Ok((date, runs))) => {
                job.next_run_at = new_next;
                job.record_claim(&tx, now_utc, date, runs)?;
                claimed.push(job);
                continue;
            }
            None => "missed_skipped",
            Some(Err(RunBlock::QuietHours)) => "skipped_quiet_hours",
            Some(Err(RunBlock::DailyCap)) => "skipped_daily_cap",
            Some(Err(RunBlock::Cooldown)) => "skipped_cooldown",
        };
        let new_next_ms = new_next.map(|dt| dt.timestamp_millis());
        tx.execute(
            "UPDATE scheduled_jobs
             SET next_run_at = ?2, last_status = ?3, updated_at = ?4
             WHERE id = ?1",
            params![job.id, new_next_ms, skip_status, now_ms],
        )?;
    }

    tx.commit()?;
    Ok(claimed)
}

#[cfg(test)]
mod cron_m4;

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn sqlite_store_crud_due_claim_and_run_history() {
        let dir = std::env::temp_dir().join(format!("mh_sched_test_{}", Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let store = SchedulerStore::new(dir.join("scheduler.db"));

        let saved = store
            .upsert_job(UpsertJobInput {
                id: Some("morning_digest".into()),
                name: "Morning Brief".into(),
                enabled: true,
                trigger_type: "cron".into(),
                cron_expr: Some("0 8 * * *".into()),
                timezone: Some("UTC".into()),
                missed_policy: Some("catch_up_once".into()),
                event_rule_json: None,
                prompt: "Check today's calendar and summarize".into(),
                profile: None,
                display_target: Some("none".into()),
                policy_mode: None,
                cooldown_secs: None,
                quiet_hours: None,
                max_runs_per_day: Some(3),
                max_prompt_tokens: Some(25_000),
                approval_timeout_secs: Some(60),
            })
            .await
            .unwrap();
        assert_eq!(saved.id, "morning_digest");
        assert!(saved.next_run_at.is_some());

        // Advance clock past next_run_at by 1 hour -> catch_up_once claims it once
        let past_due = saved.next_run_at.unwrap() + chrono::Duration::hours(1);
        let claimed = store.claim_due_cron_jobs(past_due, Some(0)).await.unwrap();
        assert_eq!(claimed.len(), 1);
        assert_eq!(claimed[0].runs_today, 1);

        // Second immediate claim at same timestamp returns empty
        let claimed2 = store.claim_due_cron_jobs(past_due, Some(0)).await.unwrap();
        assert!(claimed2.is_empty());

        let run_id = store
            .record_run_start("morning_digest", "cron", Some("scheduled"))
            .await
            .unwrap();
        store
            .record_run_finish(&run_id, Some("sess_1"), "completed", Some("All set"), 1200, None)
            .await
            .unwrap();
        let runs = store.list_runs(Some("morning_digest"), 10).await.unwrap();
        assert_eq!(runs.len(), 1);
        assert_eq!(runs[0].status, "completed");
        assert_eq!(runs[0].tokens_used, 1200);

        let toggled = store.toggle_job("morning_digest", false).await.unwrap();
        assert!(!toggled.enabled);
        assert!(store.delete_job("morning_digest").await.unwrap());
        assert!(store.list_jobs().await.unwrap().is_empty());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn m6_upsert_clamps_guardrails_and_validates_inputs() {
        let dir = std::env::temp_dir().join(format!("mh_sched_clamp_{}", Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let store = SchedulerStore::new(dir.join("scheduler.db"));

        // Empty name, empty prompt, missing cron_expr, and malformed event rule all error
        assert!(store
            .upsert_job(UpsertJobInput {
                id: None,
                name: "   ".into(),
                enabled: true,
                trigger_type: "cron".into(),
                cron_expr: Some("0 8 * * *".into()),
                timezone: None,
                missed_policy: None,
                event_rule_json: None,
                prompt: "hello".into(),
                profile: None,
                display_target: None,
                policy_mode: None,
                cooldown_secs: None,
                quiet_hours: None,
                max_runs_per_day: None,
                max_prompt_tokens: None,
                approval_timeout_secs: None,
            })
            .await
            .is_err());

        assert!(store
            .upsert_job(UpsertJobInput {
                id: None,
                name: "Missing cron".into(),
                enabled: true,
                trigger_type: "cron".into(),
                cron_expr: None,
                timezone: None,
                missed_policy: None,
                event_rule_json: None,
                prompt: "Check".into(),
                profile: None,
                display_target: None,
                policy_mode: None,
                cooldown_secs: None,
                quiet_hours: None,
                max_runs_per_day: None,
                max_prompt_tokens: None,
                approval_timeout_secs: None,
            })
            .await
            .is_err());

        assert!(store
            .upsert_job(UpsertJobInput {
                id: None,
                name: "Bad rule json".into(),
                enabled: true,
                trigger_type: "notification".into(),
                cron_expr: None,
                timezone: None,
                missed_policy: None,
                event_rule_json: Some("{not-valid-json".into()),
                prompt: "Check".into(),
                profile: None,
                display_target: None,
                policy_mode: None,
                cooldown_secs: None,
                quiet_hours: None,
                max_runs_per_day: None,
                max_prompt_tokens: None,
                approval_timeout_secs: None,
            })
            .await
            .is_err());

        // Extreme numeric limits get clamped, and disabled cron has no next_wake_time
        let clamped = store
            .upsert_job(UpsertJobInput {
                id: Some("clamped_job".into()),
                name: "Clamped Job".into(),
                enabled: false,
                trigger_type: "cron".into(),
                cron_expr: Some("*/5 * * * *".into()),
                timezone: Some("UTC".into()),
                missed_policy: Some("skip".into()),
                event_rule_json: None,
                prompt: "Periodic check".into(),
                profile: None,
                display_target: None,
                policy_mode: None,
                cooldown_secs: None,
                quiet_hours: None,
                max_runs_per_day: Some(9999),
                max_prompt_tokens: Some(10),
                approval_timeout_secs: Some(9999),
            })
            .await
            .unwrap();
        assert_eq!(clamped.max_runs_per_day, 200);
        assert_eq!(clamped.max_prompt_tokens, 1_000);
        assert_eq!(clamped.approval_timeout_secs, 600);
        assert!(clamped.next_run_at.is_none());
        assert!(store.next_cron_wake_time().await.unwrap().is_none());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn m6_claim_records_skipped_quiet_hours_and_skipped_daily_cap_statuses() {
        let dir = std::env::temp_dir().join(format!("mh_sched_status_{}", Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let store = SchedulerStore::new(dir.join("scheduler.db"));

        // 1. Due job inside quiet_hours records skipped_quiet_hours
        store
            .upsert_job(UpsertJobInput {
                id: Some("quiet_cron".into()),
                name: "Quiet Cron".into(),
                enabled: true,
                trigger_type: "cron".into(),
                cron_expr: Some("0 12 * * *".into()),
                timezone: Some("UTC".into()),
                missed_policy: Some("catch_up_once".into()),
                event_rule_json: None,
                prompt: "Run noon".into(),
                profile: None,
                display_target: Some("none".into()),
                policy_mode: None,
                cooldown_secs: None,
                quiet_hours: Some("11:00-14:00".into()),
                max_runs_per_day: Some(5),
                max_prompt_tokens: Some(20_000),
                approval_timeout_secs: Some(60),
            })
            .await
            .unwrap();

        let noon = Utc.with_ymd_and_hms(2099, 6, 15, 12, 0, 5).unwrap();
        let next_past = Utc.with_ymd_and_hms(2099, 6, 15, 12, 0, 0).unwrap().timestamp_millis();
        store
            .with_conn(move |conn| {
                conn.execute(
                    "UPDATE scheduled_jobs SET next_run_at = ?1 WHERE id = 'quiet_cron'",
                    params![next_past],
                )?;
                Ok(())
            })
            .await
            .unwrap();

        let claimed_quiet = store.claim_due_cron_jobs(noon, Some(0)).await.unwrap();
        assert!(claimed_quiet.is_empty());
        let after_quiet = store.get_job("quiet_cron").await.unwrap().unwrap();
        assert_eq!(after_quiet.last_status.as_deref(), Some("skipped_quiet_hours"));

        // 2. Due job hitting runs_today >= max_runs_per_day records skipped_daily_cap
        store
            .upsert_job(UpsertJobInput {
                id: Some("cap_cron".into()),
                name: "Cap Cron".into(),
                enabled: true,
                trigger_type: "cron".into(),
                cron_expr: Some("0 15 * * *".into()),
                timezone: Some("UTC".into()),
                missed_policy: Some("catch_up_once".into()),
                event_rule_json: None,
                prompt: "Run 3pm".into(),
                profile: None,
                display_target: Some("none".into()),
                policy_mode: None,
                cooldown_secs: None,
                quiet_hours: None,
                max_runs_per_day: Some(2),
                max_prompt_tokens: Some(20_000),
                approval_timeout_secs: Some(60),
            })
            .await
            .unwrap();

        let three_pm = Utc.with_ymd_and_hms(2099, 6, 15, 15, 0, 5).unwrap();
        let three_pm_ms = Utc.with_ymd_and_hms(2099, 6, 15, 15, 0, 0).unwrap().timestamp_millis();
        store
            .with_conn(move |conn| {
                conn.execute(
                    "UPDATE scheduled_jobs SET next_run_at = ?1, runs_today = 2, runs_today_date = '2099-06-15' WHERE id = 'cap_cron'",
                    params![three_pm_ms],
                )?;
                Ok(())
            })
            .await
            .unwrap();

        let claimed_cap = store.claim_due_cron_jobs(three_pm, Some(0)).await.unwrap();
        assert!(claimed_cap.is_empty());
        let after_cap = store.get_job("cap_cron").await.unwrap().unwrap();
        assert_eq!(after_cap.last_status.as_deref(), Some("skipped_daily_cap"));

        let _ = std::fs::remove_dir_all(&dir);
    }
}
