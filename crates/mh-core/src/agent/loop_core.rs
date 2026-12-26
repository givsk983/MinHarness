use super::dispatch::{TurnDispatchCtx, TurnDispatchOutcome};
use super::local_fallback::is_cloud_unavailable_error;
use super::observe::{strip_images_for_checkpoint, wrap_screen_observation};
use super::prompt::build_system_prompt;
use super::steering;
use super::router::{
    has_pending_user_image, prepare_messages_for_model, ModelRole, ModelRouter, StepRoutingInput,
};
use super::{
    model_likely_supports_vision, AgentRunResult, AgentRunner, ObserveMode, RunOptions,
    SteerMessage, TaskAttachment,
};
use crate::compaction::{compact_messages_deterministic, compact_messages_with_model};
use crate::events::{HarnessEvent, SessionStatus};
use crate::memory::render_for_turn_preamble;
use crate::profile::HarnessProfile;
use crate::skills::render_skill_for_agent;
use crate::spill::SpillStore;
use crate::subagent::MAX_SUBAGENT_DEPTH;
use crate::tools::{build_tools_with_flags, ToolBuildFlags};
use crate::trajectory::{
    CheckpointWriter, ConversationState, PreparedSession, SessionMeta, StepCheckpoint, TrajectoryStore,
};
use anyhow::{Context, Result};
use chrono::Utc;
use mh_android::{ActionCard, DisplayTarget, UiSnapshot};
use mh_model::{sanitize_tool_call_history, ChatMessage, ContentPart, DeltaSink, ImageUrlPart, MessageContent, RetrySink};
use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::time::Instant;
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;
use tracing::{info, warn};
use uuid::Uuid;

impl AgentRunner {
    /// Full entry point also supporting mid-run user steering messages via an unbounded channel.
    pub async fn run_with_options_and_steer(
        &self,
        task: &str,
        opts: RunOptions,
        steer_rx: Option<mpsc::UnboundedReceiver<String>>,
        cancel: CancellationToken,
    ) -> Result<AgentRunResult> {
        let resume = opts.continue_session_id.as_ref().filter(|s| !s.trim().is_empty());
        let sid = resume
            .or(opts.session_id_override.as_ref())
            .filter(|s| !s.trim().is_empty())
            .cloned()
            .unwrap_or_else(|| {
                format!("{}_{}", Utc::now().format("%Y%m%d_%H%M%S"), &Uuid::new_v4().to_string()[..8])
            });
        let session = self.store.prepare_session(sid, resume.is_some()).await?;
        self.run_prepared(session, task, opts, steer_rx, cancel).await
    }

    pub async fn run_prepared(
        &self,
        session: PreparedSession,
        task: &str,
        opts: RunOptions,
        steer_rx: Option<mpsc::UnboundedReceiver<String>>,
        cancel: CancellationToken,
    ) -> Result<AgentRunResult> {
        self.run_prepared_inner(session, task, opts, steer_rx.map(steering::Receiver::Plain), cancel).await
    }

    /// Daemon callers reserve and validate the session before acknowledging it.
    pub async fn run_prepared_with_steer_receipts(
        &self,
        session: PreparedSession,
        task: &str,
        opts: RunOptions,
        steer_rx: mpsc::UnboundedReceiver<SteerMessage>,
        cancel: CancellationToken,
    ) -> Result<AgentRunResult> {
        self.run_prepared_inner(session, task, opts, Some(steering::Receiver::Tracked(steer_rx)), cancel).await
    }

    async fn run_prepared_inner(
        &self,
        session: PreparedSession,
        task: &str,
        opts: RunOptions,
        mut steer_rx: Option<steering::Receiver>,
        cancel: CancellationToken,
    ) -> Result<AgentRunResult> {
        let PreparedSession {
            id: sid,
            history,
            lock: _lease,
        } = session;
        let now = Utc::now();
        let skills_active = self.cfg.enable_skills && self.skills.is_some();
        let catalog = if let Some(ref sk) = self.skills.as_ref().filter(|_| skills_active) {
            sk.list_skills().await.unwrap_or_default()
        } else {
            Vec::new()
        };

        let spill_enabled = self.cfg.max_inline_tool_chars > 0;
        let memory_active = self.cfg.enable_memory && self.memory.is_some();
        let subagent_enabled = self.cfg.subagent_depth < MAX_SUBAGENT_DEPTH;
        let mcp_clients_enabled = self.mcp_clients.is_some();
        let ssh_hosts_enabled = self.ssh_hosts.is_some();
        let effective_max_prompt_tokens = opts
            .max_prompt_tokens
            .filter(|&v| v > 0)
            .unwrap_or(self.cfg.max_prompt_tokens);
        let approval_timeout_secs = opts
            .approval_timeout_secs
            .unwrap_or(self.cfg.approval_timeout_secs);

        let vision_enabled = self.cfg.enable_vision || !self.cfg.vision_model.trim().is_empty();
        let (session_id, mut meta, mut messages, mut step_offset, effective_profile) =
            if let Some((mut prev_meta, mut previous)) = history {
                // Strip old reasoning_content from previous turns (DeepSeek multi-turn protocol)
                // and repair any legacy corrupted tool-call history before appending the new turn.
                for m in &mut previous {
                    m.reasoning_content = None;
                }
                let step_offset = prev_meta.total_steps;
                let eff_profile = opts.profile.unwrap_or(prev_meta.profile);
                prev_meta.profile = eff_profile;
                prev_meta.status = SessionStatus::Running;
                prev_meta.updated_at = now;
                prev_meta.turns = prev_meta.turns.checked_add(1).context("session turn overflow")?;
                prev_meta.model = self.model.model_name().to_string();
                self.store.write_meta(&prev_meta).await?;
                self.emit(
                    &sid,
                    HarnessEvent::TurnStarted {
                        turn_index: prev_meta.turns,
                        task: task.to_string(),
                    },
                )
                .await;
                (
                    sid,
                    prev_meta,
                    sanitize_tool_call_history(&previous),
                    step_offset,
                    eff_profile,
                )
            } else {
                let eff_profile = opts.profile.unwrap_or(self.cfg.profile);
                let m = SessionMeta {
                    session_id: sid.clone(),
                    task: task.to_string(),
                    model: self.model.model_name().to_string(),
                    status: SessionStatus::Running,
                    summary: String::new(),
                    created_at: now,
                    updated_at: now,
                    turns: 1,
                    total_steps: 0,
                    total_prompt_tokens: 0,
                    total_cache_hit_tokens: 0,
                    total_completion_tokens: 0,
                    profile: eff_profile,
                    parent_session_id: None,
                    forked_from_step: None,
                    role_call_counts: BTreeMap::new(),
                    model_call_counts: BTreeMap::new(),
                };
                self.store.init_session(&m).await?;
                self.emit(
                    &sid,
                    HarnessEvent::SessionStarted {
                        task: task.to_string(),
                        model: self.model.model_name().to_string(),
                        mode: self.policy.mode(),
                    },
                )
                .await;
                let sys_prompt = build_system_prompt(
                    eff_profile,
                    self.cfg.include_shell_tool,
                    vision_enabled,
                    self.cfg.enable_dev_tools,
                    memory_active,
                    spill_enabled,
                    subagent_enabled,
                    mcp_clients_enabled,
                    ssh_hosts_enabled,
                    &catalog,
                );
                (
                    sid,
                    m,
                    vec![ChatMessage::system(sys_prompt)],
                    0u32,
                    eff_profile,
                )
            };

        // Initialize the session first so even a cancelled wait has a durable terminal event.
        let mut activated_skill_ids = HashSet::new();
        let (virtual_guard, mut display_target) = if opts.virtual_display {
            match self.acquire_virtual_display(&cancel).await {
                Ok((guard, target)) => (Some(guard), target),
                Err((status, summary)) => {
                    steering::close(self, &session_id, steer_rx).await;
                    return self
                        .finalize_session(
                            &session_id,
                            &mut meta,
                            &messages,
                            &activated_skill_ids,
                            status,
                            summary.into(),
                            step_offset,
                            Vec::new(),
                        )
                        .await;
                }
            }
        } else {
            (None, DisplayTarget::Main)
        };
        let holds_virtual_lock = virtual_guard.is_some();

        let tools = build_tools_with_flags(ToolBuildFlags {
            profile: effective_profile,
            include_shell: self.cfg.include_shell_tool,
            enable_vision: self.cfg.enable_vision || !self.cfg.vision_model.trim().is_empty(),
            enable_skills: skills_active,
            enable_dev_tools: self.cfg.enable_dev_tools,
            enable_memory: memory_active,
            enable_spill: spill_enabled,
            enable_subagent: subagent_enabled,
            enable_mcp_clients: mcp_clients_enabled,
            enable_ssh_hosts: ssh_hosts_enabled,
        });
        let spill_store = SpillStore::new(self.store.root_dir());

        let memory_preamble = if let Some(ref mem_store) = self.memory.as_ref().filter(|_| memory_active) {
            let matched_mem = mem_store.match_for_task(task, 6).await;
            render_for_turn_preamble(&matched_mem)
        } else {
            String::new()
        };

        // Preload explicitly selected or practice-mode skills
        let mut skill_preamble = String::new();
        if let Some(ref sk_store) = self.skills.as_ref().filter(|_| skills_active) {
            let mut preload_ids: Vec<String> = opts.skill_ids.clone();
            if let Some(ref pid) = opts.practice_skill_id {
                if !pid.trim().is_empty() && !preload_ids.contains(pid) {
                    preload_ids.push(pid.clone());
                }
            }
            for sid in &preload_ids {
                if let Ok(skill) = sk_store.get_skill(sid).await {
                    activated_skill_ids.insert(skill.meta.id.clone());
                    self.emit(
                        &session_id,
                        HarnessEvent::SkillActivated {
                            step: step_offset,
                            skill_id: skill.meta.id.clone(),
                            skill_name: skill.meta.name.clone(),
                        },
                    )
                    .await;
                    skill_preamble.push_str("\n\n");
                    skill_preamble.push_str(&render_skill_for_agent(&skill));
                }
            }
            if opts.practice_skill_id.is_some() {
                skill_preamble.push_str(
                    "\n\n[Skill Practice Mode]: Follow the preloaded skill carefully. If you encounter any UI change, popup, or pitfall not documented in the skill, call `record_skill_lesson` so this skill learns and levels up.",
                );
            } else if preload_ids.is_empty() {
                let matched = sk_store.match_skills_for_task(task, 3).await;
                if !matched.is_empty() {
                    let names: Vec<String> = matched
                        .iter()
                        .map(|m| format!("`{}` ({})", m.id, m.name))
                        .collect();
                    skill_preamble.push_str(&format!(
                        "\n\n[Matched Cultivated Skills]: {} — call `load_skill(skill_id)` if relevant before acting.",
                        names.join(", ")
                    ));
                }
            }
        }

        let effective_observe_mode = opts.observe_mode.unwrap_or(self.cfg.observe_mode);
        let skip_initial_observe = match effective_observe_mode {
            ObserveMode::Lazy => true,
            ObserveMode::Always => false,
            ObserveMode::Auto => {
                effective_profile.prefers_lazy_observe()
                    && !opts.virtual_display
                    && opts.practice_skill_id.is_none()
            }
        };

        let mut session_allowed_scopes: HashSet<String> = HashSet::new();
        let mut macro_handoff_snap: Option<UiSnapshot> = None;
        if let Some(macro_cand) = self.select_macro_candidate(task, &opts, step_offset).await {
            match self
                .try_run_skill_macro(
                    &session_id,
                    macro_cand,
                    display_target,
                    holds_virtual_lock,
                    approval_timeout_secs,
                    &mut session_allowed_scopes,
                    &mut activated_skill_ids,
                    &steer_rx,
                    &cancel,
                )
                .await
            {
                super::macro_exec::MacroRunOutcome::AutoCompleted {
                    summary,
                    executed_steps,
                } => {
                    steering::close(self, &session_id, steer_rx).await;
                    return self
                        .finalize_session(
                            &session_id,
                            &mut meta,
                            &messages,
                            &activated_skill_ids,
                            SessionStatus::Completed,
                            summary,
                            executed_steps,
                            Vec::new(),
                        )
                        .await;
                }
                super::macro_exec::MacroRunOutcome::Cancelled {
                    summary,
                    executed_steps,
                } => {
                    steering::close(self, &session_id, steer_rx).await;
                    return self
                        .finalize_session(
                            &session_id,
                            &mut meta,
                            &messages,
                            &activated_skill_ids,
                            SessionStatus::Cancelled,
                            summary,
                            executed_steps,
                            Vec::new(),
                        )
                        .await;
                }
                super::macro_exec::MacroRunOutcome::HandOffToLlm {
                    executed_steps,
                    handoff_note,
                    last_snap: m_snap,
                    has_fresh_snap,
                } => {
                    step_offset = step_offset.saturating_add(executed_steps);
                    skill_preamble.push_str(&handoff_note);
                    if has_fresh_snap {
                        macro_handoff_snap = Some(m_snap);
                    }
                }
            }
        }

        // Initial observation — skipped in lazy/assistant mode, or gracefully degraded if locked/off!
        let init_obs_step = step_offset;
        let (mut last_snap, init_obs_text) = if let Some(m_snap) = macro_handoff_snap {
            let txt = wrap_screen_observation(&self.sanitize_text_for_llm(m_snap.to_llm_text()));
            (m_snap, txt)
        } else if skip_initial_observe {
            (
                UiSnapshot::empty_unobserved(),
                "[Lazy mode: screen not observed yet. For pure chat/Q&A/web/memory tasks, answer directly via `done(summary)` or respond cleanly. Call `observe_screen` or `launch_app` if you need to inspect or interact with the phone screen.]".to_string(),
            )
        } else {
            match self
                .observe_and_record(
                    &session_id,
                    init_obs_step,
                    0,
                    display_target,
                    display_target.is_virtual() && holds_virtual_lock,
                    &cancel,
                )
                .await
            {
                Ok(Some(snap)) => {
                    let txt = wrap_screen_observation(&self.sanitize_text_for_llm(snap.to_llm_text()));
                    (snap, txt)
                }
                Ok(None) => {
                    steering::close(self, &session_id, steer_rx).await;
                    return self
                        .finalize_session(
                            &session_id,
                            &mut meta,
                            &messages,
                            &activated_skill_ids,
                            SessionStatus::Cancelled,
                            "已取消任务（初始化屏幕观察阶段）".to_string(),
                            step_offset,
                            Vec::new(),
                        )
                        .await;
                }
                Err(err) => {
                    if self.cfg.include_shell_tool {
                        warn!("initial screen observe failed; degrading gracefully for root/system tools");
                        let empty = UiSnapshot::empty_unavailable(&err.to_string());
                        let note = format!(
                            "<screen_observation>\n[Screen currently unavailable: {}. You may still call `probe_system` / Root tools, `wake_screen`, or `ask_user` to unlock.]\n</screen_observation>",
                            err
                        );
                        (empty, note)
                    } else {
                        steering::close(self, &session_id, steer_rx).await;
                        return self
                            .finalize_session(
                                &session_id,
                                &mut meta,
                                &messages,
                                &activated_skill_ids,
                                SessionStatus::Failed,
                                format!("初始屏幕观察失败：{}", err),
                                step_offset,
                                Vec::new(),
                            )
                            .await;
                    }
                }
            }
        };

        let (attachment_note, image_parts) =
            prepare_turn_attachments(self, &session_id, step_offset, &spill_store, &opts.attachments)
                .await;

        let pre_turn_msg_len = messages.len();
        let initial_user_text = format!(
            "User Goal: {}{}{}{}\n\nCurrent Screen State:\n{}",
            task, attachment_note, memory_preamble, skill_preamble, init_obs_text
        );
        if image_parts.is_empty() {
            messages.push(ChatMessage::user(initial_user_text));
        } else {
            let mut parts = Vec::with_capacity(1 + image_parts.len());
            parts.push(ContentPart::Text {
                text: initial_user_text,
            });
            for (mime, b64) in image_parts {
                parts.push(ContentPart::ImageUrl {
                    image_url: ImageUrlPart {
                        url: format!("data:{};base64,{}", mime, b64),
                        detail: Some("auto".to_string()),
                    },
                });
            }
            messages.push(ChatMessage {
                role: "user".to_string(),
                content: Some(MessageContent::Parts(parts)),
                reasoning_content: None,
                tool_calls: None,
                tool_call_id: None,
            });
        }

        let mut prev_hash = last_snap.state_hash.clone();
        let mut identical_count: u32 = 0;
        let mut recent_history: VecDeque<(String, String)> = VecDeque::with_capacity(12);
        let final_status: SessionStatus;
        let final_summary: String;
        let mut final_action_cards: Vec<ActionCard> = Vec::new();
        let mut total_steps: u32 = step_offset;
        let mut local_step: u32 = 0;
        let mut checkpoints = CheckpointWriter::default();
        let checkpoint = |step, turn, messages: &[ChatMessage]| StepCheckpoint {
            step,
            turn,
            saved_at: Utc::now(),
            messages: strip_images_for_checkpoint(&sanitize_tool_call_history(messages)),
        };
        let mut last_checkpointed_step = step_offset;
        let mut router = ModelRouter::new(
            &self.cfg.planner_model,
            &self.cfg.executor_model,
            &self.cfg.vision_model,
            self.model.model_name(),
        );
        let mut assistant_origins: HashMap<usize, String> = HashMap::new();
        let mut consecutive_action_errors: u32 = 0;
        let mut last_effective_stuck: u32 = 0;
        let mut last_step_was_complex_tool: bool = false;
        let mut pending_visual_fallback: bool = false;
        let mut steps_since_planner: u32 = 0;
        let effective_offline_only =
            self.cfg.local_fallback.offline_only || opts.offline_only;
        let effective_privacy_force_local =
            self.cfg.local_fallback.privacy_force_local || opts.privacy_force_local;
        let force_local_reason: Option<&'static str> = if effective_offline_only {
            Some("offline_only_local")
        } else if effective_privacy_force_local {
            Some("privacy_force_local")
        } else {
            None
        };
        let primary_is_local = self.model.is_local_endpoint();
        let fallback_threshold = self.cfg.local_fallback.effective_failure_threshold();
        let recovery_cooldown = self.cfg.local_fallback.recovery_cooldown();
        let mut session_local_fallback_latched = false;

        // The persisted totals include earlier turns. Check this turn's reported
        // usage before the next call, since a single response can exceed the limit.
        let mut turn_prompt_tokens = 0u64;
        'agent_loop: loop {
            if self.cfg.max_steps > 0 && local_step >= self.cfg.max_steps {
                final_status = SessionStatus::MaxStepsReached;
                final_summary = format!(
                    "已达到单次任务步数上限（{} 步，累计 {} 步），任务已暂停。如需继续完成剩余步骤，请点击下方「继续执行」。",
                    self.cfg.max_steps, total_steps
                );
                break 'agent_loop;
            }
            let Some(next_local) = local_step.checked_add(1) else {
                final_status = SessionStatus::MaxStepsReached;
                final_summary = "已达到最大步数计数上限，任务已暂停。".to_string();
                break 'agent_loop;
            };
            local_step = next_local;
            let step = step_offset.saturating_add(local_step);
            if cancel.is_cancelled() {
                final_status = SessionStatus::Cancelled;
                final_summary = "任务已被用户或硬件急停中断".to_string();
                break;
            }
            if effective_max_prompt_tokens > 0 && turn_prompt_tokens >= effective_max_prompt_tokens {
                final_status = SessionStatus::Failed;
                final_summary = format!(
                    "已停止：超出单次任务 Prompt Token 预算（{}）",
                    effective_max_prompt_tokens
                );
                break;
            }
            total_steps = step;

            // Prefix-cache-safe checkpoint compaction ONLY when history exceeds budget
            let circuit_open_now = session_local_fallback_latched
                || self
                    .cloud_health
                    .is_circuit_open(fallback_threshold, recovery_cooldown);
            let mut step_local_prov: Option<std::sync::Arc<dyn mh_model::ModelProvider>> = None;
            let mut step_local_err: Option<String> = None;
            let need_local_probe = (force_local_reason.is_some() && !primary_is_local)
                || (circuit_open_now && !primary_is_local && self.cfg.local_fallback.enabled);
            if need_local_probe {
                match self.resolve_verified_local_fallback(false).await {
                    Ok((prov, _)) => step_local_prov = Some(prov),
                    Err(e) => step_local_err = Some(e),
                }
            }

            if self.cfg.max_context_chars > 0 {
                let compaction_outcome = if force_local_reason.is_some() {
                    if primary_is_local {
                        compact_messages_with_model(
                            &mut messages,
                            self.model.as_ref(),
                            self.cfg.max_context_chars,
                            8,
                            false,
                        )
                        .await
                    } else if let Some(ref lp) = step_local_prov {
                        compact_messages_with_model(
                            &mut messages,
                            lp.as_ref(),
                            self.cfg.max_context_chars,
                            8,
                            false,
                        )
                        .await
                    } else {
                        compact_messages_deterministic(
                            &mut messages,
                            self.cfg.max_context_chars,
                            8,
                            false,
                        )
                    }
                } else if circuit_open_now && !primary_is_local {
                    if let Some(ref lp) = step_local_prov {
                        compact_messages_with_model(
                            &mut messages,
                            lp.as_ref(),
                            self.cfg.max_context_chars,
                            8,
                            false,
                        )
                        .await
                    } else {
                        compact_messages_deterministic(
                            &mut messages,
                            self.cfg.max_context_chars,
                            8,
                            false,
                        )
                    }
                } else {
                    compact_messages_with_model(
                        &mut messages,
                        self.model.as_ref(),
                        self.cfg.max_context_chars,
                        8,
                        false,
                    )
                    .await
                };
                if let Some(outcome) = compaction_outcome {
                    assistant_origins.clear();
                    self.emit(
                        &session_id,
                        HarnessEvent::ContextCompacted {
                            step,
                            compacted_messages: outcome.compacted_messages,
                            saved_chars: outcome.saved_chars,
                            compaction_id: Some(outcome.compaction_id),
                            strategy: Some(outcome.strategy),
                        },
                    )
                    .await;
                }
            }

            let before_steer = messages.len();
            let pending_steer = steering::prepare(&mut steer_rx, &mut messages);

            let t_model = Instant::now();
            // A provider may split even a single credential across many tokens.
            // Keep unfinished lines separate for reasoning and visible content.
            let pending = std::sync::Arc::new(std::sync::Mutex::new((String::new(), String::new())));
            let delta_sink: Option<DeltaSink> = if self.cfg.enable_streaming {
                let tx_clone = self.events_tx.clone();
                let sid_clone = session_id.clone();
                let pending = pending.clone();
                Some(Box::new(move |d| {
                    let Ok(mut lines) = pending.lock() else { return };
                    let reasoning_delta = complete_lines(&mut lines.0, d.reasoning_delta);
                    let content_delta = complete_lines(&mut lines.1, d.content_delta);
                    if reasoning_delta.is_none() && content_delta.is_none() {
                        return;
                    }
                    let ev = TrajectoryStore::make_event(
                        &sid_clone,
                        HarnessEvent::ModelDelta {
                            step,
                            reasoning_delta,
                            content_delta,
                        },
                    );
                    let _ = tx_clone.send(ev);
                }))
            } else {
                None
            };

            let retry_sink: RetrySink = {
                let tx_clone = self.events_tx.clone();
                let sid_clone = session_id.clone();
                Box::new(move |r| {
                    let ev = TrajectoryStore::make_event(
                        &sid_clone,
                        HarnessEvent::RetryNotice {
                            step,
                            attempt: r.attempt,
                            reason: r.reason,
                            wait_ms: r.wait_ms,
                        },
                    );
                    let _ = tx_clone.send(ev);
                })
            };

            let has_pending_image = has_pending_user_image(&messages);
            let decision = router.decide(&StepRoutingInput {
                local_step,
                has_pending_image,
                is_visual_fallback: pending_visual_fallback,
                effective_stuck: last_effective_stuck,
                stuck_threshold: self.cfg.stuck_threshold,
                consecutive_action_errors,
                user_steered_since_last_step: !pending_steer.is_empty(),
                last_step_was_complex_tool,
                steps_since_planner,
                force_local_reason,
                primary_is_local,
                local_fallback_available: step_local_prov.is_some(),
                cloud_circuit_open: circuit_open_now,
            });
            if decision.blocked {
                messages.truncate(before_steer);
                for input in pending_steer {
                    steering::undelivered(self, &session_id, input).await;
                }
                if local_step == 1
                    && messages.len() == pre_turn_msg_len + 1
                    && messages.last().map(|m| m.role.as_str()) == Some("user")
                {
                    messages.pop();
                }
                let reason_label = force_local_reason.unwrap_or("local_only");
                let detail = step_local_err.unwrap_or_else(|| "no healthy loopback local model".to_string());
                final_status = SessionStatus::Failed;
                final_summary = format!(
                    "已硬阻断上云请求（{}）：{}",
                    reason_label, detail
                );
                break 'agent_loop;
            }
            let (mut active_model, mut actual_role, mut actual_reason) =
                if decision.role == ModelRole::LocalFallback {
                    let Some(lp) = step_local_prov.clone() else {
                        messages.truncate(before_steer);
                        for input in pending_steer {
                            steering::undelivered(self, &session_id, input).await;
                        }
                        if local_step == 1
                            && messages.len() == pre_turn_msg_len + 1
                            && messages.last().map(|m| m.role.as_str()) == Some("user")
                        {
                            messages.pop();
                        }
                        final_status = SessionStatus::Failed;
                        final_summary = "已阻断请求：local_fallback 提供商不可用".to_string();
                        break 'agent_loop;
                    };
                    (lp, ModelRole::LocalFallback, decision.reason)
                } else {
                    router.resolve_provider(&decision, &self.model, self.model_factory.as_ref())
                };

            // Defense-in-depth fail-closed guard: never send any request off-device while
            // offline_only or privacy_force_local is active.
            if force_local_reason.is_some() && !active_model.is_local_endpoint() {
                messages.truncate(before_steer);
                for input in pending_steer {
                    steering::undelivered(self, &session_id, input).await;
                }
                if local_step == 1
                    && messages.len() == pre_turn_msg_len + 1
                    && messages.last().map(|m| m.role.as_str()) == Some("user")
                {
                    messages.pop();
                }
                final_status = SessionStatus::Failed;
                final_summary = format!(
                    "已硬阻断上云请求（{}）：目标模型 '{}' 非严格回环本地端点",
                    force_local_reason.unwrap_or("local_only"),
                    active_model.model_name()
                );
                break 'agent_loop;
            }

            let target_supports_vision = actual_role == ModelRole::Vision
                || model_likely_supports_vision(active_model.model_name());
            let prepare = |name: &str, vision| {
                let mut copy = prepare_messages_for_model(&messages, &assistant_origins, name, vision);
                if self.policy.redact_pii_enabled() {
                    crate::privacy::filter_messages(&mut copy, false);
                }
                copy
            };
            let prepared_messages = prepare(active_model.model_name(), target_supports_vision);

            let mut model_result = active_model
                .chat_stream(
                    &prepared_messages,
                    &tools,
                    delta_sink.as_ref(),
                    Some(&retry_sink),
                    &cancel,
                )
                .await;

            if model_result.is_err()
                && !cancel.is_cancelled()
                && has_pending_image
                && actual_role != ModelRole::Vision
                && actual_role != ModelRole::LocalFallback
                && !self.cfg.vision_model.trim().is_empty()
            {
                if let Some(fallback_prov) =
                    router.resolve_vision_fallback(self.model_factory.as_ref())
                {
                    if force_local_reason.is_none() || fallback_prov.is_local_endpoint() {
                        warn!(
                            primary = %active_model.model_name(),
                            vision_model = %fallback_prov.model_name(),
                            "active model failed on multimodal turn; retrying with configured vision_model"
                        );
                        if let Ok(mut lines) = pending.lock() {
                            lines.0.clear();
                            lines.1.clear();
                        }
                        let fallback_messages = prepare(fallback_prov.model_name(), true);
                        active_model = fallback_prov;
                        actual_role = ModelRole::Vision;
                        actual_reason = "vision_runtime_fallback";
                        model_result = active_model
                            .chat_stream(
                                &fallback_messages,
                                &tools,
                                delta_sink.as_ref(),
                                Some(&retry_sink),
                                &cancel,
                            )
                            .await;
                    }
                }
            }

            if let Ok(_) = &model_result {
                if actual_role != ModelRole::LocalFallback && !active_model.is_local_endpoint() {
                    self.cloud_health.record_success();
                }
            } else if let Err(ref err) = model_result {
                if !cancel.is_cancelled()
                    && actual_role != ModelRole::LocalFallback
                    && !active_model.is_local_endpoint()
                    && is_cloud_unavailable_error(&err.to_string())
                {
                    let failures = self
                        .cloud_health
                        .record_failure(fallback_threshold, &err.to_string());
                    if self.cfg.local_fallback.enabled && failures >= fallback_threshold {
                        let resolved_fb = match step_local_prov.clone() {
                            Some(p) => Ok(p),
                            None => self
                                .resolve_verified_local_fallback(false)
                                .await
                                .map(|(p, _)| p),
                        };
                        match resolved_fb {
                            Ok(local_prov) => {
                                warn!(
                                    primary = %active_model.model_name(),
                                    local_model = %local_prov.model_name(),
                                    failures,
                                    "cloud unavailable; falling back to local_fallback model"
                                );
                                session_local_fallback_latched = true;
                                if let Ok(mut lines) = pending.lock() {
                                    lines.0.clear();
                                    lines.1.clear();
                                }
                                let fb_notice = TrajectoryStore::make_event(
                                    &session_id,
                                    HarnessEvent::RetryNotice {
                                        step,
                                        attempt: failures,
                                        reason: format!(
                                            "云端不可用（连续 {} 次），已切换至本地兜底模型 {}",
                                            failures,
                                            local_prov.model_name()
                                        ),
                                        wait_ms: 0,
                                    },
                                );
                                let _ = self.events_tx.send(fb_notice);
                                let fb_supports_vision =
                                    model_likely_supports_vision(local_prov.model_name());
                                let fb_messages =
                                    prepare(local_prov.model_name(), fb_supports_vision);
                                active_model = local_prov;
                                actual_role = ModelRole::LocalFallback;
                                actual_reason = "cloud_unavailable_fallback";
                                model_result = active_model
                                    .chat_stream(
                                        &fb_messages,
                                        &tools,
                                        delta_sink.as_ref(),
                                        Some(&retry_sink),
                                        &cancel,
                                    )
                                    .await;
                            }
                            Err(fb_err) => {
                                warn!(
                                    error = %fb_err,
                                    failures,
                                    "cloud unavailable and local_fallback probe failed"
                                );
                            }
                        }
                    }
                }
            }

            let resp = match model_result {
                Ok(resp) => resp,
                Err(err) => {
                    messages.truncate(before_steer);
                    for input in pending_steer {
                        steering::undelivered(self, &session_id, input).await;
                    }
                    // Roll back the unanswered user prompt if the very first model call of this
                    // turn failed so retries don't stack duplicate user messages in `state.json`.
                    if local_step == 1
                        && messages.len() == pre_turn_msg_len + 1
                        && messages.last().map(|m| m.role.as_str()) == Some("user")
                    {
                        messages.pop();
                    }
                    if cancel.is_cancelled() {
                        final_status = SessionStatus::Cancelled;
                        final_summary = "任务已在等待模型响应时取消".to_string();
                    } else {
                        final_status = SessionStatus::Failed;
                        final_summary = format!("模型调用失败：{}", err);
                    }
                    break 'agent_loop;
                }
            };
            steering::applied(self, &session_id, step, pending_steer).await;
            let latency_ms = t_model.elapsed().as_millis() as u64;
            if let Ok(mut lines) = pending.lock() {
                if !lines.0.is_empty() || !lines.1.is_empty() {
                    let _ = self.events_tx.send(TrajectoryStore::make_event(
                        &session_id,
                        HarnessEvent::ModelDelta {
                            step,
                            reasoning_delta: (!lines.0.is_empty()).then(|| std::mem::take(&mut lines.0)),
                            content_delta: (!lines.1.is_empty()).then(|| std::mem::take(&mut lines.1)),
                        },
                    ));
                }
            }
            let actual_model_name = active_model.model_name().to_string();

            turn_prompt_tokens = turn_prompt_tokens.saturating_add(resp.usage.prompt_tokens);
            meta.total_prompt_tokens = meta.total_prompt_tokens.saturating_add(resp.usage.prompt_tokens);
            meta.total_cache_hit_tokens += resp.usage.prompt_cache_hit_tokens;
            meta.total_completion_tokens += resp.usage.completion_tokens;
            meta.total_steps = total_steps;
            meta.updated_at = Utc::now();
            *meta
                .role_call_counts
                .entry(actual_role.as_str().to_string())
                .or_insert(0) += 1;
            *meta
                .model_call_counts
                .entry(actual_model_name.clone())
                .or_insert(0) += 1;
            self.store.write_meta(&meta).await.context("会话元数据写入失败")?;

            self.emit(
                &session_id,
                HarnessEvent::ModelResponded {
                    step,
                    content: resp.content.clone(),
                    reasoning: resp.reasoning_content.clone(),
                    tool_calls: resp.tool_calls.clone(),
                    usage: resp.usage.clone(),
                    latency_ms,
                    model: Some(actual_model_name.clone()),
                    model_role: Some(actual_role),
                    route_reason: Some(actual_reason.to_string()),
                },
            )
            .await;

            messages.push(ChatMessage::assistant(
                resp.content.clone(),
                resp.reasoning_content.clone(),
                if resp.tool_calls.is_empty() {
                    None
                } else {
                    Some(resp.tool_calls.clone())
                },
            ));
            assistant_origins.insert(messages.len() - 1, actual_model_name);
            if actual_role == ModelRole::Planner {
                steps_since_planner = 0;
            } else {
                steps_since_planner = steps_since_planner.saturating_add(1);
            }
            pending_visual_fallback = false;

            if resp.tool_calls.is_empty() {
                if let Some(direct_text) = resp
                    .content
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .filter(|_| skip_initial_observe || effective_profile == HarnessProfile::Assistant)
                {
                    final_status = SessionStatus::Completed;
                    final_summary = direct_text.to_string();
                    break 'agent_loop;
                }
                messages.push(ChatMessage::user(
                    "Please invoke a concrete tool call (or call `done(summary)` if the goal is complete).",
                ));
                checkpoints
                    .append(&self.store, &session_id, checkpoint(step, meta.turns, &messages))
                    .await
                    .context("会话检查点写入失败")?;
                last_checkpointed_step = step;
                continue;
            }

            let mut dispatch_ctx = TurnDispatchCtx {
                session_id: &session_id,
                step,
                cancel: &cancel,
                spill_store: &spill_store,
                effective_profile,
                display_target: &mut display_target,
                holds_virtual_lock,
                memory_active,
                approval_timeout_secs,
                messages: &mut messages,
                activated_skill_ids: &mut activated_skill_ids,
                session_allowed_scopes: &mut session_allowed_scopes,
                last_snap: &mut last_snap,
                prev_hash: &mut prev_hash,
                identical_count: &mut identical_count,
                last_effective_stuck: &mut last_effective_stuck,
                recent_history: &mut recent_history,
                offline_only: effective_offline_only,
                privacy_force_local: effective_privacy_force_local,
            };

            match self
                .dispatch_tool_calls(&resp.tool_calls, &mut dispatch_ctx)
                .await
            {
                TurnDispatchOutcome::Continue(fb) => {
                    if fb.had_action_error && !fb.had_action_success {
                        consecutive_action_errors = consecutive_action_errors.saturating_add(1);
                    } else {
                        consecutive_action_errors = 0;
                    }
                    last_step_was_complex_tool = fb.had_complex_tool;
                    pending_visual_fallback = fb.attached_visual_fallback;
                }
                TurnDispatchOutcome::Terminate {
                    status,
                    summary,
                    action_cards,
                } => {
                    final_status = status;
                    final_summary = summary;
                    final_action_cards = action_cards;
                    break 'agent_loop;
                }
            }

            checkpoints
                .append(&self.store, &session_id, checkpoint(step, meta.turns, &messages))
                .await
                .context("会话检查点写入失败")?;
            last_checkpointed_step = step;
        }

        // Close admission before finalization and release every queued receipt.
        steering::close(self, &session_id, steer_rx).await;
        if total_steps > last_checkpointed_step {
            checkpoints
                .append(&self.store, &session_id, checkpoint(total_steps, meta.turns, &messages))
                .await
                .context("会话检查点写入失败")?;
        }

        self.finalize_session(
            &session_id,
            &mut meta,
            &messages,
            &activated_skill_ids,
            final_status,
            final_summary,
            total_steps,
            final_action_cards,
        )
        .await
    }

    async fn finalize_session(
        &self,
        session_id: &str,
        meta: &mut SessionMeta,
        messages: &[ChatMessage],
        activated_skill_ids: &HashSet<String>,
        final_status: SessionStatus,
        final_summary: String,
        total_steps: u32,
        action_cards: Vec<ActionCard>,
    ) -> Result<AgentRunResult> {
        meta.status = final_status;
        meta.summary = final_summary.clone();
        meta.updated_at = Utc::now();
        meta.total_steps = total_steps;

        // Reward XP & track real-world success rate for any cultivated skill used during this run
        if let Some(ref sk_store) = self.skills {
            let succeeded = final_status == SessionStatus::Completed;
            for sid in activated_skill_ids {
                let _ = sk_store.record_run_outcome(sid, succeeded, session_id).await;
            }
        }

        // Save multi-turn conversation checkpoint (sanitize tool-call pairing & strip base64 image blobs)
        let sanitized_messages = sanitize_tool_call_history(messages);
        let slim_messages = strip_images_for_checkpoint(&sanitized_messages);
        self.store
            .save_conversation_state(&ConversationState {
                session_id: session_id.to_string(),
                turns: meta.turns,
                total_steps,
                total_prompt_tokens: meta.total_prompt_tokens,
                total_cache_hit_tokens: meta.total_cache_hit_tokens,
                total_completion_tokens: meta.total_completion_tokens,
                messages: slim_messages,
            })
            .await
            .context("会话状态写入失败")?;

        let finished = TrajectoryStore::make_event(
            session_id,
            HarnessEvent::SessionFinished {
                status: final_status,
                summary: final_summary.clone(),
                total_steps,
                total_prompt_tokens: meta.total_prompt_tokens,
                total_cache_hit_tokens: meta.total_cache_hit_tokens,
                total_completion_tokens: meta.total_completion_tokens,
                action_cards,
            },
        );
        self.store
            .append_filtered_event(&finished)
            .await
            .context("会话结束事件写入失败")?;
        self.store.write_meta(meta).await.context("会话元数据写入失败")?;
        let _ = self.events_tx.send(finished);

        // Enforce automatic retention policy (max_sessions & 512MB ceiling)
        if self.cfg.max_sessions > 0 {
            let _ = self
                .store
                .prune_sessions(self.cfg.max_sessions, 512 * 1024 * 1024)
                .await;
        }

        info!(
            session_id = %session_id,
            status = ?final_status,
            steps = total_steps,
            prompt_tokens = meta.total_prompt_tokens,
            cache_hit_tokens = meta.total_cache_hit_tokens,
            "agent session finished"
        );

        Ok(AgentRunResult {
            session_id: session_id.to_string(),
            status: final_status,
            summary: final_summary,
            total_steps,
            total_prompt_tokens: meta.total_prompt_tokens,
            total_cache_hit_tokens: meta.total_cache_hit_tokens,
            total_completion_tokens: meta.total_completion_tokens,
        })
    }
}

fn complete_lines(pending: &mut String, delta: Option<String>) -> Option<String> {
    let delta = delta?;
    let has_line = delta.contains('\n');
    pending.push_str(&delta);
    // Keep multiline keys together for the final scrub.
    if !has_line || pending.contains("-----BEGIN ") {
        return None;
    }
    let end = pending.rfind('\n')? + 1;
    Some(pending.drain(..end).collect())
}

async fn prepare_turn_attachments(
    runner: &AgentRunner,
    session_id: &str,
    step_offset: u32,
    spill_store: &SpillStore,
    attachments: &[TaskAttachment],
) -> (String, Vec<(String, String)>) {
    if attachments.is_empty() {
        return (String::new(), Vec::new());
    }
    use base64::Engine as _;

    let att_dir = runner.store.session_dir(session_id).join("attachments");
    let _ = tokio::fs::create_dir_all(&att_dir).await;
    let inline_limit = if runner.cfg.max_inline_tool_chars > 0 {
        runner.cfg.max_inline_tool_chars.min(4000).max(512)
    } else {
        0
    };

    let mut notes = String::from("\n\n[User Attachments]:");
    let mut images: Vec<(String, String)> = Vec::new();
    let mut spill_seq = 0u32;

    for (idx, att) in attachments.iter().enumerate() {
        let base_name = std::path::Path::new(att.name.trim())
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("attachment");
        let safe_name: String = mh_policy::redact_record_text(base_name)
            .chars()
            .map(|c| {
                if c.is_ascii_alphanumeric() || c == '.' || c == '-' || c == '_' {
                    c
                } else {
                    '_'
                }
            })
            .collect::<String>()
            .replace("..", "_");
        let final_name = if safe_name.trim_matches('.').is_empty() {
            format!("attachment_{}", idx)
        } else {
            safe_name
        };
        let disk_path = att_dir.join(format!("{}_{}", idx, final_name));
        let mime_raw = att.mime_type.trim();
        let mime_low = mime_raw.to_ascii_lowercase();

        if mime_low.starts_with("image/") {
            if let Some(raw_b64) = att.data_base64.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
                let b64_clean = raw_b64
                    .split_once("base64,")
                    .map(|(_, r)| r.trim())
                    .unwrap_or(raw_b64);
                let out_mime = if mime_raw.is_empty() {
                    "image/jpeg"
                } else {
                    mime_raw
                };
                if let Ok(bytes) = base64::engine::general_purpose::STANDARD.decode(b64_clean) {
                    let _ = tokio::fs::write(&disk_path, &bytes).await;
                }
                notes.push_str(&format!(
                    "\n- Image `{}` ({}, saved to attachments/{})",
                    att.name, out_mime, disk_path.file_name().and_then(|f| f.to_str()).unwrap_or(&final_name)
                ));
                images.push((out_mime.to_string(), b64_clean.to_string()));
                continue;
            }
        }

        let mut text_opt = att.text_content.clone();
        if text_opt.is_none() {
            if let Some(raw_b64) = att.data_base64.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
                if let Ok(bytes) = base64::engine::general_purpose::STANDARD.decode(raw_b64) {
                    text_opt = Some(String::from_utf8_lossy(&bytes).to_string());
                }
            }
        }
        if let Some(raw_txt) = text_opt {
            let safe_txt = runner.sanitize_text_for_llm(raw_txt);
            let _ = tokio::fs::write(&disk_path, mh_policy::redact_record_text(&safe_txt)).await;
            let body = if inline_limit > 0 && safe_txt.chars().count() > inline_limit {
                if let Ok(Some(spilled)) = spill_store
                    .maybe_spill(
                        session_id,
                        step_offset,
                        spill_seq,
                        &format!("attachment:{}", final_name),
                        &safe_txt,
                        inline_limit,
                    )
                    .await
                {
                    spill_seq += 1;
                    spilled.inline_text
                } else {
                    safe_txt
                }
            } else {
                safe_txt
            };
            notes.push_str(&format!(
                "\n<attachment name=\"{}\" mime=\"{}\">\n{}\n</attachment>",
                final_name,
                if mime_raw.is_empty() { "text/plain" } else { mime_raw },
                body
            ));
        }
    }

    (notes, images)
}
