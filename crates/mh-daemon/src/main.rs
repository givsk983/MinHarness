mod config;
mod web;

use anyhow::{Context, Result};
use clap::{Parser, Subcommand};
use config::AppConfig;
use mh_android::{spawn_volume_killswitch, DeviceBackend, ShellDeviceBackend, TransportMode};
use mh_core::{
    events::HarnessEvent, AgentRunner, ApprovalBroker, ApprovalOutcome, TrajectoryStore,
};
use mh_model::OpenAiCompatProvider;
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

    /// Override model name (e.g. deepseek-flash, deepseek-v4-pro)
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
        #[arg(long)]
        max_steps: Option<u32>,
        /// Continue an existing trajectory session in multi-turn mode
        #[arg(long)]
        session: Option<String>,
    },
    /// Start HTTP + WebSocket daemon with embedded Trajectory Web UI
    Serve {
        /// Listen address (e.g. 127.0.0.1:18080 or 0.0.0.0:18080)
        #[arg(long)]
        bind: Option<String>,
        /// Path to a 0600 file containing the shared auth bearer token (recommended on Android)
        #[arg(long)]
        auth_token_file: Option<PathBuf>,
    },
    /// List recorded trajectory sessions
    Sessions {
        /// Prune old sessions keeping only the newest N sessions
        #[arg(long)]
        prune: Option<usize>,
    },
    /// Audit / evaluate metrics for a recorded trajectory session
    Eval { session_id: String },
}

fn resolve_or_create_auth_token(
    token_file: Option<&Path>,
    cfg: &AppConfig,
) -> Result<String> {
    if let Some(p) = token_file {
        if let Ok(raw) = std::fs::read_to_string(p) {
            let trimmed = raw.trim();
            if trimmed.len() >= 16 {
                return Ok(trimmed.to_string());
            }
        }
    }
    if !cfg.server.auth_token.trim().is_empty() {
        return Ok(cfg.server.auth_token.trim().to_string());
    }

    let fallback_path = Path::new(&cfg.agent.data_dir).join(".auth_token");
    if let Ok(raw) = std::fs::read_to_string(&fallback_path) {
        let trimmed = raw.trim();
        if trimmed.len() >= 16 {
            return Ok(trimmed.to_string());
        }
    }

    // Generate cryptographically random 256-bit (64 hex chars) token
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
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| "info,hyper=warn,reqwest=warn".into()),
        )
        .init();

    let cli = Cli::parse();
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
    if let Some(m) = cli.model {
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
        Commands::Sessions { prune } => {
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
                        "{} | {:?} | turns={} steps={} | cache_hit={}/{} | {} | {}",
                        s.session_id,
                        s.status,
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
        Commands::Run {
            task,
            max_steps,
            session,
        } => {
            let model = Arc::new(OpenAiCompatProvider::new(cfg.to_model_config())?);
            let policy = Arc::new(PolicyEngine::new(cfg.to_policy_config()));
            let mut agent_cfg = cfg.to_agent_config();
            if let Some(ms) = max_steps {
                agent_cfg.max_steps = ms;
            }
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
                        } => {
                            println!(
                                "[Step {}] Compacted {} old observations (saved {} chars)",
                                step, compacted_messages, saved_chars
                            );
                        }
                        HarnessEvent::ModelResponded {
                            step,
                            reasoning,
                            tool_calls,
                            usage,
                            latency_ms,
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
                            println!(
                                "[Step {}] Model {}ms | tokens: prompt={} (cache_hit={}), completion={}",
                                step,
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
                        } => {
                            println!(
                                "\n>>> [HITL Step {} ({}, risk={:?})] {}",
                                step, kind, risk, reason
                            );
                            println!(
                                ">>> Action: {}",
                                serde_json::to_string(&action).unwrap_or_default()
                            );
                            let appr = approvals_cli.clone();
                            tokio::task::spawn_blocking(move || {
                                print!("Approve/Continue? [y/N] (optional note after space): ");
                                let _ = io::stdout().flush();
                                let mut line = String::new();
                                let _ = io::stdin().read_line(&mut line);
                                let trimmed = line.trim();
                                let approved = trimmed.to_lowercase().starts_with('y');
                                let note = trimmed
                                    .split_once(' ')
                                    .map(|(_, rest)| rest.trim().to_string())
                                    .filter(|s| !s.is_empty());
                                tokio::runtime::Handle::current().block_on(appr.resolve(
                                    &request_id,
                                    ApprovalOutcome { approved, note },
                                ));
                            });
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
                        } => {
                            println!("\n=== Finished: {:?} (steps={}) ===", status, total_steps);
                            println!("Summary: {}", summary);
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

            let runner = AgentRunner::new(
                agent_cfg,
                device,
                model,
                policy,
                store,
                approvals,
                tx,
            );
            let res = runner
                .run_with_session(&task, session.as_deref(), cancel)
                .await;
            drop(runner);
            let _ = printer.await;
            res?;
        }
        Commands::Serve {
            bind,
            auth_token_file,
        } => {
            let bind_str = bind.unwrap_or_else(|| cfg.server.bind.clone());
            let addr: SocketAddr = bind_str
                .parse()
                .with_context(|| format!("invalid bind address '{}'", bind_str))?;

            let auth_token = resolve_or_create_auth_token(auth_token_file.as_deref(), &cfg)?;
            let cfg_path = cli
                .config
                .clone()
                .unwrap_or_else(|| PathBuf::from("minharness.toml"));
            let state = web::WebState::new(cfg, cfg_path, auth_token.clone(), device, store);
            let app = web::router(state);

            info!("MinHarness Web UI listening on http://{}", addr);
            println!(
                "MinHarness Web UI ready -> http://{}/?token={}",
                addr, auth_token
            );

            let listener = tokio::net::TcpListener::bind(addr)
                .await
                .with_context(|| format!("failed to bind {}", addr))?;
            if let Err(err) = axum::serve(listener, app).await {
                error!(error = %err, "web server exited with error");
                return Err(err.into());
            }
        }
    }

    Ok(())
}
