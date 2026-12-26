mod dispatch;
mod local_fallback;
mod loop_core;
mod macro_exec;
mod observe;
mod prompt;
mod router;
mod steering;
#[cfg(test)]
mod tests;

pub use local_fallback::{
    is_cloud_unavailable_error, CloudHealthTracker, LocalFallbackConfig, LocalHealthCache,
    LocalHealthStatus,
};
pub use router::ModelRole;
pub use steering::SteerMessage;

use crate::events::{HarnessEvent, SessionStatus, TimestampedEvent};
use crate::jobs::JobManager;
use crate::mcp_client::McpClientStore;
use crate::memory::MemoryStore;
use crate::profile::HarnessProfile;
use crate::skills::SkillStore;
use crate::ssh_hosts::SshHostStore;
use crate::subagent::ModelFactory;
use crate::trajectory::TrajectoryStore;
use crate::web_tools::WebSearchConfig;
use anyhow::Result;
use mh_android::{DeviceBackend, DisplayTarget, GuiAction};
use mh_model::ModelProvider;
use mh_policy::{PolicyEngine, RiskLevel};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::sync::Arc;
use tokio::sync::{broadcast, oneshot, Mutex, MutexGuard};
use tokio_util::sync::CancellationToken;
use tracing::warn;

fn default_true() -> bool {
    true
}

fn default_max_context_chars() -> usize {
    110_000
}

fn default_max_sessions() -> usize {
    60
}

fn default_max_inline_tool_chars() -> usize {
    12_000
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum ObserveMode {
    #[default]
    Auto,
    Always,
    Lazy,
}

impl ObserveMode {
    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "auto" | "default" => Some(Self::Auto),
            "always" | "eager" => Some(Self::Always),
            "lazy" | "on_demand" | "ondemand" => Some(Self::Lazy),
            _ => None,
        }
    }

    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::Always => "always",
            Self::Lazy => "lazy",
        }
    }
}

/// Shared hardware resource lane locks allowing concurrent Main Display GUI, VirtualDisplay GUI,
/// USB-C KVM, and pure chat/web/memory/MCP sessions while serializing Android's single system
/// clipboard across concurrent screens.
#[derive(Clone, Default)]
pub struct DeviceResourceLocks {
    pub main_display_lock: Arc<Mutex<()>>,
    pub virtual_display_lock: Arc<Mutex<()>>,
    pub clipboard_lock: Arc<Mutex<()>>,
    pub kvm_lock: Arc<Mutex<()>>,
}

impl DeviceResourceLocks {
    pub fn display_lock(&self, target: DisplayTarget) -> &Arc<Mutex<()>> {
        if target.is_virtual() {
            &self.virtual_display_lock
        } else {
            &self.main_display_lock
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AgentConfig {
    /// Scenario profile controlling exposed tools & prompt sections.
    #[serde(default)]
    pub profile: HarnessProfile,
    /// Initial screen observation mode (`auto` | `always` | `lazy`).
    #[serde(default)]
    pub observe_mode: ObserveMode,
    /// Maximum steps per run/turn (0 = unlimited).
    pub max_steps: u32,
    pub settle_delay_ms: u64,
    pub stuck_threshold: u32,
    pub include_shell_tool: bool,
    pub capture_screenshots: bool,
    #[serde(default)]
    pub enable_vision: bool,
    #[serde(default = "default_true")]
    pub enable_streaming: bool,
    #[serde(default = "default_max_context_chars")]
    pub max_context_chars: usize,
    /// Optional token budget per task (0 = unlimited).
    #[serde(default)]
    pub max_prompt_tokens: u64,
    /// Automatic trajectory retention limit (0 = unlimited).
    #[serde(default = "default_max_sessions")]
    pub max_sessions: usize,
    /// Enable Skill discovery, loading, and self-cultivation tools.
    #[serde(default = "default_true")]
    pub enable_skills: bool,
    /// Enable on-device Method A native Android app development tools (`dev_*`).
    #[serde(default = "default_true")]
    pub enable_dev_tools: bool,
    /// Enable persistent device & app notebook memory (`memory_*`).
    #[serde(default = "default_true")]
    pub enable_memory: bool,
    /// Character threshold above which non-GUI system tool outputs spill to session disk (0 disables spilling).
    #[serde(default = "default_max_inline_tool_chars")]
    pub max_inline_tool_chars: usize,
    /// Recursion depth for delegated subagents (0 = root runner).
    #[serde(default)]
    pub subagent_depth: u8,
    /// Optional default child model name used when `delegate_subagent` omits `model`.
    #[serde(default)]
    pub subagent_model: String,
    /// Native `web_search` provider configuration (defaults to no-key DuckDuckGo HTML fallback).
    #[serde(default)]
    pub web_search: WebSearchConfig,
    /// Optional fallback multimodal vision model ID/spec (e.g. `openai:gpt-5.4` or `gemini-2.5-pro`)
    /// used automatically when images are present and the primary model is text-only or errors on vision.
    #[serde(default)]
    pub vision_model: String,
    /// Optional slow/high-reasoning planning brain model ID/spec (e.g. `deepseek:deepseek-v4-pro`).
    #[serde(default)]
    pub planner_model: String,
    /// Optional fast/low-latency GUI execution brain model ID/spec (e.g. `deepseek:deepseek-flash`).
    #[serde(default)]
    pub executor_model: String,
    /// Draw Set-of-Mark (SoM) numbered bounding boxes on screenshots during visual inspection/fallback.
    #[serde(default = "default_true")]
    pub enable_som_overlay: bool,
    /// Optional timeout (seconds) for interactive HITL approvals (`0` = wait indefinitely; background scheduler jobs set e.g. `90`).
    #[serde(default)]
    pub approval_timeout_secs: u64,
    /// Local OpenAI-compatible fallback model role and fail-closed offline/privacy guards.
    #[serde(default)]
    pub local_fallback: LocalFallbackConfig,
}

impl Default for AgentConfig {
    fn default() -> Self {
        Self {
            profile: HarnessProfile::Full,
            observe_mode: ObserveMode::Auto,
            max_steps: 40,
            settle_delay_ms: 650,
            stuck_threshold: 2,
            include_shell_tool: true,
            capture_screenshots: true,
            enable_vision: false,
            enable_streaming: true,
            max_context_chars: default_max_context_chars(),
            max_prompt_tokens: 0,
            max_sessions: default_max_sessions(),
            enable_skills: true,
            enable_dev_tools: true,
            enable_memory: true,
            max_inline_tool_chars: default_max_inline_tool_chars(),
            subagent_depth: 0,
            subagent_model: String::new(),
            web_search: WebSearchConfig::default(),
            vision_model: String::new(),
            planner_model: String::new(),
            executor_model: String::new(),
            enable_som_overlay: true,
            approval_timeout_secs: 0,
            local_fallback: LocalFallbackConfig::default(),
        }
    }
}

/// User-supplied multimodal attachment passed on task launch (image or text/code/log file).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct TaskAttachment {
    pub name: String,
    #[serde(default)]
    pub mime_type: String,
    #[serde(default)]
    pub data_base64: Option<String>,
    #[serde(default)]
    pub text_content: Option<String>,
}

/// Heuristic check for whether the active primary model natively supports multimodal image inputs.
pub fn model_likely_supports_vision(model_name: &str) -> bool {
    let m = model_name.trim().to_ascii_lowercase();
    if m.is_empty() {
        return false;
    }
    if m.contains("vl") || m.contains("vision") || m.contains("omni") || m.contains("multimodal") {
        return true;
    }
    if m.starts_with("deepseek") {
        return false;
    }
    m.starts_with("gpt-4o")
        || m.starts_with("gpt-4.1")
        || m.starts_with("gpt-5")
        || m.starts_with("gpt-6")
        || m.starts_with("o3")
        || m.starts_with("o4")
        || m.contains("codex")
        || m.starts_with("claude-")
        || m.starts_with("gemini-")
        || m.starts_with("pixtral")
        || m.starts_with("llava")
        || m.starts_with("glm-4v")
}

/// Optional per-run overrides (session continuation, preloaded skills, practice mode, virtual display, or scenario profile).
#[derive(Debug, Clone, Default)]
pub struct RunOptions {
    pub continue_session_id: Option<String>,
    pub session_id_override: Option<String>,
    pub skill_ids: Vec<String>,
    pub practice_skill_id: Option<String>,
    pub virtual_display: bool,
    pub profile: Option<HarnessProfile>,
    pub observe_mode: Option<ObserveMode>,
    pub attachments: Vec<TaskAttachment>,
    pub max_prompt_tokens: Option<u64>,
    pub approval_timeout_secs: Option<u64>,
    /// Monotonic per-run tightening switch: blocks all cloud calls when true.
    pub offline_only: bool,
    /// Monotonic per-run tightening switch: forces loopback-local models only when true.
    pub privacy_force_local: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ApprovalOutcome {
    pub approved: bool,
    pub note: Option<String>,
    #[serde(default)]
    pub allow_session_scope: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PendingApproval {
    pub request_id: String,
    pub session_id: String,
    pub step: u32,
    pub kind: String,
    pub action: GuiAction,
    pub reason: String,
    pub risk: Option<RiskLevel>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub options: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scope_key: Option<String>,
}

struct PendingEntry {
    info: PendingApproval,
    tx: oneshot::Sender<ApprovalOutcome>,
}

/// Coordinates Human-in-the-Loop (HITL) confirmations between the Agent Loop and CLI / Web / Android UI.
#[derive(Default)]
pub struct ApprovalBroker {
    pending: Mutex<HashMap<String, PendingEntry>>,
}

impl ApprovalBroker {
    pub fn new() -> Self {
        Self::default()
    }

    pub async fn list_pending(&self) -> Vec<PendingApproval> {
        self.pending
            .lock()
            .await
            .values()
            .map(|e| e.info.clone())
            .collect()
    }

    pub async fn request(
        &self,
        info: PendingApproval,
        cancel: &CancellationToken,
    ) -> Option<ApprovalOutcome> {
        self.request_with_timeout(info, cancel, None).await
    }

    pub async fn request_with_timeout(
        &self,
        info: PendingApproval,
        cancel: &CancellationToken,
        timeout: Option<std::time::Duration>,
    ) -> Option<ApprovalOutcome> {
        let req_id = info.request_id.clone();
        let (tx, rx) = oneshot::channel();
        self.pending
            .lock()
            .await
            .insert(req_id.clone(), PendingEntry { info, tx });

        let res = match timeout {
            Some(dur) if !dur.is_zero() => tokio::select! {
                _ = cancel.cancelled() => None,
                outcome = rx => outcome.ok(),
                _ = tokio::time::sleep(dur) => Some(ApprovalOutcome {
                    approved: false,
                    note: Some(format!(
                        "Approval timed out after {}s in background autonomy mode (auto-denied to release display lock)",
                        dur.as_secs()
                    )),
                    allow_session_scope: false,
                }),
            },
            _ => tokio::select! {
                _ = cancel.cancelled() => None,
                outcome = rx => outcome.ok(),
            },
        };

        self.pending.lock().await.remove(&req_id);
        res
    }

    pub async fn resolve(&self, request_id: &str, outcome: ApprovalOutcome) -> bool {
        if let Some(entry) = self.pending.lock().await.remove(request_id) {
            let _ = entry.tx.send(outcome);
            true
        } else {
            false
        }
    }
}

pub struct AgentRunResult {
    pub session_id: String,
    pub status: SessionStatus,
    pub summary: String,
    pub total_steps: u32,
    pub total_prompt_tokens: u64,
    pub total_cache_hit_tokens: u64,
    pub total_completion_tokens: u64,
}

pub struct AgentRunner {
    cfg: AgentConfig,
    device: Arc<dyn DeviceBackend>,
    model: Arc<dyn ModelProvider>,
    policy: Arc<PolicyEngine>,
    store: TrajectoryStore,
    skills: Option<SkillStore>,
    memory: Option<MemoryStore>,
    jobs: Arc<JobManager>,
    mcp_clients: Option<McpClientStore>,
    ssh_hosts: Option<SshHostStore>,
    scheduler: Option<mh_scheduler::SchedulerStore>,
    scheduler_notify: Option<Arc<tokio::sync::Notify>>,
    model_factory: Option<ModelFactory>,
    local_health: LocalHealthCache,
    cloud_health: CloudHealthTracker,
    #[cfg(test)]
    local_fallback_provider: Option<Arc<dyn ModelProvider>>,
    resource_locks: DeviceResourceLocks,
    approvals: Arc<ApprovalBroker>,
    events_tx: broadcast::Sender<TimestampedEvent>,
}

impl AgentRunner {
    pub fn new(
        cfg: AgentConfig,
        device: Arc<dyn DeviceBackend>,
        model: Arc<dyn ModelProvider>,
        policy: Arc<PolicyEngine>,
        store: TrajectoryStore,
        approvals: Arc<ApprovalBroker>,
        events_tx: broadcast::Sender<TimestampedEvent>,
    ) -> Self {
        Self {
            cfg,
            device,
            model,
            policy,
            store,
            skills: None,
            memory: None,
            jobs: Arc::new(JobManager::new()),
            mcp_clients: None,
            ssh_hosts: None,
            scheduler: None,
            scheduler_notify: None,
            model_factory: None,
            local_health: LocalHealthCache::new(),
            cloud_health: CloudHealthTracker::new(),
            #[cfg(test)]
            local_fallback_provider: None,
            resource_locks: DeviceResourceLocks::default(),
            approvals,
            events_tx,
        }
    }

    pub fn with_skills(mut self, skills: SkillStore) -> Self {
        self.skills = Some(skills);
        self
    }

    pub fn with_memory(mut self, memory: MemoryStore) -> Self {
        self.memory = Some(memory);
        self
    }

    pub fn with_jobs(mut self, jobs: Arc<JobManager>) -> Self {
        self.jobs = jobs;
        self
    }

    pub fn with_mcp_clients(mut self, mcp_clients: McpClientStore) -> Self {
        self.mcp_clients = Some(mcp_clients);
        self
    }

    pub fn with_ssh_hosts(mut self, ssh_hosts: SshHostStore) -> Self {
        self.ssh_hosts = Some(ssh_hosts);
        self
    }

    pub fn with_scheduler(
        mut self,
        scheduler: mh_scheduler::SchedulerStore,
        notify: Arc<tokio::sync::Notify>,
    ) -> Self {
        self.scheduler = Some(scheduler);
        self.scheduler_notify = Some(notify);
        self
    }

    pub fn with_model_factory(mut self, model_factory: ModelFactory) -> Self {
        self.model_factory = Some(model_factory);
        self
    }

    pub fn with_local_health_cache(mut self, cache: LocalHealthCache) -> Self {
        self.local_health = cache;
        self
    }

    pub fn with_cloud_health_tracker(mut self, tracker: CloudHealthTracker) -> Self {
        self.cloud_health = tracker;
        self
    }

    #[cfg(test)]
    pub(super) fn with_local_fallback_provider(mut self, prov: Arc<dyn ModelProvider>) -> Self {
        self.local_fallback_provider = Some(prov);
        self
    }

    pub(super) async fn resolve_verified_local_fallback(
        &self,
        force_refresh: bool,
    ) -> std::result::Result<(Arc<dyn ModelProvider>, LocalHealthStatus), String> {
        let local_cfg = &self.cfg.local_fallback;
        if !local_cfg.enabled {
            return Err("local_fallback is disabled".to_string());
        }
        #[cfg(test)]
        if let Some(ref injected) = self.local_fallback_provider {
            if !injected.is_local_endpoint() {
                return Err(
                    "injected local_fallback provider rejected: endpoint is not strictly loopback"
                        .to_string(),
                );
            }
            return Ok((
                injected.clone(),
                LocalHealthStatus {
                    endpoint_url: local_cfg.endpoint_url.trim().to_string(),
                    healthy: true,
                    latency_ms: 0,
                    cached: false,
                    checked_at_ms: chrono::Utc::now().timestamp_millis(),
                    models: vec![injected.model_name().to_string()],
                    error: None,
                },
            ));
        }
        if !local_cfg.is_configured() {
            return Err("local_fallback endpoint_url or model is empty".to_string());
        }
        let status = self.local_health.probe(local_cfg, force_refresh).await;
        if !status.healthy {
            return Err(status
                .error
                .unwrap_or_else(|| "local fallback endpoint unhealthy".to_string()));
        }
        let prov = local_cfg
            .build_provider()
            .map_err(|e| e.to_string())?;
        if !prov.is_local_endpoint() {
            return Err("local_fallback provider rejected: endpoint is not strictly loopback".to_string());
        }
        Ok((prov, status))
    }

    pub fn with_resource_locks(mut self, locks: DeviceResourceLocks) -> Self {
        self.resource_locks = locks;
        self
    }

    pub(super) fn sanitize_text_for_llm(&self, raw: String) -> String {
        if self.policy.redact_pii_enabled() {
            mh_policy::redact_pii_text(&raw)
        } else {
            raw
        }
    }

    async fn emit(&self, session_id: &str, event: HarnessEvent) {
        self.publish(TrajectoryStore::make_event(session_id, event)).await;
    }

    async fn publish(&self, wrapped: TimestampedEvent) {
        if wrapped.event.should_persist() {
            if let Err(err) = self.store.append_filtered_event(&wrapped).await {
                warn!(error = %err, "failed to persist trajectory event");
            }
        }
        let _ = self.events_tx.send(wrapped);
    }

    /// Run a fresh single-turn session.
    pub async fn run(&self, task: &str, cancel: CancellationToken) -> Result<AgentRunResult> {
        self.run_with_options(task, RunOptions::default(), cancel)
            .await
    }

    /// Run a new session OR continue an existing multi-turn conversation session!
    pub async fn run_with_session(
        &self,
        task: &str,
        continue_session_id: Option<&str>,
        cancel: CancellationToken,
    ) -> Result<AgentRunResult> {
        self.run_with_options(
            task,
            RunOptions {
                continue_session_id: continue_session_id.map(String::from),
                ..Default::default()
            },
            cancel,
        )
        .await
    }

    /// Full entry point supporting multi-turn continuation, explicit skill preloading, practice cultivation, and virtual display.
    pub async fn run_with_options(
        &self,
        task: &str,
        opts: RunOptions,
        cancel: CancellationToken,
    ) -> Result<AgentRunResult> {
        self.run_with_options_and_steer(task, opts, None, cancel)
            .await
    }

    async fn acquire_virtual_display(
        &self,
        cancel: &CancellationToken,
    ) -> Result<(MutexGuard<'_, ()>, DisplayTarget), (SessionStatus, &'static str)> {
        tokio::select! {
            biased;
            _ = cancel.cancelled() => Err((SessionStatus::Cancelled, "虚拟屏启动已取消")),
            result = async {
                let guard = self.resource_locks.virtual_display_lock.lock().await;
                match self.device.ensure_virtual_display(None, None, None).await {
                    Ok(info) if info.active && info.display_id > 0 => {
                        Ok((guard, DisplayTarget::Virtual(info.display_id)))
                    }
                    Ok(_) => Err((SessionStatus::Failed, "虚拟屏未激活或屏幕 ID 无效，任务已停止")),
                    Err(_) => Err((SessionStatus::Failed, "虚拟屏创建失败，任务已停止")),
                }
            } => result,
        }
    }
}
