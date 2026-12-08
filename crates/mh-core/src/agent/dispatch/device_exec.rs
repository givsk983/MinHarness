use super::super::observe::wrap_screen_observation;
use super::{
    adaptive_settle_delay_ms, fill_missing_tool_results, push_tool_result, ActionDispatchStep,
    DispatchScratch, TurnDispatchCtx, TurnDispatchOutcome,
};
use crate::agent::AgentRunner;
use crate::events::{HarnessEvent, SessionStatus};
use base64::Engine as _;
use mh_android::{DisplayTarget, GuiAction, UiSnapshot};
use mh_model::{ChatMessage, ToolCall};
use std::time::Instant;
use tokio::time::{sleep, Duration};

impl AgentRunner {
    pub(super) async fn dispatch_device_action(
        &self,
        tool_calls: &[ToolCall],
        tc: &ToolCall,
        action: &GuiAction,
        ctx: &mut TurnDispatchCtx<'_>,
        scratch: &mut DispatchScratch,
    ) -> ActionDispatchStep {
        let session_id = ctx.session_id;
        let step = ctx.step;

        // On-demand UI tree screen observation (used in lazy/assistant mode)
        if let GuiAction::ObserveScreen { ref reason } = action {
            let t_obs = Instant::now();
            let obs_snap = match self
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
                Ok(Some(s)) => {
                    scratch.obs_sub_idx += 1;
                    s
                }
                Ok(None) => {
                    fill_missing_tool_results(
                        ctx.messages,
                        tool_calls,
                        &scratch.responded_tool_ids,
                        "Cancelled by user during screen observation.",
                    );
                    return ActionDispatchStep::Terminate(TurnDispatchOutcome::Terminate {
                        status: SessionStatus::Cancelled,
                        summary: "任务已在屏幕观察时取消".to_string(),
                        action_cards: Vec::new(),
                    });
                }
                Err(err) => {
                    scratch.had_action_error = true;
                    let msg = format!("Screen observation error: {}", err);
                    self.emit(
                        session_id,
                        HarnessEvent::ActionExecuted {
                            step,
                            action: action.clone(),
                            ok: false,
                            output: msg.clone(),
                            duration_ms: t_obs.elapsed().as_millis() as u64,
                        },
                    )
                    .await;
                    push_tool_result(ctx.messages, &mut scratch.responded_tool_ids, &tc.id, msg);
                    return ActionDispatchStep::Handled;
                }
            };
            let obs_ms = t_obs.elapsed().as_millis() as u64;
            scratch.had_action_success = true;
            *ctx.last_snap = obs_snap;
            *ctx.prev_hash = ctx.last_snap.state_hash.clone();
            *ctx.identical_count = 0;
            *ctx.last_effective_stuck = 0;
            let why = reason.as_deref().unwrap_or("on-demand screen inspect");
            self.emit(
                session_id,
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
                &mut scratch.responded_tool_ids,
                &tc.id,
                format!(
                    "Observed screen ({}):\n{}",
                    why,
                    wrap_screen_observation(
                        &self.sanitize_text_for_llm(ctx.last_snap.to_llm_text())
                    )
                ),
            );
            return ActionDispatchStep::Handled;
        }

        // On-demand visual screenshot inspection (with Set-of-Mark numbering when enabled)
        if let GuiAction::InspectVisual { ref reason } = action {
            let t_vis = Instant::now();
            let vis_snap = match self
                .observe_and_record_with_som(
                    session_id,
                    step,
                    scratch.obs_sub_idx,
                    *ctx.display_target,
                    ctx.display_target.is_virtual() && ctx.holds_virtual_lock,
                    self.cfg.enable_som_overlay,
                    ctx.cancel,
                )
                .await
            {
                Ok(Some(s)) => {
                    scratch.obs_sub_idx += 1;
                    s
                }
                Ok(None) => {
                    fill_missing_tool_results(
                        ctx.messages,
                        tool_calls,
                        &scratch.responded_tool_ids,
                        "Cancelled by user during visual screen capture.",
                    );
                    return ActionDispatchStep::Terminate(TurnDispatchOutcome::Terminate {
                        status: SessionStatus::Cancelled,
                        summary: "任务已在视觉截屏分析时取消".to_string(),
                        action_cards: Vec::new(),
                    });
                }
                Err(err) => {
                    scratch.had_action_error = true;
                    push_tool_result(
                        ctx.messages,
                        &mut scratch.responded_tool_ids,
                        &tc.id,
                        format!("Visual capture error: {}", err),
                    );
                    return ActionDispatchStep::Handled;
                }
            };
            let vis_ms = t_vis.elapsed().as_millis() as u64;
            *ctx.last_snap = vis_snap;
            if ctx.last_snap.is_privacy_blocked() {
                scratch.had_action_error = true;
                let msg = format!(
                    "Privacy guard blocked visual screenshot for protected package '{}'.",
                    ctx.last_snap.foreground_package
                );
                self.emit(
                    session_id,
                    HarnessEvent::ActionExecuted {
                        step,
                        action: action.clone(),
                        ok: false,
                        output: msg.clone(),
                        duration_ms: vis_ms,
                    },
                )
                .await;
                push_tool_result(
                    ctx.messages,
                    &mut scratch.responded_tool_ids,
                    &tc.id,
                    format!(
                        "{}\n\nUpdated Screen State:\n{}",
                        msg,
                        wrap_screen_observation(
                            &self.sanitize_text_for_llm(ctx.last_snap.to_llm_text())
                        )
                    ),
                );
                return ActionDispatchStep::Handled;
            }
            let has_ss = ctx.last_snap.screenshot_png.is_some();
            if has_ss {
                scratch.had_action_success = true;
            } else {
                scratch.had_action_error = true;
            }
            self.emit(
                session_id,
                HarnessEvent::ActionExecuted {
                    step,
                    action: action.clone(),
                    ok: has_ss,
                    output: format!(
                        "captured visual screenshot ({}, som_annotated={}, marks={})",
                        reason,
                        ctx.last_snap.som_annotated,
                        ctx.last_snap.som_marks.len()
                    ),
                    duration_ms: vis_ms,
                },
            )
            .await;
            push_tool_result(
                ctx.messages,
                &mut scratch.responded_tool_ids,
                &tc.id,
                format!(
                    "Visual screenshot captured ({}). See the attached image in the next user message.\n\nUpdated Screen State:\n{}",
                    reason,
                    wrap_screen_observation(
                        &self.sanitize_text_for_llm(ctx.last_snap.to_llm_text())
                    )
                ),
            );
            if let Some(vis_msg) = build_visual_user_message(
                step,
                ctx.last_snap,
                &format!("[Visual Inspection: {}]", reason),
            ) {
                scratch.pending_user_messages.push(vis_msg);
                scratch.attached_visual_fallback = true;
            }
            return ActionDispatchStep::Handled;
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
                        &scratch.responded_tool_ids,
                        "Cancelled by user during KVM camera capture.",
                    );
                    return ActionDispatchStep::Terminate(TurnDispatchOutcome::Terminate {
                        status: SessionStatus::Cancelled,
                        summary: "任务已在物理 KVM 摄像头抓帧时取消".to_string(),
                        action_cards: Vec::new(),
                    });
                }
                g = self.resource_locks.kvm_lock.lock() => g,
            };
            let cam_res = tokio::select! {
                _ = ctx.cancel.cancelled() => {
                    fill_missing_tool_results(
                        ctx.messages,
                        tool_calls,
                        &scratch.responded_tool_ids,
                        "Cancelled by user during KVM camera capture.",
                    );
                    return ActionDispatchStep::Terminate(TurnDispatchOutcome::Terminate {
                        status: SessionStatus::Cancelled,
                        summary: "任务已在物理 KVM 摄像头抓帧时取消".to_string(),
                        action_cards: Vec::new(),
                    });
                }
                r = self.device.capture_camera_frame(lens, quality.unwrap_or(82)) => r,
            };
            drop(_kvm_guard);
            let cam_ms = t_cam.elapsed().as_millis() as u64;
            match cam_res {
                Ok((bytes, mime, w, h)) => {
                    let saved_frame = self
                        .store
                        .save_screenshot_ext(
                            session_id,
                            step,
                            scratch.obs_sub_idx,
                            &bytes,
                            &mime,
                        )
                        .await
                        .ok();
                    scratch.obs_sub_idx += 1;
                    let frame_tag = saved_frame
                        .as_deref()
                        .map(|f| format!(" [frame={}]", f))
                        .unwrap_or_default();
                    let out_msg = format!(
                        "Captured {} camera frame ({}x{}, {} bytes) for '{}'. Inspect the attached external-screen image.{}",
                        lens, w, h, bytes.len(), reason, frame_tag
                    );
                    self.emit(
                        session_id,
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
                        &mut scratch.responded_tool_ids,
                        &tc.id,
                        out_msg,
                    );
                    scratch.had_action_success = true;
                    scratch.attached_visual_fallback = true;
                    let b64 = base64::engine::general_purpose::STANDARD.encode(&bytes);
                    scratch.pending_user_messages.push(ChatMessage::user_with_image(
                        format!(
                            "[L3 KVM External Camera Frame · Step {} · {}x{} · lens={}] Reason: {} — use kvm_hid_key / kvm_hid_type / kvm_hid_mouse to drive the external host.",
                            step, w, h, lens, reason
                        ),
                        &mime,
                        &b64,
                    ));
                }
                Err(err) => {
                    scratch.had_action_error = true;
                    let err_msg = format!("Camera capture failed: {}", err);
                    self.emit(
                        session_id,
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
                        &mut scratch.responded_tool_ids,
                        &tc.id,
                        err_msg,
                    );
                }
            }
            return ActionDispatchStep::Handled;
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
                        &scratch.responded_tool_ids,
                        "Cancelled by user while waiting for KVM lock.",
                    );
                    return ActionDispatchStep::Terminate(TurnDispatchOutcome::Terminate {
                        status: SessionStatus::Cancelled,
                        summary: "任务已在等待物理 KVM 锁时取消".to_string(),
                        action_cards: Vec::new(),
                    });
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
                        &scratch.responded_tool_ids,
                        "Cancelled by user while waiting for GUI display lock.",
                    );
                    return ActionDispatchStep::Terminate(TurnDispatchOutcome::Terminate {
                        status: SessionStatus::Cancelled,
                        summary: "任务已在等待屏幕控制锁时取消".to_string(),
                        action_cards: Vec::new(),
                    });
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
                        &scratch.responded_tool_ids,
                        "Cancelled by user while waiting for clipboard lock.",
                    );
                    return ActionDispatchStep::Terminate(TurnDispatchOutcome::Terminate {
                        status: SessionStatus::Cancelled,
                        summary: "任务已在等待剪贴板锁时取消".to_string(),
                        action_cards: Vec::new(),
                    });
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
                    session_id,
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
                    &scratch.responded_tool_ids,
                    "Cancelled by user while executing action.",
                );
                return ActionDispatchStep::Terminate(TurnDispatchOutcome::Terminate {
                    status: SessionStatus::Cancelled,
                    summary: "任务已在执行操作时取消".to_string(),
                    action_cards: Vec::new(),
                });
            }
            r = self.device.execute_action_on(*ctx.display_target, action, ctx.last_snap) => r,
        };
        let act_ms = t_act.elapsed().as_millis() as u64;

        let (ok, output) = match exec_res {
            Ok(msg) => {
                scratch.had_action_success = true;
                (true, msg)
            }
            Err(err) => {
                scratch.had_action_error = true;
                (false, format!("Action error: {}", err))
            }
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
            session_id,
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
                    session_id,
                    step,
                    &mut scratch.spill_seq,
                    &tc.function.name,
                    output,
                    ok,
                )
                .await;
            push_tool_result(
                ctx.messages,
                &mut scratch.responded_tool_ids,
                &tc.id,
                if ok && final_out.starts_with("[Spilled Output:") {
                    final_out
                } else {
                    format!("Tool Result (ok={}):\n{}", ok, final_out)
                },
            );
            return ActionDispatchStep::Handled;
        }

        scratch.screen_mutated_in_turn = true;

        // Adaptive settle delay based on action type
        let settle_ms = adaptive_settle_delay_ms(action, self.cfg.settle_delay_ms);
        if ok && settle_ms > 0 {
            tokio::select! {
                _ = ctx.cancel.cancelled() => {
                    fill_missing_tool_results(
                        ctx.messages,
                        tool_calls,
                        &scratch.responded_tool_ids,
                        "Cancelled by user while waiting for UI to settle.",
                    );
                    return ActionDispatchStep::Terminate(TurnDispatchOutcome::Terminate {
                        status: SessionStatus::Cancelled,
                        summary: "任务已在等待界面稳定时取消".to_string(),
                        action_cards: Vec::new(),
                    });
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
                session_id,
                step,
                scratch.obs_sub_idx,
                *ctx.display_target,
                held_lock_matches,
                ctx.cancel,
            )
            .await
        {
            Ok(Some(fresh)) => {
                scratch.obs_sub_idx += 1;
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

                *ctx.last_effective_stuck = effective_stuck;
                *ctx.last_snap = fresh;

                let mut hint = String::new();
                if effective_stuck >= self.cfg.stuck_threshold {
                    self.emit(
                        session_id,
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
                    wrap_screen_observation(
                        &self.sanitize_text_for_llm(ctx.last_snap.to_llm_text())
                    ),
                    hint
                )
            }
            Ok(None) => {
                fill_missing_tool_results(
                    ctx.messages,
                    tool_calls,
                    &scratch.responded_tool_ids,
                    "Cancelled by user during screen observation.",
                );
                return ActionDispatchStep::Terminate(TurnDispatchOutcome::Terminate {
                    status: SessionStatus::Cancelled,
                    summary: "任务已在屏幕观察时取消".to_string(),
                    action_cards: Vec::new(),
                });
            }
            Err(err) => format!("[Observation warning: {}]", err),
        };

        push_tool_result(
            ctx.messages,
            &mut scratch.responded_tool_ids,
            &tc.id,
            format!(
                "Result: {}\n\nUpdated Screen State:\n{}",
                self.sanitize_text_for_llm(output),
                obs_text
            ),
        );

        if auto_attach_visual && !ctx.last_snap.is_privacy_blocked() {
            if self.cfg.enable_som_overlay && !ctx.last_snap.som_annotated {
                if let Ok(Some(som_snap)) = self
                    .observe_and_record_with_som(
                        session_id,
                        step,
                        scratch.obs_sub_idx,
                        *ctx.display_target,
                        held_lock_matches,
                        true,
                        ctx.cancel,
                    )
                    .await
                {
                    scratch.obs_sub_idx += 1;
                    *ctx.last_snap = som_snap;
                }
            }
            if !ctx.last_snap.is_privacy_blocked() {
                if let Some(vis_msg) = build_visual_user_message(
                    step,
                    ctx.last_snap,
                    "[Auto Visual Fallback] Text UI tree was sparse or stuck;",
                ) {
                    scratch.pending_user_messages.push(vis_msg);
                    scratch.attached_visual_fallback = true;
                }
            }
        }

        ActionDispatchStep::Handled
    }
}

fn build_visual_user_message(step: u32, snap: &UiSnapshot, prefix: &str) -> Option<ChatMessage> {
    if snap.is_privacy_blocked() {
        return None;
    }
    let bytes = snap.screenshot_png.as_ref()?;
    let b64 = base64::engine::general_purpose::STANDARD.encode(bytes);
    let body = if snap.som_annotated && !snap.som_marks.is_empty() {
        let legend = mh_android::format_som_legend(snap, &snap.som_marks);
        format!(
            "{} [Set-of-Mark SoM Screenshot · Step {} · {}x{}]\nColored numbered tags [1], [2], ... on the image match `element_id` 1:1. Prefer `tap(element_id=N)` directly on a numbered tag, or use normalized 0..1000 `tap(x, y)` for unboxed regions.\n{}",
            prefix, step, snap.screen.width, snap.screen.height, legend
        )
    } else if !snap.som_marks.is_empty() {
        let legend = mh_android::format_som_legend(snap, &snap.som_marks);
        format!(
            "{} [Visual Screenshot · Step {} · {}x{}]\nPrefer `tap(element_id=N)` using the indexed elements below, or normalized 0..1000 `tap(x, y)` coordinates if an element is missing from the tree.\n{}",
            prefix, step, snap.screen.width, snap.screen.height, legend
        )
    } else {
        format!(
            "{} [Visual Screenshot · Step {} · {}x{}] — use normalized 0..1000 coords if tapping elements missing from the text tree.",
            prefix, step, snap.screen.width, snap.screen.height
        )
    };
    Some(ChatMessage::user_with_image(
        body,
        snap.screenshot_mime_type(),
        &b64,
    ))
}
