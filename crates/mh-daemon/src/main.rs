mod channels;
mod config;
mod local_llm;
mod mcp;
mod scheduler_runner;
mod web;

use anyhow::{Context, Result};
use clap::{Parser, Subcommand};
use config::AppConfig;
use mh_android::{spawn_volume_killswitch, DeviceBackend, ShellDeviceBackend, TransportMode};
use mh_core::{
    compact_session_state, effective_group_label, events::HarnessEvent, AgentRunner,
    ApprovalBroker, ApprovalOutcome, HarnessProfile, JobManager, McpClientStore, McpServerConfig,
    MemoryCategory, MemoryStore, RunOptions, SaveMemoryInput, SkillCultivator, SkillStore,
    SshHostConfig, SshHostStore, TrajectoryStore,
};
use mh_model::{build_provider, fetch_provider_models, load_codex_auth_from_path};
use mh_policy::{PolicyEngine, PolicyMode};
use std::io::{self, Write};
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use tokio::sync::broadcast;
use tokio_util::sync::CancellationToken;
use tracing::{error, info};

#[derive(Parser)]
#[command(
    name = "minharness",
    version,
    about = "MinHarness: Lightweight Rust AI GUI Automation Harness for Rooted Android"
)]
struct Cli {
    /// Path to minharness.toml config file
    #[arg(short, long)]
    config: Option<PathBuf>,

    /// Override transport: adb or local
    #[arg(long)]
    transport: Option<String>,

    /// Override ADB device serial
    #[arg(long)]
    serial: Option<String>,

    /// Override AI provider profile (e.g. deepseek, codex, codex-oauth, openai, anthropic, gemini, openrouter, ollama)
    #[arg(long)]
    provider: Option<String>,

    /// Override model name (e.g. deepseek-flash, gpt-5.3-codex, claude-sonnet-4-5, gemini-2.5-flash)
    #[arg(long)]
    model: Option<String>,

    /// Override policy mode: observe_only | safe_gui | full_auto
    #[arg(long)]
    mode: Option<String>,

    #[command(subcommand)]
    command: Commands,
}

#[derive(Subcommand)]
enum Commands {
    /// Inspect device info and live pruned UI tree without calling any LLM
    Observe {
        /// Optional path to save a screenshot
        #[arg(long)]
        screenshot: Option<PathBuf>,
    },
    /// List installed Android packages (optionally filtered by substring)
    Apps { filter: Option<String> },
    /// Run a single GUI automation task interactively in the terminal
    Run {
        task: String,
        /// Maximum steps per run (0 = unlimited)
        #[arg(long)]
        max_steps: Option<u32>,
        /// Continue an existing trajectory session in multi-turn mode
        #[arg(long)]
        session: Option<String>,
        /// Preload one or more cultivated skills by ID
        #[arg(long)]
        skill: Vec<String>,
        /// Run headlessly inside a background VirtualDisplay without touching main screen
        #[arg(long)]
        virtual_display: bool,
        /// Scenario profile: full | assistant | gui_minimal | lspilot | kvm | dev
        #[arg(long)]
        profile: Option<String>,
    },
    /// Run as a standard JSON-RPC 2.0 MCP Server over stdio (for Claude Code / Cursor / Antigravity)
    Mcp,
    /// Run Root power, wakeup, FPS/jank, and thermal forensics report
    Forensics {
        /// Scope: all | power | fps | thermal | wakelocks
        #[arg(long, default_value = "all")]
        focus: String,
        /// Optional package name for gfxinfo FPS analysis
        #[arg(long)]
        package: Option<String>,
        /// Power & frequency sampling duration in seconds (1..8)
        #[arg(long, default_value_t = 3)]
        sample_secs: u32,
    },
    /// Manage AI providers (Codex, DeepSeek, OpenAI, Claude, Gemini, Ollama) and switch models
    Providers {
        #[command(subcommand)]
        action: ProviderCommands,
    },
    /// Manage and cultivate reusable Android automation Skills
    Skills {
        #[command(subcommand)]
        action: SkillCommands,
    },
    /// Manage persistent device & app notebook memories ("手机小本本")
    Memory {
        #[command(subcommand)]
        action: MemoryCommands,
    },
    /// Manage registered external HTTP/SSE MCP servers
    McpClients {
        #[command(subcommand)]
        action: McpClientCommands,
    },
    /// Manage controlled key-only remote SSH hosts (Desktop / NAS / Server)
    SshHosts {
        #[command(subcommand)]
        action: SshHostCommands,
    },
    /// Start HTTP + WebSocket daemon with embedded Trajectory Web UI
    Serve {
        /// Listen address (e.g. 127.0.0.1:18080 or 0.0.0.0:28080)
        #[arg(long)]
        bind: Option<String>,
        /// Override TCP listen port (1024..=65535), preserving bind IP
        #[arg(long)]
        port: Option<u16>,
        /// Path to a 0600 file containing the shared auth bearer token (recommended on Android)
        #[arg(long)]
        auth_token_file: Option<PathBuf>,
        /// Enable optional tokio-rustls HTTPS/WSS listener
        #[arg(long)]
        tls: bool,
        /// Path to PEM certificate chain (used when --tls or tls_enabled=true)
        #[arg(long)]
        tls_cert: Option<PathBuf>,
        /// Path to PEM private key (used when --tls or tls_enabled=true)
        #[arg(long)]
        tls_key: Option<PathBuf>,
        /// Auto-generate offline P-256 self-signed cert when cert/key paths are omitted
        #[arg(long)]
        tls_self_signed: bool,
        /// Legacy compatibility: allow master auth_token in URL ?token= query strings
        #[arg(long)]
        allow_legacy_query_token: bool,
    },
    /// List recorded trajectory sessions, fork checkpoints, or compact history
    Sessions {
        /// Prune old sessions keeping only the newest N sessions
        #[arg(long)]
        prune: Option<usize>,
        #[command(subcommand)]
        action: Option<SessionCommands>,
    },
    /// Audit / evaluate metrics for a recorded trajectory session
    Eval { session_id: String },
    /// Show aggregated personal cost, token, cache hit, and efficiency analytics
    Analytics {
        /// Time window: today | 7d | 30d | all
        #[arg(long, default_value = "30d")]
        range: String,
        /// Output raw JSON report
        #[arg(long)]
        json: bool,
    },
    /// Manage external local inference engine (llama-server) and .gguf model directory
    LocalLlm {
        #[command(subcommand)]
        action: LocalLlmCommands,
    },
}

#[derive(Subcommand)]
enum LocalLlmCommands {
    /// Show external local engine status, binary detection, and loopback endpoint
    Status {
        #[arg(long)]
        json: bool,
    },
    /// List validated .gguf models in the configured local models directory
    Models {
        #[arg(long)]
        json: bool,
    },
    /// Probe the configured loopback OpenAI-compatible /models endpoint
    Probe {
        #[arg(long)]
        force: bool,
        #[arg(long)]
        json: bool,
    },
    /// Start external llama-server directly (no shell interpolation, loopback by default)
    Start {
        /// Model filename or relative .gguf path inside models_dir
        #[arg(long)]
        model: Option<String>,
        /// Override external llama-server binary path
        #[arg(long)]
        bin: Option<PathBuf>,
        /// Override .gguf models directory
        #[arg(long)]
        models_dir: Option<PathBuf>,
        /// Override bind host (default 127.0.0.1)
        #[arg(long)]
        host: Option<String>,
        /// Override TCP port (1024..=65535)
        #[arg(long)]
        port: Option<u16>,
        /// Override context size
        #[arg(long)]
        ctx_size: Option<u32>,
        /// Override CPU thread count
        #[arg(long)]
        threads: Option<u32>,
        /// Override GPU offloaded layers
        #[arg(long)]
        gpu_layers: Option<u32>,
        /// Explicitly allow binding to a non-loopback address
        #[arg(long)]
        allow_non_loopback: bool,
        /// Optional seconds to wait for /models health probe after launch
        #[arg(long, default_value_t = 0)]
        wait_secs: u64,
    },
    /// Stop the managed local inference engine gracefully
    Stop,
}

#[derive(Subcommand)]
enum SessionCommands {
    /// Fork an existing session from a recorded step checkpoint (or latest state)
    Fork {
        session_id: String,
        #[arg(long)]
        step: Option<u32>,
    },
    /// Compact a session's conversation checkpoint to reduce context size
    Compact { session_id: String },
}

#[derive(Subcommand)]
enum MemoryCommands {
    /// List stored device/app/preference memories
    List {
        #[arg(long)]
        category: Option<String>,
        #[arg(long)]
        query: Option<String>,
    },
    /// Save or update a persistent memory entry
    Add {
        #[arg(long, default_value = "note")]
        category: String,
        key: String,
        content: String,
        #[arg(long)]
        tag: Vec<String>,
    },
    /// Delete a memory entry by ID or exact key
    Delete { id: String },
}

#[derive(Subcommand)]
enum McpClientCommands {
    /// List registered external MCP servers and probe their exposed tools
    List,
    /// Register or update an external HTTP/SSE MCP server
    Add {
        id: String,
        endpoint: String,
        #[arg(long, default_value = "")]
        name: String,
        #[arg(long, default_value = "")]
        bearer_token: String,
        #[arg(long, default_value = "")]
        description: String,
        #[arg(long, default_value = "")]
        group: String,
        #[arg(long)]
        tag: Vec<String>,
        #[arg(long)]
        allow_tool: Vec<String>,
    },
    /// Probe a registered external MCP server and list its remote tools
    Probe { id: String },
    /// Delete a registered external MCP server
    Delete { id: String },
}

#[derive(Subcommand)]
enum SshHostCommands {
    /// List registered key-only SSH hosts
    List,
    /// Register or update a key-only SSH host
    Add {
        id: String,
        host: String,
        user: String,
        identity_file: String,
        #[arg(long, default_value_t = 22)]
        port: u16,
        #[arg(long, default_value = "")]
        name: String,
        #[arg(long, default_value = "server")]
        group: String,
        #[arg(long)]
        tag: Vec<String>,
        #[arg(long, default_value = "")]
        known_hosts_file: String,
        #[arg(long, default_value_t = false)]
        no_verify_host_key: bool,
        #[arg(long, default_value = "")]
        description: String,
    },
    /// Probe SSH connectivity on a registered host
    Probe { id: String },
    /// Delete a registered SSH host
    Delete { id: String },
}

#[derive(Subcommand)]
enum ProviderCommands {
    /// List all configured AI providers and their available models
    List,
    /// Switch active AI provider (and optionally default model) and save to minharness.toml
    Use {
        provider_id: String,
        #[arg(long)]
        model: Option<String>,
    },
    /// Import Codex CLI OAuth credentials from ~/.codex/auth.json (or a custom path)
    ImportCodex {
        #[arg(long)]
        path: Option<PathBuf>,
    },
    /// Dynamically fetch live models from a provider endpoint
    Models { provider_id: Option<String> },
}

#[derive(Subcommand)]
enum SkillCommands {
    /// List all cultivated skills and their maturity levels
    List,
    /// Display a skill's full SKILL.md and accumulated lessons
    Show { skill_id: String },
    /// Cultivate a new skill or evolve an existing skill using AI (from a trajectory session or a goal)
    Cultivate {
        /// Distill from a recorded trajectory session ID
        #[arg(long)]
        from_session: Option<String>,
        /// Natural-language goal or coaching feedback to cultivate a skill
        #[arg(long)]
        goal: Option<String>,
        /// Existing skill ID to evolve/upgrade instead of creating a new one
        #[arg(long)]
        skill: Option<String>,
        /// Extra user coaching notes / pitfalls
        #[arg(long)]
        feedback: Option<String>,
        /// Preferred skill name when creating a new skill
        #[arg(long)]
        name: Option<String>,
    },
    /// Enable or disable a skill
    Toggle {
        skill_id: String,
        #[arg(value_parser = ["on", "off"])]
        state: String,
    },
    /// Delete a skill
    Delete { skill_id: String },
    /// Show the crystallized deterministic macro for a skill
    Macro { skill_id: String },
    /// Crystallize a deterministic macro from a recorded trajectory session
    Crystallize {
        skill_id: String,
        #[arg(long)]
        session: Option<String>,
        #[arg(long)]
        allow_early: bool,
    },
}

fn resolve_or_create_auth_token(token_file: Option<&Path>, cfg: &AppConfig) -> Result<String> {
    if let Some(p) = token_file {
        if let Ok(raw) = std::fs::read_to_string(p) {
            let trimmed = raw.trim();
            if trimmed.len() >= 16 {
                return Ok(trimmed.to_string());
            }
        }
    }
    if !cfg.server.auth_token.trim().is_empty() {
        let trimmed = cfg.server.auth_token.trim();
        if trimmed.len() < 16 {
            anyhow::bail!("configured server.auth_token must be at least 16 characters long");
        }
        return Ok(trimmed.to_string());
    }

    let fallback_path = Path::new(&cfg.agent.data_dir).join(".auth_token");
    if let Ok(raw) = std::fs::read_to_string(&fallback_path) {
        let trimmed = raw.trim();
        if trimmed.len() >= 16 {
            return Ok(trimmed.to_string());
        }
    }

    let generated = format!(
        "{}{}",
        uuid::Uuid::new_v4().simple(),
        uuid::Uuid::new_v4().simple()
    );
    if let Some(parent) = fallback_path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let _ = std::fs::write(&fallback_path, format!("{}\n", generated));
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&fallback_path, std::fs::Permissions::from_mode(0o600));
    }
    Ok(generated)
}

#[tokio::main]
async fn main() -> Result<()> {
    let cli = Cli::parse();
    let is_mcp_stdio = matches!(cli.command, Commands::Mcp);
    if is_mcp_stdio {
        tracing_subscriber::fmt()
            .with_writer(std::io::stderr)
            .with_env_filter(
                tracing_subscriber::EnvFilter::try_from_default_env()
                    .unwrap_or_else(|_| "warn".into()),
            )
            .init();
    } else {
        tracing_subscriber::fmt()
            .with_env_filter(
                tracing_subscriber::EnvFilter::try_from_default_env()
                    .unwrap_or_else(|_| "info,hyper=warn,reqwest=warn".into()),
            )
            .init();
    }

    let cfg_path = cli
        .config
        .clone()
        .unwrap_or_else(|| PathBuf::from("minharness.toml"));
    let mut cfg = AppConfig::load(cli.config.as_deref())?;

    if let Some(t) = cli.transport.as_deref() {
        cfg.device.transport = match t.to_lowercase().as_str() {
            "local" => TransportMode::Local,
            "adb" => TransportMode::Adb,
            other => anyhow::bail!("invalid transport '{}', expected 'adb' or 'local'", other),
        };
    }
    if let Some(s) = cli.serial {
        cfg.device.serial = s;
    }
    if let Some(p) = cli.provider.as_deref() {
        cfg.select_provider(p, cli.model.as_deref())?;
    } else if let Some(m) = cli.model.clone() {
        cfg.model.model = m;
    }
    if let Some(mode) = cli.mode.as_deref() {
        cfg.policy.mode = match mode.to_lowercase().as_str() {
            "observe_only" => PolicyMode::ObserveOnly,
            "safe_gui" => PolicyMode::SafeGui,
            "full_auto" => PolicyMode::FullAuto,
            other => anyhow::bail!(
                "invalid mode '{}', expected observe_only | safe_gui | full_auto",
                other
            ),
        };
    }

    let device: Arc<dyn DeviceBackend> = Arc::new(ShellDeviceBackend::new(cfg.to_device_config()));
    let store = TrajectoryStore::new(&cfg.agent.data_dir);
    let skills = SkillStore::new(cfg.skills_dir_path());
    let _ = skills.ensure_seed_skills().await;

    match cli.command {
        Commands::Observe { screenshot } => {
            let info = device.device_info().await?;
            println!(
                "Device: {} | Android {} (SDK {}) | ABI: {} | Screen: {}x{} | Root: {} | Bridge: {} | Transport: {}",
                info.model,
                info.android_version,
                info.sdk_int,
                info.abi,
                info.screen.width,
                info.screen.height,
                info.is_root_available,
                info.dex_bridge_active,
                info.transport
            );
            let snap = device.observe(screenshot.is_some()).await?;
            println!("Captured in {}ms:\n", snap.capture_ms);
            print!("{}", snap.to_llm_text());
            if let (Some(path), Some(bytes)) = (screenshot, snap.screenshot_png) {
                std::fs::write(&path, bytes)
                    .with_context(|| format!("failed to write screenshot {}", path.display()))?;
                println!("\nSaved screenshot to {}", path.display());
            }
        }
        Commands::Apps { filter } => {
            let pkgs = device.list_packages().await?;
            let f = filter.map(|s| s.to_lowercase());
            let mut count = 0;
            for p in &pkgs {
                if f.as_ref()
                    .map(|q| p.to_lowercase().contains(q))
                    .unwrap_or(true)
                {
                    println!("{}", p);
                    count += 1;
                }
            }
            println!("\nTotal matched: {} / {}", count, pkgs.len());
        }
        Commands::Providers { action } => match action {
            ProviderCommands::List => {
                println!(
                    "Active Provider: {} | Model: {}\n",
                    cfg.model.active_provider, cfg.model.model
                );
                for p in &cfg.providers {
                    let active_mark = if p.id == cfg.model.active_provider {
                        "*"
                    } else {
                        " "
                    };
                    let cred = if p.has_credentials() {
                        format!("READY ({})", p.masked_key_preview())
                    } else {
                        "NO KEY".to_string()
                    };
                    println!(
                        "[{}] {:12} | {:28} | {:16} | {} | default={} | models={}",
                        active_mark,
                        p.id,
                        p.name,
                        p.kind.as_str(),
                        cred,
                        p.default_model,
                        p.models.join(", ")
                    );
                }
            }
            ProviderCommands::Use { provider_id, model } => {
                let (pid, pname) = {
                    let p = cfg.select_provider(&provider_id, model.as_deref())?;
                    (p.id.clone(), p.name.clone())
                };
                println!(
                    "Switched active provider to '{}' ({}) | model: {}",
                    pid, pname, cfg.model.model
                );
                cfg.save_to_file(&cfg_path)?;
                println!("Saved to {}", cfg_path.display());
            }
            ProviderCommands::ImportCodex { path } => {
                let (imported, src_path) = load_codex_auth_from_path(path.as_deref())?;
                if let Some(p) = cfg.providers.iter_mut().find(|p| p.id == "codex-oauth") {
                    if !imported.access_token.is_empty() {
                        p.api_key = imported.access_token.clone();
                    }
                    if let Some(ref rt) = imported.refresh_token {
                        p.refresh_token = rt.clone();
                    }
                    if let Some(ref acct) = imported.account_id {
                        p.account_id = acct.clone();
                    }
                    p.auth_file = src_path.display().to_string();
                }
                if let Some(ref api_key) = imported.openai_api_key {
                    if let Some(p) = cfg.providers.iter_mut().find(|p| p.id == "codex") {
                        if p.api_key.trim().is_empty() {
                            p.api_key = api_key.clone();
                        }
                    }
                }
                cfg.save_to_file(&cfg_path)?;
                println!(
                    "Imported Codex auth from {} (account_id={:?}, refresh_token={})",
                    src_path.display(),
                    imported.account_id,
                    imported.refresh_token.is_some()
                );
            }
            ProviderCommands::Models { provider_id } => {
                let target_id = provider_id.unwrap_or_else(|| cfg.model.active_provider.clone());
                let profile = cfg
                    .providers
                    .iter()
                    .find(|p| p.id == target_id)
                    .cloned()
                    .ok_or_else(|| anyhow::anyhow!("provider '{}' not found", target_id))?;
                let models = fetch_provider_models(&profile).await?;
                println!("Models for {} ({}):", profile.id, models.len());
                for m in models {
                    println!("  - {}", m);
                }
            }
        },
        Commands::Skills { action } => match action {
            SkillCommands::List => {
                let list = skills.list_skills().await?;
                if list.is_empty() {
                    println!("No skills found in {}", skills.root_dir().display());
                } else {
                    for s in list {
                        println!(
                            "{} {:22} | {:10} | v{} | XP={:<4} | uses={}/{} | {} — {}",
                            if s.enabled { "[ON] " } else { "[OFF]" },
                            s.id,
                            s.stage.label_zh(),
                            s.version,
                            s.xp,
                            s.success_count,
                            s.use_count,
                            s.name,
                            s.description
                        );
                    }
                }
            }
            SkillCommands::Show { skill_id } => {
                let s = skills.get_skill(&skill_id).await?;
                println!(
                    "=== {} ({}) · v{} · {} · XP={} ===",
                    s.meta.name,
                    s.meta.id,
                    s.meta.version,
                    s.meta.stage.label_zh(),
                    s.meta.xp
                );
                println!("Description: {}", s.meta.description);
                println!("Triggers: {:?}", s.meta.triggers);
                println!("Tags: {:?}", s.meta.tags);
                println!("\n{}\n", s.instructions);
                if !s.meta.lessons.is_empty() {
                    println!("--- Accumulated Lessons ({}) ---", s.meta.lessons.len());
                    for l in &s.meta.lessons {
                        println!("- [{}] {}", l.kind, l.note);
                    }
                }
            }
            SkillCommands::Cultivate {
                from_session,
                goal,
                skill,
                feedback,
                name,
            } => {
                let model = build_provider(cfg.to_model_config())?;
                let cultivated = if let Some(sid) = from_session {
                    println!(
                        "Cultivating skill from trajectory '{}' using {}...",
                        sid,
                        model.model_name()
                    );
                    SkillCultivator::cultivate_from_session(
                        model,
                        &store,
                        &skills,
                        &sid,
                        skill.as_deref(),
                        feedback.as_deref(),
                        name.as_deref(),
                    )
                    .await?
                } else if let Some(g) = goal {
                    println!(
                        "Cultivating skill from goal using {}...",
                        model.model_name()
                    );
                    SkillCultivator::cultivate_from_goal(
                        model,
                        &skills,
                        &g,
                        feedback.as_deref(),
                        skill.as_deref(),
                    )
                    .await?
                } else {
                    anyhow::bail!("specify either --from-session <id> or --goal <description>");
                };
                println!(
                    "Cultivated Skill `{}` ({}) -> v{} ({}, XP={})",
                    cultivated.meta.id,
                    cultivated.meta.name,
                    cultivated.meta.version,
                    cultivated.meta.stage.label_zh(),
                    cultivated.meta.xp
                );
            }
            SkillCommands::Toggle { skill_id, state } => {
                let enabled = state == "on";
                let s = skills.set_enabled(&skill_id, enabled).await?;
                println!(
                    "Skill '{}' is now {}",
                    s.meta.id,
                    if enabled { "ENABLED" } else { "DISABLED" }
                );
            }
            SkillCommands::Delete { skill_id } => {
                let deleted = skills.delete_skill(&skill_id).await?;
                println!(
                    "{}",
                    if deleted {
                        format!("Deleted skill '{}'", skill_id)
                    } else {
                        format!("Skill '{}' not found", skill_id)
                    }
                );
            }
            SkillCommands::Macro { skill_id } => match skills.get_macro(&skill_id).await? {
                Some(m) => println!("{}", serde_json::to_string_pretty(&m)?),
                None => println!("Skill '{}' has no crystallized macro yet.", skill_id),
            },
            SkillCommands::Crystallize {
                skill_id,
                session,
                allow_early,
            } => {
                let m = skills
                    .crystallize_macro_from_session(
                        &skill_id,
                        &store,
                        session.as_deref(),
                        allow_early,
                    )
                    .await?;
                println!(
                    "Crystallized macro m{} for '{}' ({} steps, auto_complete={})",
                    m.version,
                    skill_id,
                    m.steps.len(),
                    m.auto_complete
                );
            }
        },
        Commands::Memory { action } => {
            let mem_store = MemoryStore::new(cfg.memory_dir_path());
            match action {
                MemoryCommands::List { category, query } => {
                    let cat = category.as_deref().map(MemoryCategory::parse);
                    let entries = mem_store.list(cat, query.as_deref()).await?;
                    if entries.is_empty() {
                        println!("No memories stored yet.");
                    } else {
                        for e in entries {
                            println!(
                                "{} | [{}] {} : {} (tags=[{}])",
                                e.id,
                                e.category.as_str(),
                                e.key,
                                e.content,
                                e.tags.join(", ")
                            );
                        }
                    }
                }
                MemoryCommands::Add {
                    category,
                    key,
                    content,
                    tag,
                } => {
                    if let Some(violation) = mh_policy::audit_persisted_text(&content)
                        .or_else(|| mh_policy::audit_persisted_text(&key))
                    {
                        anyhow::bail!("{}", violation);
                    }
                    let saved = mem_store
                        .upsert(SaveMemoryInput {
                            category: MemoryCategory::parse(&category),
                            key,
                            content,
                            tags: tag,
                            source_session_id: None,
                            ..Default::default()
                        })
                        .await?;
                    println!(
                        "Saved memory {} ([{}] {})",
                        saved.id,
                        saved.category.as_str(),
                        saved.key
                    );
                }
                MemoryCommands::Delete { id } => {
                    let deleted = mem_store.delete(&id).await?;
                    println!(
                        "{}",
                        if deleted {
                            format!("Deleted memory '{}'", id)
                        } else {
                            format!("Memory '{}' not found", id)
                        }
                    );
                }
            }
        }
        Commands::McpClients { action } => {
            let mcp_clients = McpClientStore::new(cfg.mcp_clients_dir_path());
            match action {
                McpClientCommands::List => {
                    let servers = mcp_clients.list_servers().await?;
                    if servers.is_empty() {
                        println!("No external MCP servers registered yet.");
                    } else {
                        for s in &servers {
                            let grp = effective_group_label(&s.group);
                            let tags_s = if s.tags.is_empty() {
                                "-".to_string()
                            } else {
                                s.tags.join(",")
                            };
                            println!(
                                "{} | [{}] {} | {} | tags={} | enabled={} | desc={}",
                                s.id, grp, s.name, s.endpoint, tags_s, s.enabled, s.description
                            );
                        }
                        let (tools, errs) = mcp_clients.list_tools(None).await?;
                        if !tools.is_empty() {
                            println!("\nRemote tools ({}):", tools.len());
                            for t in tools {
                                println!(
                                    "  [{}/{}] {} — {}",
                                    t.server_group, t.server_id, t.name, t.description
                                );
                            }
                        }
                        for e in errs {
                            eprintln!("  [warn] {}", e);
                        }
                    }
                }
                McpClientCommands::Add {
                    id,
                    endpoint,
                    name,
                    bearer_token,
                    description,
                    group,
                    tag,
                    allow_tool,
                } => {
                    let saved = mcp_clients
                        .upsert_server(McpServerConfig {
                            id: id.clone(),
                            name: if name.trim().is_empty() { id } else { name },
                            endpoint,
                            bearer_token,
                            headers: std::collections::HashMap::new(),
                            enabled: true,
                            timeout_secs: 20,
                            description,
                            group,
                            tags: tag,
                            tool_allowlist: allow_tool,
                        })
                        .await?;
                    println!(
                        "Saved external MCP server '{}' [{}] -> {}",
                        saved.id,
                        effective_group_label(&saved.group),
                        saved.endpoint
                    );
                }
                McpClientCommands::Probe { id } => {
                    let srv = mcp_clients.get_server(&id).await?;
                    let tools = mcp_clients.probe_server(&srv).await?;
                    println!("Server '{}' exposes {} tools:", id, tools.len());
                    for t in tools {
                        println!("  - {} : {}", t.name, t.description);
                    }
                }
                McpClientCommands::Delete { id } => {
                    let deleted = mcp_clients.delete_server(&id).await?;
                    println!(
                        "{}",
                        if deleted {
                            format!("Deleted external MCP server '{}'", id)
                        } else {
                            format!("External MCP server '{}' not found", id)
                        }
                    );
                }
            }
        }
        Commands::SshHosts { action } => {
            let ssh_hosts = SshHostStore::new(cfg.ssh_hosts_dir_path());
            match action {
                SshHostCommands::List => {
                    let hosts = ssh_hosts.list_hosts().await?;
                    if hosts.is_empty() {
                        println!("No SSH hosts registered yet.");
                    } else {
                        for h in hosts {
                            println!(
                                "{} | [{}] {} | {}@{}:{} | key={} | verify={} | tags={}",
                                h.id,
                                h.group,
                                h.name,
                                h.user,
                                h.host,
                                h.port,
                                h.identity_file,
                                h.verify_host_key,
                                h.tags.join(",")
                            );
                        }
                    }
                }
                SshHostCommands::Add {
                    id,
                    host,
                    user,
                    identity_file,
                    port,
                    name,
                    group,
                    tag,
                    known_hosts_file,
                    no_verify_host_key,
                    description,
                } => {
                    let saved = ssh_hosts
                        .upsert_host(SshHostConfig {
                            id: id.clone(),
                            name: if name.trim().is_empty() { id } else { name },
                            host,
                            port,
                            user,
                            identity_file,
                            verify_host_key: !no_verify_host_key,
                            known_hosts_file,
                            group,
                            enabled: true,
                            tags: tag,
                            timeout_secs: 30,
                            description,
                        })
                        .await?;
                    println!(
                        "Saved SSH host '{}' [{}] -> {}@{}:{}",
                        saved.id, saved.group, saved.user, saved.host, saved.port
                    );
                }
                SshHostCommands::Probe { id } => {
                    let h = ssh_hosts.get_host(&id).await?;
                    let report = ssh_hosts.probe_host(&h).await;
                    println!("{}", serde_json::to_string_pretty(&report)?);
                }
                SshHostCommands::Delete { id } => {
                    let deleted = ssh_hosts.delete_host(&id).await?;
                    println!(
                        "{}",
                        if deleted {
                            format!("Deleted SSH host '{}'", id)
                        } else {
                            format!("SSH host '{}' not found", id)
                        }
                    );
                }
            }
        }
        Commands::Sessions { prune, action } => {
            if let Some(sub) = action {
                match sub {
                    SessionCommands::Fork { session_id, step } => {
                        let forked = store.fork_session(&session_id, step).await?;
                        println!(
                            "Forked session {} -> {} (from step {:?})",
                            session_id, forked.session_id, forked.forked_from_step
                        );
                    }
                    SessionCommands::Compact { session_id } => {
                        let model_opt =
                            if cfg.active_provider().is_some_and(|p| p.has_credentials()) {
                                build_provider(cfg.to_model_config()).ok()
                            } else {
                                None
                            };
                        match compact_session_state(&store, model_opt.as_deref(), &session_id)
                            .await?
                        {
                            Some(outcome) => {
                                println!(
                                    "Compacted session {} ({}, id={}, compacted={} messages, saved {} chars)",
                                    session_id,
                                    outcome.strategy,
                                    outcome.compaction_id,
                                    outcome.compacted_messages,
                                    outcome.saved_chars
                                );
                            }
                            None => {
                                println!(
                                    "Session {} does not have enough history to compact yet.",
                                    session_id
                                );
                            }
                        }
                    }
                }
                return Ok(());
            }
            if let Some(keep) = prune {
                let (deleted, freed) = store.prune_sessions(keep, 0).await?;
                println!(
                    "Pruned {} sessions (freed {:.2} MB), keeping newest {}.",
                    deleted,
                    freed as f64 / (1024.0 * 1024.0),
                    keep
                );
                return Ok(());
            }
            let sessions = store.list_sessions().await?;
            if sessions.is_empty() {
                println!(
                    "No trajectory sessions recorded yet in {}",
                    cfg.agent.data_dir
                );
            } else {
                for s in sessions {
                    println!(
                        "{} | {:?} | profile={} | turns={} steps={} | cache_hit={}/{} | {} | {}",
                        s.session_id,
                        s.status,
                        s.profile.as_str(),
                        s.turns,
                        s.total_steps,
                        s.total_cache_hit_tokens,
                        s.total_prompt_tokens,
                        s.model,
                        s.task
                    );
                }
            }
        }
        Commands::Eval { session_id } => {
            let audit = store.audit_session(&session_id).await?;
            println!("{}", serde_json::to_string_pretty(&audit)?);
        }
        Commands::Analytics { range, json } => {
            let window = mh_core::AnalyticsWindow::parse(Some(&range));
            let pricing = mh_core::PricingStore::new(store.root_dir().join("pricing.json")).load();
            let sched_store =
                mh_scheduler::SchedulerStore::new(store.root_dir().join("scheduler.db"));
            let sched_runs: Vec<mh_core::SchedulerUsageInput> = sched_store
                .list_runs(None, 500)
                .await
                .unwrap_or_default()
                .into_iter()
                .map(|r| mh_core::SchedulerUsageInput {
                    session_id: r.session_id,
                    trigger_source: r.trigger_source,
                    status: r.status,
                    started_at: r.started_at,
                    tokens_used: r.tokens_used,
                })
                .collect();
            let tz_mins = chrono::Local::now().offset().local_minus_utc() / 60;
            let report = mh_core::compute_analytics_report(
                &store,
                &pricing,
                window,
                Some(tz_mins),
                &sched_runs,
                chrono::Utc::now(),
            )
            .await?;
            if json {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&serde_json::json!({
                        "report": report,
                        "pricing": pricing,
                    }))?
                );
            } else {
                let is_cny = pricing.currency.eq_ignore_ascii_case("CNY");
                let fx = if is_cny { pricing.usd_to_cny } else { 1.0 };
                let sym = if is_cny { "¥" } else { "$" };
                let o = &report.overview;
                println!("=== MinHarness Cost & Efficiency ({}) ===", report.window);
                println!(
                    "Cost: {}{:.4}  |  Cache Saved: {}{:.4}  |  MTD: {}{:.4}",
                    sym,
                    o.estimated_cost_usd * fx,
                    sym,
                    o.cache_saved_usd * fx,
                    sym,
                    o.month_to_date_cost_usd * fx
                );
                println!(
                    "Sessions: {} ({:.1}% completed, {} zero-observe)  |  Steps: {}  |  Calls: {}",
                    o.total_sessions,
                    o.completion_percent,
                    o.zero_observe_sessions,
                    o.total_steps,
                    o.total_model_calls
                );
                println!(
                    "Tokens: {} (prompt {}, cache_hit {} / {:.1}%, completion {})",
                    o.total_tokens,
                    o.total_prompt_tokens,
                    o.total_cache_hit_tokens,
                    o.cache_hit_percent,
                    o.total_completion_tokens
                );
                println!(
                    "Latency: avg {}ms / p95 {}ms  |  Actions: {}/{} ({:.1}% ok)  |  Obs: {} (avg {}ms)",
                    o.avg_model_latency_ms,
                    o.p95_model_latency_ms,
                    o.actions_ok,
                    o.actions_total,
                    o.action_success_percent,
                    o.observations,
                    o.avg_capture_ms
                );
                if !report.by_role.is_empty() {
                    println!("\n-- By Role --");
                    for r in &report.by_role {
                        println!(
                            "  {:10} | calls {:4} ({:5.1}%) | avg {:5}ms | tokens {:8} | {}{:.4}",
                            r.role,
                            r.model_calls,
                            r.call_share_percent,
                            r.avg_latency_ms,
                            r.total_tokens,
                            sym,
                            r.estimated_cost_usd * fx
                        );
                    }
                }
                if !report.by_model.is_empty() {
                    println!("\n-- By Model --");
                    for m in &report.by_model {
                        println!(
                            "  {:24} | {:10} | calls {:4} | cache {:5.1}% | avg {:5}ms | {}{:.4}",
                            m.model,
                            m.rate_source,
                            m.model_calls,
                            m.cache_hit_percent,
                            m.avg_latency_ms,
                            sym,
                            m.estimated_cost_usd * fx
                        );
                    }
                }
                if !report.top_sessions.is_empty() {
                    println!("\n-- Top Sessions --");
                    for s in report.top_sessions.iter().take(5) {
                        println!(
                            "  {} | {}{:.4} | {:8} tok | {:>12} | {}",
                            s.session_id,
                            sym,
                            s.estimated_cost_usd * fx,
                            s.total_tokens,
                            s.status,
                            s.task
                        );
                    }
                }
            }
        }
        Commands::Run {
            task,
            max_steps,
            session,
            skill,
            virtual_display,
            profile,
        } => {
            let parsed_profile = match profile.as_deref() {
                Some(raw) => Some(HarnessProfile::parse(raw).with_context(|| {
                    format!(
                        "invalid profile '{}', expected full | gui_minimal | lspilot | kvm | dev",
                        raw
                    )
                })?),
                None => None,
            };
            let model = build_provider(cfg.to_model_config())?;
            let policy = Arc::new(PolicyEngine::new(cfg.to_policy_config()));
            let mut agent_cfg = cfg.to_agent_config();
            if let Some(ms) = max_steps {
                agent_cfg.max_steps = ms;
            }
            let memory_store = MemoryStore::new(cfg.memory_dir_path());
            let jobs = Arc::new(JobManager::new());
            let mcp_clients = McpClientStore::new(cfg.mcp_clients_dir_path());
            let ssh_hosts = SshHostStore::new(cfg.ssh_hosts_dir_path());
            let model_factory = web::build_model_factory(cfg.clone());
            let approvals = Arc::new(ApprovalBroker::new());
            let (tx, mut rx) = broadcast::channel::<mh_core::events::TimestampedEvent>(256);
            let cancel = CancellationToken::new();

            if cfg.policy.enable_volume_killswitch {
                spawn_volume_killswitch(cancel.clone());
            }

            let cancel_sig = cancel.clone();
            tokio::spawn(async move {
                if tokio::signal::ctrl_c().await.is_ok() {
                    eprintln!("\n[MinHarness] Ctrl-C received, cancelling task...");
                    cancel_sig.cancel();
                }
            });

            let approvals_cli = approvals.clone();
            let printer = tokio::spawn(async move {
                while let Ok(ev) = rx.recv().await {
                    match ev.event {
                        HarnessEvent::SessionStarted { task, model, mode } => {
                            println!("=== MinHarness Session {} ===", ev.session_id);
                            println!("Task: {} | Model: {} | Mode: {:?}\n", task, model, mode);
                        }
                        HarnessEvent::TurnStarted { turn_index, task } => {
                            println!(
                                "\n=== Continuing Session {} (Turn {}) ===",
                                ev.session_id, turn_index
                            );
                            println!("Task: {}\n", task);
                        }
                        HarnessEvent::SkillActivated {
                            step,
                            skill_id,
                            skill_name,
                        } => {
                            println!(
                                "[Step {}] Skill Activated: {} ({})",
                                step, skill_name, skill_id
                            );
                        }
                        HarnessEvent::SkillCultivated {
                            skill_id,
                            skill_name,
                            version,
                            action,
                        } => {
                            println!(
                                "[Skill] {} {} ({}) -> v{}",
                                action, skill_name, skill_id, version
                            );
                        }
                        HarnessEvent::StepObserved {
                            step,
                            foreground_package,
                            node_count,
                            capture_ms,
                            ..
                        } => {
                            println!(
                                "[Step {}] Observed {} ({} nodes, {}ms)",
                                step, foreground_package, node_count, capture_ms
                            );
                        }
                        HarnessEvent::RetryNotice {
                            step,
                            attempt,
                            reason,
                            wait_ms,
                        } => {
                            println!(
                                "[Step {}] Retry #{} in {}ms: {}",
                                step, attempt, wait_ms, reason
                            );
                        }
                        HarnessEvent::ContextCompacted {
                            step,
                            compacted_messages,
                            saved_chars,
                            compaction_id,
                            strategy,
                        } => {
                            println!(
                                "[Step {}] Compacted {} msgs ({}, id={}, saved {} chars)",
                                step,
                                compacted_messages,
                                strategy.as_deref().unwrap_or("checkpoint"),
                                compaction_id.as_deref().unwrap_or("-"),
                                saved_chars
                            );
                        }
                        HarnessEvent::OutputSpilled {
                            step,
                            tool_name,
                            spill_id,
                            total_chars,
                            total_lines,
                            inline_chars,
                        } => {
                            println!(
                                "[Step {}] Spilled {} ({} lines / {} chars -> {} inline, id={})",
                                step, tool_name, total_lines, total_chars, inline_chars, spill_id
                            );
                        }
                        HarnessEvent::MemoryUpdated {
                            action,
                            memory_id,
                            category,
                            key,
                        } => {
                            println!(
                                "[Memory] {} [{}] '{}' ({})",
                                action, category, key, memory_id
                            );
                        }
                        HarnessEvent::SessionForked {
                            parent_session_id,
                            forked_from_step,
                        } => {
                            println!(
                                "[Fork] branched from {} @ step {}",
                                parent_session_id, forked_from_step
                            );
                        }
                        HarnessEvent::ModelResponded {
                            step,
                            reasoning,
                            tool_calls,
                            usage,
                            latency_ms,
                            model,
                            model_role,
                            ..
                        } => {
                            if let Some(r) = reasoning.filter(|s| !s.trim().is_empty()) {
                                println!("[Step {}] Thinking: {}", step, r.trim());
                            }
                            for tc in &tool_calls {
                                println!(
                                    "[Step {}] Call: {}({})",
                                    step, tc.function.name, tc.function.arguments
                                );
                            }
                            let role_tag =
                                match (model_role, model.as_deref().filter(|s| !s.is_empty())) {
                                    (Some(r), Some(m)) if r != mh_core::ModelRole::Primary => {
                                        format!(" [{}:{}]", r.as_str(), m)
                                    }
                                    (_, Some(m)) => format!(" [{}]", m),
                                    _ => String::new(),
                                };
                            println!(
                                "[Step {}] Model{} {}ms | tokens: prompt={} (cache_hit={}), completion={}",
                                step,
                                role_tag,
                                latency_ms,
                                usage.prompt_tokens,
                                usage.prompt_cache_hit_tokens,
                                usage.completion_tokens
                            );
                        }
                        HarnessEvent::ApprovalRequested {
                            request_id,
                            step,
                            kind,
                            action,
                            reason,
                            risk,
                            options,
                            scope_key,
                            ..
                        } => {
                            println!(
                                "\n>>> [HITL Step {} ({}, risk={:?})] {}",
                                step, kind, risk, reason
                            );
                            if !options.is_empty() {
                                println!(">>> Options:");
                                for (idx, opt) in options.iter().enumerate() {
                                    println!("    {}. {}", idx + 1, opt);
                                }
                            } else {
                                println!(
                                    ">>> Action: {}",
                                    serde_json::to_string(&action).unwrap_or_default()
                                );
                            }
                            let appr = approvals_cli.clone();
                            let options_owned = options.clone();
                            let has_scope = scope_key.is_some();
                            tokio::task::spawn_blocking(move || {
                                if !options_owned.is_empty() {
                                    print!(
                                        "Pick option [1-{}] or reply text [N]: ",
                                        options_owned.len()
                                    );
                                } else if has_scope {
                                    print!(
                                        "Approve? [y / a(allow same category this session) / N] (optional note after space): "
                                    );
                                } else {
                                    print!("Approve/Continue? [y/N] (optional note after space): ");
                                }
                                let _ = io::stdout().flush();
                                let mut line = String::new();
                                let _ = io::stdin().read_line(&mut line);
                                let trimmed = line.trim();
                                let lower = trimmed.to_ascii_lowercase();
                                let (approved, allow_session_scope, note) = if !options_owned
                                    .is_empty()
                                {
                                    let first_tok = trimmed.split_whitespace().next().unwrap_or("");
                                    if let Ok(idx) = first_tok.parse::<usize>() {
                                        if idx >= 1 && idx <= options_owned.len() {
                                            let chosen = &options_owned[idx - 1];
                                            let rest = trimmed[first_tok.len()..].trim();
                                            let full_note = if rest.is_empty() {
                                                chosen.clone()
                                            } else {
                                                format!("{} ({})", chosen, rest)
                                            };
                                            (true, false, Some(full_note))
                                        } else {
                                            (false, false, None)
                                        }
                                    } else if !trimmed.is_empty() && lower != "n" && lower != "no" {
                                        (true, false, Some(trimmed.to_string()))
                                    } else {
                                        (false, false, None)
                                    }
                                } else {
                                    let is_scope = lower == "a" || lower.starts_with("a ");
                                    let is_yes = lower.starts_with('y') || is_scope;
                                    let n = trimmed
                                        .split_once(' ')
                                        .map(|(_, rest)| rest.trim().to_string())
                                        .filter(|s| !s.is_empty());
                                    (is_yes, has_scope && is_scope, n)
                                };
                                tokio::runtime::Handle::current().block_on(appr.resolve(
                                    &request_id,
                                    ApprovalOutcome {
                                        approved,
                                        note,
                                        allow_session_scope,
                                    },
                                ));
                            });
                        }
                        HarnessEvent::TodoUpdated {
                            step,
                            items,
                            completed,
                            total,
                            active_title,
                        } => {
                            let active = active_title.as_deref().unwrap_or("-");
                            let titles: Vec<String> = items
                                .iter()
                                .map(|i| format!("[{:?}] {}", i.status, i.title))
                                .collect();
                            println!(
                                "[Step {}] Todo {}/{} (active={}): {}",
                                step,
                                completed,
                                total,
                                active,
                                titles.join(" | ")
                            );
                        }
                        HarnessEvent::JobUpdated {
                            job_id,
                            kind,
                            label,
                            status,
                            output_preview,
                        } => {
                            let preview = if output_preview.trim().is_empty() {
                                String::new()
                            } else {
                                format!(" -> {}", output_preview.trim())
                            };
                            println!(
                                "[Job {}] {} '{}' {:?}{}",
                                job_id, kind, label, status, preview
                            );
                        }
                        HarnessEvent::SubagentEvent {
                            step,
                            subagent_session_id,
                            status,
                            model,
                            profile,
                            virtual_display,
                            summary,
                        } => {
                            println!(
                                "[Step {}] Subagent {} ({}, profile={}, vdisplay={}) [{}]: {}",
                                step,
                                subagent_session_id,
                                status,
                                profile,
                                virtual_display,
                                model,
                                summary
                            );
                        }
                        HarnessEvent::ActionExecuted {
                            step,
                            ok,
                            output,
                            duration_ms,
                            ..
                        } => {
                            println!(
                                "[Step {}] Action {} ({}ms): {}",
                                step,
                                if ok { "OK" } else { "ERR" },
                                duration_ms,
                                output
                            );
                        }
                        HarnessEvent::StuckWarning {
                            step,
                            identical_count,
                        } => {
                            println!(
                                "[Step {}] WARNING: stuck/loop count={}; nudging model",
                                step, identical_count
                            );
                        }
                        HarnessEvent::SessionFinished {
                            status,
                            summary,
                            total_steps,
                            total_prompt_tokens,
                            total_cache_hit_tokens,
                            total_completion_tokens,
                            action_cards,
                        } => {
                            println!("\n=== Finished: {:?} (steps={}) ===", status, total_steps);
                            println!("Summary: {}", summary);
                            if !action_cards.is_empty() {
                                println!("Action Cards:");
                                for c in action_cards {
                                    println!(
                                        "  - [{} ({})]: {}",
                                        c.label,
                                        c.kind.as_deref().unwrap_or("followup"),
                                        c.prompt
                                    );
                                }
                            }
                            println!(
                                "Tokens: prompt={} (cache_hit={}), completion={}",
                                total_prompt_tokens,
                                total_cache_hit_tokens,
                                total_completion_tokens
                            );
                        }
                        _ => {}
                    }
                }
            });

            let runner = AgentRunner::new(agent_cfg, device, model, policy, store, approvals, tx)
                .with_skills(skills)
                .with_memory(memory_store)
                .with_jobs(jobs)
                .with_mcp_clients(mcp_clients)
                .with_ssh_hosts(ssh_hosts)
                .with_model_factory(model_factory);
            let res = runner
                .run_with_options(
                    &task,
                    RunOptions {
                        continue_session_id: session,
                        skill_ids: skill,
                        practice_skill_id: None,
                        virtual_display,
                        profile: parsed_profile,
                        ..Default::default()
                    },
                    cancel,
                )
                .await;
            drop(runner);
            let _ = printer.await;
            res?;
        }
        Commands::Mcp => {
            let auth_token = resolve_or_create_auth_token(None, &cfg)?;
            let state = web::WebState::new(cfg, cfg_path, auth_token, device, store, skills);
            mcp::run_mcp_stdio(state).await?;
        }
        Commands::Forensics {
            focus,
            package,
            sample_secs,
        } => {
            let report = device
                .run_forensics(&focus, package.as_deref(), sample_secs)
                .await?;
            println!("{}", report);
        }
        Commands::LocalLlm { action } => {
            let mgr = local_llm::LocalLlmManager::new(store.root_dir());
            let cache = mh_core::LocalHealthCache::new();
            let fb = cfg.to_local_fallback_config();
            match action {
                LocalLlmCommands::Status { json } => {
                    let st = mgr
                        .status(&cfg.local_llm, store.root_dir(), &fb, &cache, false)
                        .await;
                    if json {
                        println!("{}", serde_json::to_string_pretty(&st)?);
                    } else {
                        println!(
                            "Status: {} | PID: {} | Endpoint: {} | Model: {}",
                            if st.running { "RUNNING" } else { "STOPPED" },
                            st.pid.map(|p| p.to_string()).unwrap_or_else(|| "-".into()),
                            st.endpoint_url,
                            st.active_model
                                .as_deref()
                                .filter(|s| !s.is_empty())
                                .or_else(|| {
                                    let s = st.config.selected_model.as_str();
                                    (!s.is_empty()).then_some(s)
                                })
                                .unwrap_or("-")
                        );
                        println!(
                            "Binary: {} ({})",
                            if st.binary_path.is_empty() {
                                "(not found)"
                            } else {
                                &st.binary_path
                            },
                            if st.binary_detected {
                                "READY"
                            } else {
                                "MISSING"
                            }
                        );
                        if let Some(ref e) = st.binary_error {
                            println!("Binary Note: {}", e);
                        }
                        println!(
                            "Models Dir: {} ({} .gguf files)",
                            st.models_dir, st.models_count
                        );
                        if let Some(ref e) = st.last_error {
                            println!("Last Error: {}", e);
                        }
                    }
                }
                LocalLlmCommands::Models { json } => {
                    let scan = mgr.list_models(&cfg.local_llm, store.root_dir()).await;
                    if json {
                        println!("{}", serde_json::to_string_pretty(&scan)?);
                    } else {
                        println!(
                            "Models Dir: {} (exists={}, skipped_invalid={})",
                            scan.models_dir, scan.exists, scan.skipped_invalid
                        );
                        if scan.models.is_empty() {
                            println!("  (no valid .gguf models found)");
                        } else {
                            for m in scan.models {
                                println!(
                                    "  {} {:36} | {:8.1} MiB | magic={}",
                                    if m.active { "*" } else { " " },
                                    m.relative_path,
                                    m.size_bytes as f64 / (1024.0 * 1024.0),
                                    if m.gguf_magic_ok { "GGUF" } else { "INVALID" }
                                );
                            }
                        }
                    }
                }
                LocalLlmCommands::Probe { force, json } => {
                    let health = mgr.probe(&cfg.local_llm, &fb, &cache, force).await;
                    if json {
                        println!("{}", serde_json::to_string_pretty(&health)?);
                    } else {
                        println!(
                            "Endpoint: {} | Healthy: {} | Latency: {}ms | Models: {}",
                            health.endpoint_url,
                            health.healthy,
                            health.latency_ms,
                            if health.models.is_empty() {
                                "-".to_string()
                            } else {
                                health.models.join(", ")
                            }
                        );
                        if let Some(ref err) = health.error {
                            println!("Error: {}", err);
                        }
                    }
                }
                LocalLlmCommands::Start {
                    model,
                    bin,
                    models_dir,
                    host,
                    port,
                    ctx_size,
                    threads,
                    gpu_layers,
                    allow_non_loopback,
                    wait_secs,
                } => {
                    let mut run_cfg = cfg.local_llm.clone();
                    if let Some(b) = bin {
                        run_cfg.binary_path = b.display().to_string();
                    }
                    if let Some(d) = models_dir {
                        run_cfg.models_dir = d.display().to_string();
                    }
                    if let Some(h) = host {
                        run_cfg.host = h;
                    }
                    if let Some(p) = port {
                        run_cfg.port = p;
                    }
                    if let Some(c) = ctx_size {
                        run_cfg.ctx_size = c;
                    }
                    if let Some(t) = threads {
                        run_cfg.threads = t;
                    }
                    if let Some(g) = gpu_layers {
                        run_cfg.gpu_layers = g;
                    }
                    if allow_non_loopback {
                        run_cfg.allow_non_loopback = true;
                    }
                    let st = mgr
                        .start(&run_cfg, store.root_dir(), model.as_deref(), true)
                        .await?;
                    println!(
                        "Started local LLM engine (pid={}) -> {} (model={})",
                        st.pid.unwrap_or(0),
                        st.endpoint_url,
                        st.active_model.as_deref().unwrap_or("-")
                    );
                    if wait_secs > 0 {
                        let deadline = tokio::time::Instant::now()
                            + std::time::Duration::from_secs(wait_secs.min(60));
                        let mut ok = false;
                        while tokio::time::Instant::now() < deadline {
                            let h = mgr.probe(&run_cfg, &fb, &cache, true).await;
                            if h.healthy {
                                println!(
                                    "Health probe OK ({}ms, models={})",
                                    h.latency_ms,
                                    h.models.join(", ")
                                );
                                ok = true;
                                break;
                            }
                            tokio::time::sleep(std::time::Duration::from_millis(250)).await;
                        }
                        if !ok {
                            println!("Health probe did not report ready within {}s", wait_secs);
                        }
                    }
                }
                LocalLlmCommands::Stop => {
                    let (stopped, pid, code) = mgr.stop().await?;
                    if stopped {
                        println!(
                            "Stopped local LLM engine (pid={:?}, exit_code={:?})",
                            pid, code
                        );
                    } else {
                        println!("Local LLM engine is not running.");
                    }
                }
            }
        }
        Commands::Serve {
            bind,
            port,
            auth_token_file,
            tls,
            tls_cert,
            tls_key,
            tls_self_signed,
            allow_legacy_query_token,
        } => {
            let bind_str = config::validate_server_bind(bind.as_deref(), port, &cfg.server.bind)?;
            let addr: SocketAddr = bind_str
                .parse()
                .with_context(|| format!("invalid bind address '{}'", bind_str))?;
            cfg.server.bind = addr.to_string();
            if tls {
                cfg.server.tls_enabled = true;
            }
            if let Some(p) = tls_cert {
                cfg.server.tls_cert_path = p.display().to_string();
            }
            if let Some(p) = tls_key {
                cfg.server.tls_key_path = p.display().to_string();
            }
            if tls_self_signed {
                cfg.server.tls_self_signed = true;
            }
            if allow_legacy_query_token {
                cfg.server.allow_legacy_query_token = true;
            }

            let tls_runtime = if cfg.server.tls_enabled {
                let rt = web::tls::load_or_generate_tls(&cfg.server, store.root_dir(), addr.ip())
                    .context("TLS initialization failed (refusing insecure HTTP fallback)")?;
                Some(rt)
            } else {
                None
            };

            let auth_token = resolve_or_create_auth_token(auth_token_file.as_deref(), &cfg)?;
            let state = web::WebState::new(cfg, cfg_path, auth_token, device, store, skills);
            if let Some(ref rt) = tls_runtime {
                state
                    .set_tls_metadata(rt.fingerprint_sha256.clone(), rt.expires_at.clone())
                    .await;
            }
            let sched_cancel = CancellationToken::new();
            scheduler_runner::spawn_scheduler_loops(state.clone(), sched_cancel.clone());
            state
                .channels
                .start_all(state.clone(), sched_cancel.clone())
                .await;
            let app = web::router(state.clone());

            let scheme = if tls_runtime.is_some() {
                "https"
            } else {
                "http"
            };
            let display_host = if addr.ip().is_unspecified() {
                if addr.is_ipv6() {
                    format!("[::1]:{}", addr.port())
                } else {
                    format!("127.0.0.1:{}", addr.port())
                }
            } else {
                addr.to_string()
            };
            info!(
                scheme = %scheme,
                addr = %addr,
                tls = tls_runtime.is_some(),
                "MinHarness Web UI listening on {}://{}",
                scheme,
                addr
            );
            println!("MinHarness Web UI ready -> {}://{}/", scheme, display_host);
            if let Some(ref rt) = tls_runtime {
                println!(
                    "TLS cert ({}): {} [SHA-256 {}]",
                    if rt.self_signed {
                        "self-signed"
                    } else {
                        "custom PEM"
                    },
                    rt.cert_path.display(),
                    rt.fingerprint_sha256
                );
            }
            if let Ok(startup_pair) = state.pairing.create_code(
                300,
                web::pairing::DEFAULT_SESSION_TTL_SECS,
                Some("Startup CLI"),
            ) {
                println!(
                    "One-time pairing code (expires in {}s): {}",
                    startup_pair.ttl_secs, startup_pair.code
                );
                println!(
                    "Quick pair link (fragment stays client-side): {}://{}/#pair={}",
                    scheme, display_host, startup_pair.code
                );
            }

            let listener = tokio::net::TcpListener::bind(addr)
                .await
                .with_context(|| format!("failed to bind {}", addr))?;
            let serve_res = match tls_runtime {
                Some(rt) => web::tls::serve_https(listener, app, rt).await,
                None => web::tls::serve_http(listener, app).await,
            };
            if let Err(err) = serve_res {
                error!(error = %err, "web server exited with error");
                return Err(err);
            }
        }
    }

    Ok(())
}
