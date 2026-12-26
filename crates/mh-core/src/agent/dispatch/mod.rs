mod device_exec;
mod orchestration;
mod personal_scheduler;
mod workspace;

use super::router::is_complex_tool_name;
use super::{AgentRunner, PendingApproval};
use crate::events::{HarnessEvent, SessionStatus};
use crate::profile::HarnessProfile;
use crate::spill::SpillStore;
use crate::tools::parse_tool_call;
use crate::web_tools::{web_fetch, web_search};
use mh_android::{ActionCard, DisplayTarget, GuiAction, UiSnapshot};
use mh_model::{ChatMessage, ToolCall};
use mh_policy::{PolicyDecision, RiskLevel};
use std::collections::{HashSet, VecDeque};
use std::time::Instant;
use tokio::time::Duration;
use tokio_util::sync::CancellationToken;
use tracing::{info, warn};
use uuid::Uuid;

#[derive(Debug, Clone, Default)]
pub(super) struct TurnStepFeedback {
    pub had_action_error: bool,
    pub had_action_success: bool,
    pub had_complex_tool: bool,
    pub attached_visual_fallback: bool,
}

pub(super) enum TurnDispatchOutcome {
    Continue(TurnStepFeedback),
    Terminate {
        status: SessionStatus,
        summary: String,
        action_cards: Vec<ActionCard>,
    },
}

pub(super) struct TurnDispatchCtx<'a> {
    pub session_id: &'a str,
    pub step: u32,
    pub cancel: &'a CancellationToken,
    pub spill_store: &'a SpillStore,
    pub effective_profile: HarnessProfile,
    pub display_target: &'a mut DisplayTarget,
    pub holds_virtual_lock: bool,
    pub memory_active: bool,
    pub approval_timeout_secs: u64,
    pub messages: &'a mut Vec<ChatMessage>,
    pub activated_skill_ids: &'a mut HashSet<String>,
    pub session_allowed_scopes: &'a mut HashSet<String>,
    pub last_snap: &'a mut UiSnapshot,
    pub prev_hash: &'a mut String,
    pub identical_count: &'a mut u32,
    pub last_effective_stuck: &'a mut u32,
    pub recent_history: &'a mut VecDeque<(String, String)>,
    pub offline_only: bool,
    pub privacy_force_local: bool,
}

pub(super) struct DispatchScratch {
    pub screen_mutated_in_turn: bool,
    pub obs_sub_idx: u32,
    pub spill_seq: u32,
    pub responded_tool_ids: HashSet<String>,
    pub pending_user_messages: Vec<ChatMessage>,
    pub had_action_error: bool,
    pub had_action_success: bool,
    pub had_complex_tool: bool,
    pub attached_visual_fallback: bool,
}

pub(super) enum ActionDispatchStep {
    Unhandled,
    Handled,
    Terminate(TurnDispatchOutcome),
}

impl AgentRunner {
    pub(super) async fn dispatch_tool_calls(
        &self,
        tool_calls: &[ToolCall],
        ctx: &mut TurnDispatchCtx<'_>,
    ) -> TurnDispatchOutcome {
        let mut scratch = DispatchScratch {
            screen_mutated_in_turn: false,
            obs_sub_idx: 0,
            spill_seq: 0,
            responded_tool_ids: HashSet::with_capacity(tool_calls.len()),
            pending_user_messages: Vec::new(),
            had_action_error: false,
            had_action_success: false,
            had_complex_tool: false,
            attached_visual_fallback: false,
        };

        for tc in tool_calls {
            if ctx.cancel.is_cancelled() {
                fill_missing_tool_results(
                    ctx.messages,
                    tool_calls,
                    &scratch.responded_tool_ids,
                    "Cancelled by user before execution.",
                );
                return TurnDispatchOutcome::Terminate {
                    status: SessionStatus::Cancelled,
                    summary: "任务已在执行动作前取消".to_string(),
                    action_cards: Vec::new(),
                };
            }

            let action = match parse_tool_call(&tc.function.name, &tc.function.arguments) {
                Ok(a) => a,
                Err(err) => {
                    scratch.had_action_error = true;
                    push_tool_result(
                        ctx.messages,
                        &mut scratch.responded_tool_ids,
                        &tc.id,
                        format!("Tool argument error: {}. Please fix and retry.", err),
                    );
                    continue;
                }
            };

            if is_complex_tool_name(&tc.function.name) {
                scratch.had_complex_tool = true;
            }

            // Multi-tool-call safety: never resolve an old element_id against a screen mutated by an earlier call in the same turn!
            if scratch.screen_mutated_in_turn && action.uses_element_id() {
                scratch.had_action_error = true;
                push_tool_result(
                    ctx.messages,
                    &mut scratch.responded_tool_ids,
                    &tc.id,
                    "Skipped stale element_id action because an earlier tool call in this turn already updated the screen. Inspect the latest Updated Screen State and re-issue with updated element_id.",
                );
                continue;
            }

            // Terminal / HITL / Web actions (checked BEFORE generic policy gate)
            match self
                .try_dispatch_terminal_or_web_action(tool_calls, tc, &action, ctx, &mut scratch)
                .await
            {
                ActionDispatchStep::Handled => continue,
                ActionDispatchStep::Terminate(outcome) => return outcome,
                ActionDispatchStep::Unhandled => {}
            }

            // Policy guardrail evaluation before any mutating or personal/remote action
            match self
                .evaluate_policy_gate(tool_calls, tc, &action, ctx, &mut scratch)
                .await
            {
                ActionDispatchStep::Handled => continue,
                ActionDispatchStep::Terminate(outcome) => return outcome,
                ActionDispatchStep::Unhandled => {}
            }

            // Skill, spill, memory & todo tools handled natively in mh-core
            match self
                .try_dispatch_workspace_action(tc, &action, ctx, &mut scratch)
                .await
            {
                ActionDispatchStep::Handled => continue,
                ActionDispatchStep::Terminate(outcome) => return outcome,
                ActionDispatchStep::Unhandled => {}
            }

            // Background jobs, subagents, external MCP client & controlled SSH host tools
            match self
                .try_dispatch_orchestration_action(tool_calls, tc, &action, ctx, &mut scratch)
                .await
            {
                ActionDispatchStep::Handled => continue,
                ActionDispatchStep::Terminate(outcome) => return outcome,
                ActionDispatchStep::Unhandled => {}
            }

            // Personal data & persistent scheduler tools
            match self
                .try_dispatch_personal_or_scheduler_action(tc, &action, ctx, &mut scratch)
                .await
            {
                ActionDispatchStep::Handled => continue,
                ActionDispatchStep::Terminate(outcome) => return outcome,
                ActionDispatchStep::Unhandled => {}
            }

            // Screen observation, visual capture, KVM & general device execution
            if let ActionDispatchStep::Terminate(outcome) = self
                .dispatch_device_action(tool_calls, tc, &action, ctx, &mut scratch)
                .await
            {
                return outcome;
            }
        }

        // Guarantee all tool_calls have responses before appending any deferred visual user messages.
        fill_missing_tool_results(
            ctx.messages,
            tool_calls,
            &scratch.responded_tool_ids,
            "Skipped: tool call did not produce a result.",
        );
        ctx.messages.extend(scratch.pending_user_messages);

        TurnDispatchOutcome::Continue(TurnStepFeedback {
            had_action_error: scratch.had_action_error,
            had_action_success: scratch.had_action_success,
            had_complex_tool: scratch.had_complex_tool,
            attached_visual_fallback: scratch.attached_visual_fallback,
        })
    }

    // The broker and live consumers must see the same protected approval.
    // The original action and session scope remain with the dispatcher.
    async fn request_approval(
        &self,
        ctx: &TurnDispatchCtx<'_>,
        event: HarnessEvent,
    ) -> Option<super::ApprovalOutcome> {
        self.request_approval_event(ctx.session_id, ctx.approval_timeout_secs, ctx.cancel, event)
            .await
    }

    pub(super) async fn request_approval_event(
        &self,
        session_id: &str,
        approval_timeout_secs: u64,
        cancel: &CancellationToken,
        event: HarnessEvent,
    ) -> Option<super::ApprovalOutcome> {
        let wrapped = crate::trajectory::TrajectoryStore::make_event(session_id, event);
        self.publish(wrapped.clone()).await;
        let HarnessEvent::ApprovalRequested {
            request_id, step, kind, action, reason, risk, options, scope_key,
        } = wrapped.event else {
            return None;
        };
        self.approvals
            .request_with_timeout(
                PendingApproval {
                    session_id: session_id.to_string(),
                    request_id,
                    step,
                    kind,
                    action,
                    reason,
                    risk,
                    options,
                    scope_key,
                },
                cancel,
                (approval_timeout_secs > 0)
                    .then(|| Duration::from_secs(approval_timeout_secs)),
            )
            .await
    }

    async fn try_dispatch_terminal_or_web_action(
        &self,
        tool_calls: &[ToolCall],
        tc: &ToolCall,
        action: &GuiAction,
        ctx: &mut TurnDispatchCtx<'_>,
        scratch: &mut DispatchScratch,
    ) -> ActionDispatchStep {
        let session_id = ctx.session_id;
        let step = ctx.step;

        match action {
            GuiAction::Done {
                summary,
                action_cards,
            } => {
                self.emit(
                    session_id,
                    HarnessEvent::ActionExecuted {
                        step,
                        action: action.clone(),
                        ok: true,
                        output: summary.clone(),
                        duration_ms: 0,
                    },
                )
                .await;
                // Record tool_result for this call AND close any trailing sibling tool_calls
                // so multi-turn checkpoint remains valid OpenAI tool-call history!
                push_tool_result(
                    ctx.messages,
                    &mut scratch.responded_tool_ids,
                    &tc.id,
                    "Task marked done.",
                );
                fill_missing_tool_results(
                    ctx.messages,
                    tool_calls,
                    &scratch.responded_tool_ids,
                    "Skipped: an earlier tool call already marked the task done.",
                );
                ActionDispatchStep::Terminate(TurnDispatchOutcome::Terminate {
                    status: SessionStatus::Completed,
                    summary: summary.clone(),
                    action_cards: action_cards.clone(),
                })
            }
            GuiAction::Fail { reason } => {
                self.emit(
                    session_id,
                    HarnessEvent::ActionExecuted {
                        step,
                        action: action.clone(),
                        ok: false,
                        output: reason.clone(),
                        duration_ms: 0,
                    },
                )
                .await;
                push_tool_result(
                    ctx.messages,
                    &mut scratch.responded_tool_ids,
                    &tc.id,
                    "Task marked failed.",
                );
                fill_missing_tool_results(
                    ctx.messages,
                    tool_calls,
                    &scratch.responded_tool_ids,
                    "Skipped: an earlier tool call already marked the task failed.",
                );
                ActionDispatchStep::Terminate(TurnDispatchOutcome::Terminate {
                    status: SessionStatus::Failed,
                    summary: reason.clone(),
                    action_cards: Vec::new(),
                })
            }
            GuiAction::AskUser { reason, options } => {
                let req_id = Uuid::new_v4().to_string();
                let outcome = self.request_approval(
                    ctx,
                    HarnessEvent::ApprovalRequested {
                        request_id: req_id.clone(),
                        step,
                        kind: "ask_user".to_string(),
                        action: action.clone(),
                        reason: reason.clone(),
                        risk: None,
                        options: options.clone(),
                        scope_key: None,
                    },
                )
                .await;
                let Some(outcome) = outcome else {
                    fill_missing_tool_results(
                        ctx.messages,
                        tool_calls,
                        &scratch.responded_tool_ids,
                        "Cancelled by user while waiting for user input.",
                    );
                    return ActionDispatchStep::Terminate(TurnDispatchOutcome::Terminate {
                        status: SessionStatus::Cancelled,
                        summary: "任务已在等待用户输入时取消".to_string(),
                        action_cards: Vec::new(),
                    });
                };

                self.emit(
                    session_id,
                    HarnessEvent::ApprovalResolved {
                        request_id: req_id,
                        approved: outcome.approved,
                        note: outcome.note.clone(),
                        allow_session_scope: outcome.allow_session_scope,
                    },
                )
                .await;

                if !outcome.approved {
                    let abort_msg = outcome
                        .note
                        .unwrap_or_else(|| "用户已中止任务".to_string());
                    fill_missing_tool_results(
                        ctx.messages,
                        tool_calls,
                        &scratch.responded_tool_ids,
                        format!("Cancelled: user aborted the task ({}).", abort_msg),
                    );
                    return ActionDispatchStep::Terminate(TurnDispatchOutcome::Terminate {
                        status: SessionStatus::Cancelled,
                        summary: abort_msg,
                        action_cards: Vec::new(),
                    });
                }

                if let Ok(Some(fresh)) = self
                    .observe_and_record(
                        session_id,
                        step,
                        scratch.obs_sub_idx,
                        *ctx.display_target,
                        ctx.display_target.is_virtual() && ctx.holds_virtual_lock,
                        ctx.cancel,
                    )
                    .await
                {
                    scratch.obs_sub_idx += 1;
                    *ctx.last_snap = fresh;
                    *ctx.prev_hash = ctx.last_snap.state_hash.clone();
                    *ctx.identical_count = 0;
                    scratch.screen_mutated_in_turn = true;
                }
                let user_note = outcome
                    .note
                    .filter(|s| !s.trim().is_empty())
                    .unwrap_or_else(|| {
                        "User completed the manual step; please continue.".to_string()
                    });
                push_tool_result(
                    ctx.messages,
                    &mut scratch.responded_tool_ids,
                    &tc.id,
                    format!(
                        "User response: {}\n\nUpdated Screen State:\n{}",
                        user_note,
                        super::observe::wrap_screen_observation(
                            &self.sanitize_text_for_llm(ctx.last_snap.to_llm_text())
                        )
                    ),
                );
                ActionDispatchStep::Handled
            }
            GuiAction::WebFetch {
                ref url,
                max_chars,
            } => {
                if ctx.offline_only {
                    scratch.had_action_error = true;
                    let msg = "Blocked by offline_only: outbound web_fetch request denied";
                    self.emit(
                        session_id,
                        HarnessEvent::ActionExecuted {
                            step,
                            action: action.clone(),
                            ok: false,
                            output: msg.to_string(),
                            duration_ms: 0,
                        },
                    )
                    .await;
                    push_tool_result(
                        ctx.messages,
                        &mut scratch.responded_tool_ids,
                        &tc.id,
                        msg,
                    );
                    return ActionDispatchStep::Handled;
                }
                match self.policy.evaluate(action, ctx.last_snap) {
                    PolicyDecision::Deny { reason } => {
                        scratch.had_action_error = true;
                        self.emit(
                            session_id,
                            HarnessEvent::ActionExecuted {
                                step,
                                action: action.clone(),
                                ok: false,
                                output: format!("Blocked by SSRF/policy: {}", reason),
                                duration_ms: 0,
                            },
                        )
                        .await;
                        push_tool_result(
                            ctx.messages,
                            &mut scratch.responded_tool_ids,
                            &tc.id,
                            format!("Blocked by security policy: {}", reason),
                        );
                        return ActionDispatchStep::Handled;
                    }
                    PolicyDecision::RequireApproval { .. } | PolicyDecision::Allow => {}
                }
                let t_web = Instant::now();
                let limit = max_chars.unwrap_or(self.cfg.max_inline_tool_chars.max(4000));
                let (ok, raw_out) = tokio::select! {
                    _ = ctx.cancel.cancelled() => {
                        fill_missing_tool_results(
                            ctx.messages,
                            tool_calls,
                            &scratch.responded_tool_ids,
                            "Cancelled by user during web_fetch.",
                        );
                        return ActionDispatchStep::Terminate(TurnDispatchOutcome::Terminate {
                            status: SessionStatus::Cancelled,
                            summary: "任务已在网页抓取时取消".to_string(),
                            action_cards: Vec::new(),
                        });
                    }
                    r = web_fetch(url, limit) => match r {
                        Ok(txt) => {
                            scratch.had_action_success = true;
                            (true, self.sanitize_text_for_llm(txt))
                        }
                        Err(err) => {
                            scratch.had_action_error = true;
                            (false, format!("web_fetch failed: {}", err))
                        }
                    }
                };
                let ms = t_web.elapsed().as_millis() as u64;
                self.emit(
                    session_id,
                    HarnessEvent::ActionExecuted {
                        step,
                        action: action.clone(),
                        ok,
                        output: raw_out.clone(),
                        duration_ms: ms,
                    },
                )
                .await;
                let final_out = self
                    .maybe_spill_or_inline(
                        ctx.spill_store,
                        session_id,
                        step,
                        &mut scratch.spill_seq,
                        &tc.function.name,
                        raw_out,
                        ok,
                    )
                    .await;
                push_tool_result(
                    ctx.messages,
                    &mut scratch.responded_tool_ids,
                    &tc.id,
                    final_out,
                );
                ActionDispatchStep::Handled
            }
            GuiAction::WebSearch { ref query, count } => {
                if ctx.offline_only {
                    scratch.had_action_error = true;
                    let msg = "Blocked by offline_only: outbound web_search request denied";
                    self.emit(
                        session_id,
                        HarnessEvent::ActionExecuted {
                            step,
                            action: action.clone(),
                            ok: false,
                            output: msg.to_string(),
                            duration_ms: 0,
                        },
                    )
                    .await;
                    push_tool_result(
                        ctx.messages,
                        &mut scratch.responded_tool_ids,
                        &tc.id,
                        msg,
                    );
                    return ActionDispatchStep::Handled;
                }
                match self.policy.evaluate(action, ctx.last_snap) {
                    PolicyDecision::Deny { reason } => {
                        scratch.had_action_error = true;
                        push_tool_result(
                            ctx.messages,
                            &mut scratch.responded_tool_ids,
                            &tc.id,
                            format!("Blocked by policy: {}", reason),
                        );
                        return ActionDispatchStep::Handled;
                    }
                    PolicyDecision::RequireApproval { .. } | PolicyDecision::Allow => {}
                }
                let t_ws = Instant::now();
                let (ok, raw_out) = tokio::select! {
                    _ = ctx.cancel.cancelled() => {
                        fill_missing_tool_results(
                            ctx.messages,
                            tool_calls,
                            &scratch.responded_tool_ids,
                            "Cancelled by user during web_search.",
                        );
                        return ActionDispatchStep::Terminate(TurnDispatchOutcome::Terminate {
                            status: SessionStatus::Cancelled,
                            summary: "任务已在联网搜索时取消".to_string(),
                            action_cards: Vec::new(),
                        });
                    }
                    r = web_search(query, count.unwrap_or(5), &self.cfg.web_search) => match r {
                        Ok(txt) => {
                            scratch.had_action_success = true;
                            (true, self.sanitize_text_for_llm(txt))
                        }
                        Err(err) => {
                            scratch.had_action_error = true;
                            (false, format!("web_search failed: {}", err))
                        }
                    }
                };
                let ms = t_ws.elapsed().as_millis() as u64;
                self.emit(
                    session_id,
                    HarnessEvent::ActionExecuted {
                        step,
                        action: action.clone(),
                        ok,
                        output: raw_out.clone(),
                        duration_ms: ms,
                    },
                )
                .await;
                let final_out = self
                    .maybe_spill_or_inline(
                        ctx.spill_store,
                        session_id,
                        step,
                        &mut scratch.spill_seq,
                        &tc.function.name,
                        raw_out,
                        ok,
                    )
                    .await;
                push_tool_result(
                    ctx.messages,
                    &mut scratch.responded_tool_ids,
                    &tc.id,
                    final_out,
                );
                ActionDispatchStep::Handled
            }
            _ => ActionDispatchStep::Unhandled,
        }
    }

    async fn evaluate_policy_gate(
        &self,
        tool_calls: &[ToolCall],
        tc: &ToolCall,
        action: &GuiAction,
        ctx: &mut TurnDispatchCtx<'_>,
        scratch: &mut DispatchScratch,
    ) -> ActionDispatchStep {
        let session_id = ctx.session_id;
        let step = ctx.step;

        match self.policy.evaluate(action, ctx.last_snap) {
            PolicyDecision::Allow => ActionDispatchStep::Unhandled,
            PolicyDecision::Deny { reason } => {
                scratch.had_action_error = true;
                warn!(step, "action denied by policy");
                self.emit(
                    session_id,
                    HarnessEvent::ActionExecuted {
                        step,
                        action: action.clone(),
                        ok: false,
                        output: format!("DENIED by policy: {}", reason),
                        duration_ms: 0,
                    },
                )
                .await;
                push_tool_result(
                    ctx.messages,
                    &mut scratch.responded_tool_ids,
                    &tc.id,
                    format!(
                        "Action BLOCKED by safety policy: {}. Do not retry blocked actions; choose a safe alternative or call ask_user/fail.",
                        reason
                    ),
                );
                ActionDispatchStep::Handled
            }
            PolicyDecision::RequireApproval { reason, risk } => {
                let scope_key = compute_approval_scope_key(action, risk);
                if scope_key
                    .as_ref()
                    .is_some_and(|k| ctx.session_allowed_scopes.contains(k))
                {
                    info!(step, "auto-allowed by session-scoped approval");
                    return ActionDispatchStep::Unhandled;
                }
                let req_id = Uuid::new_v4().to_string();
                let outcome = self.request_approval(
                    ctx,
                    HarnessEvent::ApprovalRequested {
                        request_id: req_id.clone(),
                        step,
                        kind: "policy".to_string(),
                        action: action.clone(),
                        reason: reason.clone(),
                        risk: Some(risk),
                        options: Vec::new(),
                        scope_key: scope_key.clone(),
                    },
                )
                .await;
                let Some(outcome) = outcome else {
                    fill_missing_tool_results(
                        ctx.messages,
                        tool_calls,
                        &scratch.responded_tool_ids,
                        "Cancelled by user while waiting for policy approval.",
                    );
                    return ActionDispatchStep::Terminate(TurnDispatchOutcome::Terminate {
                        status: SessionStatus::Cancelled,
                        summary: "任务已在等待人工确认时取消".to_string(),
                        action_cards: Vec::new(),
                    });
                };

                self.emit(
                    session_id,
                    HarnessEvent::ApprovalResolved {
                        request_id: req_id,
                        approved: outcome.approved,
                        note: outcome.note.clone(),
                        allow_session_scope: outcome.allow_session_scope,
                    },
                )
                .await;

                if !outcome.approved {
                    scratch.had_action_error = true;
                    let msg = format!(
                        "User REJECTED this sensitive action ({}). {}",
                        reason,
                        outcome.note.unwrap_or_default()
                    );
                    push_tool_result(ctx.messages, &mut scratch.responded_tool_ids, &tc.id, msg);
                    return ActionDispatchStep::Handled;
                }

                if outcome.allow_session_scope {
                    if let Some(k) = scope_key {
                        ctx.session_allowed_scopes.insert(k);
                    }
                }
                ActionDispatchStep::Unhandled
            }
        }
    }

    pub(super) async fn maybe_spill_or_inline(
        &self,
        spill_store: &SpillStore,
        session_id: &str,
        step: u32,
        spill_seq: &mut u32,
        tool_name: &str,
        raw_output: String,
        ok: bool,
    ) -> String {
        // Scrub before a spill can cut a credential in half in its preview.
        let raw_output = self.sanitize_text_for_llm(raw_output);
        if ok && self.cfg.max_inline_tool_chars > 0 {
            if let Ok(Some(spilled)) = spill_store
                .maybe_spill(
                    session_id,
                    step,
                    *spill_seq,
                    tool_name,
                    &raw_output,
                    self.cfg.max_inline_tool_chars,
                )
                .await
            {
                *spill_seq += 1;
                let inline_chars = spilled.inline_text.chars().count();
                self.emit(
                    session_id,
                    HarnessEvent::OutputSpilled {
                        step,
                        tool_name: spilled.tool_name,
                        spill_id: spilled.spill_id,
                        total_chars: spilled.total_chars,
                        total_lines: spilled.total_lines,
                        inline_chars,
                    },
                )
                .await;
                return spilled.inline_text;
            }
        }
        raw_output
    }

    pub(super) async fn record_and_spill_tool_result(
        &self,
        ctx: &mut TurnDispatchCtx<'_>,
        scratch: &mut DispatchScratch,
        tc: &ToolCall,
        action: &GuiAction,
        ok: bool,
        raw_out: String,
        duration_ms: u64,
    ) {
        if ok {
            scratch.had_action_success = true;
        } else {
            scratch.had_action_error = true;
        }
        self.emit(
            ctx.session_id,
            HarnessEvent::ActionExecuted {
                step: ctx.step,
                action: action.clone(),
                ok,
                output: raw_out.clone(),
                duration_ms,
            },
        )
        .await;
        let final_out = self
            .maybe_spill_or_inline(
                ctx.spill_store,
                ctx.session_id,
                ctx.step,
                &mut scratch.spill_seq,
                &tc.function.name,
                raw_out,
                ok,
            )
            .await;
        push_tool_result(
            ctx.messages,
            &mut scratch.responded_tool_ids,
            &tc.id,
            final_out,
        );
    }
}

pub(super) fn push_tool_result(
    messages: &mut Vec<ChatMessage>,
    responded: &mut HashSet<String>,
    tool_call_id: &str,
    content: impl Into<String>,
) {
    responded.insert(tool_call_id.to_string());
    messages.push(ChatMessage::tool_result(tool_call_id, content));
}

pub(super) fn fill_missing_tool_results(
    messages: &mut Vec<ChatMessage>,
    tool_calls: &[ToolCall],
    responded: &HashSet<String>,
    reason: impl AsRef<str>,
) {
    let reason = reason.as_ref();
    let mut emitted = HashSet::new();
    for tc in tool_calls {
        if !responded.contains(&tc.id) && emitted.insert(tc.id.as_str()) {
            messages.push(ChatMessage::tool_result(&tc.id, reason));
        }
    }
}

pub(super) fn compute_approval_scope_key(action: &GuiAction, risk: RiskLevel) -> Option<String> {
    if risk == RiskLevel::Critical {
        return None;
    }
    match action {
        GuiAction::Shell { command, .. } => {
            if mh_policy::is_readonly_shell_command(command) {
                Some("shell_readonly".to_string())
            } else {
                None
            }
        }
        GuiAction::PilotRules { package_name, .. } => Some(format!("pilot_rules:{}", package_name)),
        GuiAction::PilotScripts { package_name, .. } => {
            Some(format!("pilot_scripts:{}", package_name))
        }
        GuiAction::PilotDeployScript { package_name, .. } => {
            Some(format!("pilot_deploy:{}", package_name))
        }
        GuiAction::DevWriteFile { project_id, .. }
        | GuiAction::DevEditFile { project_id, .. }
        | GuiAction::DevBuildApk { project_id, .. } => Some(format!("dev_project:{}", project_id)),
        GuiAction::KvmHidKey { .. }
        | GuiAction::KvmHidType { .. }
        | GuiAction::KvmHidMouse { .. } => Some("kvm_hid".to_string()),
        GuiAction::Clipboard { .. } => Some("clipboard".to_string()),
        GuiAction::ReadNotifications { .. } => Some("notifications".to_string()),
        GuiAction::CalendarListEvents { .. } => Some("personal:calendar".to_string()),
        GuiAction::ContactsSearch { .. } => Some("personal:contacts".to_string()),
        GuiAction::LocalDocsSearch { .. } | GuiAction::LocalDocsRead { .. } => {
            Some("personal:local_docs".to_string())
        }
        GuiAction::McpCallTool { server_id, .. } => Some(format!("mcp:{}", server_id)),
        GuiAction::SshExec {
            host_id, command, ..
        } => {
            if mh_policy::is_readonly_shell_command(command) {
                Some(format!("ssh_readonly:{}", host_id.trim()))
            } else {
                None
            }
        }
        _ => None,
    }
}

pub(super) fn adaptive_settle_delay_ms(action: &GuiAction, base_ms: u64) -> u64 {
    if base_ms == 0 {
        return 0;
    }
    match action {
        GuiAction::Wait { .. } | GuiAction::InspectVisual { .. } => 0,
        GuiAction::LaunchApp { .. } | GuiAction::OpenUri { .. } => base_ms.max(1200),
        GuiAction::TypeText { .. } => base_ms.min(300),
        _ => base_ms,
    }
}
