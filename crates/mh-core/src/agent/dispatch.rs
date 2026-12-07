use super::observe::wrap_screen_observation;
use super::{AgentRunner, DeviceResourceLocks, PendingApproval, RunOptions};
use crate::events::{HarnessEvent, SessionStatus, TimestampedEvent};
use crate::memory::{MemoryCategory, SaveMemoryInput};
use crate::profile::HarnessProfile;
use crate::skills::{render_skill_for_agent, SaveSkillInput};
use crate::spill::SpillStore;
use crate::subagent::{build_child_agent_config, MAX_SUBAGENT_DEPTH};
use crate::tools::parse_tool_call;
use crate::web_tools::{web_fetch, web_search};
use base64::Engine as _;
use chrono::{DateTime, Local, NaiveDate, NaiveDateTime, TimeZone, Utc};
use mh_android::{ActionCard, DisplayTarget, GuiAction, UiSnapshot};
use mh_model::{ChatMessage, ModelProvider, ToolCall};
use mh_policy::{PolicyDecision, RiskLevel};
use std::collections::{HashSet, VecDeque};
use std::sync::Arc;
use std::time::Instant;
use tokio::sync::{broadcast, Mutex};
use tokio::time::{sleep, Duration};
use tokio_util::sync::CancellationToken;
use tracing::{info, warn};
use uuid::Uuid;

pub(super) enum TurnDispatchOutcome {
    Continue,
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
    pub recent_history: &'a mut VecDeque<(String, String)>,
}

impl AgentRunner {
    pub(super) async fn dispatch_tool_calls(
        &self,
        tool_calls: &[ToolCall],
        ctx: &mut TurnDispatchCtx<'_>,
    ) -> TurnDispatchOutcome {
        let session_id = ctx.session_id.to_string();
        let step = ctx.step;
        let mut screen_mutated_in_turn = false;
        let mut obs_sub_idx: u32 = 0;
        let mut spill_seq: u32 = 0;
        let mut responded_tool_ids: HashSet<String> = HashSet::with_capacity(tool_calls.len());
        let mut pending_user_messages: Vec<ChatMessage> = Vec::new();

        for tc in tool_calls {
            if ctx.cancel.is_cancelled() {
                fill_missing_tool_results(
                    ctx.messages,
                    tool_calls,
                    &responded_tool_ids,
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
                    push_tool_result(
                        ctx.messages,
                        &mut responded_tool_ids,
                        &tc.id,
                        format!("Tool argument error: {}. Please fix and retry.", err),
                    );
                    continue;
                }
            };

            // Multi-tool-call safety: never resolve an old element_id against a screen mutated by an earlier call in the same turn!
            if screen_mutated_in_turn && action.uses_element_id() {
                push_tool_result(
                    ctx.messages,
                    &mut responded_tool_ids,
                    &tc.id,
                    "Skipped stale element_id action because an earlier tool call in this turn already updated the screen. Inspect the latest Updated Screen State and re-issue with updated element_id.",
                );
                continue;
            }

            // Terminal / HITL actions
            match &action {
                GuiAction::Done {
                    summary,
                    action_cards,
                } => {
                    self.emit(
                        &session_id,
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
                        &mut responded_tool_ids,
                        &tc.id,
                        "Task marked done.",
                    );
                    fill_missing_tool_results(
                        ctx.messages,
                        tool_calls,
                        &responded_tool_ids,
                        "Skipped: an earlier tool call already marked the task done.",
                    );
                    return TurnDispatchOutcome::Terminate {
                        status: SessionStatus::Completed,
                        summary: summary.clone(),
                        action_cards: action_cards.clone(),
                    };
                }
                GuiAction::Fail { reason } => {
                    self.emit(
                        &session_id,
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
                        &mut responded_tool_ids,
                        &tc.id,
                        "Task marked failed.",
                    );
                    fill_missing_tool_results(
                        ctx.messages,
                        tool_calls,
                        &responded_tool_ids,
                        "Skipped: an earlier tool call already marked the task failed.",
                    );
                    return TurnDispatchOutcome::Terminate {
                        status: SessionStatus::Failed,
                        summary: reason.clone(),
                        action_cards: Vec::new(),
                    };
                }
                GuiAction::AskUser { reason, options } => {
                    let req_id = Uuid::new_v4().to_string();
                    self.emit(
                        &session_id,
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

                    let approval_timeout = (ctx.approval_timeout_secs > 0)
                        .then(|| Duration::from_secs(ctx.approval_timeout_secs));
                    let outcome = self
                        .approvals
                        .request_with_timeout(
                            PendingApproval {
                                request_id: req_id.clone(),
                                session_id: session_id.clone(),
                                step,
                                kind: "ask_user".to_string(),
                                action: action.clone(),
                                reason: reason.clone(),
                                risk: None,
                                options: options.clone(),
                                scope_key: None,
                            },
                            ctx.cancel,
                            approval_timeout,
                        )
                        .await;

                    let Some(outcome) = outcome else {
                        fill_missing_tool_results(
                            ctx.messages,
                            tool_calls,
                            &responded_tool_ids,
                            "Cancelled by user while waiting for user input.",
                        );
                        return TurnDispatchOutcome::Terminate {
                            status: SessionStatus::Cancelled,
                            summary: "任务已在等待用户输入时取消".to_string(),
                            action_cards: Vec::new(),
                        };
                    };

                    self.emit(
                        &session_id,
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
                            &responded_tool_ids,
                            format!("Cancelled: user aborted the task ({}).", abort_msg),
                        );
                        return TurnDispatchOutcome::Terminate {
                            status: SessionStatus::Cancelled,
                            summary: abort_msg,
                            action_cards: Vec::new(),
                        };
                    }

                    if let Ok(Some(fresh)) = self
                        .observe_and_record(
                            &session_id,
                            step,
                            obs_sub_idx,
                            *ctx.display_target,
                            ctx.display_target.is_virtual() && ctx.holds_virtual_lock,
                            ctx.cancel,
                        )
                        .await
                    {
                        obs_sub_idx += 1;
                        *ctx.last_snap = fresh;
                        *ctx.prev_hash = ctx.last_snap.state_hash.clone();
                        *ctx.identical_count = 0;
                        screen_mutated_in_turn = true;
                    }
                    let user_note = outcome
                        .note
                        .filter(|s| !s.trim().is_empty())
                        .unwrap_or_else(|| {
                            "User completed the manual step; please continue.".to_string()
                        });
                    push_tool_result(
                        ctx.messages,
                        &mut responded_tool_ids,
                        &tc.id,
                        format!(
                            "User response: {}\n\nUpdated Screen State:\n{}",
                            user_note,
                            wrap_screen_observation(&self.sanitize_text_for_llm(ctx.last_snap.to_llm_text()))
                        ),
                    );
                    continue;
                }
                GuiAction::WebFetch {
                    ref url,
                    max_chars,
                } => {
                    match self.policy.evaluate(&action, ctx.last_snap) {
                        PolicyDecision::Deny { reason } => {
                            self.emit(
                                &session_id,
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
                                &mut responded_tool_ids,
                                &tc.id,
                                format!("Blocked by security policy: {}", reason),
                            );
                            continue;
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
                                &responded_tool_ids,
                                "Cancelled by user during web_fetch.",
                            );
                            return TurnDispatchOutcome::Terminate {
                                status: SessionStatus::Cancelled,
                                summary: "任务已在网页抓取时取消".to_string(),
                                action_cards: Vec::new(),
                            };
                        }
                        r = web_fetch(url, limit) => match r {
                            Ok(txt) => (true, self.sanitize_text_for_llm(txt)),
                            Err(err) => (false, format!("web_fetch failed: {}", err)),
                        }
                    };
                    let ms = t_web.elapsed().as_millis() as u64;
                    self.emit(
                        &session_id,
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
                            &session_id,
                            step,
                            &mut spill_seq,
                            &tc.function.name,
                            raw_out,
                            ok,
                        )
                        .await;
                    push_tool_result(ctx.messages, &mut responded_tool_ids, &tc.id, final_out);
                    continue;
                }
                GuiAction::WebSearch { ref query, count } => {
                    match self.policy.evaluate(&action, ctx.last_snap) {
                        PolicyDecision::Deny { reason } => {
                            push_tool_result(
                                ctx.messages,
                                &mut responded_tool_ids,
                                &tc.id,
                                format!("Blocked by policy: {}", reason),
                            );
                            continue;
                        }
                        PolicyDecision::RequireApproval { .. } | PolicyDecision::Allow => {}
                    }
                    let t_ws = Instant::now();
                    let (ok, raw_out) = tokio::select! {
                        _ = ctx.cancel.cancelled() => {
                            fill_missing_tool_results(
                                ctx.messages,
                                tool_calls,
                                &responded_tool_ids,
                                "Cancelled by user during web_search.",
                            );
                            return TurnDispatchOutcome::Terminate {
                                status: SessionStatus::Cancelled,
                                summary: "任务已在联网搜索时取消".to_string(),
                                action_cards: Vec::new(),
                            };
                        }
                        r = web_search(query, count.unwrap_or(5), &self.cfg.web_search) => match r {
                            Ok(txt) => (true, self.sanitize_text_for_llm(txt)),
                            Err(err) => (false, format!("web_search failed: {}", err)),
                        }
                    };
                    let ms = t_ws.elapsed().as_millis() as u64;
                    self.emit(
                        &session_id,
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
                            &session_id,
                            step,
                            &mut spill_seq,
                            &tc.function.name,
                            raw_out,
                            ok,
                        )
                        .await;
                    push_tool_result(ctx.messages, &mut responded_tool_ids, &tc.id, final_out);
                    continue;
                }
                _ => {}
            }

            // Policy guardrail evaluation before any mutating action
            match self.policy.evaluate(&action, ctx.last_snap) {
                PolicyDecision::Allow => {}
                PolicyDecision::Deny { reason } => {
                    warn!(step, reason = %reason, "action denied by policy");
                    self.emit(
                        &session_id,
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
                        &mut responded_tool_ids,
                        &tc.id,
                        format!(
                            "Action BLOCKED by safety policy: {}. Do not retry blocked actions; choose a safe alternative or call ask_user/fail.",
                            reason
                        ),
                    );
                    continue;
                }
                PolicyDecision::RequireApproval { reason, risk } => {
                    let scope_key = compute_approval_scope_key(&action, risk);
                    if scope_key
                        .as_ref()
                        .is_some_and(|k| ctx.session_allowed_scopes.contains(k))
                    {
                        info!(step, scope = ?scope_key, "auto-allowed by session-scoped approval");
                    } else {
                        let req_id = Uuid::new_v4().to_string();
                        self.emit(
                            &session_id,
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

                        let approval_timeout = (ctx.approval_timeout_secs > 0)
                            .then(|| Duration::from_secs(ctx.approval_timeout_secs));
                        let outcome = self
                            .approvals
                            .request_with_timeout(
                                PendingApproval {
                                    request_id: req_id.clone(),
                                    session_id: session_id.clone(),
                                    step,
                                    kind: "policy".to_string(),
                                    action: action.clone(),
                                    reason: reason.clone(),
                                    risk: Some(risk),
                                    options: Vec::new(),
                                    scope_key: scope_key.clone(),
                                },
                                ctx.cancel,
                                approval_timeout,
                            )
                            .await;

                        let Some(outcome) = outcome else {
                            fill_missing_tool_results(
                                ctx.messages,
                                tool_calls,
                                &responded_tool_ids,
                                "Cancelled by user while waiting for policy approval.",
                            );
                            return TurnDispatchOutcome::Terminate {
                                status: SessionStatus::Cancelled,
                                summary: "任务已在等待人工确认时取消".to_string(),
                                action_cards: Vec::new(),
                            };
                        };

                        self.emit(
                            &session_id,
                            HarnessEvent::ApprovalResolved {
                                request_id: req_id,
                                approved: outcome.approved,
                                note: outcome.note.clone(),
                                allow_session_scope: outcome.allow_session_scope,
                            },
                        )
                        .await;

                        if !outcome.approved {
                            let msg = format!(
                                "User REJECTED this sensitive action ({}). {}",
                                reason,
                                outcome.note.unwrap_or_default()
                            );
                            push_tool_result(ctx.messages, &mut responded_tool_ids, &tc.id, msg);
                            continue;
                        }

                        if outcome.allow_session_scope {
                            if let Some(k) = scope_key {
                                ctx.session_allowed_scopes.insert(k);
                            }
                        }
                    }
                }
            }

            // Skill tools handled natively in mh-core (after policy evaluation)
            match &action {
                GuiAction::ListSkills { query } => {
                    let out = if let Some(ref sk_store) = self.skills {
                        let all = sk_store.list_skills().await.unwrap_or_default();
                        let q_lower = query
                            .as_deref()
                            .map(|s| s.trim().to_lowercase())
                            .unwrap_or_default();
                        let filtered: Vec<_> = all
                            .into_iter()
                            .filter(|s| {
                                if q_lower.is_empty() {
                                    true
                                } else {
                                    s.id.to_lowercase().contains(&q_lower)
                                        || s.name.to_lowercase().contains(&q_lower)
                                        || s.description.to_lowercase().contains(&q_lower)
                                        || s.triggers
                                            .iter()
                                            .any(|t| t.to_lowercase().contains(&q_lower))
                                        || s.tags
                                            .iter()
                                            .any(|t| t.to_lowercase().contains(&q_lower))
                                }
                            })
                            .collect();
                        if filtered.is_empty() {
                            "No matching skills found.".to_string()
                        } else {
                            filtered
                                .iter()
                                .map(|s| {
                                    format!(
                                        "- {} | {} (v{}, {}, enabled={}, uses={}): {} [triggers: {}]",
                                        s.id,
                                        s.name,
                                        s.version,
                                        s.stage.label_zh(),
                                        s.enabled,
                                        s.use_count,
                                        s.description,
                                        s.triggers.join(", ")
                                    )
                                })
                                .collect::<Vec<_>>()
                                .join("\n")
                        }
                    } else {
                        "Skills subsystem is not enabled.".to_string()
                    };
                    self.emit(
                        &session_id,
                        HarnessEvent::ActionExecuted {
                            step,
                            action: action.clone(),
                            ok: true,
                            output: out.clone(),
                            duration_ms: 0,
                        },
                    )
                    .await;
                    push_tool_result(ctx.messages, &mut responded_tool_ids, &tc.id, out);
                    continue;
                }
                GuiAction::LoadSkill { skill_id } => {
                    let (ok, out) = if let Some(ref sk_store) = self.skills {
                        match sk_store.get_skill(skill_id).await {
                            Ok(skill) => {
                                ctx.activated_skill_ids.insert(skill.meta.id.clone());
                                self.emit(
                                    &session_id,
                                    HarnessEvent::SkillActivated {
                                        step,
                                        skill_id: skill.meta.id.clone(),
                                        skill_name: skill.meta.name.clone(),
                                    },
                                )
                                .await;
                                (true, render_skill_for_agent(&skill))
                            }
                            Err(err) => (false, format!("Failed to load skill: {}", err)),
                        }
                    } else {
                        (false, "Skills subsystem is not enabled.".to_string())
                    };
                    self.emit(
                        &session_id,
                        HarnessEvent::ActionExecuted {
                            step,
                            action: action.clone(),
                            ok,
                            output: out.clone(),
                            duration_ms: 0,
                        },
                    )
                    .await;
                    push_tool_result(ctx.messages, &mut responded_tool_ids, &tc.id, out);
                    continue;
                }
                GuiAction::SaveSkill {
                    id,
                    name,
                    description,
                    instructions,
                    triggers,
                    tags,
                    change_note,
                } => {
                    let (ok, out) = if let Some(ref sk_store) = self.skills {
                        let existed = sk_store.get_skill(id).await.is_ok();
                        match sk_store
                            .save_skill(SaveSkillInput {
                                id: Some(id.clone()),
                                name: name.clone(),
                                description: description.clone(),
                                instructions: instructions.clone(),
                                triggers: triggers.clone(),
                                tags: tags.clone(),
                                enabled: Some(true),
                                change_note: change_note.clone(),
                                source_session_id: Some(session_id.clone()),
                                bonus_xp: if existed { 20 } else { 25 },
                            })
                            .await
                        {
                            Ok(saved) => {
                                ctx.activated_skill_ids.insert(saved.meta.id.clone());
                                self.emit(
                                    &session_id,
                                    HarnessEvent::SkillCultivated {
                                        skill_id: saved.meta.id.clone(),
                                        skill_name: saved.meta.name.clone(),
                                        version: saved.meta.version,
                                        action: if existed {
                                            "evolved".to_string()
                                        } else {
                                            "created".to_string()
                                        },
                                    },
                                )
                                .await;
                                (
                                    true,
                                    format!(
                                        "Saved skill `{}` ({}) at v{} ({}, XP={}).",
                                        saved.meta.id,
                                        saved.meta.name,
                                        saved.meta.version,
                                        saved.meta.stage.label_zh(),
                                        saved.meta.xp
                                    ),
                                )
                            }
                            Err(err) => (false, format!("Failed to save skill: {}", err)),
                        }
                    } else {
                        (false, "Skills subsystem is not enabled.".to_string())
                    };
                    self.emit(
                        &session_id,
                        HarnessEvent::ActionExecuted {
                            step,
                            action: action.clone(),
                            ok,
                            output: out.clone(),
                            duration_ms: 0,
                        },
                    )
                    .await;
                    push_tool_result(ctx.messages, &mut responded_tool_ids, &tc.id, out);
                    continue;
                }
                GuiAction::RecordSkillLesson {
                    skill_id,
                    lesson,
                    kind,
                } => {
                    let (ok, out) = if let Some(ref sk_store) = self.skills {
                        match sk_store
                            .add_lesson(skill_id, lesson, kind, Some(session_id.clone()))
                            .await
                        {
                            Ok(updated) => {
                                self.emit(
                                    &session_id,
                                    HarnessEvent::SkillCultivated {
                                        skill_id: updated.meta.id.clone(),
                                        skill_name: updated.meta.name.clone(),
                                        version: updated.meta.version,
                                        action: "lesson_added".to_string(),
                                    },
                                )
                                .await;
                                (
                                    true,
                                    format!(
                                        "Recorded lesson on skill `{}` (XP={}, {}).",
                                        updated.meta.id,
                                        updated.meta.xp,
                                        updated.meta.stage.label_zh()
                                    ),
                                )
                            }
                            Err(err) => (false, format!("Failed to record lesson: {}", err)),
                        }
                    } else {
                        (false, "Skills subsystem is not enabled.".to_string())
                    };
                    self.emit(
                        &session_id,
                        HarnessEvent::ActionExecuted {
                            step,
                            action: action.clone(),
                            ok,
                            output: out.clone(),
                            duration_ms: 0,
                        },
                    )
                    .await;
                    push_tool_result(ctx.messages, &mut responded_tool_ids, &tc.id, out);
                    continue;
                }
                GuiAction::ReadSpilledOutput {
                    spill_id,
                    query,
                    start_line,
                    max_lines,
                } => {
                    let (ok, out) = match ctx
                        .spill_store
                        .read_slice(
                            &session_id,
                            spill_id,
                            query.as_deref(),
                            *start_line,
                            *max_lines,
                        )
                        .await
                    {
                        Ok(txt) => (true, txt),
                        Err(err) => (false, format!("Failed to read spilled output: {}", err)),
                    };
                    self.emit(
                        &session_id,
                        HarnessEvent::ActionExecuted {
                            step,
                            action: action.clone(),
                            ok,
                            output: out.clone(),
                            duration_ms: 0,
                        },
                    )
                    .await;
                    push_tool_result(ctx.messages, &mut responded_tool_ids, &tc.id, out);
                    continue;
                }
                GuiAction::MemorySave {
                    category,
                    key,
                    content,
                    tags,
                } => {
                    let (ok, out) = if let Some(ref mem_store) =
                        self.memory.as_ref().filter(|_| ctx.memory_active)
                    {
                        let cat = MemoryCategory::parse(category);
                        match mem_store
                            .upsert(SaveMemoryInput {
                                category: cat,
                                key: key.clone(),
                                content: content.clone(),
                                tags: tags.clone(),
                                source_session_id: Some(session_id.clone()),
                                ..Default::default()
                            })
                            .await
                        {
                            Ok(saved) => {
                                self.emit(
                                    &session_id,
                                    HarnessEvent::MemoryUpdated {
                                        action: "saved".to_string(),
                                        memory_id: saved.id.clone(),
                                        category: saved.category.as_str().to_string(),
                                        key: saved.key.clone(),
                                    },
                                )
                                .await;
                                (
                                    true,
                                    format!(
                                        "Saved memory [{}] '{}' (id={}).",
                                        saved.category.as_str(),
                                        saved.key,
                                        saved.id
                                    ),
                                )
                            }
                            Err(err) => (false, format!("Failed to save memory: {}", err)),
                        }
                    } else {
                        (false, "Memory subsystem is not enabled.".to_string())
                    };
                    self.emit(
                        &session_id,
                        HarnessEvent::ActionExecuted {
                            step,
                            action: action.clone(),
                            ok,
                            output: out.clone(),
                            duration_ms: 0,
                        },
                    )
                    .await;
                    push_tool_result(ctx.messages, &mut responded_tool_ids, &tc.id, out);
                    continue;
                }
                GuiAction::MemorySearch {
                    query,
                    category,
                    limit,
                } => {
                    let (ok, out) = if let Some(ref mem_store) =
                        self.memory.as_ref().filter(|_| ctx.memory_active)
                    {
                        let cat = category.as_deref().map(MemoryCategory::parse);
                        match mem_store.list(cat, query.as_deref()).await {
                            Ok(entries) => {
                                let cap = limit.unwrap_or(15).clamp(1, 50);
                                let sliced: Vec<_> = entries.into_iter().take(cap).collect();
                                if sliced.is_empty() {
                                    (true, "No matching memories found.".to_string())
                                } else {
                                    let formatted = sliced
                                        .iter()
                                        .map(|e| {
                                            format!(
                                                "- [{} | {}] {} (id={}, tags=[{}])",
                                                e.category.as_str(),
                                                e.key,
                                                e.content,
                                                e.id,
                                                e.tags.join(", ")
                                            )
                                        })
                                        .collect::<Vec<_>>()
                                        .join("\n");
                                    (true, formatted)
                                }
                            }
                            Err(err) => (false, format!("Failed to search memories: {}", err)),
                        }
                    } else {
                        (false, "Memory subsystem is not enabled.".to_string())
                    };
                    self.emit(
                        &session_id,
                        HarnessEvent::ActionExecuted {
                            step,
                            action: action.clone(),
                            ok,
                            output: out.clone(),
                            duration_ms: 0,
                        },
                    )
                    .await;
                    push_tool_result(ctx.messages, &mut responded_tool_ids, &tc.id, out);
                    continue;
                }
                GuiAction::MemoryDelete { id } => {
                    let (ok, out) = if let Some(ref mem_store) =
                        self.memory.as_ref().filter(|_| ctx.memory_active)
                    {
                        let existing_meta = mem_store.list(None, None).await.ok().and_then(|v| {
                            let lower = id.trim().to_lowercase();
                            v.into_iter()
                                .find(|e| e.id == id.trim() || e.key.to_lowercase() == lower)
                        });
                        match mem_store.delete(id).await {
                            Ok(true) => {
                                let (cat_str, key_str, mem_id) = match existing_meta {
                                    Some(e) => (e.category.as_str().to_string(), e.key, e.id),
                                    None => ("note".to_string(), id.clone(), id.clone()),
                                };
                                self.emit(
                                    &session_id,
                                    HarnessEvent::MemoryUpdated {
                                        action: "deleted".to_string(),
                                        memory_id: mem_id.clone(),
                                        category: cat_str,
                                        key: key_str,
                                    },
                                )
                                .await;
                                (true, format!("Deleted memory '{}'.", mem_id))
                            }
                            Ok(false) => (false, format!("Memory '{}' not found.", id)),
                            Err(err) => (false, format!("Failed to delete memory: {}", err)),
                        }
                    } else {
                        (false, "Memory subsystem is not enabled.".to_string())
                    };
                    self.emit(
                        &session_id,
                        HarnessEvent::ActionExecuted {
                            step,
                            action: action.clone(),
                            ok,
                            output: out.clone(),
                            duration_ms: 0,
                        },
                    )
                    .await;
                    push_tool_result(ctx.messages, &mut responded_tool_ids, &tc.id, out);
                    continue;
                }
                GuiAction::MemoryConsolidate { mode, dry_run } => {
                    let t_cons = Instant::now();
                    let mode_norm = mode
                        .as_deref()
                        .unwrap_or("local")
                        .trim()
                        .to_ascii_lowercase();
                    let (ok, out) = if let Some(ref mem_store) =
                        self.memory.as_ref().filter(|_| ctx.memory_active)
                    {
                        match mem_store.maintain(None, *dry_run).await {
                            Ok(maint) => {
                                if mode_norm == "llm" {
                                    let candidates = mem_store
                                        .list_for_consolidation(40)
                                        .await
                                        .unwrap_or_default();
                                    if candidates.len() < 2 {
                                        (
                                            true,
                                            serde_json::to_string_pretty(&serde_json::json!({
                                                "mode": "llm",
                                                "dry_run": dry_run,
                                                "maintenance": maint,
                                                "consolidation": { "saved_count": 0, "archived_count": 0, "rejected": [] },
                                                "note": "fewer than 2 active non-Device memories to consolidate"
                                            }))
                                            .unwrap_or_default(),
                                        )
                                    } else {
                                        match run_llm_memory_consolidation(
                                            self.model.as_ref(),
                                            mem_store,
                                            &candidates,
                                            &session_id,
                                            *dry_run,
                                        )
                                        .await
                                        {
                                            Ok(cons) => (
                                                true,
                                                serde_json::to_string_pretty(&serde_json::json!({
                                                    "mode": "llm",
                                                    "dry_run": dry_run,
                                                    "maintenance": maint,
                                                    "consolidation": cons
                                                }))
                                                .unwrap_or_default(),
                                            ),
                                            Err(err) => (
                                                false,
                                                format!(
                                                    "Local maintenance ok ({}), but LLM consolidation failed: {}",
                                                    serde_json::to_string(&maint).unwrap_or_default(),
                                                    err
                                                ),
                                            ),
                                        }
                                    }
                                } else {
                                    (
                                        true,
                                        serde_json::to_string_pretty(&serde_json::json!({
                                            "mode": "local",
                                            "dry_run": dry_run,
                                            "maintenance": maint
                                        }))
                                        .unwrap_or_default(),
                                    )
                                }
                            }
                            Err(err) => (false, format!("Failed memory maintenance: {}", err)),
                        }
                    } else {
                        (false, "Memory subsystem is not enabled.".to_string())
                    };
                    self.emit(
                        &session_id,
                        HarnessEvent::ActionExecuted {
                            step,
                            action: action.clone(),
                            ok,
                            output: out.clone(),
                            duration_ms: t_cons.elapsed().as_millis() as u64,
                        },
                    )
                    .await;
                    push_tool_result(ctx.messages, &mut responded_tool_ids, &tc.id, out);
                    continue;
                }
                GuiAction::UpdateTodo { items } => {
                    let total = items.len();
                    let completed = items
                        .iter()
                        .filter(|i| i.status == "done" || i.status == "skipped")
                        .count();
                    let active_title = items
                        .iter()
                        .find(|i| i.status == "in_progress")
                        .map(|i| i.title.clone());
                    self.emit(
                        &session_id,
                        HarnessEvent::TodoUpdated {
                            step,
                            items: items.clone(),
                            completed,
                            total,
                            active_title: active_title.clone(),
                        },
                    )
                    .await;
                    let out = format!(
                        "Updated todo checklist ({}/{} done{}).",
                        completed,
                        total,
                        active_title
                            .as_deref()
                            .map(|t| format!(", current: {}", t))
                            .unwrap_or_default()
                    );
                    self.emit(
                        &session_id,
                        HarnessEvent::ActionExecuted {
                            step,
                            action: action.clone(),
                            ok: true,
                            output: out.clone(),
                            duration_ms: 0,
                        },
                    )
                    .await;
                    push_tool_result(ctx.messages, &mut responded_tool_ids, &tc.id, out);
                    continue;
                }
                GuiAction::JobStart { kind, label, .. } => {
                    let job_label = label
                        .as_deref()
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .unwrap_or(kind.as_str())
                        .to_string();
                    let (ok, out) = match action.resolve_job_inner_action() {
                        Ok(inner) => match self
                            .jobs
                            .start_job(
                                kind.clone(),
                                job_label,
                                self.device.clone(),
                                inner,
                                ctx.last_snap.clone(),
                                ctx.cancel,
                                Some((self.events_tx.clone(), session_id.clone())),
                            )
                            .await
                        {
                            Ok(j) => (
                                true,
                                format!(
                                    "Started background job {} (kind={}, label='{}', status={}). Use `job_status(job_id=\"{}\", wait_secs=10)` when ready.",
                                    j.job_id,
                                    j.kind,
                                    j.label,
                                    j.status.as_str(),
                                    j.job_id
                                ),
                            ),
                            Err(err) => (false, format!("Failed to start job: {}", err)),
                        },
                        Err(err) => (false, err),
                    };
                    self.emit(
                        &session_id,
                        HarnessEvent::ActionExecuted {
                            step,
                            action: action.clone(),
                            ok,
                            output: out.clone(),
                            duration_ms: 0,
                        },
                    )
                    .await;
                    push_tool_result(ctx.messages, &mut responded_tool_ids, &tc.id, out);
                    continue;
                }
                GuiAction::JobStatus { job_id, wait_secs } => {
                    let (ok, raw_out) = match self
                        .jobs
                        .status(job_id.as_deref(), *wait_secs, ctx.cancel)
                        .await
                    {
                        Ok(list) => {
                            if list.is_empty() {
                                (true, "No background jobs recorded.".to_string())
                            } else {
                                let formatted = list
                                    .iter()
                                    .map(|j| {
                                        if j.output.is_empty() {
                                            format!(
                                                "- {} [{}] '{}' status={}",
                                                j.job_id,
                                                j.kind,
                                                j.label,
                                                j.status.as_str()
                                            )
                                        } else {
                                            format!(
                                                "- {} [{}] '{}' status={}:\n{}",
                                                j.job_id,
                                                j.kind,
                                                j.label,
                                                j.status.as_str(),
                                                j.output
                                            )
                                        }
                                    })
                                    .collect::<Vec<_>>()
                                    .join("\n\n");
                                (true, formatted)
                            }
                        }
                        Err(err) => (false, format!("Failed to query job status: {}", err)),
                    };
                    self.emit(
                        &session_id,
                        HarnessEvent::ActionExecuted {
                            step,
                            action: action.clone(),
                            ok,
                            output: raw_out.clone(),
                            duration_ms: 0,
                        },
                    )
                    .await;
                    let final_out = self
                        .maybe_spill_or_inline(
                            ctx.spill_store,
                            &session_id,
                            step,
                            &mut spill_seq,
                            &tc.function.name,
                            raw_out,
                            ok,
                        )
                        .await;
                    push_tool_result(ctx.messages, &mut responded_tool_ids, &tc.id, final_out);
                    continue;
                }
                GuiAction::JobCancel { job_id } => {
                    let (ok, out) = match self.jobs.cancel(job_id).await {
                        Ok(true) => (true, format!("Cancelled background job '{}'.", job_id)),
                        Ok(false) => (
                            false,
                            format!("Job '{}' was not running or not found.", job_id),
                        ),
                        Err(err) => (false, format!("Failed to cancel job: {}", err)),
                    };
                    self.emit(
                        &session_id,
                        HarnessEvent::ActionExecuted {
                            step,
                            action: action.clone(),
                            ok,
                            output: out.clone(),
                            duration_ms: 0,
                        },
                    )
                    .await;
                    push_tool_result(ctx.messages, &mut responded_tool_ids, &tc.id, out);
                    continue;
                }
                GuiAction::DelegateSubagent {
                    goal,
                    profile,
                    model,
                    virtual_display,
                    max_steps,
                } => {
                    let t_sub = Instant::now();
                    let (ok, raw_out) = if self.cfg.subagent_depth >= MAX_SUBAGENT_DEPTH {
                        (
                            false,
                            format!(
                                "Subagent delegation denied: max depth ({}) reached.",
                                MAX_SUBAGENT_DEPTH
                            ),
                        )
                    } else {
                        let child_profile = profile
                            .as_deref()
                            .and_then(HarnessProfile::parse)
                            .unwrap_or(ctx.effective_profile);
                        let child_cfg =
                            build_child_agent_config(&self.cfg, child_profile, *max_steps);
                        let requested_model = model
                            .as_deref()
                            .map(str::trim)
                            .filter(|s| !s.is_empty())
                            .or_else(|| {
                                let sm = self.cfg.subagent_model.trim();
                                if sm.is_empty() {
                                    None
                                } else {
                                    Some(sm)
                                }
                            });
                        let child_model: Arc<dyn ModelProvider> = match requested_model {
                            Some(m_name) if m_name != self.model.model_name() => {
                                if let Some(ref factory) = self.model_factory {
                                    factory(m_name).unwrap_or_else(|_| self.model.clone())
                                } else {
                                    self.model.clone()
                                }
                            }
                            _ => self.model.clone(),
                        };

                        self.emit(
                            &session_id,
                            HarnessEvent::SubagentEvent {
                                step,
                                subagent_session_id: String::new(),
                                status: "running".to_string(),
                                model: child_model.model_name().to_string(),
                                profile: child_profile.as_str().to_string(),
                                virtual_display: *virtual_display,
                                summary: goal.clone(),
                            },
                        )
                        .await;

                        let (child_tx, mut child_rx) =
                            broadcast::channel::<TimestampedEvent>(64);
                        let parent_tx = self.events_tx.clone();
                        let bridge_handle = tokio::spawn(async move {
                            while let Ok(ev) = child_rx.recv().await {
                                if matches!(
                                    ev.event,
                                    HarnessEvent::ApprovalRequested { .. }
                                        | HarnessEvent::ApprovalResolved { .. }
                                ) {
                                    let _ = parent_tx.send(ev);
                                }
                            }
                        });

                        let child_locks = if ctx.holds_virtual_lock && *virtual_display {
                            DeviceResourceLocks {
                                main_display_lock: self.resource_locks.main_display_lock.clone(),
                                virtual_display_lock: Arc::new(Mutex::new(())),
                                clipboard_lock: self.resource_locks.clipboard_lock.clone(),
                                kvm_lock: self.resource_locks.kvm_lock.clone(),
                            }
                        } else {
                            self.resource_locks.clone()
                        };
                        let mut child_runner = AgentRunner::new(
                            child_cfg,
                            self.device.clone(),
                            child_model.clone(),
                            self.policy.clone(),
                            self.store.clone(),
                            self.approvals.clone(),
                            child_tx,
                        )
                        .with_jobs(self.jobs.clone())
                        .with_resource_locks(child_locks);
                        if let Some(ref sk) = self.skills {
                            child_runner = child_runner.with_skills(sk.clone());
                        }
                        if let Some(ref mem) = self.memory {
                            child_runner = child_runner.with_memory(mem.clone());
                        }
                        if let Some(ref mcps) = self.mcp_clients {
                            child_runner = child_runner.with_mcp_clients(mcps.clone());
                        }

                        let child_res = Box::pin(child_runner.run_with_options(
                            goal,
                            RunOptions {
                                virtual_display: *virtual_display,
                                profile: Some(child_profile),
                                ..Default::default()
                            },
                            ctx.cancel.child_token(),
                        ))
                        .await;
                        bridge_handle.abort();

                        match child_res {
                            Ok(res) => {
                                let succeeded = res.status == SessionStatus::Completed;
                                self.emit(
                                    &session_id,
                                    HarnessEvent::SubagentEvent {
                                        step,
                                        subagent_session_id: res.session_id.clone(),
                                        status: if succeeded {
                                            "completed".to_string()
                                        } else {
                                            format!("{:?}", res.status).to_lowercase()
                                        },
                                        model: child_model.model_name().to_string(),
                                        profile: child_profile.as_str().to_string(),
                                        virtual_display: *virtual_display,
                                        summary: res.summary.clone(),
                                    },
                                )
                                .await;
                                (
                                    succeeded,
                                    format!(
                                        "[Subagent session={} status={:?} steps={} model={} profile={}]\n{}",
                                        res.session_id,
                                        res.status,
                                        res.total_steps,
                                        child_model.model_name(),
                                        child_profile.as_str(),
                                        res.summary
                                    ),
                                )
                            }
                            Err(err) => {
                                self.emit(
                                    &session_id,
                                    HarnessEvent::SubagentEvent {
                                        step,
                                        subagent_session_id: String::new(),
                                        status: "failed".to_string(),
                                        model: child_model.model_name().to_string(),
                                        profile: child_profile.as_str().to_string(),
                                        virtual_display: *virtual_display,
                                        summary: err.to_string(),
                                    },
                                )
                                .await;
                                (false, format!("Subagent error: {}", err))
                            }
                        }
                    };
                    let sub_ms = t_sub.elapsed().as_millis() as u64;
                    self.emit(
                        &session_id,
                        HarnessEvent::ActionExecuted {
                            step,
                            action: action.clone(),
                            ok,
                            output: raw_out.clone(),
                            duration_ms: sub_ms,
                        },
                    )
                    .await;
                    let final_out = self
                        .maybe_spill_or_inline(
                            ctx.spill_store,
                            &session_id,
                            step,
                            &mut spill_seq,
                            &tc.function.name,
                            raw_out,
                            ok,
                        )
                        .await;
                    push_tool_result(ctx.messages, &mut responded_tool_ids, &tc.id, final_out);
                    continue;
                }
                GuiAction::McpListTools { server_id } => {
                    let (ok, out) = if let Some(ref mcps) = self.mcp_clients {
                        match mcps.list_tools(server_id.as_deref()).await {
                            Ok((list, errs)) => {
                                let mut lines = Vec::new();
                                for t in &list {
                                    lines.push(format!(
                                        "- {}/{} : {} | schema={}",
                                        t.server_id, t.name, t.description, t.input_schema
                                    ));
                                }
                                for e in &errs {
                                    lines.push(format!("[Probe error] {}", e));
                                }
                                if lines.is_empty() {
                                    (true, "No external MCP servers or tools configured.".to_string())
                                } else {
                                    (true, lines.join("\n"))
                                }
                            }
                            Err(err) => (false, format!("MCP discovery error: {}", err)),
                        }
                    } else {
                        (false, "External MCP client subsystem is not enabled.".to_string())
                    };
                    self.emit(
                        &session_id,
                        HarnessEvent::ActionExecuted {
                            step,
                            action: action.clone(),
                            ok,
                            output: out.clone(),
                            duration_ms: 0,
                        },
                    )
                    .await;
                    push_tool_result(ctx.messages, &mut responded_tool_ids, &tc.id, out);
                    continue;
                }
                GuiAction::McpCallTool {
                    server_id,
                    tool_name,
                    arguments_json,
                } => {
                    let t_mcp = Instant::now();
                    let (ok, raw_out) = if let Some(ref mcps) = self.mcp_clients {
                        let args_val: serde_json::Value = if arguments_json.trim().is_empty() {
                            serde_json::json!({})
                        } else {
                            match serde_json::from_str(arguments_json) {
                                Ok(v) => v,
                                Err(err) => {
                                    let msg = format!(
                                        "Invalid arguments_json for mcp_call_tool: {}",
                                        err
                                    );
                                    push_tool_result(
                                        ctx.messages,
                                        &mut responded_tool_ids,
                                        &tc.id,
                                        msg,
                                    );
                                    continue;
                                }
                            }
                        };
                        match mcps.call_tool(server_id, tool_name, args_val).await {
                            Ok(res) => (true, res),
                            Err(err) => (false, format!("MCP call error: {}", err)),
                        }
                    } else {
                        (false, "External MCP client subsystem is not enabled.".to_string())
                    };
                    let mcp_ms = t_mcp.elapsed().as_millis() as u64;
                    self.emit(
                        &session_id,
                        HarnessEvent::ActionExecuted {
                            step,
                            action: action.clone(),
                            ok,
                            output: raw_out.clone(),
                            duration_ms: mcp_ms,
                        },
                    )
                    .await;
                    let final_out = self
                        .maybe_spill_or_inline(
                            ctx.spill_store,
                            &session_id,
                            step,
                            &mut spill_seq,
                            &tc.function.name,
                            raw_out,
                            ok,
                        )
                        .await;
                    push_tool_result(ctx.messages, &mut responded_tool_ids, &tc.id, final_out);
                    continue;
                }
                GuiAction::CalendarListEvents {
                    start,
                    end,
                    query,
                    limit,
                } => {
                    let t0 = Instant::now();
                    let now_ms = Utc::now().timestamp_millis();
                    let start_ms = start
                        .as_deref()
                        .and_then(|s| parse_iso_or_epoch_ms(s, false))
                        .unwrap_or(now_ms - 86_400_000);
                    let mut end_ms = end
                        .as_deref()
                        .and_then(|s| parse_iso_or_epoch_ms(s, true))
                        .unwrap_or(now_ms + 14 * 86_400_000);
                    if end_ms < start_ms {
                        end_ms = start_ms + 86_400_000;
                    }
                    let (ok, raw_out) = self
                        .format_personal_json_result(
                            "calendar_list_events",
                            self.device
                                .calendar_list_events(
                                    start_ms,
                                    end_ms,
                                    query.as_deref(),
                                    limit.unwrap_or(20).clamp(1, 30),
                                )
                                .await,
                        );
                    self.record_and_spill_tool_result(
                        ctx,
                        &mut responded_tool_ids,
                        &mut spill_seq,
                        tc,
                        &action,
                        ok,
                        raw_out,
                        t0.elapsed().as_millis() as u64,
                    )
                    .await;
                    continue;
                }
                GuiAction::ContactsSearch { query, limit } => {
                    let t0 = Instant::now();
                    let (ok, raw_out) = self.format_personal_json_result(
                        "contacts_search",
                        self.device
                            .contacts_search(query, limit.unwrap_or(5).clamp(1, 10))
                            .await,
                    );
                    self.record_and_spill_tool_result(
                        ctx,
                        &mut responded_tool_ids,
                        &mut spill_seq,
                        tc,
                        &action,
                        ok,
                        raw_out,
                        t0.elapsed().as_millis() as u64,
                    )
                    .await;
                    continue;
                }
                GuiAction::LocalDocsSearch {
                    query,
                    subdir,
                    limit,
                } => {
                    let t0 = Instant::now();
                    let (ok, raw_out) = self.format_personal_json_result(
                        "local_docs_search",
                        self.device
                            .local_docs_search(
                                self.policy.local_docs_allowlist(),
                                query.as_deref(),
                                subdir.as_deref(),
                                limit.unwrap_or(15).clamp(1, 30),
                            )
                            .await,
                    );
                    self.record_and_spill_tool_result(
                        ctx,
                        &mut responded_tool_ids,
                        &mut spill_seq,
                        tc,
                        &action,
                        ok,
                        raw_out,
                        t0.elapsed().as_millis() as u64,
                    )
                    .await;
                    continue;
                }
                GuiAction::LocalDocsRead {
                    path,
                    page,
                    max_chars,
                } => {
                    let t0 = Instant::now();
                    let trimmed = path.trim();
                    if let Some(page_idx) =
                        page.filter(|_| trimmed.to_ascii_lowercase().ends_with(".pdf"))
                    {
                        match self
                            .device
                            .pdf_render_page(
                                self.policy.local_docs_allowlist(),
                                trimmed,
                                page_idx,
                            )
                            .await
                        {
                            Ok((bytes, mime, w, h)) => {
                                let out_msg = format!(
                                    "Rendered PDF page {} (0-based) of '{}' ({}x{}, {} bytes). Inspect the attached page image.",
                                    page_idx,
                                    trimmed,
                                    w,
                                    h,
                                    bytes.len()
                                );
                                self.emit(
                                    &session_id,
                                    HarnessEvent::ActionExecuted {
                                        step,
                                        action: action.clone(),
                                        ok: true,
                                        output: out_msg.clone(),
                                        duration_ms: t0.elapsed().as_millis() as u64,
                                    },
                                )
                                .await;
                                push_tool_result(
                                    ctx.messages,
                                    &mut responded_tool_ids,
                                    &tc.id,
                                    out_msg,
                                );
                                let b64 =
                                    base64::engine::general_purpose::STANDARD.encode(&bytes);
                                pending_user_messages.push(ChatMessage::user_with_image(
                                    format!(
                                        "[PDF Page Render · '{}' · page {} · {}x{}]",
                                        trimmed, page_idx, w, h
                                    ),
                                    &mime,
                                    &b64,
                                ));
                            }
                            Err(err) => {
                                let err_msg = format!(
                                    "pdf_render_page failed for '{}' page {}: {} (you can retry local_docs_read without `page` for basic text extraction)",
                                    trimmed, page_idx, err
                                );
                                self.emit(
                                    &session_id,
                                    HarnessEvent::ActionExecuted {
                                        step,
                                        action: action.clone(),
                                        ok: false,
                                        output: err_msg.clone(),
                                        duration_ms: t0.elapsed().as_millis() as u64,
                                    },
                                )
                                .await;
                                push_tool_result(
                                    ctx.messages,
                                    &mut responded_tool_ids,
                                    &tc.id,
                                    err_msg,
                                );
                            }
                        }
                        continue;
                    }

                    let (ok, raw_out) = self.format_personal_json_result(
                        "local_docs_read",
                        self.device
                            .local_docs_read(
                                self.policy.local_docs_allowlist(),
                                trimmed,
                                max_chars.unwrap_or(24_000).clamp(500, 100_000),
                            )
                            .await,
                    );
                    self.record_and_spill_tool_result(
                        ctx,
                        &mut responded_tool_ids,
                        &mut spill_seq,
                        tc,
                        &action,
                        ok,
                        raw_out,
                        t0.elapsed().as_millis() as u64,
                    )
                    .await;
                    continue;
                }
                GuiAction::SchedulerList => {
                    let t0 = Instant::now();
                    let (ok, raw_out) = if let Some(ref sched) = self.scheduler {
                        match sched.list_jobs().await {
                            Ok(jobs) => (
                                true,
                                serde_json::to_string_pretty(&jobs)
                                    .unwrap_or_else(|_| "[]".to_string()),
                            ),
                            Err(err) => (false, format!("scheduler_list failed: {}", err)),
                        }
                    } else {
                        (false, "Scheduler subsystem is not enabled.".to_string())
                    };
                    self.record_and_spill_tool_result(
                        ctx,
                        &mut responded_tool_ids,
                        &mut spill_seq,
                        tc,
                        &action,
                        ok,
                        raw_out,
                        t0.elapsed().as_millis() as u64,
                    )
                    .await;
                    continue;
                }
                GuiAction::SchedulerUpsert {
                    id,
                    name,
                    trigger_type,
                    cron_expr,
                    missed_policy,
                    event_rule_json,
                    prompt,
                    profile,
                    display_target,
                    policy_mode,
                    cooldown_secs,
                    quiet_hours,
                    max_runs_per_day,
                    max_prompt_tokens,
                    approval_timeout_secs,
                    enabled,
                } => {
                    let t0 = Instant::now();
                    let (ok, raw_out) = if let Some(ref sched) = self.scheduler {
                        match sched
                            .upsert_job(mh_scheduler::UpsertJobInput {
                                id: id.clone(),
                                name: name.clone(),
                                enabled: *enabled,
                                trigger_type: trigger_type.clone(),
                                cron_expr: cron_expr.clone(),
                                timezone: None,
                                missed_policy: missed_policy.clone(),
                                event_rule_json: event_rule_json.clone(),
                                prompt: prompt.clone(),
                                profile: profile.clone(),
                                display_target: display_target.clone(),
                                policy_mode: policy_mode.clone(),
                                cooldown_secs: *cooldown_secs,
                                quiet_hours: quiet_hours.clone(),
                                max_runs_per_day: *max_runs_per_day,
                                max_prompt_tokens: *max_prompt_tokens,
                                approval_timeout_secs: *approval_timeout_secs,
                            })
                            .await
                        {
                            Ok(job) => {
                                if let Some(ref notify) = self.scheduler_notify {
                                    notify.notify_one();
                                }
                                (
                                    true,
                                    serde_json::to_string_pretty(&job)
                                        .unwrap_or_else(|_| format!("saved job {}", job.id)),
                                )
                            }
                            Err(err) => (false, format!("scheduler_upsert failed: {}", err)),
                        }
                    } else {
                        (false, "Scheduler subsystem is not enabled.".to_string())
                    };
                    self.record_and_spill_tool_result(
                        ctx,
                        &mut responded_tool_ids,
                        &mut spill_seq,
                        tc,
                        &action,
                        ok,
                        raw_out,
                        t0.elapsed().as_millis() as u64,
                    )
                    .await;
                    continue;
                }
                GuiAction::SchedulerDelete { id } => {
                    let t0 = Instant::now();
                    let (ok, out) = if let Some(ref sched) = self.scheduler {
                        match sched.delete_job(id).await {
                            Ok(true) => {
                                if let Some(ref notify) = self.scheduler_notify {
                                    notify.notify_one();
                                }
                                (true, format!("Deleted scheduled job '{}'.", id))
                            }
                            Ok(false) => (false, format!("Scheduled job '{}' not found.", id)),
                            Err(err) => (false, format!("scheduler_delete failed: {}", err)),
                        }
                    } else {
                        (false, "Scheduler subsystem is not enabled.".to_string())
                    };
                    self.record_and_spill_tool_result(
                        ctx,
                        &mut responded_tool_ids,
                        &mut spill_seq,
                        tc,
                        &action,
                        ok,
                        out,
                        t0.elapsed().as_millis() as u64,
                    )
                    .await;
                    continue;
                }
                GuiAction::SchedulerToggle { id, enabled } => {
                    let t0 = Instant::now();
                    let (ok, raw_out) = if let Some(ref sched) = self.scheduler {
                        match sched.toggle_job(id, *enabled).await {
                            Ok(job) => {
                                if let Some(ref notify) = self.scheduler_notify {
                                    notify.notify_one();
                                }
                                (
                                    true,
                                    serde_json::to_string_pretty(&job)
                                        .unwrap_or_else(|_| format!("toggled job {}", job.id)),
                                )
                            }
                            Err(err) => (false, format!("scheduler_toggle failed: {}", err)),
                        }
                    } else {
                        (false, "Scheduler subsystem is not enabled.".to_string())
                    };
                    self.record_and_spill_tool_result(
                        ctx,
                        &mut responded_tool_ids,
                        &mut spill_seq,
                        tc,
                        &action,
                        ok,
                        raw_out,
                        t0.elapsed().as_millis() as u64,
                    )
                    .await;
                    continue;
                }
                _ => {}
            }

            // On-demand UI tree screen observation (used in lazy/assistant mode)
            if let GuiAction::ObserveScreen { ref reason } = action {
                let t_obs = Instant::now();
                let obs_snap = match self
                    .observe_and_record(
                        &session_id,
                        step,
                        obs_sub_idx,
                        *ctx.display_target,
                        ctx.display_target.is_virtual() && ctx.holds_virtual_lock,
                        ctx.cancel,
                    )
                    .await
                {
                    Ok(Some(s)) => {
                        obs_sub_idx += 1;
                        s
                    }
                    Ok(None) => {
                        fill_missing_tool_results(
                            ctx.messages,
                            tool_calls,
                            &responded_tool_ids,
                            "Cancelled by user during screen observation.",
                        );
                        return TurnDispatchOutcome::Terminate {
                            status: SessionStatus::Cancelled,
                            summary: "任务已在屏幕观察时取消".to_string(),
                            action_cards: Vec::new(),
                        };
                    }
                    Err(err) => {
                        let msg = format!("Screen observation error: {}", err);
                        self.emit(
                            &session_id,
                            HarnessEvent::ActionExecuted {
                                step,
                                action: action.clone(),
                                ok: false,
                                output: msg.clone(),
                                duration_ms: t_obs.elapsed().as_millis() as u64,
                            },
                        )
                        .await;
                        push_tool_result(ctx.messages, &mut responded_tool_ids, &tc.id, msg);
                        continue;
                    }
                };
                let obs_ms = t_obs.elapsed().as_millis() as u64;
                *ctx.last_snap = obs_snap;
                *ctx.prev_hash = ctx.last_snap.state_hash.clone();
                *ctx.identical_count = 0;
                let why = reason.as_deref().unwrap_or("on-demand screen inspect");
                self.emit(
                    &session_id,
                    HarnessEvent::ActionExecuted {
                        step,
                        action: action.clone(),
                        ok: true,
                        output: format!("observed screen ({})", why),
                        duration_ms: obs_ms,
                    },
                )
                .await;
                push_tool_result(
                    ctx.messages,
                    &mut responded_tool_ids,
                    &tc.id,
                    format!(
                        "Observed screen ({}):\n{}",
                        why,
                        wrap_screen_observation(&self.sanitize_text_for_llm(ctx.last_snap.to_llm_text()))
                    ),
                );
                continue;
            }

            // On-demand visual screenshot inspection
            if let GuiAction::InspectVisual { ref reason } = action {
                let t_vis = Instant::now();
                let vis_snap = match self
                    .observe_and_record(
                        &session_id,
                        step,
                        obs_sub_idx,
                        *ctx.display_target,
                        ctx.display_target.is_virtual() && ctx.holds_virtual_lock,
                        ctx.cancel,
                    )
                    .await
                {
                    Ok(Some(s)) => {
                        obs_sub_idx += 1;
                        s
                    }
                    Ok(None) => {
                        fill_missing_tool_results(
                            ctx.messages,
                            tool_calls,
                            &responded_tool_ids,
                            "Cancelled by user during visual screen capture.",
                        );
                        return TurnDispatchOutcome::Terminate {
                            status: SessionStatus::Cancelled,
                            summary: "任务已在视觉截屏分析时取消".to_string(),
                            action_cards: Vec::new(),
                        };
                    }
                    Err(err) => {
                        push_tool_result(
                            ctx.messages,
                            &mut responded_tool_ids,
                            &tc.id,
                            format!("Visual capture error: {}", err),
                        );
                        continue;
                    }
                };
                let vis_ms = t_vis.elapsed().as_millis() as u64;
                *ctx.last_snap = vis_snap;
                self.emit(
                    &session_id,
                    HarnessEvent::ActionExecuted {
                        step,
                        action: action.clone(),
                        ok: ctx.last_snap.screenshot_png.is_some(),
                        output: format!("captured visual screenshot ({})", reason),
                        duration_ms: vis_ms,
                    },
                )
                .await;
                push_tool_result(
                    ctx.messages,
                    &mut responded_tool_ids,
                    &tc.id,
                    format!(
                        "Visual screenshot captured ({}). See the attached image in the next user message.\n\nUpdated Screen State:\n{}",
                        reason,
                        wrap_screen_observation(&self.sanitize_text_for_llm(ctx.last_snap.to_llm_text()))
                    ),
                );
                if let Some(ref bytes) = ctx.last_snap.screenshot_png {
                    let b64 = base64::engine::general_purpose::STANDARD.encode(bytes);
                    pending_user_messages.push(ChatMessage::user_with_image(
                        format!(
                            "[Visual Screenshot for Step {}] Screen {}x{} — use normalized 0..1000 coords if tapping elements missing from the text tree.",
                            step, ctx.last_snap.screen.width, ctx.last_snap.screen.height
                        ),
                        ctx.last_snap.screenshot_mime_type(),
                        &b64,
                    ));
                }
                continue;
            }

            // L3 Physical AI KVM live camera observation of external target monitor/screen
            if let GuiAction::KvmCaptureCamera {
                ref lens,
                ref reason,
                quality,
            } = action
            {
                let t_cam = Instant::now();
                let _kvm_guard = tokio::select! {
                    _ = ctx.cancel.cancelled() => {
                        fill_missing_tool_results(
                            ctx.messages,
                            tool_calls,
                            &responded_tool_ids,
                            "Cancelled by user during KVM camera capture.",
                        );
                        return TurnDispatchOutcome::Terminate {
                            status: SessionStatus::Cancelled,
                            summary: "任务已在物理 KVM 摄像头抓帧时取消".to_string(),
                            action_cards: Vec::new(),
                        };
                    }
                    g = self.resource_locks.kvm_lock.lock() => g,
                };
                let cam_res = tokio::select! {
                    _ = ctx.cancel.cancelled() => {
                        fill_missing_tool_results(
                            ctx.messages,
                            tool_calls,
                            &responded_tool_ids,
                            "Cancelled by user during KVM camera capture.",
                        );
                        return TurnDispatchOutcome::Terminate {
                            status: SessionStatus::Cancelled,
                            summary: "任务已在物理 KVM 摄像头抓帧时取消".to_string(),
                            action_cards: Vec::new(),
                        };
                    }
                    r = self.device.capture_camera_frame(lens, quality.unwrap_or(82)) => r,
                };
                drop(_kvm_guard);
                let cam_ms = t_cam.elapsed().as_millis() as u64;
                match cam_res {
                    Ok((bytes, mime, w, h)) => {
                        let saved_frame = self
                            .store
                            .save_screenshot_ext(&session_id, step, obs_sub_idx, &bytes, &mime)
                            .await
                            .ok();
                        obs_sub_idx += 1;
                        let frame_tag = saved_frame
                            .as_deref()
                            .map(|f| format!(" [frame={}]", f))
                            .unwrap_or_default();
                        let out_msg = format!(
                            "Captured {} camera frame ({}x{}, {} bytes) for '{}'. Inspect the attached external-screen image.{}",
                            lens, w, h, bytes.len(), reason, frame_tag
                        );
                        self.emit(
                            &session_id,
                            HarnessEvent::ActionExecuted {
                                step,
                                action: action.clone(),
                                ok: true,
                                output: out_msg.clone(),
                                duration_ms: cam_ms,
                            },
                        )
                        .await;
                        push_tool_result(
                            ctx.messages,
                            &mut responded_tool_ids,
                            &tc.id,
                            out_msg,
                        );
                        let b64 = base64::engine::general_purpose::STANDARD.encode(&bytes);
                        pending_user_messages.push(ChatMessage::user_with_image(
                            format!(
                                "[L3 KVM External Camera Frame · Step {} · {}x{} · lens={}] Reason: {} — use kvm_hid_key / kvm_hid_type / kvm_hid_mouse to drive the external host.",
                                step, w, h, lens, reason
                            ),
                            &mime,
                            &b64,
                        ));
                    }
                    Err(err) => {
                        let err_msg = format!("Camera capture failed: {}", err);
                        self.emit(
                            &session_id,
                            HarnessEvent::ActionExecuted {
                                step,
                                action: action.clone(),
                                ok: false,
                                output: err_msg.clone(),
                                duration_ms: cam_ms,
                            },
                        )
                        .await;
                        push_tool_result(
                            ctx.messages,
                            &mut responded_tool_ids,
                            &tc.id,
                            err_msg,
                        );
                    }
                }
                continue;
            }

            // Acquire exclusive hardware resource lane lock (KVM vs GUI/Display)
            let is_kvm_action = matches!(
                action,
                GuiAction::KvmUsbGadget { .. }
                    | GuiAction::KvmIso { .. }
                    | GuiAction::KvmHidKey { .. }
                    | GuiAction::KvmHidType { .. }
                    | GuiAction::KvmHidMouse { .. }
            );
            let _kvm_guard = if is_kvm_action {
                Some(tokio::select! {
                    _ = ctx.cancel.cancelled() => {
                        fill_missing_tool_results(
                            ctx.messages,
                            tool_calls,
                            &responded_tool_ids,
                            "Cancelled by user while waiting for KVM lock.",
                        );
                        return TurnDispatchOutcome::Terminate {
                            status: SessionStatus::Cancelled,
                            summary: "任务已在等待物理 KVM 锁时取消".to_string(),
                            action_cards: Vec::new(),
                        };
                    }
                    g = self.resource_locks.kvm_lock.lock() => g,
                })
            } else {
                None
            };
            let target_for_action = if matches!(action, GuiAction::VirtualDisplay { .. }) {
                DisplayTarget::Virtual(ctx.display_target.display_id().max(1))
            } else {
                *ctx.display_target
            };
            let holds_target_lock = target_for_action.is_virtual() && ctx.holds_virtual_lock;
            let needs_gui_lock = !holds_target_lock
                && (!action.is_system_tool() || matches!(action, GuiAction::VirtualDisplay { .. }));
            let _gui_guard = if needs_gui_lock {
                Some(tokio::select! {
                    _ = ctx.cancel.cancelled() => {
                        fill_missing_tool_results(
                            ctx.messages,
                            tool_calls,
                            &responded_tool_ids,
                            "Cancelled by user while waiting for GUI display lock.",
                        );
                        return TurnDispatchOutcome::Terminate {
                            status: SessionStatus::Cancelled,
                            summary: "任务已在等待屏幕控制锁时取消".to_string(),
                            action_cards: Vec::new(),
                        };
                    }
                    g = self.resource_locks.display_lock(target_for_action).lock() => g,
                })
            } else {
                None
            };
            let needs_clip_lock = matches!(
                action,
                GuiAction::TypeText { .. } | GuiAction::Clipboard { .. }
            );
            let _clip_guard = if needs_clip_lock {
                Some(tokio::select! {
                    _ = ctx.cancel.cancelled() => {
                        fill_missing_tool_results(
                            ctx.messages,
                            tool_calls,
                            &responded_tool_ids,
                            "Cancelled by user while waiting for clipboard lock.",
                        );
                        return TurnDispatchOutcome::Terminate {
                            status: SessionStatus::Cancelled,
                            summary: "任务已在等待剪贴板锁时取消".to_string(),
                            action_cards: Vec::new(),
                        };
                    }
                    g = self.resource_locks.clipboard_lock.lock() => g,
                })
            } else {
                None
            };

            // Notify floating overlay to dodge/ghost BEFORE physical touch lands (display 0 only)
            if !ctx.display_target.is_virtual() && ctx.last_snap.display_id == 0 {
                if let Some(pt) = action.target_norm_point(ctx.last_snap) {
                    self.emit(
                        &session_id,
                        HarnessEvent::ActionStarting {
                            step,
                            action: action.clone(),
                            norm_point: Some(pt),
                        },
                    )
                    .await;
                    // Brief 25ms yield so local SSE listener can make the overlay non-touchable
                    sleep(Duration::from_millis(25)).await;
                }
            }

            // Execute action with full CancellationToken support
            let t_act = Instant::now();
            let exec_res = tokio::select! {
                _ = ctx.cancel.cancelled() => {
                    fill_missing_tool_results(
                        ctx.messages,
                        tool_calls,
                        &responded_tool_ids,
                        "Cancelled by user while executing action.",
                    );
                    return TurnDispatchOutcome::Terminate {
                        status: SessionStatus::Cancelled,
                        summary: "任务已在执行操作时取消".to_string(),
                        action_cards: Vec::new(),
                    };
                }
                r = self.device.execute_action_on(*ctx.display_target, &action, ctx.last_snap) => r,
            };
            let act_ms = t_act.elapsed().as_millis() as u64;

            let (ok, output) = match exec_res {
                Ok(msg) => (true, msg),
                Err(err) => (false, format!("Action error: {}", err)),
            };

            if ok {
                if let GuiAction::VirtualDisplay { ref operation, .. } = action {
                    let op_low = operation.trim().to_ascii_lowercase();
                    if op_low == "create" || op_low == "use_virtual" {
                        if let Ok(v) = serde_json::from_str::<serde_json::Value>(&output) {
                            let id = v.get("display_id").and_then(|x| x.as_u64()).unwrap_or(0) as u32;
                            if id > 0 {
                                *ctx.display_target = DisplayTarget::Virtual(id);
                            }
                        }
                    } else if op_low == "use_main" || op_low == "destroy" {
                        *ctx.display_target = DisplayTarget::Main;
                    }
                }
            }

            drop(_clip_guard);

            self.emit(
                &session_id,
                HarnessEvent::ActionExecuted {
                    step,
                    action: action.clone(),
                    ok,
                    output: output.clone(),
                    duration_ms: act_ms,
                },
            )
            .await;

            // Non-GUI system tools don't alter UI hierarchy; spill oversized outputs to disk
            if action.is_system_tool() {
                drop(_gui_guard);
                drop(_kvm_guard);
                let final_out = self
                    .maybe_spill_or_inline(
                        ctx.spill_store,
                        &session_id,
                        step,
                        &mut spill_seq,
                        &tc.function.name,
                        output,
                        ok,
                    )
                    .await;
                push_tool_result(
                    ctx.messages,
                    &mut responded_tool_ids,
                    &tc.id,
                    if ok && final_out.starts_with("[Spilled Output:") {
                        final_out
                    } else {
                        format!("Tool Result (ok={}):\n{}", ok, final_out)
                    },
                );
                continue;
            }

            screen_mutated_in_turn = true;

            // Adaptive settle delay based on action type
            let settle_ms = adaptive_settle_delay_ms(&action, self.cfg.settle_delay_ms);
            if ok && settle_ms > 0 {
                tokio::select! {
                    _ = ctx.cancel.cancelled() => {
                        fill_missing_tool_results(
                            ctx.messages,
                            tool_calls,
                            &responded_tool_ids,
                            "Cancelled by user while waiting for UI to settle.",
                        );
                        return TurnDispatchOutcome::Terminate {
                            status: SessionStatus::Cancelled,
                            summary: "任务已在等待界面稳定时取消".to_string(),
                            action_cards: Vec::new(),
                        };
                    }
                    _ = sleep(Duration::from_millis(settle_ms)) => {}
                }
            }

            // Capture updated screen state (keeping display lock only if it guards `*ctx.display_target`)
            let held_lock_matches = (ctx.holds_virtual_lock && ctx.display_target.is_virtual())
                || (_gui_guard.is_some()
                    && target_for_action.is_virtual() == ctx.display_target.is_virtual());
            if !held_lock_matches {
                drop(_gui_guard);
            }
            let mut auto_attach_visual = false;
            let obs_text = match self
                .observe_and_record(
                    &session_id,
                    step,
                    obs_sub_idx,
                    *ctx.display_target,
                    held_lock_matches,
                    ctx.cancel,
                )
                .await
            {
                Ok(Some(fresh)) => {
                    obs_sub_idx += 1;
                    let sig = action.action_signature();
                    if fresh.state_hash == *ctx.prev_hash {
                        *ctx.identical_count += 1;
                    } else {
                        *ctx.identical_count = 0;
                        *ctx.prev_hash = fresh.state_hash.clone();
                    }

                    // Detect A->B->A->B oscillation cycles in recent history window
                    let cycle_hits = ctx
                        .recent_history
                        .iter()
                        .filter(|(h, _)| h == &fresh.state_hash)
                        .count() as u32;
                    if ctx.recent_history.len() >= 10 {
                        ctx.recent_history.pop_front();
                    }
                    ctx.recent_history.push_back((fresh.state_hash.clone(), sig));

                    let effective_stuck = (*ctx.identical_count).max(if cycle_hits >= 2 {
                        cycle_hits
                    } else {
                        0
                    });

                    *ctx.last_snap = fresh;

                    let mut hint = String::new();
                    if effective_stuck >= self.cfg.stuck_threshold {
                        self.emit(
                            &session_id,
                            HarnessEvent::StuckWarning {
                                step,
                                identical_count: effective_stuck,
                            },
                        )
                        .await;
                        if effective_stuck >= self.cfg.stuck_threshold + 3 {
                            hint = format!(
                                "\n[HARNESS ESCALATION] Screen has been stuck or oscillating for {} steps. You MUST either try a completely different approach or call `ask_user` / `fail` instead of repeating.",
                                effective_stuck
                            );
                        } else {
                            hint = format!(
                                "\n[HARNESS WARNING] Screen state did not progress (stuck/loop count={}). Change strategy: try `scroll_element`, `press_key(BACK)`, tapping coordinates directly, or `ask_user`.",
                                effective_stuck
                            );
                        }
                        if self.cfg.enable_vision
                            && effective_stuck >= self.cfg.stuck_threshold + 1
                            && ctx.last_snap.screenshot_png.is_some()
                        {
                            auto_attach_visual = true;
                        }
                    }

                    // Auto-attach vision when foreground screen has suspiciously few text nodes (WebView/Flutter/Game)
                    if self.cfg.enable_vision
                        && ctx.last_snap.nodes.len() <= 3
                        && ctx.last_snap.screenshot_png.is_some()
                        && ctx.last_snap.screen_on
                        && !ctx.last_snap.screen_locked
                    {
                        auto_attach_visual = true;
                    }

                    format!(
                        "{}{}",
                        wrap_screen_observation(&self.sanitize_text_for_llm(ctx.last_snap.to_llm_text())),
                        hint
                    )
                }
                Ok(None) => {
                    fill_missing_tool_results(
                        ctx.messages,
                        tool_calls,
                        &responded_tool_ids,
                        "Cancelled by user during screen observation.",
                    );
                    return TurnDispatchOutcome::Terminate {
                        status: SessionStatus::Cancelled,
                        summary: "任务已在屏幕观察时取消".to_string(),
                        action_cards: Vec::new(),
                    };
                }
                Err(err) => format!("[Observation warning: {}]", err),
            };

            push_tool_result(
                ctx.messages,
                &mut responded_tool_ids,
                &tc.id,
                format!(
                    "Result: {}\n\nUpdated Screen State:\n{}",
                    self.sanitize_text_for_llm(output),
                    obs_text
                ),
            );

            if auto_attach_visual {
                if let Some(ref bytes) = ctx.last_snap.screenshot_png {
                    let b64 = base64::engine::general_purpose::STANDARD.encode(bytes);
                    pending_user_messages.push(ChatMessage::user_with_image(
                        format!(
                            "[Auto Visual Fallback · Step {}] Text UI tree was sparse or stuck; inspect this screenshot ({}x{}).",
                            step, ctx.last_snap.screen.width, ctx.last_snap.screen.height
                        ),
                        ctx.last_snap.screenshot_mime_type(),
                        &b64,
                    ));
                }
            }
        }

        // Guarantee all tool_calls have responses before appending any deferred visual user messages.
        fill_missing_tool_results(
            ctx.messages,
            tool_calls,
            &responded_tool_ids,
            "Skipped: tool call did not produce a result.",
        );
        ctx.messages.extend(pending_user_messages);

        TurnDispatchOutcome::Continue
    }

    async fn maybe_spill_or_inline(
        &self,
        spill_store: &SpillStore,
        session_id: &str,
        step: u32,
        spill_seq: &mut u32,
        tool_name: &str,
        raw_output: String,
        ok: bool,
    ) -> String {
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

    fn format_personal_json_result(
        &self,
        label: &str,
        res: anyhow::Result<serde_json::Value>,
    ) -> (bool, String) {
        match res {
            Ok(val) => {
                let pretty = serde_json::to_string_pretty(&val).unwrap_or_else(|_| val.to_string());
                (true, self.sanitize_text_for_llm(pretty))
            }
            Err(err) => (false, format!("{} failed: {}", label, err)),
        }
    }

    #[allow(clippy::too_many_arguments)]
    async fn record_and_spill_tool_result(
        &self,
        ctx: &mut TurnDispatchCtx<'_>,
        responded_tool_ids: &mut HashSet<String>,
        spill_seq: &mut u32,
        tc: &ToolCall,
        action: &GuiAction,
        ok: bool,
        raw_out: String,
        duration_ms: u64,
    ) {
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
                spill_seq,
                &tc.function.name,
                raw_out,
                ok,
            )
            .await;
        push_tool_result(ctx.messages, responded_tool_ids, &tc.id, final_out);
    }
}

fn push_tool_result(
    messages: &mut Vec<ChatMessage>,
    responded: &mut HashSet<String>,
    tool_call_id: &str,
    content: impl Into<String>,
) {
    responded.insert(tool_call_id.to_string());
    messages.push(ChatMessage::tool_result(tool_call_id, content));
}

fn fill_missing_tool_results(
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

fn compute_approval_scope_key(action: &GuiAction, risk: RiskLevel) -> Option<String> {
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
        _ => None,
    }
}

fn parse_iso_or_epoch_ms(raw: &str, is_end: bool) -> Option<i64> {
    let t = raw.trim();
    if t.is_empty() {
        return None;
    }
    if let Ok(num) = t.parse::<i64>() {
        // Heuristic: < 10_000_000_000 is likely epoch seconds
        return Some(if num.abs() < 10_000_000_000 {
            num * 1000
        } else {
            num
        });
    }
    if let Ok(dt) = DateTime::parse_from_rfc3339(t) {
        return Some(dt.timestamp_millis());
    }
    for fmt in [
        "%Y-%m-%dT%H:%M:%S",
        "%Y-%m-%d %H:%M:%S",
        "%Y-%m-%dT%H:%M",
        "%Y-%m-%d %H:%M",
    ] {
        if let Ok(ndt) = NaiveDateTime::parse_from_str(t, fmt) {
            if let Some(dt) = Local.from_local_datetime(&ndt).earliest() {
                return Some(dt.timestamp_millis());
            }
            return Some(ndt.and_utc().timestamp_millis());
        }
    }
    if let Ok(d) = NaiveDate::parse_from_str(t, "%Y-%m-%d") {
        let ndt = if is_end {
            d.and_hms_opt(23, 59, 59)?
        } else {
            d.and_hms_opt(0, 0, 0)?
        };
        if let Some(dt) = Local.from_local_datetime(&ndt).earliest() {
            return Some(dt.timestamp_millis());
        }
        return Some(ndt.and_utc().timestamp_millis());
    }
    None
}

fn adaptive_settle_delay_ms(action: &GuiAction, base_ms: u64) -> u64 {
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

async fn run_llm_memory_consolidation(
    model: &dyn ModelProvider,
    mem_store: &crate::memory::MemoryStore,
    candidates: &[crate::memory::MemoryEntry],
    session_id: &str,
    dry_run: bool,
) -> anyhow::Result<crate::memory::ConsolidationResult> {
    let mut prompt = String::from(
        "You are a memory consolidation engine. Merge redundant/fragmented notes below into concise factual memories and identify superseded IDs to archive.\n\
         Rules:\n\
         1) NEVER include passwords, API keys, tokens, OTP codes, or destructive shell commands.\n\
         2) Preserve pinned entries (never list pinned IDs in archive_ids).\n\
         3) Return ONLY strict JSON: {\"merges\":[{\"category\":\"app|preference|note\",\"key\":\"...\",\"content\":\"...\",\"tags\":[\"...\"],\"importance\":1.0,\"pinned\":false}],\"archive_ids\":[\"id1\"]}\n\n\
         Active Memories:\n",
    );
    for m in candidates {
        prompt.push_str(&format!(
            "- id={} cat={} pinned={} hits={} key={} | {}\n",
            m.id,
            m.category.as_str(),
            m.pinned,
            m.hit_count,
            m.key,
            m.content.replace('\n', " ")
        ));
    }
    let resp = model
        .chat(
            &[
                ChatMessage::system(
                    "Consolidate factual memories into minimal deduplicated entries. Output valid JSON only.",
                ),
                ChatMessage::user(prompt),
            ],
            &[],
        )
        .await?;
    let raw = resp.content.unwrap_or_default();
    let json_slice = extract_json_object_slice(&raw)
        .ok_or_else(|| anyhow::anyhow!("LLM consolidation did not return JSON"))?;
    let val: serde_json::Value = serde_json::from_str(json_slice)
        .map_err(|e| anyhow::anyhow!("invalid consolidation JSON: {}", e))?;

    let mut merged = Vec::new();
    if let Some(arr) = val.get("merges").and_then(|x| x.as_array()) {
        for item in arr {
            let Some(key) = item.get("key").and_then(|x| x.as_str()) else {
                continue;
            };
            let Some(content) = item.get("content").and_then(|x| x.as_str()) else {
                continue;
            };
            let cat = item
                .get("category")
                .and_then(|x| x.as_str())
                .map(MemoryCategory::parse)
                .unwrap_or(MemoryCategory::Note);
            let tags = item
                .get("tags")
                .and_then(|x| x.as_array())
                .map(|t| {
                    t.iter()
                        .filter_map(|v| v.as_str().map(String::from))
                        .collect()
                })
                .unwrap_or_default();
            let importance = item
                .get("importance")
                .and_then(|x| x.as_f64())
                .map(|f| f as f32);
            let pinned = item.get("pinned").and_then(|x| x.as_bool());
            merged.push(SaveMemoryInput {
                category: cat,
                key: key.to_string(),
                content: content.to_string(),
                tags,
                source_session_id: Some(session_id.to_string()),
                importance,
                pinned,
            });
        }
    }

    let mut archive_ids = Vec::new();
    if let Some(arr) = val.get("archive_ids").and_then(|x| x.as_array()) {
        for id in arr.iter().filter_map(|x| x.as_str()) {
            let trimmed = id.trim();
            if !trimmed.is_empty() {
                archive_ids.push((trimmed.to_string(), None));
            }
        }
    }

    mem_store
        .apply_consolidation(merged, archive_ids, dry_run)
        .await
}

fn extract_json_object_slice(raw: &str) -> Option<&str> {
    let start = raw.find('{')?;
    let end = raw.rfind('}')?;
    if end >= start {
        Some(&raw[start..=end])
    } else {
        None
    }
}
