use super::{
    fill_missing_tool_results, push_tool_result, ActionDispatchStep, DispatchScratch,
    TurnDispatchCtx,
};
use crate::agent::{AgentRunner, DeviceResourceLocks, RunOptions};
use crate::events::{HarnessEvent, SessionStatus, TimestampedEvent};
use crate::profile::HarnessProfile;
use crate::ssh_hosts::format_ssh_exec_output;
use crate::subagent::{build_child_agent_config, MAX_SUBAGENT_DEPTH};
use mh_android::GuiAction;
use mh_model::{ModelProvider, ToolCall};
use std::sync::Arc;
use std::time::Instant;
use tokio::sync::{broadcast, Mutex};

impl AgentRunner {
    pub(super) async fn try_dispatch_orchestration_action(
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
                            Some((self.events_tx.clone(), session_id.to_string())),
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
                    session_id,
                    HarnessEvent::ActionExecuted {
                        step,
                        action: action.clone(),
                        ok,
                        output: out.clone(),
                        duration_ms: 0,
                    },
                )
                .await;
                push_tool_result(ctx.messages, &mut scratch.responded_tool_ids, &tc.id, out);
                ActionDispatchStep::Handled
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
                    session_id,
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
                    session_id,
                    HarnessEvent::ActionExecuted {
                        step,
                        action: action.clone(),
                        ok,
                        output: out.clone(),
                        duration_ms: 0,
                    },
                )
                .await;
                push_tool_result(ctx.messages, &mut scratch.responded_tool_ids, &tc.id, out);
                ActionDispatchStep::Handled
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
                    let force_local = self.cfg.local_fallback.offline_only
                        || ctx.offline_only
                        || self.cfg.local_fallback.privacy_force_local
                        || ctx.privacy_force_local;
                    let candidate_child_model: Arc<dyn ModelProvider> = match requested_model {
                        Some(m_name) if m_name != self.model.model_name() => {
                            if let Some(ref factory) = self.model_factory {
                                factory(m_name).unwrap_or_else(|_| self.model.clone())
                            } else {
                                self.model.clone()
                            }
                        }
                        _ => self.model.clone(),
                    };
                    let child_model: Arc<dyn ModelProvider> =
                        if force_local && !candidate_child_model.is_local_endpoint() {
                            match self.resolve_verified_local_fallback(false).await {
                                Ok((lp, _)) => lp,
                                Err(err) => {
                                    let msg = format!(
                                        "Subagent delegation blocked by offline_only / privacy_force_local: {}",
                                        err
                                    );
                                    self.emit(
                                        session_id,
                                        HarnessEvent::ActionExecuted {
                                            step,
                                            action: action.clone(),
                                            ok: false,
                                            output: msg.clone(),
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
                            }
                        } else {
                            candidate_child_model
                        };

                    self.emit(
                        session_id,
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
                    .with_local_health_cache(self.local_health.clone())
                    .with_cloud_health_tracker(self.cloud_health.clone())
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
                    if let Some(ref sshs) = self.ssh_hosts {
                        child_runner = child_runner.with_ssh_hosts(sshs.clone());
                    }

                    let child_res = Box::pin(child_runner.run_with_options(
                        goal,
                        RunOptions {
                            virtual_display: *virtual_display,
                            profile: Some(child_profile),
                            offline_only: ctx.offline_only || self.cfg.local_fallback.offline_only,
                            privacy_force_local: ctx.privacy_force_local
                                || self.cfg.local_fallback.privacy_force_local,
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
                                session_id,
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
                                session_id,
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
                    session_id,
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
            GuiAction::McpListTools {
                server_id,
                group,
                tag,
                refresh,
            } => {
                let (ok, out) = if let Some(ref mcps) = self.mcp_clients {
                    match mcps
                        .list_tools_filtered(
                            server_id.as_deref(),
                            group.as_deref(),
                            tag.as_deref(),
                            *refresh,
                        )
                        .await
                    {
                        Ok((list, errs)) => {
                            let mut lines = Vec::new();
                            for t in &list {
                                let grp = if t.server_group.is_empty() {
                                    "server"
                                } else {
                                    t.server_group.as_str()
                                };
                                lines.push(format!(
                                    "- [{}] {}/{} : {} | schema={}",
                                    grp, t.server_id, t.name, t.description, t.input_schema
                                ));
                            }
                            for e in &errs {
                                lines.push(format!("[Probe error] {}", e));
                            }
                            if lines.is_empty() {
                                (true, "No matching external MCP servers or tools configured.".to_string())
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
                    session_id,
                    HarnessEvent::ActionExecuted {
                        step,
                        action: action.clone(),
                        ok,
                        output: out.clone(),
                        duration_ms: 0,
                    },
                )
                .await;
                push_tool_result(ctx.messages, &mut scratch.responded_tool_ids, &tc.id, out);
                ActionDispatchStep::Handled
            }
            GuiAction::SshListHosts { group, tag } => {
                let (ok, out) = if let Some(ref sshs) = self.ssh_hosts {
                    match sshs
                        .list_hosts_filtered(group.as_deref(), tag.as_deref())
                        .await
                    {
                        Ok(hosts) => {
                            if hosts.is_empty() {
                                (true, "No matching SSH hosts registered.".to_string())
                            } else {
                                let lines: Vec<String> = hosts
                                    .iter()
                                    .map(|h| {
                                        let tags_str = if h.tags.is_empty() {
                                            String::new()
                                        } else {
                                            format!(" tags=[{}]", h.tags.join(","))
                                        };
                                        let desc = if h.description.is_empty() {
                                            String::new()
                                        } else {
                                            format!(" — {}", h.description)
                                        };
                                        format!(
                                            "- [{}] {} ({}) {}@{}:{} enabled={} verify_host_key={} timeout={}s{}{}",
                                            h.group,
                                            h.id,
                                            h.name,
                                            h.user,
                                            h.host,
                                            h.port,
                                            h.enabled,
                                            h.verify_host_key,
                                            h.timeout_secs,
                                            tags_str,
                                            desc
                                        )
                                    })
                                    .collect();
                                (true, lines.join("\n"))
                            }
                        }
                        Err(err) => (false, format!("SSH host list error: {}", err)),
                    }
                } else {
                    (false, "Controlled SSH host subsystem is not enabled.".to_string())
                };
                self.emit(
                    session_id,
                    HarnessEvent::ActionExecuted {
                        step,
                        action: action.clone(),
                        ok,
                        output: out.clone(),
                        duration_ms: 0,
                    },
                )
                .await;
                push_tool_result(ctx.messages, &mut scratch.responded_tool_ids, &tc.id, out);
                ActionDispatchStep::Handled
            }
            GuiAction::SshExec {
                host_id,
                command,
                timeout_secs,
                ..
            } => {
                let t_ssh = Instant::now();
                let (ok, raw_out) = if let Some(ref sshs) = self.ssh_hosts {
                    tokio::select! {
                        _ = ctx.cancel.cancelled() => {
                            fill_missing_tool_results(
                                ctx.messages,
                                tool_calls,
                                &scratch.responded_tool_ids,
                                "Cancelled by user during ssh_exec.",
                            );
                            return ActionDispatchStep::Terminate(super::TurnDispatchOutcome::Terminate {
                                status: SessionStatus::Cancelled,
                                summary: "任务已在远程 SSH 执行期间取消".to_string(),
                                action_cards: Vec::new(),
                            });
                        }
                        r = sshs.exec_on_host(host_id, command, *timeout_secs) => match r {
                            Ok(res) => {
                                let succeeded = res.exit_code == 0 && !res.timed_out;
                                let formatted = self.sanitize_text_for_llm(format_ssh_exec_output(&res));
                                (succeeded, formatted)
                            }
                            Err(err) => (false, format!("SSH execution error: {}", err)),
                        }
                    }
                } else {
                    (false, "Controlled SSH host subsystem is not enabled.".to_string())
                };
                let ms = t_ssh.elapsed().as_millis() as u64;
                self.record_and_spill_tool_result(ctx, scratch, tc, action, ok, raw_out, ms)
                    .await;
                ActionDispatchStep::Handled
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
                                    &mut scratch.responded_tool_ids,
                                    &tc.id,
                                    msg,
                                );
                                return ActionDispatchStep::Handled;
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
                    session_id,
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
}
