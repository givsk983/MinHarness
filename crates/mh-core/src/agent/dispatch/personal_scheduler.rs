use super::{push_tool_result, ActionDispatchStep, DispatchScratch, TurnDispatchCtx};
use crate::agent::AgentRunner;
use crate::events::HarnessEvent;
use base64::Engine as _;
use chrono::{DateTime, Local, NaiveDate, NaiveDateTime, TimeZone, Utc};
use mh_android::GuiAction;
use mh_model::{ChatMessage, ToolCall};
use std::time::Instant;

impl AgentRunner {
    pub(super) async fn try_dispatch_personal_or_scheduler_action(
        &self,
        tc: &ToolCall,
        action: &GuiAction,
        ctx: &mut TurnDispatchCtx<'_>,
        scratch: &mut DispatchScratch,
    ) -> ActionDispatchStep {
        let session_id = ctx.session_id;
        let step = ctx.step;

        match action {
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
                let (ok, raw_out) = self.format_personal_json_result(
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
                    scratch,
                    tc,
                    action,
                    ok,
                    raw_out,
                    t0.elapsed().as_millis() as u64,
                )
                .await;
                ActionDispatchStep::Handled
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
                    scratch,
                    tc,
                    action,
                    ok,
                    raw_out,
                    t0.elapsed().as_millis() as u64,
                )
                .await;
                ActionDispatchStep::Handled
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
                    scratch,
                    tc,
                    action,
                    ok,
                    raw_out,
                    t0.elapsed().as_millis() as u64,
                )
                .await;
                ActionDispatchStep::Handled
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
                                session_id,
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
                                &mut scratch.responded_tool_ids,
                                &tc.id,
                                out_msg,
                            );
                            let b64 =
                                base64::engine::general_purpose::STANDARD.encode(&bytes);
                            scratch.pending_user_messages.push(ChatMessage::user_with_image(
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
                                session_id,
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
                                &mut scratch.responded_tool_ids,
                                &tc.id,
                                err_msg,
                            );
                        }
                    }
                    return ActionDispatchStep::Handled;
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
                    scratch,
                    tc,
                    action,
                    ok,
                    raw_out,
                    t0.elapsed().as_millis() as u64,
                )
                .await;
                ActionDispatchStep::Handled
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
                    scratch,
                    tc,
                    action,
                    ok,
                    raw_out,
                    t0.elapsed().as_millis() as u64,
                )
                .await;
                ActionDispatchStep::Handled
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
                    scratch,
                    tc,
                    action,
                    ok,
                    raw_out,
                    t0.elapsed().as_millis() as u64,
                )
                .await;
                ActionDispatchStep::Handled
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
                    scratch,
                    tc,
                    action,
                    ok,
                    out,
                    t0.elapsed().as_millis() as u64,
                )
                .await;
                ActionDispatchStep::Handled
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
                    scratch,
                    tc,
                    action,
                    ok,
                    raw_out,
                    t0.elapsed().as_millis() as u64,
                )
                .await;
                ActionDispatchStep::Handled
            }
            _ => ActionDispatchStep::Unhandled,
        }
    }

    fn format_personal_json_result(
        &self,
        label: &str,
        res: anyhow::Result<serde_json::Value>,
    ) -> (bool, String) {
        match res {
            Ok(val) => {
                let pretty =
                    serde_json::to_string_pretty(&val).unwrap_or_else(|_| val.to_string());
                (true, self.sanitize_text_for_llm(pretty))
            }
            Err(err) => (false, format!("{} failed: {}", label, err)),
        }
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
