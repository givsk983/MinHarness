use super::steering;
use super::{AgentRunner, RunOptions};
use crate::events::HarnessEvent;
use crate::skill_macro::{
    macro_action_to_gui_action, node_matches_expect_text, resolve_selector,
    validate_and_audit_macro, MacroAction, SkillMacro,
};
use crate::skills::Skill;
use mh_android::{DisplayTarget, GuiAction, UiSnapshot};
use mh_policy::PolicyDecision;
use std::collections::HashSet;
use std::time::Instant;
use tokio::time::{sleep, Duration};
use tokio_util::sync::CancellationToken;
use uuid::Uuid;

pub(super) struct MacroCandidate {
    pub skill: Skill,
    pub macro_def: SkillMacro,
}

pub(super) enum MacroRunOutcome {
    AutoCompleted {
        summary: String,
        executed_steps: u32,
    },
    Cancelled {
        summary: String,
        executed_steps: u32,
    },
    HandOffToLlm {
        executed_steps: u32,
        handoff_note: String,
        last_snap: UiSnapshot,
        has_fresh_snap: bool,
    },
}

impl AgentRunner {
    /// Select a crystallized SkillMacro eligible to run before the first LLM call.
    pub(super) async fn select_macro_candidate(
        &self,
        task: &str,
        opts: &RunOptions,
        step_offset: u32,
    ) -> Option<MacroCandidate> {
        if step_offset > 0 || opts.practice_skill_id.is_some() || !opts.attachments.is_empty() {
            return None;
        }
        if !self.cfg.enable_skills {
            return None;
        }
        let sk_store = self.skills.as_ref()?;

        if opts.skill_ids.len() == 1 {
            let skill = sk_store.get_skill(&opts.skill_ids[0]).await.ok()?;
            if !skill.meta.enabled {
                return None;
            }
            let macro_def = sk_store.get_macro(&skill.meta.id).await.ok()??;
            if !macro_def.enabled || validate_and_audit_macro(&macro_def).is_err() {
                return None;
            }
            return Some(MacroCandidate { skill, macro_def });
        }

        if opts.skill_ids.is_empty() {
            let matches = sk_store.match_skills_with_scores(task, 1).await;
            let (score, meta) = matches.into_iter().next()?;
            if score < 5 || meta.stage.level() < 3 || !meta.has_macro || !meta.macro_enabled {
                return None;
            }
            let skill = sk_store.get_skill(&meta.id).await.ok()?;
            let macro_def = sk_store.get_macro(&meta.id).await.ok()??;
            if !macro_def.enabled || validate_and_audit_macro(&macro_def).is_err() {
                return None;
            }
            return Some(MacroCandidate { skill, macro_def });
        }

        None
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) async fn try_run_skill_macro(
        &self,
        session_id: &str,
        candidate: MacroCandidate,
        display_target: DisplayTarget,
        holds_virtual_lock: bool,
        approval_timeout_secs: u64,
        session_allowed_scopes: &mut HashSet<String>,
        activated_skill_ids: &mut HashSet<String>,
        steer_rx: &Option<steering::Receiver>,
        cancel: &CancellationToken,
    ) -> MacroRunOutcome {
        let skill_id = candidate.skill.meta.id.clone();
        let skill_name = candidate.skill.meta.name.clone();
        let macro_def = candidate.macro_def;
        let total_steps = macro_def.steps.len();
        let t_all = Instant::now();

        activated_skill_ids.insert(skill_id.clone());
        self.emit(
            session_id,
            HarnessEvent::SkillActivated {
                step: 0,
                skill_id: skill_id.clone(),
                skill_name: skill_name.clone(),
            },
        )
        .await;
        self.emit(
            session_id,
            HarnessEvent::MacroStarted {
                skill_id: skill_id.clone(),
                skill_name: skill_name.clone(),
                total_steps,
                auto_complete: macro_def.auto_complete,
            },
        )
        .await;

        let mut last_snap = UiSnapshot::empty_unobserved();
        let mut snap_fresh = false;
        let mut executed_steps: u32 = 0;
        let mut step_logs: Vec<String> = Vec::new();
        let mut fallback_reason: Option<(usize, String)> = None;

        for (idx, step_def) in macro_def.steps.iter().enumerate() {
            if cancel.is_cancelled() {
                return MacroRunOutcome::Cancelled {
                    summary: format!("已在宏执行第 {} 步时取消", idx + 1),
                    executed_steps,
                };
            }
            if steer_rx.as_ref().is_some_and(|r| r.has_pending()) {
                fallback_reason = Some((idx + 1, "user sent mid-run steering message".to_string()));
                break;
            }
            if step_def.action.has_unresolved_placeholder() {
                fallback_reason = Some((
                    idx + 1,
                    "macro step requires dynamic parameter placeholder".to_string(),
                ));
                break;
            }

            let cur_step = (idx + 1) as u32;
            let needs_snap = step_def.expect_package.is_some()
                || step_def.expect_text.is_some()
                || step_def.action.uses_selector();

            if needs_snap && !snap_fresh {
                match self
                    .observe_and_record(
                        session_id,
                        cur_step,
                        0,
                        display_target,
                        display_target.is_virtual() && holds_virtual_lock,
                        cancel,
                    )
                    .await
                {
                    Ok(Some(s)) => {
                        last_snap = s;
                        snap_fresh = true;
                    }
                    Ok(None) => {
                        return MacroRunOutcome::Cancelled {
                            summary: format!("已在宏观察第 {} 步时取消", idx + 1),
                            executed_steps,
                        };
                    }
                    Err(err) => {
                        fallback_reason = Some((idx + 1, format!("observe failed: {}", err)));
                        break;
                    }
                }
            }

            if snap_fresh && last_snap.is_privacy_blocked() {
                fallback_reason = Some((idx + 1, "privacy_blocked_package".to_string()));
                break;
            }

            if let Some(ref exp_pkg) = step_def.expect_package {
                if !exp_pkg.trim().is_empty()
                    && !last_snap
                        .foreground_package
                        .to_ascii_lowercase()
                        .contains(&exp_pkg.trim().to_ascii_lowercase())
                {
                    fallback_reason = Some((
                        idx + 1,
                        format!(
                            "foreground package mismatch (expected '{}', got '{}')",
                            exp_pkg, last_snap.foreground_package
                        ),
                    ));
                    break;
                }
            }

            if let Some(ref exp_text) = step_def.expect_text {
                if !node_matches_expect_text(&last_snap, exp_text) {
                    fallback_reason = Some((
                        idx + 1,
                        format!("expected UI text '{}' not found", exp_text),
                    ));
                    break;
                }
            }

            let resolved_target = match &step_def.action {
                MacroAction::Tap { selector }
                | MacroAction::DoubleTap { selector }
                | MacroAction::LongPress { selector, .. } => {
                    let Some(t) = resolve_selector(selector, &last_snap) else {
                        fallback_reason = Some((
                            idx + 1,
                            format!("target UI element not found ({})", selector.summary()),
                        ));
                        break;
                    };
                    Some(t)
                }
                MacroAction::ScrollElement {
                    selector: Some(selector),
                    ..
                } => {
                    let Some(t) = resolve_selector(selector, &last_snap) else {
                        fallback_reason = Some((
                            idx + 1,
                            format!("scroll container not found ({})", selector.summary()),
                        ));
                        break;
                    };
                    Some(t)
                }
                _ => None,
            };

            let Some(gui_action) = macro_action_to_gui_action(&step_def.action, resolved_target)
            else {
                fallback_reason = Some((idx + 1, "unable to resolve macro action".to_string()));
                break;
            };

            // Strictly enforce mh-policy for every macro step
            match self.policy.evaluate(&gui_action, &last_snap) {
                PolicyDecision::Allow => {}
                PolicyDecision::Deny { reason } => {
                    fallback_reason = Some((idx + 1, format!("policy denied: {}", reason)));
                    break;
                }
                PolicyDecision::RequireApproval { reason, risk } => {
                    let scope_key = super::dispatch::compute_approval_scope_key(&gui_action, risk);
                    let pre_approved = scope_key
                        .as_deref()
                        .is_some_and(|k| session_allowed_scopes.contains(k));
                    if !pre_approved {
                        let req_id = Uuid::new_v4().to_string();
                        let ev = HarnessEvent::ApprovalRequested {
                            request_id: req_id.clone(),
                            step: cur_step,
                            kind: "policy".to_string(),
                            action: gui_action.clone(),
                            reason,
                            risk: Some(risk),
                            options: vec![],
                            scope_key: scope_key.clone(),
                        };
                        let outcome = self
                            .request_approval_event(session_id, approval_timeout_secs, cancel, ev)
                            .await;
                        match outcome {
                            Some(app) if app.approved => {
                                if app.allow_session_scope {
                                    if let Some(k) = scope_key {
                                        session_allowed_scopes.insert(k);
                                    }
                                }
                            }
                            _ => {
                                if cancel.is_cancelled() {
                                    return MacroRunOutcome::Cancelled {
                                        summary: format!("已在宏审批第 {} 步时取消", idx + 1),
                                        executed_steps,
                                    };
                                }
                                fallback_reason =
                                    Some((idx + 1, "approval rejected or timed out".to_string()));
                                break;
                            }
                        }
                    }
                }
            }

            let t_step = Instant::now();
            let (ok, output) = match &gui_action {
                GuiAction::ObserveScreen { reason } => {
                    match self
                        .observe_and_record(
                            session_id,
                            cur_step,
                            0,
                            display_target,
                            display_target.is_virtual() && holds_virtual_lock,
                            cancel,
                        )
                        .await
                    {
                        Ok(Some(s)) => {
                            last_snap = s;
                            snap_fresh = true;
                            (
                                true,
                                format!("observed ({})", reason.as_deref().unwrap_or("macro")),
                            )
                        }
                        Ok(None) => {
                            return MacroRunOutcome::Cancelled {
                                summary: format!("已在宏观察第 {} 步时取消", idx + 1),
                                executed_steps,
                            };
                        }
                        Err(e) => (false, e.to_string()),
                    }
                }
                GuiAction::Wait { seconds } => {
                    let dur = Duration::from_secs_f32(seconds.clamp(0.0, 30.0));
                    tokio::select! {
                        _ = cancel.cancelled() => {
                            return MacroRunOutcome::Cancelled {
                                summary: format!("已在宏等待第 {} 步时取消", idx + 1),
                                executed_steps,
                            };
                        }
                        _ = sleep(dur) => (true, format!("waited {:.1}s", seconds)),
                    }
                }
                _ => {
                    let _gui_guard = if !(display_target.is_virtual() && holds_virtual_lock) {
                        Some(tokio::select! {
                            _ = cancel.cancelled() => {
                                return MacroRunOutcome::Cancelled {
                                    summary: "已在等待屏幕锁时取消".to_string(),
                                    executed_steps,
                                };
                            }
                            g = self.resource_locks.display_lock(display_target).lock() => g,
                        })
                    } else {
                        None
                    };
                    let _clip_guard = if matches!(gui_action, GuiAction::TypeText { .. }) {
                        Some(tokio::select! {
                            _ = cancel.cancelled() => {
                                return MacroRunOutcome::Cancelled {
                                    summary: "已在等待剪贴板锁时取消".to_string(),
                                    executed_steps,
                                };
                            }
                            g = self.resource_locks.clipboard_lock.lock() => g,
                        })
                    } else {
                        None
                    };
                    match self
                        .device
                        .execute_action_on(display_target, &gui_action, &last_snap)
                        .await
                    {
                        Ok(out) => (true, self.sanitize_text_for_llm(out)),
                        Err(err) => (false, err.to_string()),
                    }
                }
            };

            let duration_ms = t_step.elapsed().as_millis() as u64;
            executed_steps = cur_step;
            self.emit(
                session_id,
                HarnessEvent::ActionExecuted {
                    step: cur_step,
                    action: gui_action,
                    ok,
                    output: output.clone(),
                    duration_ms,
                },
            )
            .await;

            if !ok {
                fallback_reason = Some((idx + 1, format!("step failed: {}", output)));
                break;
            }

            let step_desc = if step_def.label.trim().is_empty() {
                step_def.action.op_name().to_string()
            } else {
                step_def.label.trim().to_string()
            };
            let clipped_out: String = output.chars().take(1200).collect();
            step_logs.push(format!(
                "Step {}: {} -> {}",
                cur_step, step_desc, clipped_out
            ));

            if step_def.action.is_mutating() {
                snap_fresh = false;
                if idx + 1 < total_steps {
                    let settle = step_def
                        .settle_ms
                        .unwrap_or(self.cfg.settle_delay_ms)
                        .min(5000);
                    if settle > 0 {
                        tokio::select! {
                            _ = cancel.cancelled() => {
                                return MacroRunOutcome::Cancelled {
                                    summary: "已在宏等待稳定时取消".to_string(),
                                    executed_steps,
                                };
                            }
                            _ = sleep(Duration::from_millis(settle)) => {}
                        }
                    }
                }
            }
        }

        if let Some((failed_step, reason)) = fallback_reason {
            if let Some(ref sk_store) = self.skills {
                let _ = sk_store.record_macro_outcome(&skill_id, false).await;
            }
            self.emit(
                session_id,
                HarnessEvent::MacroFallback {
                    skill_id: skill_id.clone(),
                    failed_step,
                    total_steps,
                    reason: reason.clone(),
                },
            )
            .await;
            if !snap_fresh && !cancel.is_cancelled() {
                if let Ok(Some(s)) = self
                    .observe_and_record(
                        session_id,
                        executed_steps,
                        1,
                        display_target,
                        display_target.is_virtual() && holds_virtual_lock,
                        cancel,
                    )
                    .await
                {
                    last_snap = s;
                    snap_fresh = true;
                }
            }
            let done_log = if step_logs.is_empty() {
                "  (none)".to_string()
            } else {
                step_logs
                    .iter()
                    .map(|l| format!("  - {}", l))
                    .collect::<Vec<_>>()
                    .join("\n")
            };
            let handoff_note = format!(
                "\n\n[Skill Macro Fallback — `{}` ({})]\nDeterministic macro paused at step {}/{} because: {}\nAlready completed steps (DO NOT repeat unless needed):\n{}\nContinue from the current screen state to finish the user's goal.",
                skill_id, skill_name, failed_step, total_steps, reason, done_log
            );
            return MacroRunOutcome::HandOffToLlm {
                executed_steps,
                handoff_note,
                last_snap,
                has_fresh_snap: snap_fresh,
            };
        }

        if let Some(ref sk_store) = self.skills {
            let _ = sk_store.record_macro_outcome(&skill_id, true).await;
        }
        let duration_ms = t_all.elapsed().as_millis() as u64;
        self.emit(
            session_id,
            HarnessEvent::MacroCompleted {
                skill_id: skill_id.clone(),
                executed_steps: executed_steps as usize,
                total_steps,
                auto_completed: macro_def.auto_complete,
                duration_ms,
            },
        )
        .await;

        if macro_def.auto_complete {
            let summary = if macro_def.completion_summary.trim().is_empty() {
                format!(
                    "已完成技能「{}」确定性宏执行（{} 步）",
                    skill_name, executed_steps
                )
            } else {
                macro_def.completion_summary
            };
            return MacroRunOutcome::AutoCompleted {
                summary,
                executed_steps,
            };
        }

        let collected = step_logs
            .iter()
            .map(|l| format!("  - {}", l))
            .collect::<Vec<_>>()
            .join("\n");
        let handoff_note = format!(
            "\n\n[Skill Macro Completed — `{}` ({})]\nAll {} deterministic steps succeeded and collected the following results:\n{}\nSynthesize the final answer for the user (or take any remaining action) and call `done(summary)`.",
            skill_id, skill_name, executed_steps, collected
        );
        MacroRunOutcome::HandOffToLlm {
            executed_steps,
            handoff_note,
            last_snap,
            has_fresh_snap: snap_fresh,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent::{AgentConfig, ApprovalBroker};
    use crate::skill_macro::{ElementSelector, MacroStep};
    use crate::skills::SaveSkillInput;
    use crate::trajectory::TrajectoryStore;
    use async_trait::async_trait;
    use chrono::Utc;
    use mh_android::{Bounds, DeviceBackend, DeviceInfo, ScreenSize, UiNode};
    use mh_model::{ChatMessage, ModelProvider, ModelResponse, TokenUsage, ToolCall};
    use mh_policy::{PolicyConfig, PolicyEngine, PolicyMode};
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    use std::sync::Arc;
    use tokio::sync::broadcast;

    struct ZeroCallModel {
        calls: Arc<AtomicUsize>,
    }

    #[async_trait]
    impl ModelProvider for ZeroCallModel {
        fn model_name(&self) -> &str {
            "zero-call-mock"
        }

        async fn chat(
            &self,
            _messages: &[ChatMessage],
            _tools: &[mh_model::ToolDefinition],
        ) -> anyhow::Result<ModelResponse> {
            self.calls.fetch_add(1, Ordering::SeqCst);
            Ok(ModelResponse {
                content: Some("LLM synthesized result".into()),
                reasoning_content: None,
                tool_calls: vec![ToolCall {
                    id: "tc_done".into(),
                    kind: "function".into(),
                    function: mh_model::FunctionCall {
                        name: "done".into(),
                        arguments: r#"{"summary":"LLM_FALLBACK_DONE"}"#.into(),
                    },
                }],
                usage: TokenUsage {
                    prompt_tokens: 120,
                    completion_tokens: 20,
                    total_tokens: 140,
                    prompt_cache_hit_tokens: 0,
                    prompt_cache_miss_tokens: 120,
                },
            })
        }
    }

    struct MacroMockDevice {
        pkg: String,
        button_present: Arc<AtomicBool>,
        privacy_blocked: Arc<AtomicBool>,
        executed: Arc<tokio::sync::Mutex<Vec<String>>>,
    }

    #[async_trait]
    impl DeviceBackend for MacroMockDevice {
        async fn device_info(&self) -> anyhow::Result<DeviceInfo> {
            Ok(DeviceInfo {
                model: "Mock".into(),
                android_version: "16".into(),
                sdk_int: 36,
                abi: "arm64-v8a".into(),
                screen: ScreenSize::default(),
                is_root_available: true,
                dex_bridge_active: false,
                active_display_id: 0,
                transport: "mock".into(),
            })
        }

        async fn observe(&self, _include_screenshot: bool) -> anyhow::Result<UiSnapshot> {
            if self.privacy_blocked.load(Ordering::SeqCst) {
                return Ok(UiSnapshot::privacy_blocked(&self.pkg));
            }
            let nodes = if self.button_present.load(Ordering::SeqCst) {
                vec![UiNode {
                    id: 1,
                    class_short: "TextView".into(),
                    text: "显示".into(),
                    content_desc: String::new(),
                    resource_id: "android:id/title".into(),
                    bounds: Bounds {
                        left: 100,
                        top: 200,
                        right: 600,
                        bottom: 300,
                    },
                    norm_bounds: [100, 200, 600, 300],
                    clickable: true,
                    long_clickable: false,
                    scrollable: false,
                    checkable: false,
                    checked: false,
                    editable: false,
                    focused: false,
                    password: false,
                    enabled: true,
                }]
            } else {
                vec![]
            };
            Ok(UiSnapshot {
                foreground_package: self.pkg.clone(),
                foreground_activity: ".Settings".into(),
                screen: ScreenSize::default(),
                display_id: 0,
                rotation: 0,
                screen_on: true,
                screen_locked: false,
                keyboard_visible: false,
                nodes,
                state_hash: "mock_hash".into(),
                capture_ms: 20,
                screenshot_png: None,
                screenshot_mime: None,
                som_annotated: false,
                som_marks: vec![],
            })
        }

        async fn execute_action(
            &self,
            action: &GuiAction,
            _last_snapshot: &UiSnapshot,
        ) -> anyhow::Result<String> {
            self.executed.lock().await.push(action.action_signature());
            Ok(match action {
                GuiAction::ProbeSystem { scope } => format!("probe_ok:{}", scope),
                _ => "action_ok".to_string(),
            })
        }

        async fn run_shell(&self, _command: &str, _as_root: bool) -> anyhow::Result<String> {
            Ok(String::new())
        }

        async fn list_packages(&self) -> anyhow::Result<Vec<String>> {
            Ok(vec![self.pkg.clone()])
        }
    }

    async fn setup_lv3_skill(
        skills: &crate::skills::SkillStore,
        id: &str,
        trigger: &str,
        macro_def: SkillMacro,
    ) {
        skills
            .save_skill(SaveSkillInput {
                id: Some(id.into()),
                name: "测试宏技能".into(),
                description: "desc".into(),
                instructions: "do it".into(),
                triggers: vec![trigger.into()],
                tags: vec!["test".into()],
                enabled: Some(true),
                change_note: None,
                source_session_id: None,
                bonus_xp: 200,
            })
            .await
            .unwrap();
        // Bump to Lv.3 Proficient (xp>=75, success_count>=2)
        skills.record_run_outcome(id, true, "seed1").await.unwrap();
        skills.record_run_outcome(id, true, "seed2").await.unwrap();
        skills.save_macro(id, macro_def).await.unwrap();
    }

    fn make_runner(
        tmp: &std::path::Path,
        mode: PolicyMode,
        model_calls: Arc<AtomicUsize>,
        device: Arc<dyn DeviceBackend>,
        skills: crate::skills::SkillStore,
    ) -> AgentRunner {
        let (tx, _) = broadcast::channel(64);
        AgentRunner::new(
            AgentConfig {
                enable_skills: true,
                settle_delay_ms: 0,
                ..Default::default()
            },
            device,
            Arc::new(ZeroCallModel { calls: model_calls }),
            Arc::new(PolicyEngine::new(PolicyConfig {
                mode,
                ..Default::default()
            })),
            TrajectoryStore::new(tmp.join("traj")),
            Arc::new(ApprovalBroker::new()),
            tx,
        )
        .with_skills(skills)
    }

    #[tokio::test]
    async fn auto_complete_macro_runs_with_zero_llm_calls() {
        let tmp = std::env::temp_dir().join(format!("mh_macro_zero_{}", uuid::Uuid::new_v4()));
        let skills = crate::skills::SkillStore::new(tmp.join("skills"));
        let macro_def = SkillMacro {
            version: 1,
            enabled: true,
            auto_complete: true,
            completion_summary: "ZERO_TOKEN_MACRO_OK".into(),
            params: vec![],
            steps: vec![
                MacroStep {
                    label: "打开设置".into(),
                    expect_package: None,
                    expect_text: None,
                    action: MacroAction::LaunchApp {
                        query: "设置".into(),
                    },
                    settle_ms: Some(0),
                },
                MacroStep {
                    label: "点击显示".into(),
                    expect_package: Some("com.android.settings".into()),
                    expect_text: Some("显示".into()),
                    action: MacroAction::Tap {
                        selector: ElementSelector {
                            text: Some("显示".into()),
                            resource_id: Some("android:id/title".into()),
                            ..Default::default()
                        },
                    },
                    settle_ms: Some(0),
                },
            ],
            source_session_id: None,
            crystallized_at: Utc::now(),
            replay_count: 0,
            replay_success_count: 0,
            fallback_count: 0,
        };
        setup_lv3_skill(&skills, "open-display", "打开显示", macro_def).await;

        let calls = Arc::new(AtomicUsize::new(0));
        let executed = Arc::new(tokio::sync::Mutex::new(vec![]));
        let device = Arc::new(MacroMockDevice {
            pkg: "com.android.settings".into(),
            button_present: Arc::new(AtomicBool::new(true)),
            privacy_blocked: Arc::new(AtomicBool::new(false)),
            executed: executed.clone(),
        });

        let runner = make_runner(
            &tmp,
            PolicyMode::SafeGui,
            calls.clone(),
            device,
            skills.clone(),
        );
        let res = runner
            .run_with_options_and_steer(
                "帮我打开显示",
                RunOptions::default(),
                None,
                CancellationToken::new(),
            )
            .await
            .unwrap();

        assert_eq!(res.status, crate::events::SessionStatus::Completed);
        assert_eq!(res.summary, "ZERO_TOKEN_MACRO_OK");
        assert_eq!(calls.load(Ordering::SeqCst), 0);
        assert_eq!(res.total_prompt_tokens, 0);
        assert_eq!(executed.lock().await.len(), 2);

        let meta = skills.get_skill("open-display").await.unwrap().meta;
        assert_eq!(meta.macro_replay_success_count, 1);
        assert_eq!(meta.macro_fallback_count, 0);

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[tokio::test]
    async fn probe_macro_hands_off_to_llm_in_one_call_and_fallback_handles_missing_and_privacy() {
        let tmp = std::env::temp_dir().join(format!("mh_macro_fb_{}", uuid::Uuid::new_v4()));
        let skills = crate::skills::SkillStore::new(tmp.join("skills"));

        // 1. auto_complete = false runs ProbeSystem then calls LLM once
        let probe_macro = SkillMacro {
            version: 1,
            enabled: true,
            auto_complete: false,
            completion_summary: String::new(),
            params: vec![],
            steps: vec![MacroStep {
                label: "电池探针".into(),
                expect_package: None,
                expect_text: None,
                action: MacroAction::ProbeSystem {
                    scope: "battery".into(),
                },
                settle_ms: None,
            }],
            source_session_id: None,
            crystallized_at: Utc::now(),
            replay_count: 0,
            replay_success_count: 0,
            fallback_count: 0,
        };
        setup_lv3_skill(&skills, "batt-probe", "电池体检", probe_macro).await;
        let calls = Arc::new(AtomicUsize::new(0));
        let device = Arc::new(MacroMockDevice {
            pkg: "com.android.settings".into(),
            button_present: Arc::new(AtomicBool::new(true)),
            privacy_blocked: Arc::new(AtomicBool::new(false)),
            executed: Arc::new(tokio::sync::Mutex::new(vec![])),
        });
        let runner = make_runner(
            &tmp,
            PolicyMode::SafeGui,
            calls.clone(),
            device,
            skills.clone(),
        );
        let res = runner
            .run_with_options_and_steer(
                "电池体检",
                RunOptions::default(),
                None,
                CancellationToken::new(),
            )
            .await
            .unwrap();
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        assert_eq!(res.summary, "LLM_FALLBACK_DONE");
        assert_eq!(
            skills
                .get_skill("batt-probe")
                .await
                .unwrap()
                .meta
                .macro_replay_success_count,
            1
        );

        // 2. Missing UI element triggers fallback + increments fallback_count
        let tap_macro = SkillMacro {
            version: 1,
            enabled: true,
            auto_complete: true,
            completion_summary: "NEVER_REACHED".into(),
            params: vec![],
            steps: vec![MacroStep {
                label: "点击不存在按钮".into(),
                expect_package: None,
                expect_text: None,
                action: MacroAction::Tap {
                    selector: ElementSelector {
                        text: Some("显示".into()),
                        ..Default::default()
                    },
                },
                settle_ms: None,
            }],
            source_session_id: None,
            crystallized_at: Utc::now(),
            replay_count: 0,
            replay_success_count: 0,
            fallback_count: 0,
        };
        setup_lv3_skill(&skills, "tap-miss", "点不到按钮", tap_macro).await;
        let calls2 = Arc::new(AtomicUsize::new(0));
        let device2 = Arc::new(MacroMockDevice {
            pkg: "com.android.settings".into(),
            button_present: Arc::new(AtomicBool::new(false)),
            privacy_blocked: Arc::new(AtomicBool::new(false)),
            executed: Arc::new(tokio::sync::Mutex::new(vec![])),
        });
        let runner2 = make_runner(
            &tmp,
            PolicyMode::ObserveOnly,
            calls2.clone(),
            device2,
            skills.clone(),
        );
        let res2 = runner2
            .run_with_options_and_steer(
                "点不到按钮",
                RunOptions::default(),
                None,
                CancellationToken::new(),
            )
            .await
            .unwrap();
        assert_eq!(calls2.load(Ordering::SeqCst), 1);
        assert_eq!(res2.summary, "LLM_FALLBACK_DONE");
        assert_eq!(
            skills
                .get_skill("tap-miss")
                .await
                .unwrap()
                .meta
                .macro_fallback_count,
            1
        );

        // 3. ObserveOnly policy blocks mutating macro step without calling execute_action
        let executed3 = Arc::new(tokio::sync::Mutex::new(vec![]));
        let calls3 = Arc::new(AtomicUsize::new(0));
        let device3 = Arc::new(MacroMockDevice {
            pkg: "com.android.settings".into(),
            button_present: Arc::new(AtomicBool::new(true)),
            privacy_blocked: Arc::new(AtomicBool::new(false)),
            executed: executed3.clone(),
        });
        let runner3 = make_runner(
            &tmp,
            PolicyMode::ObserveOnly,
            calls3.clone(),
            device3,
            skills.clone(),
        );
        let _ = runner3
            .run_with_options_and_steer(
                "点不到按钮",
                RunOptions::default(),
                None,
                CancellationToken::new(),
            )
            .await
            .unwrap();
        assert!(executed3.lock().await.is_empty());
        assert_eq!(calls3.load(Ordering::SeqCst), 1);

        // 4. Privacy-blocked foreground triggers fallback immediately without executing action
        let executed4 = Arc::new(tokio::sync::Mutex::new(vec![]));
        let calls4 = Arc::new(AtomicUsize::new(0));
        let device4 = Arc::new(MacroMockDevice {
            pkg: "com.example.bank".into(),
            button_present: Arc::new(AtomicBool::new(true)),
            privacy_blocked: Arc::new(AtomicBool::new(true)),
            executed: executed4.clone(),
        });
        let runner4 = make_runner(&tmp, PolicyMode::SafeGui, calls4.clone(), device4, skills);
        let _ = runner4
            .run_with_options_and_steer(
                "点不到按钮",
                RunOptions::default(),
                None,
                CancellationToken::new(),
            )
            .await
            .unwrap();
        assert!(executed4.lock().await.is_empty());
        assert_eq!(calls4.load(Ordering::SeqCst), 1);

        let _ = std::fs::remove_dir_all(&tmp);
    }
}
