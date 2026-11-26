use anyhow::{Context, Result};
use mh_android::{DeviceConfig, TextInputMode, TransportMode};
use mh_core::AgentConfig;
use mh_model::ModelConfig;
use mh_policy::{PolicyConfig, PolicyMode};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AppConfig {
    #[serde(default)]
    pub model: ModelConfigFile,
    #[serde(default)]
    pub device: DeviceConfigFile,
    #[serde(default)]
    pub agent: AgentConfigFile,
    #[serde(default)]
    pub policy: PolicyConfigFile,
    #[serde(default)]
    pub server: ServerConfigFile,
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            model: ModelConfigFile::default(),
            device: DeviceConfigFile::default(),
            agent: AgentConfigFile::default(),
            policy: PolicyConfigFile::default(),
            server: ServerConfigFile::default(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct ModelConfigFile {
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
    pub max_steps: u32,
    pub settle_delay_ms: u64,
    pub stuck_threshold: u32,
    pub include_shell_tool: bool,
    pub enable_vision: bool,
    pub enable_streaming: bool,
    pub max_context_chars: usize,
    pub max_prompt_tokens: u64,
    pub max_sessions: usize,
    pub data_dir: String,
}

impl Default for AgentConfigFile {
    fn default() -> Self {
        let d = AgentConfig::default();
        Self {
            max_steps: d.max_steps,
            settle_delay_ms: d.settle_delay_ms,
            stuck_threshold: d.stuck_threshold,
            include_shell_tool: d.include_shell_tool,
            enable_vision: d.enable_vision,
            enable_streaming: d.enable_streaming,
            max_context_chars: d.max_context_chars,
            max_prompt_tokens: d.max_prompt_tokens,
            max_sessions: d.max_sessions,
            data_dir: "./trajectories".to_string(),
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
}

impl Default for PolicyConfigFile {
    fn default() -> Self {
        Self {
            mode: PolicyMode::SafeGui,
            enable_volume_killswitch: true,
            full_auto_protect_payments: true,
            extra_sensitive_keywords: Vec::new(),
            extra_sensitive_packages: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct ServerConfigFile {
    pub bind: String,
    pub auth_token: String,
}

impl Default for ServerConfigFile {
    fn default() -> Self {
        Self {
            bind: "127.0.0.1:18080".to_string(),
            auth_token: String::new(),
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

        // Environment variable overrides
        if cfg.model.api_key.trim().is_empty() {
            if let Ok(k) =
                std::env::var("DEEPSEEK_API_KEY").or_else(|_| std::env::var("MH_API_KEY"))
            {
                cfg.model.api_key = k;
            }
        }
        if let Ok(u) = std::env::var("MH_BASE_URL") {
            if !u.trim().is_empty() {
                cfg.model.base_url = u;
            }
        }
        if let Ok(m) = std::env::var("MH_MODEL") {
            if !m.trim().is_empty() {
                cfg.model.model = m;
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
        if let Ok(tok) = std::env::var("MH_AUTH_TOKEN") {
            if !tok.trim().is_empty() {
                cfg.server.auth_token = tok;
            }
        }

        if cfg.device.adb_path.trim().is_empty() {
            cfg.device.adb_path = detect_adb_path();
        }

        Ok(cfg)
    }

    pub fn to_model_config(&self) -> ModelConfig {
        ModelConfig {
            base_url: self.model.base_url.clone(),
            model: self.model.model.clone(),
            api_key: self.model.api_key.clone(),
            reasoning_effort: self.model.reasoning_effort.clone(),
            provider_dialect: self.model.provider_dialect.clone(),
            temperature: self.model.temperature,
            max_tokens: self.model.max_tokens,
            timeout_secs: self.model.timeout_secs,
        }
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
        }
    }

    pub fn to_agent_config(&self) -> AgentConfig {
        AgentConfig {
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
        }
    }

    pub fn to_policy_config(&self) -> PolicyConfig {
        PolicyConfig {
            mode: self.policy.mode,
            extra_sensitive_keywords: self.policy.extra_sensitive_keywords.clone(),
            extra_sensitive_packages: self.policy.extra_sensitive_packages.clone(),
            full_auto_protect_payments: self.policy.full_auto_protect_payments,
        }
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
