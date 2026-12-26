use anyhow::{anyhow, Context, Result};
use mh_android::{DevConfig, DeviceConfig, TextInputMode, TransportMode};
use mh_core::{AgentConfig, HarnessProfile};
use mh_model::{default_provider_profiles, ModelConfig, ProviderProfile};
use mh_policy::{PolicyConfig, PolicyMode};
use serde::{Deserialize, Serialize};
use std::net::{IpAddr, SocketAddr};
use std::path::{Path, PathBuf};

pub const DEFAULT_SERVER_HOST: &str = "127.0.0.1";
pub const DEFAULT_SERVER_PORT: u16 = 18080;
pub const MIN_CUSTOM_PORT: u16 = 1024;
pub const MAX_CUSTOM_PORT: u16 = 65535;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AppConfig {
    #[serde(default)]
    pub model: ModelConfigFile,
    #[serde(default)]
    pub providers: Vec<ProviderProfile>,
    #[serde(default)]
    pub device: DeviceConfigFile,
    #[serde(default)]
    pub agent: AgentConfigFile,
    #[serde(default)]
    pub policy: PolicyConfigFile,
    #[serde(default)]
    pub server: ServerConfigFile,
    #[serde(default)]
    pub dev: DevConfigFile,
    #[serde(default)]
    pub local_fallback: LocalFallbackConfigFile,
    #[serde(default)]
    pub local_llm: crate::local_llm::LocalLlmConfig,
}

impl Default for AppConfig {
    fn default() -> Self {
        let mut cfg = Self {
            model: ModelConfigFile::default(),
            providers: default_provider_profiles(),
            device: DeviceConfigFile::default(),
            agent: AgentConfigFile::default(),
            policy: PolicyConfigFile::default(),
            server: ServerConfigFile::default(),
            dev: DevConfigFile::default(),
            local_fallback: LocalFallbackConfigFile::default(),
            local_llm: crate::local_llm::LocalLlmConfig::default(),
        };
        cfg.model.active_provider = "deepseek".to_string();
        cfg
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct ModelConfigFile {
    /// Active provider profile ID matching one entry in `[[providers]]`.
    pub active_provider: String,
    pub base_url: String,
    pub model: String,
    pub api_key: String,
    pub reasoning_effort: String,
    pub provider_dialect: String,
    pub temperature: f32,
    pub max_tokens: u32,
    pub timeout_secs: u64,
}

impl Default for ModelConfigFile {
    fn default() -> Self {
        let d = ModelConfig::default();
        Self {
            active_provider: "deepseek".to_string(),
            base_url: d.base_url,
            model: d.model,
            api_key: d.api_key,
            reasoning_effort: d.reasoning_effort,
            provider_dialect: d.provider_dialect,
            temperature: d.temperature,
            max_tokens: d.max_tokens,
            timeout_secs: d.timeout_secs,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct DeviceConfigFile {
    pub transport: TransportMode,
    pub serial: String,
    pub adb_path: String,
    pub use_root: bool,
    pub text_input: TextInputMode,
    pub capture_screenshots: bool,
    pub enable_dex_bridge: bool,
    pub command_timeout_secs: u64,
    pub github_proxy: String,
}

impl Default for DeviceConfigFile {
    fn default() -> Self {
        let d = DeviceConfig::default();
        Self {
            transport: d.transport,
            serial: String::new(),
            adb_path: detect_adb_path(),
            use_root: d.use_root,
            text_input: d.text_input,
            capture_screenshots: d.capture_screenshots,
            enable_dex_bridge: d.enable_dex_bridge,
            command_timeout_secs: d.command_timeout_secs,
            github_proxy: String::new(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct AgentConfigFile {
    pub profile: HarnessProfile,
    pub observe_mode: mh_core::ObserveMode,
    pub max_steps: u32,
    pub settle_delay_ms: u64,
    pub stuck_threshold: u32,
    pub include_shell_tool: bool,
    pub enable_vision: bool,
    pub enable_streaming: bool,
    pub enable_skills: bool,
    pub skills_dir: String,
    pub enable_memory: bool,
    pub memory_dir: String,
    pub max_inline_tool_chars: usize,
    pub subagent_model: String,
    pub max_context_chars: usize,
    pub max_prompt_tokens: u64,
    pub max_sessions: usize,
    pub data_dir: String,
    pub web_search_provider: String,
    pub web_search_api_key: String,
    pub web_search_endpoint: String,
    pub vision_model: String,
    pub planner_model: String,
    pub executor_model: String,
    pub enable_som_overlay: bool,
}

impl Default for AgentConfigFile {
    fn default() -> Self {
        let d = AgentConfig::default();
        Self {
            profile: d.profile,
            observe_mode: d.observe_mode,
            max_steps: d.max_steps,
            settle_delay_ms: d.settle_delay_ms,
            stuck_threshold: d.stuck_threshold,
            include_shell_tool: d.include_shell_tool,
            enable_vision: d.enable_vision,
            enable_streaming: d.enable_streaming,
            enable_skills: d.enable_skills,
            skills_dir: String::new(),
            enable_memory: d.enable_memory,
            memory_dir: String::new(),
            max_inline_tool_chars: d.max_inline_tool_chars,
            subagent_model: d.subagent_model,
            max_context_chars: d.max_context_chars,
            max_prompt_tokens: d.max_prompt_tokens,
            max_sessions: d.max_sessions,
            data_dir: "./trajectories".to_string(),
            web_search_provider: String::new(),
            web_search_api_key: String::new(),
            web_search_endpoint: String::new(),
            vision_model: String::new(),
            planner_model: String::new(),
            executor_model: String::new(),
            enable_som_overlay: d.enable_som_overlay,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct PolicyConfigFile {
    pub mode: PolicyMode,
    pub enable_volume_killswitch: bool,
    pub full_auto_protect_payments: bool,
    pub extra_sensitive_keywords: Vec<String>,
    pub extra_sensitive_packages: Vec<String>,
    pub privacy_blocked_packages: Vec<String>,
    pub redact_pii_before_llm: bool,
    pub allow_calendar_read: bool,
    pub allow_contacts_read: bool,
    pub allow_local_docs_read: bool,
    pub local_docs_allowlist: Vec<String>,
}

impl Default for PolicyConfigFile {
    fn default() -> Self {
        Self {
            mode: PolicyMode::SafeGui,
            enable_volume_killswitch: true,
            full_auto_protect_payments: true,
            extra_sensitive_keywords: Vec::new(),
            extra_sensitive_packages: Vec::new(),
            privacy_blocked_packages: mh_policy::default_privacy_blocked_packages(),
            redact_pii_before_llm: false,
            allow_calendar_read: true,
            allow_contacts_read: true,
            allow_local_docs_read: true,
            local_docs_allowlist: mh_android::local_docs::default_local_docs_allowlist(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct ServerConfigFile {
    pub bind: String,
    pub auth_token: String,
    /// Enable optional HTTPS/WSS via tokio-rustls (default false = pure local HTTP zero-config).
    pub tls_enabled: bool,
    /// Optional path to PEM certificate chain. Empty + tls_self_signed = auto-generate under <data_dir>/tls/.
    pub tls_cert_path: String,
    /// Optional path to PEM private key (PKCS#8 / SEC1 / PKCS#1).
    pub tls_key_path: String,
    /// When tls_enabled=true and cert/key paths are empty, auto-generate an offline P-256 self-signed cert.
    pub tls_self_signed: bool,
    /// Extra DNS names or IPs embedded as SANs in auto-generated self-signed certs (e.g. Tailscale MagicDNS).
    pub tls_extra_sans: Vec<String>,
    /// Explicit switch: allow RFC 1918 / ULA private LAN origins (default false = localhost only).
    pub allow_lan_origins: bool,
    /// Explicit switch: allow Tailscale (100.64.0.0/10, fd7a:115c:a1e0::/48, *.ts.net) origins (default false).
    pub allow_tailscale_origins: bool,
    /// Explicit switch: allow WireGuard/VPN origins matching `wireguard_cidrs` (default false).
    pub allow_wireguard_origins: bool,
    /// Explicit CIDRs trusted when `allow_wireguard_origins=true` (e.g. ["10.8.0.0/24"]).
    pub wireguard_cidrs: Vec<String>,
    /// Explicit exact Origin allowlist (canonical scheme://host[:port]).
    pub allowed_origins: Vec<String>,
    /// Legacy compatibility flag: allow master `auth_token` in URL `?token=` query strings (default false).
    pub allow_legacy_query_token: bool,
}

impl Default for ServerConfigFile {
    fn default() -> Self {
        Self {
            bind: format!("{}:{}", DEFAULT_SERVER_HOST, DEFAULT_SERVER_PORT),
            auth_token: String::new(),
            tls_enabled: false,
            tls_cert_path: String::new(),
            tls_key_path: String::new(),
            tls_self_signed: true,
            tls_extra_sans: Vec::new(),
            allow_lan_origins: false,
            allow_tailscale_origins: false,
            allow_wireguard_origins: false,
            wireguard_cidrs: Vec::new(),
            allowed_origins: Vec::new(),
            allow_legacy_query_token: false,
        }
    }
}

fn parse_env_bool(name: &str) -> Option<bool> {
    let raw = std::env::var(name).ok()?;
    match raw.trim().to_ascii_lowercase().as_str() {
        "1" | "true" | "yes" | "on" => Some(true),
        "0" | "false" | "no" | "off" => Some(false),
        _ => None,
    }
}

/// Split a `host:port` or `[ipv6]:port` bind string into `(host, port)` with safe defaults.
pub fn parse_bind_host_port(bind: &str) -> (String, u16) {
    let trimmed = bind.trim();
    if let Ok(addr) = trimmed.parse::<SocketAddr>() {
        return (addr.ip().to_string(), addr.port());
    }
    if let Some((h, p_str)) = trimmed.rsplit_once(':') {
        let host = h.trim().trim_start_matches('[').trim_end_matches(']');
        if let Ok(port) = p_str.trim().parse::<u16>() {
            return (
                if host.is_empty() {
                    DEFAULT_SERVER_HOST.to_string()
                } else {
                    host.to_string()
                },
                port,
            );
        }
    }
    (DEFAULT_SERVER_HOST.to_string(), DEFAULT_SERVER_PORT)
}

/// Format an `IpAddr` and port into a canonical `SocketAddr` string (bracketing IPv6).
pub fn format_bind_addr(ip: IpAddr, port: u16) -> String {
    SocketAddr::new(ip, port).to_string()
}

/// Validate and normalize a custom daemon bind address and/or port (`1024..=65535`).
/// - If `raw_bind` is given (`host:port`, `[::1]:port`, or bare `host`/`ip` when combined with `raw_port`), validates IP + port.
/// - If only `raw_port` is given, preserves the IP host from `fallback_bind`.
pub fn validate_server_bind(
    raw_bind: Option<&str>,
    raw_port: Option<u16>,
    fallback_bind: &str,
) -> Result<String> {
    let (fallback_host, fallback_port) = parse_bind_host_port(fallback_bind);

    let (host_str, mut port) = match raw_bind.map(str::trim).filter(|s| !s.is_empty()) {
        Some(raw) => {
            if let Ok(sa) = raw.parse::<SocketAddr>() {
                (sa.ip().to_string(), sa.port())
            } else if let Ok(ip) = raw
                .trim_start_matches('[')
                .trim_end_matches(']')
                .parse::<IpAddr>()
            {
                (ip.to_string(), fallback_port)
            } else if let Some((h, p_str)) = raw.rsplit_once(':') {
                let host_clean = h.trim().trim_start_matches('[').trim_end_matches(']');
                let parsed_port: u16 = p_str.trim().parse().map_err(|_| {
                    anyhow!("invalid server port '{}' in bind '{}'", p_str.trim(), raw)
                })?;
                (host_clean.to_string(), parsed_port)
            } else {
                return Err(anyhow!(
                    "invalid bind address '{}' (expected e.g. 127.0.0.1:18080 or 0.0.0.0:28080)",
                    raw
                ));
            }
        }
        None => (fallback_host, fallback_port),
    };

    if let Some(p) = raw_port {
        port = p;
    }

    if port < MIN_CUSTOM_PORT {
        return Err(anyhow!(
            "server port {} out of allowed range ({}..={})",
            port,
            MIN_CUSTOM_PORT,
            MAX_CUSTOM_PORT
        ));
    }

    let ip: IpAddr = host_str.parse().map_err(|_| {
        anyhow!(
            "invalid bind IP '{}' (expected 127.0.0.1, 0.0.0.0, ::1, or valid IP)",
            host_str
        )
    })?;

    Ok(format_bind_addr(ip, port))
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct DevConfigFile {
    pub enabled: bool,
    pub sdk_dir: String,
    pub projects_dir: String,
    pub build_timeout_secs: u64,
    pub sdk_github_repo: String,
}

impl Default for DevConfigFile {
    fn default() -> Self {
        let d = DevConfig::default();
        Self {
            enabled: true,
            sdk_dir: d.sdk_dir,
            projects_dir: d.projects_dir,
            build_timeout_secs: d.build_timeout_secs,
            sdk_github_repo: d.sdk_github_repo,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct LocalFallbackConfigFile {
    pub enabled: bool,
    pub endpoint_url: String,
    pub model: String,
    pub api_key: String,
    pub timeout_secs: u64,
    pub probe_timeout_ms: u64,
    pub health_cache_ttl_secs: u64,
    pub failure_threshold: u32,
    pub offline_only: bool,
    pub privacy_force_local: bool,
}

impl Default for LocalFallbackConfigFile {
    fn default() -> Self {
        let d = mh_core::LocalFallbackConfig::default();
        Self {
            enabled: d.enabled,
            endpoint_url: d.endpoint_url,
            model: d.model,
            api_key: d.api_key,
            timeout_secs: d.timeout_secs,
            probe_timeout_ms: d.probe_timeout_ms,
            health_cache_ttl_secs: d.health_cache_ttl_secs,
            failure_threshold: d.failure_threshold,
            offline_only: d.offline_only,
            privacy_force_local: d.privacy_force_local,
        }
    }
}

impl AppConfig {
    pub fn load(path: Option<&Path>) -> Result<Self> {
        let mut cfg = if let Some(p) = path {
            let text = std::fs::read_to_string(p)
                .with_context(|| format!("failed to read config file {}", p.display()))?;
            toml::from_str::<AppConfig>(&text)
                .with_context(|| format!("failed to parse TOML in {}", p.display()))?
        } else {
            let default_path = Path::new("minharness.toml");
            if default_path.exists() {
                let text = std::fs::read_to_string(default_path)?;
                toml::from_str::<AppConfig>(&text)?
            } else {
                AppConfig::default()
            }
        };

        cfg.reconcile_providers();

        // Provider-specific environment variables (only fill if empty in config)
        let env_pairs = [
            ("deepseek", "DEEPSEEK_API_KEY"),
            ("codex", "OPENAI_API_KEY"),
            ("openai", "OPENAI_API_KEY"),
            ("anthropic", "ANTHROPIC_API_KEY"),
            ("gemini", "GEMINI_API_KEY"),
            ("gemini", "GOOGLE_API_KEY"),
            ("openrouter", "OPENROUTER_API_KEY"),
        ];
        for (pid, var_name) in env_pairs {
            if let Ok(val) = std::env::var(var_name) {
                let trimmed = val.trim();
                if !trimmed.is_empty() {
                    if let Some(p) = cfg.providers.iter_mut().find(|p| p.id == pid) {
                        if p.api_key.trim().is_empty() {
                            p.api_key = trimmed.to_string();
                        }
                    }
                }
            }
        }

        if let Ok(prov) = std::env::var("MH_PROVIDER") {
            let t = prov.trim();
            if !t.is_empty() && cfg.providers.iter().any(|p| p.id == t) {
                cfg.model.active_provider = t.to_string();
                cfg.sync_legacy_from_active(false);
            }
        }

        // Legacy MH_* overrides apply to active provider
        if let Ok(k) = std::env::var("MH_API_KEY") {
            let trimmed = k.trim().to_string();
            if !trimmed.is_empty() {
                cfg.model.api_key = trimmed.clone();
                if let Some(p) = cfg.active_provider_mut() {
                    p.api_key = trimmed;
                }
            }
        }
        if let Ok(u) = std::env::var("MH_BASE_URL") {
            let trimmed = u.trim().to_string();
            if !trimmed.is_empty() {
                cfg.model.base_url = trimmed.clone();
                if let Some(p) = cfg.active_provider_mut() {
                    p.base_url = trimmed;
                }
            }
        }
        if let Ok(m) = std::env::var("MH_MODEL") {
            if !m.trim().is_empty() {
                cfg.model.model = m.trim().to_string();
            }
        }
        if let Ok(re) = std::env::var("MH_REASONING_EFFORT") {
            if !re.trim().is_empty() {
                cfg.model.reasoning_effort = mh_model::normalize_reasoning_effort(&re).to_string();
            }
        }
        if let Ok(d) = std::env::var("MH_PROVIDER_DIALECT") {
            if !d.trim().is_empty() {
                cfg.model.provider_dialect = mh_model::normalize_provider_dialect(&d).to_string();
            }
        }
        if let Ok(t) = std::env::var("MH_TRANSPORT") {
            match t.to_lowercase().as_str() {
                "local" => cfg.device.transport = TransportMode::Local,
                "adb" => cfg.device.transport = TransportMode::Adb,
                _ => {}
            }
        }
        if let Ok(s) = std::env::var("MH_SERIAL") {
            cfg.device.serial = s;
        }
        if let Ok(p) = std::env::var("MH_GITHUB_PROXY") {
            if !p.trim().is_empty() {
                cfg.device.github_proxy = p;
            }
        }
        if let Ok(d) = std::env::var("MH_DATA_DIR") {
            if !d.trim().is_empty() {
                cfg.agent.data_dir = d;
            }
        }
        if let Ok(sd) = std::env::var("MH_SKILLS_DIR") {
            if !sd.trim().is_empty() {
                cfg.agent.skills_dir = sd;
            }
        }
        if let Ok(prof) = std::env::var("MH_PROFILE") {
            if let Some(parsed) = HarnessProfile::parse(&prof) {
                cfg.agent.profile = parsed;
            }
        }
        if let Ok(md) = std::env::var("MH_MEMORY_DIR") {
            if !md.trim().is_empty() {
                cfg.agent.memory_dir = md;
            }
        }
        if let Ok(pm) = std::env::var("MH_PLANNER_MODEL") {
            if !pm.trim().is_empty() {
                cfg.agent.planner_model = pm.trim().to_string();
            }
        }
        if let Ok(em) = std::env::var("MH_EXECUTOR_MODEL") {
            if !em.trim().is_empty() {
                cfg.agent.executor_model = em.trim().to_string();
            }
        }
        if let Ok(vm) = std::env::var("MH_VISION_MODEL") {
            if !vm.trim().is_empty() {
                cfg.agent.vision_model = vm.trim().to_string();
            }
        }
        if let Ok(tok) = std::env::var("MH_AUTH_TOKEN") {
            if !tok.trim().is_empty() {
                cfg.server.auth_token = tok;
            }
        }
        let env_bind = std::env::var("MH_BIND").ok();
        let env_port = match std::env::var("MH_PORT") {
            Ok(raw) if !raw.trim().is_empty() => Some(
                raw.trim()
                    .parse::<u16>()
                    .with_context(|| format!("invalid MH_PORT '{}'", raw.trim()))?,
            ),
            _ => None,
        };
        if env_bind
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .is_some()
            || env_port.is_some()
        {
            cfg.server.bind =
                validate_server_bind(env_bind.as_deref(), env_port, &cfg.server.bind)?;
        }
        if let Some(v) = parse_env_bool("MH_TLS_ENABLED") {
            cfg.server.tls_enabled = v;
        }
        if let Ok(p) = std::env::var("MH_TLS_CERT") {
            if !p.trim().is_empty() {
                cfg.server.tls_cert_path = p.trim().to_string();
            }
        }
        if let Ok(p) = std::env::var("MH_TLS_KEY") {
            if !p.trim().is_empty() {
                cfg.server.tls_key_path = p.trim().to_string();
            }
        }
        if let Some(v) = parse_env_bool("MH_TLS_SELF_SIGNED") {
            cfg.server.tls_self_signed = v;
        }
        if let Some(v) = parse_env_bool("MH_ALLOW_LAN_ORIGINS") {
            cfg.server.allow_lan_origins = v;
        }
        if let Some(v) = parse_env_bool("MH_ALLOW_TAILSCALE_ORIGINS") {
            cfg.server.allow_tailscale_origins = v;
        }
        if let Some(v) = parse_env_bool("MH_ALLOW_WIREGUARD_ORIGINS") {
            cfg.server.allow_wireguard_origins = v;
        }
        if let Some(v) = parse_env_bool("MH_ALLOW_LEGACY_QUERY_TOKEN") {
            cfg.server.allow_legacy_query_token = v;
        }
        if let Ok(sdk) = std::env::var("MH_SDK_DIR") {
            if !sdk.trim().is_empty() {
                cfg.dev.sdk_dir = sdk.trim().to_string();
            }
        }
        if let Ok(proj) = std::env::var("MH_PROJECTS_DIR") {
            if !proj.trim().is_empty() {
                cfg.dev.projects_dir = proj.trim().to_string();
            }
        }
        if let Some(v) = parse_env_bool("MH_LOCAL_FALLBACK_ENABLED") {
            cfg.local_fallback.enabled = v;
        }
        if let Ok(u) = std::env::var("MH_LOCAL_FALLBACK_URL") {
            if !u.trim().is_empty() {
                cfg.local_fallback.endpoint_url = u.trim().to_string();
            }
        }
        if let Ok(m) = std::env::var("MH_LOCAL_FALLBACK_MODEL") {
            if !m.trim().is_empty() {
                cfg.local_fallback.model = m.trim().to_string();
            }
        }
        if let Ok(raw) = std::env::var("MH_LOCAL_FALLBACK_TIMEOUT_SECS") {
            if let Ok(v) = raw.trim().parse::<u64>() {
                cfg.local_fallback.timeout_secs = v.max(5);
            }
        }
        if let Ok(raw) = std::env::var("MH_LOCAL_PROBE_TIMEOUT_MS") {
            if let Ok(v) = raw.trim().parse::<u64>() {
                cfg.local_fallback.probe_timeout_ms = v.clamp(50, 5_000);
            }
        }
        if let Ok(raw) = std::env::var("MH_LOCAL_HEALTH_CACHE_TTL_SECS") {
            if let Ok(v) = raw.trim().parse::<u64>() {
                cfg.local_fallback.health_cache_ttl_secs = v.min(300);
            }
        }
        if let Ok(raw) = std::env::var("MH_LOCAL_FAILURE_THRESHOLD") {
            if let Ok(v) = raw.trim().parse::<u32>() {
                cfg.local_fallback.failure_threshold = v.clamp(1, 20);
            }
        }
        if let Some(v) = parse_env_bool("MH_OFFLINE_ONLY") {
            cfg.local_fallback.offline_only = v;
        }
        if let Some(v) = parse_env_bool("MH_PRIVACY_FORCE_LOCAL") {
            cfg.local_fallback.privacy_force_local = v;
        }
        if let Ok(b) = std::env::var("MH_LOCAL_LLM_BIN") {
            if !b.trim().is_empty() {
                cfg.local_llm.binary_path = b.trim().to_string();
            }
        }
        if let Ok(d) = std::env::var("MH_LOCAL_LLM_MODELS_DIR") {
            if !d.trim().is_empty() {
                cfg.local_llm.models_dir = d.trim().to_string();
            }
        }
        if let Ok(h) = std::env::var("MH_LOCAL_LLM_HOST") {
            if !h.trim().is_empty() {
                cfg.local_llm.host = h.trim().to_string();
            }
        }
        if let Ok(raw) = std::env::var("MH_LOCAL_LLM_PORT") {
            if let Ok(p) = raw.trim().parse::<u16>() {
                cfg.local_llm.port = p;
            }
        }

        if cfg.device.adb_path.trim().is_empty() {
            cfg.device.adb_path = detect_adb_path();
        }

        cfg.sync_legacy_from_active(false);
        Ok(cfg)
    }

    /// Ensure built-in providers exist and migrate legacy single-model or v0.2.0 untouched presets seamlessly.
    pub fn reconcile_providers(&mut self) {
        let had_providers = !self.providers.is_empty();
        if !had_providers {
            self.providers = default_provider_profiles();
        } else {
            // Keep user's custom list intact while ensuring core presets exist and upgrading untouched v0.2.0 lists
            for preset in default_provider_profiles() {
                if let Some(existing) = self.providers.iter_mut().find(|p| p.id == preset.id) {
                    if mh_model::is_legacy_default_model_list(&existing.id, &existing.models) {
                        existing.models = preset.models.clone();
                        let legacy_def = mh_model::legacy_default_provider_models(&existing.id)
                            .map(|(d, _)| d)
                            .unwrap_or("");
                        if existing.default_model.trim().is_empty()
                            || existing.default_model == legacy_def
                        {
                            existing.default_model = preset.default_model.clone();
                            if self.model.active_provider == existing.id
                                && self.model.model == legacy_def
                            {
                                self.model.model = existing.default_model.clone();
                            }
                        } else if !existing.models.iter().any(|m| m == &existing.default_model) {
                            existing.models.insert(0, existing.default_model.clone());
                        }
                        if existing.id == "deepseek" {
                            existing.vision_supported = true;
                        }
                    }
                } else {
                    self.providers.push(preset);
                }
            }
        }

        // Migrate legacy [model] config into matching provider on first upgrade
        if !had_providers {
            let matched_id = guess_provider_id_from_legacy(&self.model);
            self.model.active_provider = matched_id.clone();
            if let Some(p) = self.providers.iter_mut().find(|p| p.id == matched_id) {
                if !self.model.base_url.trim().is_empty() {
                    p.base_url = self.model.base_url.clone();
                }
                if !self.model.api_key.trim().is_empty() {
                    p.api_key = self.model.api_key.clone();
                }
                if !self.model.model.trim().is_empty() {
                    p.default_model = self.model.model.clone();
                    if !p.models.iter().any(|m| m == &self.model.model) {
                        p.models.insert(0, self.model.model.clone());
                    }
                }
                if self.model.provider_dialect != "auto" {
                    p.dialect = self.model.provider_dialect.clone();
                }
            }
        }

        if self.model.active_provider.trim().is_empty()
            || !self
                .providers
                .iter()
                .any(|p| p.id == self.model.active_provider)
        {
            self.model.active_provider = self
                .providers
                .first()
                .map(|p| p.id.clone())
                .unwrap_or_else(|| "deepseek".to_string());
        }
    }

    pub fn active_provider(&self) -> Option<&ProviderProfile> {
        self.providers
            .iter()
            .find(|p| p.id == self.model.active_provider)
            .or_else(|| self.providers.first())
    }

    pub fn active_provider_mut(&mut self) -> Option<&mut ProviderProfile> {
        let id = self.model.active_provider.clone();
        self.providers.iter_mut().find(|p| p.id == id)
    }

    /// Keep top-level `[model]` fields in sync with the active provider profile.
    pub fn sync_legacy_from_active(&mut self, reset_model_to_default: bool) {
        if let Some(p) = self.active_provider().cloned() {
            self.model.active_provider = p.id.clone();
            self.model.base_url = p.base_url.clone();
            self.model.api_key = p.api_key.clone();
            self.model.provider_dialect = p.dialect.clone();
            if reset_model_to_default || self.model.model.trim().is_empty() {
                self.model.model = p.default_model.clone();
            }
        }
    }

    pub fn select_provider(
        &mut self,
        provider_id: &str,
        model_override: Option<&str>,
    ) -> Result<&ProviderProfile> {
        let idx = self
            .providers
            .iter()
            .position(|p| p.id.eq_ignore_ascii_case(provider_id.trim()))
            .ok_or_else(|| anyhow::anyhow!("provider '{}' not found", provider_id))?;
        let pid = self.providers[idx].id.clone();
        self.model.active_provider = pid;
        if let Some(m) = model_override.map(str::trim).filter(|s| !s.is_empty()) {
            self.model.model = m.to_string();
            self.providers[idx].default_model = m.to_string();
            if !self.providers[idx].models.iter().any(|x| x == m) {
                self.providers[idx].models.insert(0, m.to_string());
            }
            self.sync_legacy_from_active(false);
        } else {
            self.sync_legacy_from_active(true);
        }
        Ok(&self.providers[idx])
    }

    pub fn resolve_model_config(
        &self,
        provider_override: Option<&str>,
        model_override: Option<&str>,
        reasoning_override: Option<&str>,
    ) -> ModelConfig {
        let eff = reasoning_override
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or(&self.model.reasoning_effort);

        let chosen_provider = provider_override
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .and_then(|pid| {
                self.providers
                    .iter()
                    .find(|p| p.id.eq_ignore_ascii_case(pid))
            })
            .or_else(|| self.active_provider());

        if let Some(profile) = chosen_provider {
            let effective_model = model_override
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .or_else(|| {
                    if provider_override.is_none() && !self.model.model.trim().is_empty() {
                        Some(self.model.model.as_str())
                    } else {
                        None
                    }
                });
            return profile.to_model_config(
                effective_model,
                eff,
                self.model.temperature,
                self.model.max_tokens,
                self.model.timeout_secs,
            );
        }

        ModelConfig {
            base_url: self.model.base_url.clone(),
            model: model_override
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or(&self.model.model)
                .to_string(),
            api_key: self.model.api_key.clone(),
            reasoning_effort: mh_model::normalize_reasoning_effort(eff).to_string(),
            provider_dialect: self.model.provider_dialect.clone(),
            temperature: self.model.temperature,
            max_tokens: self.model.max_tokens,
            timeout_secs: self.model.timeout_secs,
            ..Default::default()
        }
    }

    pub fn to_model_config(&self) -> ModelConfig {
        self.resolve_model_config(None, None, None)
    }

    pub fn skills_dir_path(&self) -> PathBuf {
        if !self.agent.skills_dir.trim().is_empty() {
            PathBuf::from(self.agent.skills_dir.trim())
        } else {
            Path::new(&self.agent.data_dir).join("skills")
        }
    }

    pub fn memory_dir_path(&self) -> PathBuf {
        if !self.agent.memory_dir.trim().is_empty() {
            PathBuf::from(self.agent.memory_dir.trim())
        } else {
            Path::new(&self.agent.data_dir).join("memory")
        }
    }

    pub fn mcp_clients_dir_path(&self) -> PathBuf {
        Path::new(&self.agent.data_dir).join("mcp_clients")
    }

    pub fn ssh_hosts_dir_path(&self) -> PathBuf {
        Path::new(&self.agent.data_dir).join("ssh_hosts")
    }

    pub fn to_device_config(&self) -> DeviceConfig {
        DeviceConfig {
            transport: self.device.transport,
            serial: if self.device.serial.trim().is_empty() {
                None
            } else {
                Some(self.device.serial.clone())
            },
            adb_path: self.device.adb_path.clone(),
            use_root: self.device.use_root,
            text_input: self.device.text_input,
            capture_screenshots: self.device.capture_screenshots,
            enable_dex_bridge: self.device.enable_dex_bridge,
            command_timeout_secs: self.device.command_timeout_secs,
            github_proxy: if self.device.github_proxy.trim().is_empty() {
                None
            } else {
                Some(self.device.github_proxy.clone())
            },
            dev: DevConfig {
                sdk_dir: self.dev.sdk_dir.clone(),
                projects_dir: self.dev.projects_dir.clone(),
                build_timeout_secs: self.dev.build_timeout_secs,
                sdk_github_repo: self.dev.sdk_github_repo.clone(),
            },
        }
    }

    pub fn to_agent_config(&self) -> AgentConfig {
        AgentConfig {
            profile: self.agent.profile,
            observe_mode: self.agent.observe_mode,
            max_steps: self.agent.max_steps,
            settle_delay_ms: self.agent.settle_delay_ms,
            stuck_threshold: self.agent.stuck_threshold,
            include_shell_tool: self.agent.include_shell_tool,
            capture_screenshots: self.device.capture_screenshots,
            enable_vision: self.agent.enable_vision,
            enable_streaming: self.agent.enable_streaming,
            max_context_chars: self.agent.max_context_chars,
            max_prompt_tokens: self.agent.max_prompt_tokens,
            max_sessions: self.agent.max_sessions,
            enable_skills: self.agent.enable_skills,
            enable_dev_tools: self.dev.enabled,
            enable_memory: self.agent.enable_memory,
            max_inline_tool_chars: self.agent.max_inline_tool_chars,
            subagent_depth: 0,
            subagent_model: self.agent.subagent_model.clone(),
            web_search: mh_core::WebSearchConfig {
                provider: self.agent.web_search_provider.clone(),
                api_key: self.agent.web_search_api_key.clone(),
                endpoint: self.agent.web_search_endpoint.clone(),
            },
            vision_model: self.agent.vision_model.clone(),
            planner_model: self.agent.planner_model.clone(),
            executor_model: self.agent.executor_model.clone(),
            enable_som_overlay: self.agent.enable_som_overlay,
            approval_timeout_secs: 0,
            local_fallback: self.to_local_fallback_config(),
        }
    }

    pub fn to_local_fallback_config(&self) -> mh_core::LocalFallbackConfig {
        mh_core::LocalFallbackConfig {
            enabled: self.local_fallback.enabled,
            endpoint_url: self.local_fallback.endpoint_url.trim().to_string(),
            model: self.local_fallback.model.trim().to_string(),
            api_key: self.local_fallback.api_key.trim().to_string(),
            timeout_secs: self.local_fallback.timeout_secs.max(5),
            probe_timeout_ms: self.local_fallback.probe_timeout_ms.clamp(50, 5_000),
            health_cache_ttl_secs: self.local_fallback.health_cache_ttl_secs.min(300),
            failure_threshold: self.local_fallback.failure_threshold.clamp(1, 20),
            offline_only: self.local_fallback.offline_only,
            privacy_force_local: self.local_fallback.privacy_force_local,
        }
    }

    pub fn to_policy_config(&self) -> PolicyConfig {
        PolicyConfig {
            mode: self.policy.mode,
            extra_sensitive_keywords: self.policy.extra_sensitive_keywords.clone(),
            extra_sensitive_packages: self.policy.extra_sensitive_packages.clone(),
            full_auto_protect_payments: self.policy.full_auto_protect_payments,
            privacy_blocked_packages: self.policy.privacy_blocked_packages.clone(),
            redact_pii_before_llm: self.policy.redact_pii_before_llm,
            allow_calendar_read: self.policy.allow_calendar_read,
            allow_contacts_read: self.policy.allow_contacts_read,
            allow_local_docs_read: self.policy.allow_local_docs_read,
            local_docs_allowlist: self.policy.local_docs_allowlist.clone(),
        }
    }

    pub fn save_to_file(&self, path: &Path) -> Result<()> {
        let toml_text = toml::to_string_pretty(self)?;
        if let Some(parent) = path.parent() {
            if !parent.as_os_str().is_empty() {
                std::fs::create_dir_all(parent)?;
            }
        }
        std::fs::write(path, toml_text)?;
        Ok(())
    }
}

fn guess_provider_id_from_legacy(m: &ModelConfigFile) -> String {
    let url = m.base_url.to_ascii_lowercase();
    let model = m.model.to_ascii_lowercase();
    if url.contains("chatgpt.com/backend-api") {
        "codex-oauth".to_string()
    } else if model.contains("codex") {
        "codex".to_string()
    } else if url.contains("anthropic") || model.starts_with("claude") {
        "anthropic".to_string()
    } else if url.contains("generativelanguage.googleapis.com") || model.starts_with("gemini") {
        "gemini".to_string()
    } else if url.contains("openrouter.ai") {
        "openrouter".to_string()
    } else if url.contains("11434") || url.contains("127.0.0.1") || url.contains("localhost") {
        "ollama".to_string()
    } else if url.contains("openai.com") {
        "openai".to_string()
    } else {
        "deepseek".to_string()
    }
}

fn detect_adb_path() -> String {
    if let Ok(p) = std::env::var("ADB_PATH") {
        if !p.trim().is_empty() {
            return p;
        }
    }
    if let Ok(home) = std::env::var("HOME") {
        let mac_sdk = PathBuf::from(&home).join("Library/Android/sdk/platform-tools/adb");
        if mac_sdk.exists() {
            return mac_sdk.to_string_lossy().into_owned();
        }
        let linux_sdk = PathBuf::from(&home).join("Android/Sdk/platform-tools/adb");
        if linux_sdk.exists() {
            return linux_sdk.to_string_lossy().into_owned();
        }
    }
    "adb".to_string()
}
