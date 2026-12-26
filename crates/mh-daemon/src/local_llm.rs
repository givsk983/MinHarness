//! Zero-bloat external local inference engine manager (`llama-server` / compatible OpenAI server).
//!
//! Strictly avoids bundling NDK C++ / llama.cpp sources into the APK. Instead, manages an external
//! binary and `.gguf` model directory with strict security guardrails:
//! - Loopback-only binding by default (`127.0.0.1` / `[::1]` / `localhost`).
//! - `O_NOFOLLOW` + symlink rejection + `canonicalize` containment for `.gguf` models, explicit
//!   engine binaries, and engine log files.
//! - Case-insensitive `.gguf` suffix and `GGUF` magic-header enforcement.
//! - Direct `Command::new(canon_bin).args(validated_args)` execution with zero shell interpolation
//!   and a strict allowlist for optional `extra_args`.
//! - Optional API key passed via `LLAMA_API_KEY` environment variable (never exposed in argv or API views).

use anyhow::{anyhow, bail, Context, Result};
use chrono::Utc;
use mh_core::{LocalFallbackConfig, LocalHealthCache, LocalHealthStatus};
use mh_model::is_strict_loopback_url;
use serde::{Deserialize, Serialize};
use std::fs::{File, OpenOptions};
use std::io::{Read, Seek, SeekFrom};
use std::net::IpAddr;
use std::path::{Component, Path, PathBuf};
use std::process::Stdio;
use std::sync::Arc;
use std::time::{Duration, UNIX_EPOCH};
use tokio::process::{Child, Command};
use tokio::sync::Mutex;

pub const DEFAULT_LOCAL_LLM_HOST: &str = "127.0.0.1";
pub const DEFAULT_LOCAL_LLM_PORT: u16 = 8080;
pub const MIN_LOCAL_LLM_PORT: u16 = 1024;
pub const MAX_LOCAL_LLM_PORT: u16 = 65535;
pub const DEFAULT_LOCAL_LLM_CTX_SIZE: u32 = 4096;
pub const DEFAULT_LOCAL_LLM_THREADS: u32 = 4;
pub const DEFAULT_LOCAL_LLM_BATCH_SIZE: u32 = 512;
pub const MAX_EXTRA_ARGS: usize = 24;
pub const MAX_MODELS_SCAN: usize = 256;
pub const MAX_MODELS_DEPTH: usize = 3;
pub const MAX_LOG_FILE_BYTES: u64 = 2 * 1024 * 1024;
pub const DEFAULT_LOG_TAIL_BYTES: usize = 8192;
pub const MAX_LOG_TAIL_BYTES: usize = 32768;

const GGUF_MAGIC: &[u8; 4] = b"GGUF";
const STOP_GRACE_TIMEOUT: Duration = Duration::from_millis(3000);
const START_SETTLE_DELAY: Duration = Duration::from_millis(250);

const FORBIDDEN_BINARY_NAMES: &[&str] = &[
    "sh",
    "bash",
    "zsh",
    "ash",
    "dash",
    "ksh",
    "csh",
    "tcsh",
    "fish",
    "pwsh",
    "powershell",
    "python",
    "python2",
    "python3",
    "perl",
    "ruby",
    "node",
    "nodejs",
    "php",
    "lua",
    "awk",
    "nc",
    "ncat",
    "netcat",
    "socat",
    "curl",
    "wget",
    "su",
    "sudo",
    "doas",
    "eval",
    "exec",
    "env",
    "xargs",
    "busybox",
    "toybox",
];

const SCRIPT_INTERPRETER_PREFIXES: &[&str] = &["python", "perl", "ruby", "node", "php", "lua"];

fn is_versioned_interpreter(base: &str) -> bool {
    SCRIPT_INTERPRETER_PREFIXES.iter().any(|prefix| {
        base.strip_prefix(prefix)
            .map(|rest| !rest.is_empty() && rest.chars().all(|c| c.is_ascii_digit() || c == '.'))
            .unwrap_or(false)
    })
}

fn is_script_interpreter_basename(base: &str) -> bool {
    let lower = base.to_ascii_lowercase();
    matches!(
        lower.as_str(),
        "sh" | "bash"
            | "zsh"
            | "ash"
            | "dash"
            | "ksh"
            | "python"
            | "python2"
            | "python3"
            | "perl"
            | "ruby"
            | "node"
            | "nodejs"
            | "php"
            | "lua"
            | "env"
    ) || is_versioned_interpreter(&lower)
}

const SAFE_BOOL_FLAGS: &[&str] = &[
    "--mlock",
    "--no-mmap",
    "--flash-attn",
    "-fa",
    "--cont-batching",
    "--no-cont-batching",
    "--jinja",
    "--metrics",
    "--verbose",
    "-v",
    "--no-warmup",
];

const SAFE_CACHE_TYPES: &[&str] = &[
    "f16", "f32", "q8_0", "q4_0", "q4_1", "q5_0", "q5_1", "iq4_nl",
];

/// Persistent configuration stored under `[local_llm]` in `minharness.toml`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct LocalLlmConfig {
    /// Path to external `llama-server` (empty = auto-detect from standard paths).
    pub binary_path: String,
    /// Directory containing `.gguf` model files (empty = `<data_dir>/models`).
    pub models_dir: String,
    /// Selected `.gguf` model filename (or safe relative path) inside `models_dir`.
    pub selected_model: String,
    /// Bind host (defaults to `127.0.0.1`; non-loopback rejected unless `allow_non_loopback=true`).
    pub host: String,
    /// TCP port (`1024..=65535`).
    pub port: u16,
    /// Context size (`512..=131072`).
    pub ctx_size: u32,
    /// Inference threads (`0..=64`, `0` = engine default).
    pub threads: u32,
    /// GPU/Vulkan/Metal offloaded layers (`0..=256`).
    pub gpu_layers: u32,
    /// Prompt batch size (`64..=4096`).
    pub batch_size: u32,
    /// Strict allowlisted extra CLI flags passed directly via `Command::args` (no shell).
    pub extra_args: Vec<String>,
    /// Optional Bearer API key passed via `LLAMA_API_KEY` env var (never leaked in API views).
    pub api_key: String,
    /// Explicit opt-in required to bind non-loopback addresses (default `false`).
    pub allow_non_loopback: bool,
    /// Automatically point `[local_fallback]` at this loopback engine when saving/starting.
    pub auto_sync_fallback: bool,
}

impl Default for LocalLlmConfig {
    fn default() -> Self {
        Self {
            binary_path: String::new(),
            models_dir: String::new(),
            selected_model: String::new(),
            host: DEFAULT_LOCAL_LLM_HOST.to_string(),
            port: DEFAULT_LOCAL_LLM_PORT,
            ctx_size: DEFAULT_LOCAL_LLM_CTX_SIZE,
            threads: DEFAULT_LOCAL_LLM_THREADS,
            gpu_layers: 0,
            batch_size: DEFAULT_LOCAL_LLM_BATCH_SIZE,
            extra_args: Vec::new(),
            api_key: String::new(),
            allow_non_loopback: false,
            auto_sync_fallback: true,
        }
    }
}

impl LocalLlmConfig {
    pub fn endpoint_url(&self) -> String {
        let h = normalize_host_display(&self.host);
        format!("http://{}:{}/v1", h, self.port)
    }

    pub fn to_view(&self, effective_models_dir: &Path) -> LocalLlmConfigView {
        LocalLlmConfigView {
            binary_path: self.binary_path.clone(),
            models_dir: self.models_dir.clone(),
            effective_models_dir: effective_models_dir.display().to_string(),
            selected_model: self.selected_model.clone(),
            host: self.host.clone(),
            port: self.port,
            ctx_size: self.ctx_size,
            threads: self.threads,
            gpu_layers: self.gpu_layers,
            batch_size: self.batch_size,
            extra_args: self.extra_args.clone(),
            has_api_key: !self.api_key.trim().is_empty(),
            allow_non_loopback: self.allow_non_loopback,
            auto_sync_fallback: self.auto_sync_fallback,
            endpoint_url: self.endpoint_url(),
        }
    }

    pub fn to_fallback_probe_cfg(&self, base: &LocalFallbackConfig) -> LocalFallbackConfig {
        LocalFallbackConfig {
            enabled: true,
            endpoint_url: self.endpoint_url(),
            model: if self.selected_model.trim().is_empty() {
                base.model.clone()
            } else {
                self.selected_model.trim().to_string()
            },
            api_key: self.api_key.trim().to_string(),
            timeout_secs: base.timeout_secs.max(5),
            probe_timeout_ms: base.probe_timeout_ms.clamp(50, 5_000),
            health_cache_ttl_secs: base.health_cache_ttl_secs.min(300),
            failure_threshold: base.failure_threshold.clamp(1, 20),
            offline_only: base.offline_only,
            privacy_force_local: base.privacy_force_local,
        }
    }
}

/// Safe read-only projection of `LocalLlmConfig` omitting raw `api_key`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LocalLlmConfigView {
    pub binary_path: String,
    pub models_dir: String,
    pub effective_models_dir: String,
    pub selected_model: String,
    pub host: String,
    pub port: u16,
    pub ctx_size: u32,
    pub threads: u32,
    pub gpu_layers: u32,
    pub batch_size: u32,
    pub extra_args: Vec<String>,
    pub has_api_key: bool,
    pub allow_non_loopback: bool,
    pub auto_sync_fallback: bool,
    pub endpoint_url: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LocalModelEntry {
    pub name: String,
    pub relative_path: String,
    pub size_bytes: u64,
    pub modified_ms: i64,
    pub gguf_magic_ok: bool,
    pub active: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LocalModelsScan {
    pub models_dir: String,
    pub exists: bool,
    pub models: Vec<LocalModelEntry>,
    pub skipped_invalid: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LocalLlmStatus {
    pub running: bool,
    pub pid: Option<u32>,
    pub managed: bool,
    pub started_at_ms: Option<i64>,
    pub uptime_secs: Option<u64>,
    pub active_model: Option<String>,
    pub endpoint_url: String,
    pub host: String,
    pub port: u16,
    pub binary_detected: bool,
    pub binary_path: String,
    pub binary_error: Option<String>,
    pub models_dir: String,
    pub models_count: usize,
    pub last_exit_code: Option<i32>,
    pub last_error: Option<String>,
    pub health: Option<LocalHealthStatus>,
    pub config: LocalLlmConfigView,
    pub install_hint: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct PersistedRunState {
    pid: u32,
    binary_path: String,
    model_relative: String,
    host: String,
    port: u16,
    endpoint_url: String,
    started_at_ms: i64,
}

struct ManagedProcess {
    child: Child,
    state: PersistedRunState,
}

struct ManagerInner {
    process: Option<ManagedProcess>,
    last_exit_code: Option<i32>,
    last_error: Option<String>,
}

/// Thread-safe external `llama-server` process supervisor shared across Axum routes and CLI.
#[derive(Clone)]
pub struct LocalLlmManager {
    state_dir: PathBuf,
    inner: Arc<Mutex<ManagerInner>>,
}

impl LocalLlmManager {
    pub fn new(data_dir: impl AsRef<Path>) -> Self {
        let state_dir = data_dir.as_ref().join("local_llm");
        Self {
            state_dir,
            inner: Arc::new(Mutex::new(ManagerInner {
                process: None,
                last_exit_code: None,
                last_error: None,
            })),
        }
    }

    fn state_file(&self) -> PathBuf {
        self.state_dir.join("state.json")
    }

    pub fn log_file(&self) -> PathBuf {
        self.state_dir.join("engine.log")
    }

    pub fn effective_models_dir(&self, cfg: &LocalLlmConfig, data_dir: &Path) -> PathBuf {
        if !cfg.models_dir.trim().is_empty() {
            PathBuf::from(cfg.models_dir.trim())
        } else {
            data_dir.join("models")
        }
    }

    fn ensure_state_dir(&self) -> Result<()> {
        if self.state_dir.exists() {
            let meta = std::fs::symlink_metadata(&self.state_dir)
                .with_context(|| format!("failed to stat {}", self.state_dir.display()))?;
            if meta.file_type().is_symlink() || !meta.is_dir() {
                bail!(
                    "local_llm state directory '{}' must be a regular directory (not a symlink)",
                    self.state_dir.display()
                );
            }
            return Ok(());
        }
        std::fs::create_dir_all(&self.state_dir)
            .with_context(|| format!("failed to create {}", self.state_dir.display()))?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ =
                std::fs::set_permissions(&self.state_dir, std::fs::Permissions::from_mode(0o700));
        }
        Ok(())
    }

    fn save_state_file(&self, st: &PersistedRunState) {
        if self.ensure_state_dir().is_err() {
            return;
        }
        let path = self.state_file();
        if let Ok(json) = serde_json::to_vec_pretty(st) {
            if let Ok(mut f) = open_write_nofollow(&path, false, true, 0o600) {
                use std::io::Write;
                let _ = f.write_all(&json);
            }
        }
    }

    fn remove_state_file(&self) {
        let path = self.state_file();
        if let Ok(meta) = std::fs::symlink_metadata(&path) {
            if meta.file_type().is_file() {
                let _ = std::fs::remove_file(&path);
            }
        }
    }

    fn read_persisted_state(&self) -> Option<PersistedRunState> {
        let mut f = open_regular_nofollow(&self.state_file()).ok()?;
        let mut buf = String::new();
        f.read_to_string(&mut buf).ok()?;
        serde_json::from_str::<PersistedRunState>(&buf).ok()
    }

    async fn poll_and_snapshot(
        &self,
    ) -> (Option<PersistedRunState>, bool, Option<i32>, Option<String>) {
        let mut g = self.inner.lock().await;
        if let Some(ref mut proc) = g.process {
            match proc.child.try_wait() {
                Ok(Some(status)) => {
                    let code = status.code();
                    g.last_exit_code = code;
                    if !status.success() {
                        g.last_error = Some(format!("engine exited with status {}", status));
                    }
                    g.process = None;
                    self.remove_state_file();
                }
                Ok(None) => {
                    return (
                        Some(proc.state.clone()),
                        true,
                        g.last_exit_code,
                        g.last_error.clone(),
                    );
                }
                Err(err) => {
                    g.last_error = Some(err.to_string());
                    g.process = None;
                    self.remove_state_file();
                }
            }
        }

        // Check detached process recorded in state.json (e.g. started via CLI).
        if let Some(persisted) = self.read_persisted_state() {
            if is_pid_matching_binary(persisted.pid, &persisted.binary_path) {
                return (
                    Some(persisted),
                    true,
                    g.last_exit_code,
                    g.last_error.clone(),
                );
            } else {
                self.remove_state_file();
            }
        }

        (None, false, g.last_exit_code, g.last_error.clone())
    }

    /// Return current engine status, model count, binary detection, and optional cached health probe.
    pub async fn status(
        &self,
        cfg: &LocalLlmConfig,
        data_dir: &Path,
        fallback_base: &LocalFallbackConfig,
        health_cache: &LocalHealthCache,
        probe_now: bool,
    ) -> LocalLlmStatus {
        let (run_state, managed, last_exit_code, last_error) = self.poll_and_snapshot().await;
        let models_dir = self.effective_models_dir(cfg, data_dir);
        let active_model = run_state.as_ref().map(|s| s.model_relative.clone());
        let scan = scan_models_dir(&models_dir, active_model.as_deref());

        let (binary_detected, binary_path, binary_error) =
            match resolve_binary_path(&cfg.binary_path) {
                Ok(p) => (true, p.display().to_string(), None),
                Err(e) => (
                    false,
                    cfg.binary_path.trim().to_string(),
                    Some(e.to_string()),
                ),
            };

        let host = run_state
            .as_ref()
            .map(|s| s.host.clone())
            .unwrap_or_else(|| cfg.host.clone());
        let port = run_state.as_ref().map(|s| s.port).unwrap_or(cfg.port);
        let endpoint_url = run_state
            .as_ref()
            .map(|s| s.endpoint_url.clone())
            .unwrap_or_else(|| cfg.endpoint_url());
        let now_ms = Utc::now().timestamp_millis();
        let uptime_secs = run_state
            .as_ref()
            .map(|s| ((now_ms - s.started_at_ms).max(0) as u64) / 1000);

        let health = if probe_now {
            Some(self.probe(cfg, fallback_base, health_cache, false).await)
        } else {
            health_cache.last_status().await
        };

        LocalLlmStatus {
            running: run_state.is_some(),
            pid: run_state.as_ref().map(|s| s.pid),
            managed,
            started_at_ms: run_state.as_ref().map(|s| s.started_at_ms),
            uptime_secs,
            active_model,
            endpoint_url,
            host,
            port,
            binary_detected,
            binary_path,
            binary_error,
            models_dir: models_dir.display().to_string(),
            models_count: scan.models.len(),
            last_exit_code,
            last_error,
            health,
            config: cfg.to_view(&models_dir),
            install_hint: build_install_hint(&models_dir),
        }
    }

    /// Probe the configured local engine's OpenAI-compatible `/models` endpoint via M1's cache.
    /// Strictly enforces loopback-only URLs via `LocalHealthCache`.
    pub async fn probe(
        &self,
        cfg: &LocalLlmConfig,
        fallback_base: &LocalFallbackConfig,
        health_cache: &LocalHealthCache,
        force_refresh: bool,
    ) -> LocalHealthStatus {
        let probe_cfg = cfg.to_fallback_probe_cfg(fallback_base);
        health_cache.probe(&probe_cfg, force_refresh).await
    }

    /// List validated `.gguf` models inside `models_dir`.
    pub async fn list_models(&self, cfg: &LocalLlmConfig, data_dir: &Path) -> LocalModelsScan {
        let (run_state, _, _, _) = self.poll_and_snapshot().await;
        let models_dir = self.effective_models_dir(cfg, data_dir);
        let active_model = run_state.as_ref().map(|s| s.model_relative.as_str());
        scan_models_dir(&models_dir, active_model)
    }

    /// Launch external `llama-server` directly with `Command::new().args(...)` (zero shell).
    pub async fn start(
        &self,
        cfg: &LocalLlmConfig,
        data_dir: &Path,
        model_override: Option<&str>,
        detach_process_group: bool,
    ) -> Result<LocalLlmStatus> {
        // Validate configuration before taking the mutex or touching disk/processes.
        let normalized_host = validate_bind_host(&cfg.host, cfg.allow_non_loopback)?;
        validate_port(cfg.port)?;
        let validated_extra = validate_extra_args(&cfg.extra_args)?;
        let canon_binary = resolve_binary_path(&cfg.binary_path)?;

        let models_dir = self.effective_models_dir(cfg, data_dir);
        let canon_models_dir = validate_models_dir(&models_dir, false)?;

        let model_rel = model_override
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| cfg.selected_model.trim());
        if model_rel.is_empty() {
            bail!("no .gguf model selected; configure selected_model or pass --model");
        }
        let (canon_model, normalized_rel) =
            resolve_model_path_strict(&canon_models_dir, model_rel, true)?;

        let args = build_launch_args_inner(
            &canon_model,
            &normalized_host,
            cfg.port,
            cfg.ctx_size,
            cfg.threads,
            cfg.gpu_layers,
            cfg.batch_size,
            &validated_extra,
        )?;

        self.ensure_state_dir()?;
        let log_path = self.log_file();
        let truncate_log = std::fs::symlink_metadata(&log_path)
            .map(|m| m.len() > MAX_LOG_FILE_BYTES)
            .unwrap_or(false);
        let log_file = open_write_nofollow(&log_path, !truncate_log, truncate_log, 0o600)
            .with_context(|| format!("failed to open log file {}", log_path.display()))?;
        let err_file = log_file.try_clone()?;

        let mut g = self.inner.lock().await;
        if let Some(ref mut existing) = g.process {
            if matches!(existing.child.try_wait(), Ok(None)) {
                bail!(
                    "local LLM engine is already running (pid={}, model={})",
                    existing.state.pid,
                    existing.state.model_relative
                );
            }
            g.process = None;
            self.remove_state_file();
        } else if let Some(persisted) = self.read_persisted_state() {
            if is_pid_matching_binary(persisted.pid, &persisted.binary_path) {
                bail!(
                    "local LLM engine is already running (pid={}, model={})",
                    persisted.pid,
                    persisted.model_relative
                );
            }
            self.remove_state_file();
        }

        let mut cmd = Command::new(&canon_binary);
        cmd.args(&args)
            .stdin(Stdio::null())
            .stdout(Stdio::from(log_file))
            .stderr(Stdio::from(err_file))
            .kill_on_drop(false);
        if !cfg.api_key.trim().is_empty() {
            cmd.env("LLAMA_API_KEY", cfg.api_key.trim());
        } else {
            cmd.env_remove("LLAMA_API_KEY");
        }
        #[cfg(unix)]
        if detach_process_group {
            cmd.process_group(0);
        }

        let mut child = cmd
            .spawn()
            .with_context(|| format!("failed to spawn {}", canon_binary.display()))?;
        let pid = child.id().unwrap_or(0);
        let endpoint_url = format!(
            "http://{}:{}/v1",
            normalize_host_display(&normalized_host),
            cfg.port
        );
        let run_state = PersistedRunState {
            pid,
            binary_path: canon_binary.display().to_string(),
            model_relative: normalized_rel.clone(),
            host: normalized_host.clone(),
            port: cfg.port,
            endpoint_url: endpoint_url.clone(),
            started_at_ms: Utc::now().timestamp_millis(),
        };

        // Brief settle check so immediate crash (bad flag / corrupt model) surfaces clearly.
        tokio::time::sleep(START_SETTLE_DELAY).await;
        if let Ok(Some(exit)) = child.try_wait() {
            let code = exit.code();
            g.last_exit_code = code;
            let tail = self
                .read_log_tail_redacted(
                    1024,
                    (!cfg.api_key.trim().is_empty()).then_some(cfg.api_key.as_str()),
                )
                .unwrap_or_default();
            let err_msg = if tail.trim().is_empty() {
                format!("engine exited immediately with status {}", exit)
            } else {
                format!("engine exited immediately ({}): {}", exit, tail.trim())
            };
            g.last_error = Some(err_msg.clone());
            self.remove_state_file();
            bail!("{}", err_msg);
        }

        g.last_error = None;
        g.last_exit_code = None;
        self.save_state_file(&run_state);
        g.process = Some(ManagedProcess {
            child,
            state: run_state.clone(),
        });
        drop(g);

        let fallback_default = LocalFallbackConfig::default();
        let cache = LocalHealthCache::new();
        Ok(self
            .status(cfg, data_dir, &fallback_default, &cache, false)
            .await)
    }

    /// Gracefully stop the managed local inference engine (`SIGTERM`, then `SIGKILL` after grace period).
    pub async fn stop(&self) -> Result<(bool, Option<u32>, Option<i32>)> {
        let mut g = self.inner.lock().await;
        if let Some(mut managed) = g.process.take() {
            let pid = managed.state.pid;
            let exit_code = stop_child_gracefully(&mut managed.child, pid).await;
            g.last_exit_code = exit_code;
            self.remove_state_file();
            return Ok((true, Some(pid), exit_code));
        }
        drop(g);

        if let Some(persisted) = self.read_persisted_state() {
            if is_pid_matching_binary(persisted.pid, &persisted.binary_path) {
                stop_detached_pid_gracefully(persisted.pid, &persisted.binary_path).await;
                self.remove_state_file();
                return Ok((true, Some(persisted.pid), None));
            }
            self.remove_state_file();
        }
        Ok((false, None, None))
    }

    /// Delete a verified `.gguf` model file inside `models_dir`, refusing deletion if active.
    pub async fn delete_model(
        &self,
        cfg: &LocalLlmConfig,
        data_dir: &Path,
        requested_name: &str,
    ) -> Result<String> {
        let (run_state, _, _, _) = self.poll_and_snapshot().await;
        let models_dir = self.effective_models_dir(cfg, data_dir);
        let canon_models_dir = validate_models_dir(&models_dir, false)?;
        let (canon_target, normalized_rel) =
            resolve_model_path_strict(&canon_models_dir, requested_name, false)?;

        if let Some(active) = run_state {
            if active.model_relative == normalized_rel {
                bail!(
                    "cannot delete active running model '{}'; stop the engine first",
                    normalized_rel
                );
            }
        }

        // Re-verify leaf is a regular non-symlink right before unlinking.
        let meta = std::fs::symlink_metadata(&canon_target)
            .with_context(|| format!("model '{}' not found", normalized_rel))?;
        if meta.file_type().is_symlink() || !meta.is_file() {
            bail!(
                "refusing to delete non-regular or symlink model '{}'",
                normalized_rel
            );
        }
        std::fs::remove_file(&canon_target)
            .with_context(|| format!("failed to remove model '{}'", normalized_rel))?;
        Ok(normalized_rel)
    }

    /// Safely read the tail of `engine.log` using `O_NOFOLLOW` with secret redaction.
    #[cfg(test)]
    pub fn read_log_tail(&self, max_bytes: usize) -> Result<String> {
        self.read_log_tail_redacted(max_bytes, None)
    }

    /// Safely read the tail of `engine.log` bounded to `max_bytes`, redacting both known
    /// credential patterns and the configured local engine API key.
    pub fn read_log_tail_redacted(
        &self,
        max_bytes: usize,
        secret_api_key: Option<&str>,
    ) -> Result<String> {
        let cap = max_bytes.clamp(512, MAX_LOG_TAIL_BYTES);
        let path = self.log_file();
        if !path.exists() {
            return Ok(String::new());
        }
        let mut f = open_regular_nofollow(&path)?;
        let len = f.metadata()?.len();
        let start = len.saturating_sub(cap as u64);
        f.seek(SeekFrom::Start(start))?;
        let mut buf = Vec::new();
        f.take(cap as u64).read_to_end(&mut buf)?;
        let mut text = String::from_utf8_lossy(&buf).into_owned();
        if let Some(secret) = secret_api_key.map(str::trim).filter(|s| !s.is_empty()) {
            text = text.replace(secret, "[REDACTED]");
        }
        Ok(mh_policy::redact_record_text(&text))
    }
}

/// Validate a `LocalLlmConfig` candidate and return a normalized copy without mutating state.
pub fn validate_and_normalize_config(
    cfg: &LocalLlmConfig,
    data_dir: &Path,
) -> Result<LocalLlmConfig> {
    let mut out = cfg.clone();
    out.host = validate_bind_host(&cfg.host, cfg.allow_non_loopback)?;
    validate_port(cfg.port)?;
    out.ctx_size = cfg.ctx_size.clamp(512, 131_072);
    out.threads = cfg.threads.min(64);
    out.gpu_layers = cfg.gpu_layers.min(256);
    out.batch_size = cfg.batch_size.clamp(64, 4096);
    out.extra_args = validate_extra_args(&cfg.extra_args)?;
    out.api_key = cfg.api_key.trim().to_string();
    if contains_control_chars(&out.api_key) {
        bail!("api_key must not contain control characters");
    }

    out.binary_path = cfg.binary_path.trim().to_string();
    if !out.binary_path.is_empty() {
        let canon = validate_explicit_binary(&out.binary_path)?;
        out.binary_path = canon.display().to_string();
    }

    out.models_dir = cfg.models_dir.trim().to_string();
    let effective_dir = if !out.models_dir.is_empty() {
        validate_models_dir(Path::new(&out.models_dir), true)?
    } else {
        data_dir.join("models")
    };
    if !out.models_dir.is_empty() {
        out.models_dir = effective_dir.display().to_string();
    }

    out.selected_model = cfg.selected_model.trim().to_string();
    if !out.selected_model.is_empty() {
        let normalized = validate_relative_gguf_spec(&out.selected_model)?;
        // If models_dir exists, also verify the file isn't a symlink or escaping directory.
        if effective_dir.exists() {
            let canon_dir = validate_models_dir(&effective_dir, false)?;
            let (_, verified_rel) = resolve_model_path_strict(&canon_dir, &normalized, false)?;
            out.selected_model = verified_rel;
        } else {
            out.selected_model = normalized;
        }
    }

    Ok(out)
}

pub fn validate_bind_host(raw: &str, allow_non_loopback: bool) -> Result<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Ok(DEFAULT_LOCAL_LLM_HOST.to_string());
    }
    if contains_control_chars(trimmed)
        || trimmed.contains('/')
        || trimmed.contains('\\')
        || trimmed.contains(char::is_whitespace)
    {
        bail!("invalid local_llm host '{}'", trimmed);
    }
    let unbracketed = trimmed
        .strip_prefix('[')
        .and_then(|s| s.strip_suffix(']'))
        .unwrap_or(trimmed);

    if unbracketed.eq_ignore_ascii_case("localhost") {
        return Ok("127.0.0.1".to_string());
    }
    let ip: IpAddr = unbracketed.parse().map_err(|_| {
        anyhow!(
            "local_llm host '{}' must be a valid IP address or localhost",
            trimmed
        )
    })?;
    if !allow_non_loopback && !ip.is_loopback() {
        bail!(
            "local_llm host '{}' is non-loopback; keep 127.0.0.1/[::1] or explicitly enable allow_non_loopback",
            ip
        );
    }
    Ok(ip.to_string())
}

pub fn validate_port(port: u16) -> Result<()> {
    if port < MIN_LOCAL_LLM_PORT {
        bail!(
            "local_llm port {} out of allowed range ({}..={})",
            port,
            MIN_LOCAL_LLM_PORT,
            MAX_LOCAL_LLM_PORT
        );
    }
    Ok(())
}

/// Strictly validate `extra_args` against an allowlist of safe tuning flags (no shell, no paths, no overrides).
pub fn validate_extra_args(raw_args: &[String]) -> Result<Vec<String>> {
    if raw_args.len() > MAX_EXTRA_ARGS {
        bail!(
            "too many extra_args ({} > {})",
            raw_args.len(),
            MAX_EXTRA_ARGS
        );
    }
    let mut out = Vec::with_capacity(raw_args.len());
    let mut i = 0;
    while i < raw_args.len() {
        let arg = raw_args[i].trim();
        if arg.is_empty() {
            i += 1;
            continue;
        }
        if contains_control_chars(arg) || has_shell_metachar(arg) {
            bail!("extra_args entry '{}' contains forbidden characters", arg);
        }

        // Handle `--flag=value` inline form.
        let (flag, inline_val) = match arg.split_once('=') {
            Some((f, v)) => (f, Some(v)),
            None => (arg, None),
        };

        if SAFE_BOOL_FLAGS.contains(&flag) {
            if inline_val.is_some() {
                bail!("boolean flag '{}' does not accept a value", flag);
            }
            out.push(flag.to_string());
            i += 1;
            continue;
        }

        let val = match inline_val {
            Some(v) => {
                i += 1;
                v
            }
            None => {
                let next = raw_args
                    .get(i + 1)
                    .map(|s| s.trim())
                    .ok_or_else(|| anyhow!("extra_args flag '{}' requires a value", flag))?;
                if contains_control_chars(next) || has_shell_metachar(next) {
                    bail!("extra_args value '{}' contains forbidden characters", next);
                }
                i += 2;
                next
            }
        };

        validate_flag_value(flag, val)?;
        out.push(flag.to_string());
        out.push(val.to_string());
    }
    Ok(out)
}

fn validate_flag_value(flag: &str, val: &str) -> Result<()> {
    match flag {
        "--n-predict" | "-n" => {
            let v: i32 = val
                .parse()
                .map_err(|_| anyhow!("invalid integer for '{}': '{}'", flag, val))?;
            if !(-1..=32_768).contains(&v) {
                bail!("'{}' value {} out of range (-1..=32768)", flag, v);
            }
        }
        "--ubatch-size" | "-ub" => {
            let v: u32 = val
                .parse()
                .map_err(|_| anyhow!("invalid integer for '{}': '{}'", flag, val))?;
            if !(16..=4096).contains(&v) {
                bail!("'{}' value {} out of range (16..=4096)", flag, v);
            }
        }
        "--parallel" | "-np" => {
            let v: u32 = val
                .parse()
                .map_err(|_| anyhow!("invalid integer for '{}': '{}'", flag, val))?;
            if !(1..=16).contains(&v) {
                bail!("'{}' value {} out of range (1..=16)", flag, v);
            }
        }
        "--threads-batch" | "-tb" => {
            let v: u32 = val
                .parse()
                .map_err(|_| anyhow!("invalid integer for '{}': '{}'", flag, val))?;
            if !(1..=64).contains(&v) {
                bail!("'{}' value {} out of range (1..=64)", flag, v);
            }
        }
        "--top-k" => {
            let v: u32 = val
                .parse()
                .map_err(|_| anyhow!("invalid integer for '{}': '{}'", flag, val))?;
            if v > 500 {
                bail!("'{}' value {} out of range (0..=500)", flag, v);
            }
        }
        "--temp" => {
            let v: f32 = val
                .parse()
                .map_err(|_| anyhow!("invalid float for '{}': '{}'", flag, val))?;
            if !v.is_finite() || !(0.0..=2.0).contains(&v) {
                bail!("'{}' value {} out of range (0.0..=2.0)", flag, val);
            }
        }
        "--top-p" => {
            let v: f32 = val
                .parse()
                .map_err(|_| anyhow!("invalid float for '{}': '{}'", flag, val))?;
            if !v.is_finite() || !(0.0..=1.0).contains(&v) {
                bail!("'{}' value {} out of range (0.0..=1.0)", flag, val);
            }
        }
        "--repeat-penalty" => {
            let v: f32 = val
                .parse()
                .map_err(|_| anyhow!("invalid float for '{}': '{}'", flag, val))?;
            if !v.is_finite() || !(0.5..=2.0).contains(&v) {
                bail!("'{}' value {} out of range (0.5..=2.0)", flag, val);
            }
        }
        "--cache-type-k" | "-ctk" | "--cache-type-v" | "-ctv" => {
            if !SAFE_CACHE_TYPES.contains(&val) {
                bail!(
                    "invalid cache type '{}' for '{}' (allowed: {})",
                    val,
                    flag,
                    SAFE_CACHE_TYPES.join(", ")
                );
            }
        }
        "--alias" => {
            if val.is_empty()
                || val.len() > 64
                || val.starts_with('-')
                || !val
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-' | ':'))
            {
                bail!("invalid '--alias' value '{}'", val);
            }
        }
        other => {
            bail!(
                "extra_args flag '{}' is not in the safe allowlist (cannot override host/port/model/paths)",
                other
            );
        }
    }
    Ok(())
}

/// Build the argv vector for `Command::new(binary).args(args)` without any shell involvement.
#[cfg(test)]
pub fn build_launch_args(cfg: &LocalLlmConfig, canon_model_path: &Path) -> Result<Vec<String>> {
    let host = validate_bind_host(&cfg.host, cfg.allow_non_loopback)?;
    validate_port(cfg.port)?;
    let extra = validate_extra_args(&cfg.extra_args)?;
    build_launch_args_inner(
        canon_model_path,
        &host,
        cfg.port,
        cfg.ctx_size,
        cfg.threads,
        cfg.gpu_layers,
        cfg.batch_size,
        &extra,
    )
}

#[allow(clippy::too_many_arguments)]
fn build_launch_args_inner(
    canon_model_path: &Path,
    host: &str,
    port: u16,
    ctx_size: u32,
    threads: u32,
    gpu_layers: u32,
    batch_size: u32,
    validated_extra: &[String],
) -> Result<Vec<String>> {
    let model_str = canon_model_path
        .to_str()
        .ok_or_else(|| anyhow!("model path is not valid UTF-8"))?;
    let mut args = vec![
        "-m".to_string(),
        model_str.to_string(),
        "--host".to_string(),
        host.to_string(),
        "--port".to_string(),
        port.to_string(),
        "-c".to_string(),
        ctx_size.clamp(512, 131_072).to_string(),
        "-b".to_string(),
        batch_size.clamp(64, 4096).to_string(),
        "-ngl".to_string(),
        gpu_layers.min(256).to_string(),
    ];
    if threads > 0 {
        args.push("-t".to_string());
        args.push(threads.min(64).to_string());
    }
    args.extend(validated_extra.iter().cloned());
    Ok(args)
}

/// Resolve an explicit binary path strictly (rejecting symlinks & interpreters) or auto-detect.
pub fn resolve_binary_path(explicit: &str) -> Result<PathBuf> {
    let trimmed = explicit.trim();
    if !trimmed.is_empty() {
        return validate_explicit_binary(trimmed);
    }
    for candidate in auto_detect_candidates() {
        if let Ok(canon) = validate_autodetect_binary(&candidate) {
            return Ok(canon);
        }
    }
    bail!(
        "llama-server binary not found; install external llama-server or configure local_llm.binary_path"
    )
}

fn auto_detect_candidates() -> Vec<PathBuf> {
    let mut list = vec![
        PathBuf::from("/data/local/tmp/minharness/bin/llama-server"),
        PathBuf::from("/data/local/tmp/llama.cpp/llama-server"),
        PathBuf::from("/data/data/com.termux/files/usr/bin/llama-server"),
        PathBuf::from("/opt/homebrew/bin/llama-server"),
        PathBuf::from("/usr/local/bin/llama-server"),
        PathBuf::from("/usr/bin/llama-server"),
    ];
    if let Ok(path_var) = std::env::var("PATH") {
        for dir in std::env::split_paths(&path_var) {
            let cand = dir.join("llama-server");
            if !list.iter().any(|x| x == &cand) {
                list.push(cand);
            }
        }
    }
    list
}

fn validate_explicit_binary(raw: &str) -> Result<PathBuf> {
    if contains_control_chars(raw) {
        bail!("binary_path must not contain control characters");
    }
    let path = Path::new(raw);
    if !path.is_absolute() {
        bail!("binary_path '{}' must be an absolute path", raw);
    }
    let meta = std::fs::symlink_metadata(path)
        .with_context(|| format!("binary_path '{}' not accessible", raw))?;
    if meta.file_type().is_symlink() {
        bail!("symlink rejected for binary_path '{}'", raw);
    }
    if !meta.is_file() {
        bail!("binary_path '{}' must be a regular executable file", raw);
    }
    // Open with O_NOFOLLOW to close TOCTOU symlink swaps on the leaf.
    let f = open_regular_nofollow(path)?;
    check_executable_and_name(path, &f.metadata()?)?;
    let canon = std::fs::canonicalize(path)
        .with_context(|| format!("failed to canonicalize binary_path '{}'", raw))?;
    check_forbidden_binary_basename(&canon)?;
    Ok(canon)
}

fn validate_autodetect_binary(path: &Path) -> Result<PathBuf> {
    if !path.exists() {
        bail!("missing");
    }
    // Auto-detection may traverse package-manager symlinks (e.g. Homebrew), but validates final target.
    let canon = std::fs::canonicalize(path)?;
    let f = open_regular_nofollow(&canon)?;
    check_executable_and_name(&canon, &f.metadata()?)?;
    check_forbidden_binary_basename(&canon)?;
    Ok(canon)
}

fn check_executable_and_name(path: &Path, meta: &std::fs::Metadata) -> Result<()> {
    if !meta.is_file() {
        bail!("'{}' is not a regular file", path.display());
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if meta.permissions().mode() & 0o111 == 0 {
            bail!("'{}' is not executable", path.display());
        }
    }
    check_forbidden_binary_basename(path)
}

fn check_forbidden_binary_basename(path: &Path) -> Result<()> {
    let base = path
        .file_name()
        .and_then(|s| s.to_str())
        .ok_or_else(|| anyhow!("invalid binary filename '{}'", path.display()))?
        .to_ascii_lowercase();
    if FORBIDDEN_BINARY_NAMES.contains(&base.as_str()) || is_versioned_interpreter(&base) {
        bail!(
            "binary '{}' is a forbidden shell/interpreter; specify a dedicated inference engine binary",
            base
        );
    }
    Ok(())
}

/// Validate `models_dir` rejecting symlinks on the directory itself and verifying it's a directory.
pub fn validate_models_dir(dir: &Path, allow_missing: bool) -> Result<PathBuf> {
    let raw = dir.to_string_lossy();
    if raw.trim().is_empty() || contains_control_chars(&raw) {
        bail!("invalid models_dir '{}'", raw);
    }
    if dir.components().any(|c| matches!(c, Component::ParentDir)) {
        bail!("models_dir '{}' must not contain '..'", raw);
    }
    match std::fs::symlink_metadata(dir) {
        Ok(meta) => {
            if meta.file_type().is_symlink() {
                bail!("symlink rejected for models_dir '{}'", dir.display());
            }
            if !meta.is_dir() {
                bail!("models_dir '{}' is not a directory", dir.display());
            }
            std::fs::canonicalize(dir)
                .with_context(|| format!("failed to canonicalize models_dir '{}'", dir.display()))
        }
        Err(_) if allow_missing => Ok(dir.to_path_buf()),
        Err(err) => Err(anyhow!(
            "models_dir '{}' does not exist or is unreadable: {}",
            dir.display(),
            err
        )),
    }
}

/// Validate a relative `.gguf` model specifier without touching disk.
pub fn validate_relative_gguf_spec(raw: &str) -> Result<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || contains_control_chars(trimmed) || has_shell_metachar(trimmed) {
        bail!("invalid model name '{}'", raw);
    }
    if trimmed.contains('\\') || trimmed.starts_with('/') {
        bail!(
            "model name '{}' must be a relative path inside models_dir",
            trimmed
        );
    }
    let p = Path::new(trimmed);
    let mut parts = Vec::new();
    for comp in p.components() {
        match comp {
            Component::Normal(seg) => {
                let s = seg
                    .to_str()
                    .ok_or_else(|| anyhow!("non-UTF-8 model segment"))?;
                if s.is_empty() || s == "." || s == ".." {
                    bail!("invalid model path segment '{}'", s);
                }
                parts.push(s.to_string());
            }
            _ => bail!(
                "model path '{}' must not contain traversal or root segments",
                trimmed
            ),
        }
    }
    if parts.is_empty() {
        bail!("model path cannot be empty");
    }
    let normalized = parts.join("/");
    if !has_gguf_extension(Path::new(&normalized)) {
        bail!("model '{}' must have a .gguf extension", normalized);
    }
    Ok(normalized)
}

/// Resolve a `.gguf` model path strictly inside `canon_models_dir`:
/// rejects `..`, absolute paths, backslashes, symlinks on ANY segment, non-`.gguf` extensions,
/// non-regular files (FIFO/device/dir), canonical escapes, and optionally invalid `GGUF` magic headers.
pub fn resolve_model_path_strict(
    canon_models_dir: &Path,
    raw_rel: &str,
    require_magic: bool,
) -> Result<(PathBuf, String)> {
    let normalized_rel = validate_relative_gguf_spec(raw_rel)?;
    let mut cur = canon_models_dir.to_path_buf();
    for seg in normalized_rel.split('/') {
        cur.push(seg);
        let meta = std::fs::symlink_metadata(&cur)
            .with_context(|| format!("model path '{}' not found", normalized_rel))?;
        if meta.file_type().is_symlink() {
            bail!("symlink rejected in model path '{}'", normalized_rel);
        }
    }

    let mut f = open_regular_nofollow(&cur)
        .with_context(|| format!("failed to open model '{}'", normalized_rel))?;
    let meta = f.metadata()?;
    if !meta.is_file() {
        bail!("model '{}' must be a regular file", normalized_rel);
    }
    let canon = std::fs::canonicalize(&cur)
        .with_context(|| format!("failed to canonicalize model '{}'", normalized_rel))?;
    if !canon.starts_with(canon_models_dir) {
        bail!("model path '{}' escapes models_dir", normalized_rel);
    }
    if require_magic && !check_gguf_magic(&mut f) {
        bail!(
            "model '{}' does not have a valid GGUF magic header",
            normalized_rel
        );
    }
    Ok((canon, normalized_rel))
}

pub fn scan_models_dir(models_dir: &Path, active_model: Option<&str>) -> LocalModelsScan {
    let Ok(canon_dir) = validate_models_dir(models_dir, false) else {
        return LocalModelsScan {
            models_dir: models_dir.display().to_string(),
            exists: false,
            models: Vec::new(),
            skipped_invalid: 0,
        };
    };
    let mut models = Vec::new();
    let mut skipped_invalid = 0usize;
    scan_dir_recursive(
        &canon_dir,
        &canon_dir,
        0,
        active_model,
        &mut models,
        &mut skipped_invalid,
    );
    models.sort_by(|a, b| a.relative_path.cmp(&b.relative_path));
    LocalModelsScan {
        models_dir: canon_dir.display().to_string(),
        exists: true,
        models,
        skipped_invalid,
    }
}

fn scan_dir_recursive(
    root: &Path,
    cur: &Path,
    depth: usize,
    active_model: Option<&str>,
    out: &mut Vec<LocalModelEntry>,
    skipped: &mut usize,
) {
    if depth > MAX_MODELS_DEPTH || out.len() >= MAX_MODELS_SCAN {
        return;
    }
    let Ok(entries) = std::fs::read_dir(cur) else {
        return;
    };
    for entry in entries.flatten() {
        if out.len() >= MAX_MODELS_SCAN {
            break;
        }
        let path = entry.path();
        let Ok(meta) = std::fs::symlink_metadata(&path) else {
            *skipped += 1;
            continue;
        };
        if meta.file_type().is_symlink() {
            *skipped += 1;
            continue;
        }
        if meta.is_dir() {
            scan_dir_recursive(root, &path, depth + 1, active_model, out, skipped);
            continue;
        }
        if !meta.is_file() || !has_gguf_extension(&path) {
            continue;
        }
        let Ok(rel_path) = path.strip_prefix(root) else {
            *skipped += 1;
            continue;
        };
        let rel_str = rel_path
            .components()
            .filter_map(|c| match c {
                Component::Normal(s) => s.to_str(),
                _ => None,
            })
            .collect::<Vec<_>>()
            .join("/");
        if rel_str.is_empty() {
            *skipped += 1;
            continue;
        }
        let Ok(mut f) = open_regular_nofollow(&path) else {
            *skipped += 1;
            continue;
        };
        let Ok(fmeta) = f.metadata() else {
            *skipped += 1;
            continue;
        };
        if !fmeta.is_file() {
            *skipped += 1;
            continue;
        }
        let gguf_magic_ok = check_gguf_magic(&mut f);
        let modified_ms = fmeta
            .modified()
            .ok()
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .map(|d| d.as_millis() as i64)
            .unwrap_or(0);
        let name = path
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or(&rel_str)
            .to_string();
        let active = active_model == Some(rel_str.as_str());
        out.push(LocalModelEntry {
            name,
            relative_path: rel_str,
            size_bytes: fmeta.len(),
            modified_ms,
            gguf_magic_ok,
            active,
        });
    }
}

fn has_gguf_extension(path: &Path) -> bool {
    path.extension()
        .and_then(|s| s.to_str())
        .map(|ext| ext.eq_ignore_ascii_case("gguf"))
        .unwrap_or(false)
}

fn check_gguf_magic(f: &mut File) -> bool {
    let mut magic = [0u8; 4];
    f.seek(SeekFrom::Start(0)).is_ok() && f.read_exact(&mut magic).is_ok() && &magic == GGUF_MAGIC
}

fn open_regular_nofollow(path: &Path) -> Result<File> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        let f = OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC | libc::O_NONBLOCK)
            .open(path)
            .with_context(|| {
                format!(
                    "failed to open '{}' without following symlinks",
                    path.display()
                )
            })?;
        if !f.metadata()?.is_file() {
            bail!("'{}' is not a regular file", path.display());
        }
        Ok(f)
    }
    #[cfg(not(unix))]
    {
        let meta = std::fs::symlink_metadata(path)?;
        if meta.file_type().is_symlink() || !meta.is_file() {
            bail!("'{}' must be a regular non-symlink file", path.display());
        }
        Ok(File::open(path)?)
    }
}

fn open_write_nofollow(path: &Path, append: bool, truncate: bool, mode: u32) -> Result<File> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        let mut opts = OpenOptions::new();
        opts.write(true).create(true);
        if append {
            opts.append(true);
        }
        if truncate {
            opts.truncate(true);
        }
        opts.mode(mode);
        opts.custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC);
        let f = opts.open(path)?;
        let meta = f.metadata()?;
        if !meta.is_file() {
            bail!("'{}' is not a regular file", path.display());
        }
        use std::os::unix::fs::PermissionsExt;
        let _ = f.set_permissions(std::fs::Permissions::from_mode(mode));
        Ok(f)
    }
    #[cfg(not(unix))]
    {
        let _ = mode;
        let mut opts = OpenOptions::new();
        opts.write(true).create(true);
        if append {
            opts.append(true);
        }
        if truncate {
            opts.truncate(true);
        }
        Ok(opts.open(path)?)
    }
}

fn contains_control_chars(s: &str) -> bool {
    s.chars().any(|c| c.is_control())
}

fn has_shell_metachar(s: &str) -> bool {
    s.chars().any(|c| {
        matches!(
            c,
            ';' | '|' | '&' | '$' | '`' | '>' | '<' | '(' | ')' | '{' | '}' | '\n' | '\r' | '\0'
        )
    })
}

fn normalize_host_display(host: &str) -> String {
    let trimmed = host.trim();
    if trimmed.contains(':') && !trimmed.starts_with('[') {
        format!("[{}]", trimmed)
    } else {
        trimmed.to_string()
    }
}

pub fn should_sync_fallback_endpoint(host: &str, port: u16) -> Option<String> {
    let url = format!("http://{}:{}/v1", normalize_host_display(host), port);
    if is_strict_loopback_url(&url) {
        Some(url)
    } else {
        None
    }
}

fn build_install_hint(models_dir: &Path) -> String {
    format!(
        "Zero-bloat mode: MinHarness APK does not bundle llama.cpp C++. Place an external ARM64 `llama-server` binary in `/data/local/tmp/minharness/bin/llama-server` (or Termux `pkg install llama-cpp`), and put quantized `.gguf` models in `{}`.",
        models_dir.display()
    )
}

fn matches_command_args(argv: &[&str], expected_binary: &str) -> bool {
    let Some(first) = argv.first().map(|s| s.trim()).filter(|s| !s.is_empty()) else {
        return false;
    };
    if first == expected_binary {
        return true;
    }
    let first_base = Path::new(first)
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or(first);
    if is_script_interpreter_basename(first_base) {
        if let Some(second) = argv.get(1).map(|s| s.trim()) {
            if second == expected_binary {
                return true;
            }
        }
    }
    false
}

fn matches_ps_command_line(cmdline: &str, expected_binary: &str) -> bool {
    let trimmed = cmdline.trim();
    if trimmed.is_empty() || expected_binary.is_empty() {
        return false;
    }
    if trimmed == expected_binary
        || trimmed
            .strip_prefix(expected_binary)
            .map(|rest| rest.starts_with(char::is_whitespace))
            .unwrap_or(false)
    {
        return true;
    }
    if let Some((first, rest)) = trimmed.split_once(char::is_whitespace) {
        let first_base = Path::new(first)
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or(first);
        if is_script_interpreter_basename(first_base) {
            let after_ws = rest.trim_start();
            if after_ws == expected_binary
                || after_ws
                    .strip_prefix(expected_binary)
                    .map(|tail| tail.starts_with(char::is_whitespace))
                    .unwrap_or(false)
            {
                return true;
            }
        }
    }
    false
}

fn is_pid_matching_binary(pid: u32, expected_binary: &str) -> bool {
    if pid == 0 || pid == std::process::id() || expected_binary.trim().is_empty() {
        return false;
    }
    #[cfg(unix)]
    {
        let alive = unsafe { libc::kill(pid as libc::pid_t, 0) } == 0
            || std::io::Error::last_os_error().raw_os_error() == Some(libc::EPERM);
        if !alive {
            return false;
        }
        // Prefer canonical /proc/<pid>/exe on Linux/Android for exact binary identity.
        let proc_exe = format!("/proc/{}/exe", pid);
        if let Ok(exe_path) = std::fs::read_link(&proc_exe) {
            if exe_path == Path::new(expected_binary) {
                return true;
            }
        }
        // Fall back to NUL-delimited /proc/<pid>/cmdline checking exact argv[0] (or argv[1] for #! scripts).
        let proc_cmdline = format!("/proc/{}/cmdline", pid);
        if let Ok(bytes) = std::fs::read(&proc_cmdline) {
            let cmdline = String::from_utf8_lossy(&bytes);
            let argv: Vec<&str> = cmdline.split('\0').filter(|s| !s.is_empty()).collect();
            return matches_command_args(&argv, expected_binary);
        }
        // macOS fallback via `ps -p <pid> -o command=` (no shell, exact full-path match only).
        if let Ok(out) = std::process::Command::new("ps")
            .args(["-p", &pid.to_string(), "-o", "command="])
            .output()
        {
            if out.status.success() {
                let cmdline = String::from_utf8_lossy(&out.stdout);
                return matches_ps_command_line(&cmdline, expected_binary);
            }
        }
        false
    }
    #[cfg(not(unix))]
    {
        let _ = expected_binary;
        false
    }
}

async fn stop_child_gracefully(child: &mut Child, pid: u32) -> Option<i32> {
    #[cfg(unix)]
    if pid > 0 {
        unsafe {
            libc::kill(pid as libc::pid_t, libc::SIGTERM);
        }
    }
    let deadline = tokio::time::Instant::now() + STOP_GRACE_TIMEOUT;
    loop {
        match child.try_wait() {
            Ok(Some(st)) => return st.code(),
            Ok(None) => {
                if tokio::time::Instant::now() >= deadline {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
            Err(_) => break,
        }
    }
    let _ = child.kill().await;
    child.wait().await.ok().and_then(|s| s.code())
}

async fn stop_detached_pid_gracefully(pid: u32, expected_binary: &str) {
    #[cfg(unix)]
    {
        if !is_pid_matching_binary(pid, expected_binary) {
            return;
        }
        unsafe {
            libc::kill(pid as libc::pid_t, libc::SIGTERM);
        }
        let deadline = tokio::time::Instant::now() + STOP_GRACE_TIMEOUT;
        while tokio::time::Instant::now() < deadline {
            if !is_pid_matching_binary(pid, expected_binary) {
                return;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        if is_pid_matching_binary(pid, expected_binary) {
            unsafe {
                libc::kill(pid as libc::pid_t, libc::SIGKILL);
            }
        }
    }
    #[cfg(not(unix))]
    {
        let _ = (pid, expected_binary);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("mh_llm_{}_{}", tag, uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn write_gguf(path: &Path, payload: &[u8]) {
        if let Some(p) = path.parent() {
            std::fs::create_dir_all(p).unwrap();
        }
        let mut bytes = GGUF_MAGIC.to_vec();
        bytes.extend_from_slice(payload);
        std::fs::write(path, bytes).unwrap();
    }

    #[cfg(unix)]
    fn write_mock_llama_server(path: &Path) {
        use std::os::unix::fs::PermissionsExt;
        let script = r#"#!/usr/bin/env python3
import json, os, signal, sys
from http.server import BaseHTTPRequestHandler, HTTPServer

args = sys.argv[1:]
def opt(name, default):
    if name in args:
        idx = args.index(name)
        if idx + 1 < len(args):
            return args[idx + 1]
    return default

host = opt("--host", "127.0.0.1")
port = int(opt("--port", "18089"))
model = opt("-m", "")
api_key = os.environ.get("LLAMA_API_KEY", "")

class H(BaseHTTPRequestHandler):
    def log_message(self, fmt, *a):
        pass
    def do_GET(self):
        if api_key and self.headers.get("Authorization") != f"Bearer {api_key}":
            self.send_response(401)
            self.end_headers()
            return
        if self.path.endswith("/models"):
            body = json.dumps({"data": [{"id": os.path.basename(model)}]}).encode()
            self.send_response(200)
            self.send_header("Content-Type", "application/json")
            self.send_header("Content-Length", str(len(body)))
            self.end_headers()
            self.wfile.write(body)
        else:
            self.send_response(404)
            self.end_headers()

srv = HTTPServer((host, port), H)
def handle_term(signum, frame):
    raise SystemExit(0)
signal.signal(signal.SIGTERM, handle_term)
print(f"mock-llama-server listening on {host}:{port} model={os.path.basename(model)} argv={args}", flush=True)
try:
    srv.serve_forever()
except SystemExit:
    pass
"#;
        std::fs::write(path, script).unwrap();
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
    }

    #[test]
    fn rejects_path_traversal_non_gguf_and_bad_magic() {
        let root = temp_dir("paths");
        let models = root.join("models");
        std::fs::create_dir_all(&models).unwrap();
        write_gguf(&models.join("qwen2.5-3b.gguf"), b"\x03\x00\x00\x00test");
        write_gguf(&models.join("sub/tiny.GGUF"), b"\x03\x00\x00\x00sub");
        std::fs::write(models.join("not_model.bin"), b"GGUFfake").unwrap();
        std::fs::write(models.join("bad_magic.gguf"), b"NOTGGUF").unwrap();
        std::fs::write(root.join("outside.gguf"), b"GGUFout").unwrap();

        let canon_models = validate_models_dir(&models, false).unwrap();

        // Valid paths
        let (_, rel1) = resolve_model_path_strict(&canon_models, "qwen2.5-3b.gguf", true).unwrap();
        assert_eq!(rel1, "qwen2.5-3b.gguf");
        let (_, rel2) = resolve_model_path_strict(&canon_models, "sub/tiny.GGUF", true).unwrap();
        assert_eq!(rel2, "sub/tiny.GGUF");

        // Traversal, absolute, backslash, non-.gguf, injection chars
        for bad in [
            "",
            "../outside.gguf",
            "sub/../../outside.gguf",
            "/etc/passwd",
            "/tmp/a.gguf",
            "..\\outside.gguf",
            "sub\\tiny.GGUF",
            "not_model.bin",
            "notes.txt",
            "model.gguf.sh",
            ".gguf",
            "a;rm.gguf",
            "$(id).gguf",
            "a\0b.gguf",
        ] {
            assert!(
                resolve_model_path_strict(&canon_models, bad, false).is_err(),
                "expected rejection for '{}'",
                bad
            );
        }

        // Bad magic header fails when require_magic=true
        assert!(resolve_model_path_strict(&canon_models, "bad_magic.gguf", false).is_ok());
        assert!(resolve_model_path_strict(&canon_models, "bad_magic.gguf", true).is_err());

        let scan = scan_models_dir(&models, Some("qwen2.5-3b.gguf"));
        assert!(scan.exists);
        assert_eq!(scan.models.len(), 3);
        let bad_entry = scan
            .models
            .iter()
            .find(|m| m.relative_path == "bad_magic.gguf")
            .unwrap();
        assert!(!bad_entry.gguf_magic_ok);

        let _ = std::fs::remove_dir_all(&root);
    }

    #[cfg(unix)]
    #[test]
    fn rejects_symlinks_for_models_dir_model_files_binary_and_logs() {
        use std::os::unix::fs::{symlink, PermissionsExt};
        let root = temp_dir("symlinks");
        let real_models = root.join("real_models");
        std::fs::create_dir_all(&real_models).unwrap();
        let outside = root.join("outside.gguf");
        write_gguf(&outside, b"\x03\x00\x00\x00");

        let link_dir = root.join("link_models");
        symlink(&real_models, &link_dir).unwrap();
        assert!(validate_models_dir(&link_dir, false).is_err());

        let link_model = real_models.join("evil.gguf");
        symlink(&outside, &link_model).unwrap();
        let canon_models = validate_models_dir(&real_models, false).unwrap();
        assert!(resolve_model_path_strict(&canon_models, "evil.gguf", false).is_err());

        let sub_target = root.join("sub_outside");
        std::fs::create_dir_all(&sub_target).unwrap();
        write_gguf(&sub_target.join("nested.gguf"), b"\x03\x00\x00\x00");
        symlink(&sub_target, real_models.join("sublink")).unwrap();
        assert!(resolve_model_path_strict(&canon_models, "sublink/nested.gguf", false).is_err());

        let scan = scan_models_dir(&real_models, None);
        assert_eq!(scan.models.len(), 0);
        assert!(scan.skipped_invalid >= 2);

        // Binary symlink and forbidden shell interpreters rejected
        let real_bin = root.join("mock-llama-server");
        std::fs::write(&real_bin, b"#!/bin/sh\n").unwrap();
        std::fs::set_permissions(&real_bin, std::fs::Permissions::from_mode(0o755)).unwrap();
        let link_bin = root.join("llama-link");
        symlink(&real_bin, &link_bin).unwrap();
        assert!(resolve_binary_path(&link_bin.display().to_string()).is_err());
        assert!(resolve_binary_path("/bin/sh").is_err());
        assert!(resolve_binary_path("/bin/bash").is_err());

        // Non-executable binary rejected
        let non_exec = root.join("non-exec-llama");
        std::fs::write(&non_exec, b"binary").unwrap();
        std::fs::set_permissions(&non_exec, std::fs::Permissions::from_mode(0o644)).unwrap();
        assert!(resolve_binary_path(&non_exec.display().to_string()).is_err());

        // Log symlink rejected
        let mgr = LocalLlmManager::new(&root);
        mgr.ensure_state_dir().unwrap();
        let secret = root.join("secret.txt");
        std::fs::write(&secret, b"top-secret").unwrap();
        symlink(&secret, mgr.log_file()).unwrap();
        assert!(mgr.read_log_tail(1024).is_err());

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn enforces_loopback_binding_port_range_and_extra_args_allowlist() {
        assert_eq!(validate_bind_host("127.0.0.1", false).unwrap(), "127.0.0.1");
        assert_eq!(validate_bind_host("localhost", false).unwrap(), "127.0.0.1");
        assert_eq!(validate_bind_host("[::1]", false).unwrap(), "::1");
        assert!(validate_bind_host("0.0.0.0", false).is_err());
        assert!(validate_bind_host("192.168.1.20", false).is_err());
        assert!(validate_bind_host("::", false).is_err());
        assert!(validate_bind_host("127.0.0.1;id", true).is_err());
        assert_eq!(validate_bind_host("0.0.0.0", true).unwrap(), "0.0.0.0");

        assert!(validate_port(80).is_err());
        assert!(validate_port(1023).is_err());
        assert!(validate_port(1024).is_ok());
        assert!(validate_port(8080).is_ok());

        let ok_args = vec![
            "--flash-attn".into(),
            "--mlock".into(),
            "--n-predict".into(),
            "512".into(),
            "--temp=0.7".into(),
            "--cache-type-k=q8_0".into(),
            "--alias".into(),
            "local-qwen:3b".into(),
        ];
        assert_eq!(validate_extra_args(&ok_args).unwrap().len(), 10);

        for bad_args in [
            vec!["--host".into(), "0.0.0.0".into()],
            vec!["--port=9999".into()],
            vec!["-m".into(), "/etc/passwd".into()],
            vec!["--model=/etc/passwd".into()],
            vec!["--api-key-file".into(), "/etc/shadow".into()],
            vec!["--log-file".into(), "/tmp/pwn".into()],
            vec!["--lora".into(), "/tmp/x".into()],
            vec!["--temp".into(), "9.5".into()],
            vec!["--cache-type-k=bad".into()],
            vec!["--alias".into(), "a;id".into()],
            vec!["--unknown".into()],
            vec!["$(whoami)".into()],
            vec!["--mlock=1".into()],
        ] {
            assert!(
                validate_extra_args(&bad_args).is_err(),
                "expected extra_args rejection for {:?}",
                bad_args
            );
        }

        let cfg = LocalLlmConfig {
            host: "127.0.0.1".into(),
            port: 8081,
            ctx_size: 2048,
            threads: 2,
            gpu_layers: 0,
            batch_size: 256,
            api_key: "super-secret-key".into(),
            extra_args: vec!["--flash-attn".into()],
            ..Default::default()
        };
        let argv = build_launch_args(&cfg, Path::new("/tmp/m.gguf")).unwrap();
        assert!(argv.contains(&"-m".to_string()));
        assert!(!argv.iter().any(|a| a.contains("super-secret-key")));
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn full_mock_engine_lifecycle_probe_and_delete_protection() {
        let root = temp_dir("lifecycle");
        let models = root.join("models");
        std::fs::create_dir_all(&models).unwrap();
        write_gguf(&models.join("demo.gguf"), b"\x03\x00\x00\x00hello");

        let bin = root.join("mock-llama-server");
        write_mock_llama_server(&bin);

        // Pick an ephemeral free localhost port.
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        drop(listener);

        let cfg = LocalLlmConfig {
            binary_path: bin.display().to_string(),
            models_dir: models.display().to_string(),
            selected_model: "demo.gguf".into(),
            host: "127.0.0.1".into(),
            port,
            api_key: "local-test-secret".into(),
            ..Default::default()
        };
        let mgr = LocalLlmManager::new(&root);
        let cache = LocalHealthCache::new();
        let fb = LocalFallbackConfig::default();

        let st = mgr.start(&cfg, &root, None, false).await.unwrap();
        assert!(st.running);
        assert!(st.pid.unwrap_or(0) > 0);
        assert_eq!(st.active_model.as_deref(), Some("demo.gguf"));
        assert!(st.config.has_api_key);

        // Wait briefly for python mock server to accept HTTP.
        let mut healthy = false;
        for _ in 0..20 {
            let p = mgr.probe(&cfg, &fb, &cache, true).await;
            if p.healthy {
                assert_eq!(p.models, vec!["demo.gguf"]);
                healthy = true;
                break;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        assert!(
            healthy,
            "mock engine failed /models probe: {:?}",
            mgr.read_log_tail(2048)
        );

        // API key must NOT appear in argv logged by mock server.
        let log_tail = mgr.read_log_tail(4096).unwrap();
        assert!(
            !log_tail.contains("local-test-secret"),
            "API key leaked into argv!"
        );

        // Stop cleanly, then delete succeeds.
        assert!(mgr.delete_model(&cfg, &root, "demo.gguf").await.is_err());

        let (stopped, pid, _) = mgr.stop().await.unwrap();
        assert!(stopped);
        assert!(pid.is_some());
        let st_after = mgr.status(&cfg, &root, &fb, &cache, false).await;
        assert!(!st_after.running);

        let deleted = mgr.delete_model(&cfg, &root, "demo.gguf").await.unwrap();
        assert_eq!(deleted, "demo.gguf");
        assert!(!models.join("demo.gguf").exists());

        let _ = std::fs::remove_dir_all(&root);
    }

    #[cfg(unix)]
    #[test]
    fn hardening_pid_match_log_redaction_permissions_and_versioned_interpreters() {
        use std::os::unix::fs::PermissionsExt;

        // 1. Versioned interpreter names and flag-shaped --alias must be rejected
        assert!(check_forbidden_binary_basename(Path::new("/usr/bin/python3.12")).is_err());
        assert!(check_forbidden_binary_basename(Path::new("/usr/bin/perl5")).is_err());
        assert!(check_forbidden_binary_basename(Path::new("/usr/bin/curl")).is_err());
        assert!(validate_extra_args(&["--alias".into(), "-m".into()]).is_err());

        // 2. PID matcher must reject self PID and unrelated commands only mentioning the basename
        assert!(!is_pid_matching_binary(
            std::process::id(),
            "/usr/bin/llama-server"
        ));
        assert!(!matches_command_args(
            &["grep", "llama-server", "/tmp/log"],
            "/opt/bin/llama-server"
        ));
        assert!(!matches_command_args(
            &["/usr/bin/python3", "/tmp/other.py", "/opt/bin/llama-server"],
            "/opt/bin/llama-server"
        ));
        assert!(matches_command_args(
            &["/opt/bin/llama-server", "-m", "a.gguf"],
            "/opt/bin/llama-server"
        ));
        assert!(matches_command_args(
            &[
                "/usr/bin/python3",
                "/tmp/a b/mock-llama-server",
                "-m",
                "a.gguf"
            ],
            "/tmp/a b/mock-llama-server"
        ));
        assert!(!matches_ps_command_line(
            "grep /opt/bin/llama-server notes.txt",
            "/opt/bin/llama-server"
        ));
        assert!(matches_ps_command_line(
            "/usr/bin/python3 /tmp/a b/mock-llama-server -m a.gguf",
            "/tmp/a b/mock-llama-server"
        ));
        assert!(matches_ps_command_line(
            "/tmp/a b/mock-llama-server -m a.gguf",
            "/tmp/a b/mock-llama-server"
        ));

        // 3. Log permissions tightened to 0600 and configured secret + sk-* tokens redacted
        let root = temp_dir("redact");
        let mgr = LocalLlmManager::new(&root);
        mgr.ensure_state_dir().unwrap();
        std::fs::write(mgr.log_file(), b"old").unwrap();
        std::fs::set_permissions(mgr.log_file(), std::fs::Permissions::from_mode(0o644)).unwrap();
        {
            use std::io::Write;
            let mut f = open_write_nofollow(&mgr.log_file(), false, true, 0o600).unwrap();
            writeln!(
                f,
                "key=custom-local-secret-999 token=sk-1234567890abcdefghijklmnop"
            )
            .unwrap();
        }
        let mode = std::fs::symlink_metadata(mgr.log_file())
            .unwrap()
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(mode, 0o600);
        let redacted = mgr
            .read_log_tail_redacted(1024, Some("custom-local-secret-999"))
            .unwrap();
        assert!(!redacted.contains("custom-local-secret-999"));
        assert!(!redacted.contains("sk-1234567890abcdefghijklmnop"));
        assert!(redacted.contains("[REDACTED]"));

        let _ = std::fs::remove_dir_all(&root);
    }
}
