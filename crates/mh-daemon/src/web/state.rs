use super::pairing::PairingManager;
use crate::config::AppConfig;
use chrono::{DateTime, Utc};
use mh_android::{DeviceBackend, KillSwitchHub};
use mh_core::{
    events::TimestampedEvent, ApprovalBroker, DeviceResourceLocks, JobManager, McpClientStore,
    McpHttpTransport, MemoryStore, ModelFactory, PricingStore, SkillStore, SshHostStore,
    SshTransport, SteerMessage, TrajectoryStore,
};
use mh_model::build_provider;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use tokio::sync::{broadcast, mpsc, oneshot, RwLock};
use tokio_util::sync::CancellationToken;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum GuiLane {
    None,
    MainDisplay,
    VirtualDisplay,
}

impl GuiLane {
    pub(super) fn as_str(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::MainDisplay => "main_display",
            Self::VirtualDisplay => "virtual_display",
        }
    }
}

pub(super) struct ActiveTask {
    pub(super) session_id: String,
    pub(super) task: String,
    pub(super) cancel: CancellationToken,
    pub(super) steer_tx: mpsc::UnboundedSender<SteerMessage>,
    pub(super) started_at: DateTime<Utc>,
    pub(super) virtual_display: bool,
    pub(super) exclusive_gui: bool,
    pub(super) gui_lane: GuiLane,
}

#[derive(Debug)]
pub(crate) enum SteerError {
    NotRunning,
    Closed,
}

pub(crate) struct QueuedSteer {
    pub id: String,
    result: oneshot::Receiver<bool>,
}

impl QueuedSteer {
    pub async fn report(self, state: &WebState, session_id: &str) -> bool {
        if let Ok(applied) = self.result.await {
            return applied;
        }
        let event = TrajectoryStore::make_event(
            session_id,
            mh_core::HarnessEvent::SteerUndelivered { steer_id: self.id },
        );
        let _ = state.events_tx.send(event);
        false
    }
}

pub struct WebState {
    pub cfg: RwLock<AppConfig>,
    pub config_path: PathBuf,
    pub auth_token: String,
    pub device: Arc<dyn DeviceBackend>,
    pub store: TrajectoryStore,
    pub skills: SkillStore,
    pub memory: MemoryStore,
    pub jobs: Arc<JobManager>,
    pub mcp_clients: McpClientStore,
    pub ssh_hosts: SshHostStore,
    pub channels: Arc<crate::channels::ChannelManager>,
    pub scheduler: mh_scheduler::SchedulerStore,
    pub scheduler_notify: Arc<tokio::sync::Notify>,
    pub sentinel_eval: Arc<mh_scheduler::SentinelEvaluator>,
    pub pricing: PricingStore,
    pub pairing: Arc<PairingManager>,
    pub tls_enabled: bool,
    pub tls_self_signed: bool,
    pub tls_fingerprint_sha256: RwLock<Option<String>>,
    pub tls_expires_at: RwLock<Option<String>>,
    pub approvals: Arc<ApprovalBroker>,
    pub killswitch: Arc<KillSwitchHub>,
    pub events_tx: broadcast::Sender<TimestampedEvent>,
    pub daemon_pid: u32,
    pub daemon_binary: String,
    pub daemon_binary_size: u64,
    pub daemon_binary_mtime_ms: u64,
    pub running_bind: String,
    pub(super) last_session_id: RwLock<Option<String>>,
    pub(super) running_tasks: RwLock<HashMap<String, ActiveTask>>,
    pub resource_locks: DeviceResourceLocks,
    pub local_health_cache: mh_core::LocalHealthCache,
    pub cloud_health_tracker: mh_core::CloudHealthTracker,
    pub local_llm: Arc<crate::local_llm::LocalLlmManager>,
}

fn capture_binary_identity() -> (u32, String, u64, u64) {
    let pid = std::process::id();
    let exe_path = std::env::current_exe().ok();
    let binary_str = exe_path
        .as_ref()
        .map(|p| p.display().to_string())
        .unwrap_or_default();
    let (size, mtime_ms) = exe_path
        .as_ref()
        .and_then(|p| std::fs::metadata(p).ok())
        .map(|m| {
            let sz = m.len();
            let mt = m
                .modified()
                .ok()
                .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                .map(|d| d.as_millis() as u64)
                .unwrap_or(0);
            (sz, mt)
        })
        .unwrap_or((0, 0));
    (pid, binary_str, size, mtime_ms)
}

impl WebState {
    pub fn new(
        cfg: AppConfig,
        config_path: PathBuf,
        auth_token: String,
        device: Arc<dyn DeviceBackend>,
        store: TrajectoryStore,
        skills: SkillStore,
    ) -> Arc<Self> {
        Self::new_with_transports(
            cfg,
            config_path,
            auth_token,
            device,
            store,
            skills,
            None,
            None,
        )
    }

    #[cfg(test)]
    pub fn with_mcp_transport(
        cfg: AppConfig,
        config_path: PathBuf,
        auth_token: String,
        device: Arc<dyn DeviceBackend>,
        store: TrajectoryStore,
        skills: SkillStore,
        mcp_transport: Arc<dyn McpHttpTransport>,
    ) -> Arc<Self> {
        Self::new_with_transports(
            cfg,
            config_path,
            auth_token,
            device,
            store,
            skills,
            Some(mcp_transport),
            None,
        )
    }

    #[cfg(test)]
    pub fn with_transports(
        cfg: AppConfig,
        config_path: PathBuf,
        auth_token: String,
        device: Arc<dyn DeviceBackend>,
        store: TrajectoryStore,
        skills: SkillStore,
        mcp_transport: Option<Arc<dyn McpHttpTransport>>,
        ssh_transport: Option<Arc<dyn SshTransport>>,
    ) -> Arc<Self> {
        Self::new_with_transports(
            cfg,
            config_path,
            auth_token,
            device,
            store,
            skills,
            mcp_transport,
            ssh_transport,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn new_with_transports(
        cfg: AppConfig,
        config_path: PathBuf,
        auth_token: String,
        device: Arc<dyn DeviceBackend>,
        store: TrajectoryStore,
        skills: SkillStore,
        mcp_transport: Option<Arc<dyn McpHttpTransport>>,
        ssh_transport: Option<Arc<dyn SshTransport>>,
    ) -> Arc<Self> {
        let killswitch = KillSwitchHub::start(cfg.policy.enable_volume_killswitch);
        let (events_tx, _) = broadcast::channel(512);
        let (daemon_pid, daemon_binary, daemon_binary_size, daemon_binary_mtime_ms) =
            capture_binary_identity();
        let running_bind = cfg.server.bind.clone();
        let mem_dir = if !cfg.agent.memory_dir.trim().is_empty() {
            PathBuf::from(cfg.agent.memory_dir.trim())
        } else {
            store.root_dir().join("memory")
        };
        let memory = MemoryStore::new(mem_dir);
        let mcp_dir = store.root_dir().join("mcp_clients");
        let mcp_clients = match mcp_transport {
            Some(transport) => McpClientStore::with_transport(mcp_dir, transport),
            None => McpClientStore::new(mcp_dir),
        };
        let ssh_dir = store.root_dir().join("ssh_hosts");
        let ssh_hosts = match ssh_transport {
            Some(transport) => SshHostStore::with_transport(ssh_dir, transport),
            None => SshHostStore::new(ssh_dir),
        };
        let channels = Arc::new(crate::channels::ChannelManager::new(
            store.root_dir().join("channels"),
        ));
        let scheduler = mh_scheduler::SchedulerStore::new(store.root_dir().join("scheduler.db"));
        let scheduler_notify = Arc::new(tokio::sync::Notify::new());
        let sentinel_eval = Arc::new(mh_scheduler::SentinelEvaluator::new());
        let pricing = PricingStore::new(store.root_dir().join("pricing.json"));
        let local_llm = Arc::new(crate::local_llm::LocalLlmManager::new(store.root_dir()));
        let pairing = Arc::new(PairingManager::new());
        let tls_enabled = cfg.server.tls_enabled;
        let tls_self_signed = cfg.server.tls_cert_path.trim().is_empty()
            && cfg.server.tls_key_path.trim().is_empty()
            && cfg.server.tls_self_signed;
        Arc::new(Self {
            cfg: RwLock::new(cfg),
            config_path,
            auth_token,
            device,
            store,
            skills,
            memory,
            jobs: Arc::new(JobManager::new()),
            mcp_clients,
            ssh_hosts,
            channels,
            scheduler,
            scheduler_notify,
            sentinel_eval,
            pricing,
            pairing,
            tls_enabled,
            tls_self_signed,
            tls_fingerprint_sha256: RwLock::new(None),
            tls_expires_at: RwLock::new(None),
            approvals: Arc::new(ApprovalBroker::new()),
            killswitch,
            events_tx,
            daemon_pid,
            daemon_binary,
            daemon_binary_size,
            daemon_binary_mtime_ms,
            running_bind,
            last_session_id: RwLock::new(None),
            running_tasks: RwLock::new(HashMap::new()),
            resource_locks: DeviceResourceLocks::default(),
            local_health_cache: mh_core::LocalHealthCache::new(),
            cloud_health_tracker: mh_core::CloudHealthTracker::new(),
            local_llm,
        })
    }

    pub async fn set_tls_metadata(&self, fingerprint_sha256: String, expires_at: String) {
        *self.tls_fingerprint_sha256.write().await = Some(fingerprint_sha256);
        *self.tls_expires_at.write().await = if expires_at.is_empty() {
            None
        } else {
            Some(expires_at)
        };
    }

    pub(crate) async fn running_tasks_count(&self) -> usize {
        self.running_tasks.read().await.len()
    }

    pub(crate) async fn is_session_running(&self, session_id: &str) -> bool {
        self.running_tasks.read().await.contains_key(session_id)
    }

    pub(crate) async fn running_session_info(
        &self,
        session_id: &str,
    ) -> Option<(String, DateTime<Utc>, bool)> {
        self.running_tasks
            .read()
            .await
            .get(session_id)
            .map(|t| (t.task.clone(), t.started_at, t.virtual_display))
    }

    pub(crate) async fn steer_running_task(
        &self,
        session_id: &str,
        text: String,
    ) -> Result<QueuedSteer, SteerError> {
        let guard = self.running_tasks.read().await;
        let Some(task) = guard.get(session_id) else {
            return Err(SteerError::NotRunning);
        };
        if task.cancel.is_cancelled() {
            return Err(SteerError::Closed);
        }
        let id = uuid::Uuid::new_v4().to_string();
        let (input, result) = SteerMessage::tracked(text, id.clone());
        task.steer_tx.send(input).map_err(|_| SteerError::Closed)?;
        Ok(QueuedSteer { id, result })
    }

    pub(crate) async fn stop_running_task(&self, session_id: Option<&str>) -> Vec<String> {
        let mut stopped = Vec::new();
        let guard = self.running_tasks.read().await;
        if let Some(sid) = session_id {
            if let Some(task) = guard.get(sid) {
                task.cancel.cancel();
                stopped.push(sid.to_string());
            }
        } else {
            for (sid, task) in guard.iter() {
                task.cancel.cancel();
                stopped.push(sid.clone());
            }
        }
        stopped
    }

    #[cfg(test)]
    pub(crate) async fn insert_test_active_task(
        &self,
        session_id: &str,
        task: &str,
        cancel: CancellationToken,
        steer_tx: mpsc::UnboundedSender<SteerMessage>,
    ) {
        self.running_tasks.write().await.insert(
            session_id.to_string(),
            ActiveTask {
                session_id: session_id.to_string(),
                task: task.to_string(),
                cancel,
                steer_tx,
                started_at: Utc::now(),
                virtual_display: false,
                exclusive_gui: false,
                gui_lane: GuiLane::None,
            },
        );
    }

    pub(super) async fn persist_config(&self, cfg: &AppConfig) -> Result<(), String> {
        let toml_text = toml::to_string_pretty(cfg).map_err(|e| e.to_string())?;
        if let Some(parent) = self.config_path.parent() {
            if !parent.as_os_str().is_empty() {
                let _ = tokio::fs::create_dir_all(parent).await;
            }
        }
        tokio::fs::write(&self.config_path, toml_text)
            .await
            .map_err(|e| format!("failed to save config: {}", e))
    }
}

pub(crate) fn build_model_factory(cfg: AppConfig) -> ModelFactory {
    Arc::new(move |spec: &str| {
        let trimmed = spec.trim();
        if trimmed.is_empty() {
            return build_provider(cfg.to_model_config());
        }
        if let Some((prov, mdl)) = trimmed.split_once(':') {
            let p_trim = prov.trim();
            if cfg
                .providers
                .iter()
                .any(|p| p.id.eq_ignore_ascii_case(p_trim))
            {
                return build_provider(cfg.resolve_model_config(
                    Some(p_trim),
                    Some(mdl.trim()),
                    None,
                ));
            }
        }
        build_provider(cfg.resolve_model_config(None, Some(trimmed), None))
    })
}
