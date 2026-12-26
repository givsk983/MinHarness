use super::{short_id, ChannelConfig};
use crate::web::{spawn_agent_task, StartTaskParams, WebState};
use mh_core::{ApprovalOutcome, HarnessProfile};
use mh_policy::PolicyMode;
use serde::{Deserialize, Serialize};
use std::sync::Arc;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct InboundMessage {
    pub channel_id: String,
    pub chat_id: String,
    pub user_id: String,
    pub text: String,
    pub message_id: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct InboundCallback {
    pub channel_id: String,
    pub chat_id: String,
    pub user_id: String,
    pub callback_id: Option<String>,
    pub request_id: String,
    pub approved: bool,
    pub allow_session_scope: bool,
    pub note: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InboundCommand {
    New {
        initial_task: Option<String>,
    },
    Stop {
        all: bool,
    },
    Status,
    Approve {
        request_id: Option<String>,
        allow_session_scope: bool,
        note: Option<String>,
    },
    Reject {
        request_id: Option<String>,
        note: Option<String>,
    },
    Help,
    Prompt(String),
}

#[derive(Debug, Clone)]
pub struct InboundDispatchResult {
    pub ok: bool,
    pub authorized: bool,
    pub steered: bool,
    pub steer_id: Option<String>,
    pub steer_status: Option<&'static str>,
    pub session_id: Option<String>,
    pub reply_text: Option<String>,
}

/// Strict default-deny authorization against explicit allowlists.
pub fn authorize_inbound(cfg: &ChannelConfig, chat_id: &str, user_id: &str) -> Result<(), String> {
    if cfg.allowed_chat_ids.is_empty() && cfg.allowed_user_ids.is_empty() {
        return Err(
            "default-deny: both allowed_chat_ids and allowed_user_ids are empty".to_string(),
        );
    }
    let clean_chat = chat_id.trim();
    let clean_user = user_id.trim();

    if !cfg.allowed_chat_ids.is_empty() {
        let chat_ok = cfg
            .allowed_chat_ids
            .iter()
            .any(|c| c != "*" && c.trim() == clean_chat && !clean_chat.is_empty());
        if !chat_ok {
            return Err(format!("chat '{}' not in allowed_chat_ids", clean_chat));
        }
    }
    if !cfg.allowed_user_ids.is_empty() {
        let user_ok = cfg
            .allowed_user_ids
            .iter()
            .any(|u| u != "*" && u.trim() == clean_user && !clean_user.is_empty());
        if !user_ok {
            return Err(format!("user '{}' not in allowed_user_ids", clean_user));
        }
    }
    Ok(())
}

/// Parse remote chat commands (`/new`, `/stop`, `/status`, `/approve`, `/reject`, `/help`)
/// with Telegram `@botname` suffix tolerance.
pub fn parse_inbound_command(text: &str) -> InboundCommand {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return InboundCommand::Help;
    }
    if !trimmed.starts_with('/') {
        return InboundCommand::Prompt(trimmed.to_string());
    }

    let (raw_cmd, rest) = match trimmed.split_once(char::is_whitespace) {
        Some((c, r)) => (c, r.trim()),
        None => (trimmed, ""),
    };
    let cmd_base = raw_cmd
        .split('@')
        .next()
        .unwrap_or(raw_cmd)
        .to_ascii_lowercase();

    match cmd_base.as_str() {
        "/new" | "/reset" => InboundCommand::New {
            initial_task: (!rest.is_empty()).then(|| rest.to_string()),
        },
        "/stop" | "/cancel" => {
            let all = rest.eq_ignore_ascii_case("all");
            InboundCommand::Stop { all }
        }
        "/status" => InboundCommand::Status,
        "/help" | "/start" => InboundCommand::Help,
        "/approve" | "/yes" => parse_approve_args(rest),
        "/reject" | "/deny" | "/no" => parse_reject_args(rest),
        _ => InboundCommand::Prompt(trimmed.to_string()),
    }
}

fn is_scope_kw(tok: &str) -> bool {
    matches!(tok.to_ascii_lowercase().as_str(), "always" | "session")
}

fn parse_approve_args(rest: &str) -> InboundCommand {
    let tokens: Vec<&str> = rest.split_whitespace().collect();
    if tokens.is_empty() {
        return InboundCommand::Approve {
            request_id: None,
            allow_session_scope: false,
            note: None,
        };
    }
    let mut idx: usize;
    let mut request_id = None;
    let mut allow_session_scope = false;

    if is_scope_kw(tokens[0]) {
        allow_session_scope = true;
        idx = 1;
    } else {
        request_id = Some(tokens[0].to_string());
        idx = 1;
        if idx < tokens.len() && is_scope_kw(tokens[idx]) {
            allow_session_scope = true;
            idx += 1;
        }
    }

    let note = if idx < tokens.len() {
        Some(tokens[idx..].join(" "))
    } else {
        None
    };

    InboundCommand::Approve {
        request_id,
        allow_session_scope,
        note,
    }
}

fn parse_reject_args(rest: &str) -> InboundCommand {
    let tokens: Vec<&str> = rest.split_whitespace().collect();
    if tokens.is_empty() {
        return InboundCommand::Reject {
            request_id: None,
            note: None,
        };
    }
    let request_id = Some(tokens[0].to_string());
    let note = if tokens.len() > 1 {
        Some(tokens[1..].join(" "))
    } else {
        None
    };
    InboundCommand::Reject { request_id, note }
}

pub fn cap_policy_mode(channel_mode_raw: &str, global: PolicyMode) -> PolicyMode {
    let requested = match channel_mode_raw.trim().to_ascii_lowercase().as_str() {
        "observe_only" => PolicyMode::ObserveOnly,
        "full_auto" => PolicyMode::FullAuto,
        _ => PolicyMode::SafeGui,
    };
    let rank = |m: PolicyMode| -> u8 {
        match m {
            PolicyMode::ObserveOnly => 0,
            PolicyMode::SafeGui => 1,
            PolicyMode::FullAuto => 2,
        }
    };
    if rank(requested) <= rank(global) {
        requested
    } else {
        global
    }
}

pub async fn route_inbound_message(
    state: &Arc<WebState>,
    msg: InboundMessage,
) -> InboundDispatchResult {
    let Some(cfg) = state.channels.get_channel_raw(&msg.channel_id).await else {
        return InboundDispatchResult {
            ok: false,
            authorized: false,
            steered: false,
            steer_id: None,
            steer_status: None,
            session_id: None,
            reply_text: None,
        };
    };
    if !cfg.enabled {
        return InboundDispatchResult {
            ok: false,
            authorized: false,
            steered: false,
            steer_id: None,
            steer_status: None,
            session_id: None,
            reply_text: None,
        };
    }
    if let Err(reason) = authorize_inbound(&cfg, &msg.chat_id, &msg.user_id) {
        tracing::warn!(
            channel_id = %msg.channel_id,
            chat_id = %msg.chat_id,
            user_id = %msg.user_id,
            reason = %reason,
            "rejected unauthorized remote channel inbound message"
        );
        return InboundDispatchResult {
            ok: false,
            authorized: false,
            steered: false,
            steer_id: None,
            steer_status: None,
            session_id: None,
            reply_text: None,
        };
    }

    let _ = state.channels.mark_inbound(&msg.channel_id).await;
    let bound_sid = state
        .channels
        .get_binding(&msg.channel_id, &msg.chat_id)
        .await;

    match parse_inbound_command(&msg.text) {
        InboundCommand::Help => InboundDispatchResult {
            ok: true,
            authorized: true,
            steered: false,
            steer_id: None,
            steer_status: None,
            session_id: bound_sid,
            reply_text: Some(format_help_text()),
        },
        InboundCommand::Status => {
            let reply = build_status_text(state, bound_sid.as_deref()).await;
            InboundDispatchResult {
                ok: true,
                authorized: true,
                steered: false,
                steer_id: None,
                steer_status: None,
                session_id: bound_sid,
                reply_text: Some(reply),
            }
        }
        InboundCommand::New { initial_task } => {
            let _ = state
                .channels
                .clear_binding(&msg.channel_id, &msg.chat_id)
                .await;
            if let Some(task) = initial_task {
                start_or_continue_task(state, &cfg, &msg.channel_id, &msg.chat_id, None, task).await
            } else {
                InboundDispatchResult {
                    ok: true,
                    authorized: true,
                    steered: false,
                    steer_id: None,
                    steer_status: None,
                    session_id: None,
                    reply_text: Some(
                        "🆕 已清空当前聊天绑定，下一条指令将开启全新会话。".to_string(),
                    ),
                }
            }
        }
        InboundCommand::Stop { all } => {
            if all {
                let stopped = state.stop_running_task(None).await;
                let reply = if stopped.is_empty() {
                    "ℹ️ 当前没有运行中的任务。".to_string()
                } else {
                    format!("🛑 已中止 {} 个运行中任务。", stopped.len())
                };
                InboundDispatchResult {
                    ok: true,
                    authorized: true,
                    steered: false,
                    steer_id: None,
                    steer_status: None,
                    session_id: bound_sid,
                    reply_text: Some(reply),
                }
            } else if let Some(ref sid) = bound_sid {
                let stopped = state.stop_running_task(Some(sid)).await;
                let reply = if stopped.is_empty() {
                    format!(
                        "ℹ️ 当前绑定会话 `{}` 未在运行（发送 `/stop all` 可中止全部任务）。",
                        short_id(sid)
                    )
                } else {
                    format!("🛑 已向会话 `{}` 发送中止信号。", short_id(sid))
                };
                InboundDispatchResult {
                    ok: true,
                    authorized: true,
                    steered: false,
                    steer_id: None,
                    steer_status: None,
                    session_id: bound_sid,
                    reply_text: Some(reply),
                }
            } else {
                InboundDispatchResult {
                    ok: true,
                    authorized: true,
                    steered: false,
                    steer_id: None,
                    steer_status: None,
                    session_id: None,
                    reply_text: Some(
                        "ℹ️ 当前聊天尚未绑定活跃会话（发送 `/stop all` 可中止全部任务）。"
                            .to_string(),
                    ),
                }
            }
        }
        InboundCommand::Approve {
            request_id,
            allow_session_scope,
            note,
        } => {
            resolve_approval_from_remote(
                state,
                bound_sid.as_deref(),
                request_id.as_deref(),
                true,
                allow_session_scope,
                note,
            )
            .await
        }
        InboundCommand::Reject { request_id, note } => {
            resolve_approval_from_remote(
                state,
                bound_sid.as_deref(),
                request_id.as_deref(),
                false,
                false,
                note,
            )
            .await
        }
        InboundCommand::Prompt(text) => {
            if let Some(ref sid) = bound_sid {
                if state.is_session_running(sid).await {
                    state
                        .channels
                        .register_session_route(sid, &msg.channel_id, &msg.chat_id)
                        .await;
                    return match state.steer_running_task(sid, text).await {
                        Ok(queued) => {
                            let steer_id = queued.id.clone();
                            let task_id = sid.clone();
                            let state = state.clone();
                            let channel_id = msg.channel_id;
                            let chat_id = msg.chat_id;
                            let user_id = msg.user_id;
                            let receipt_id = steer_id.clone();
                            tokio::spawn(async move {
                                let applied = queued.report(&state, &task_id).await;
                                state
                                    .channels
                                    .send_steer_outcome(
                                        &channel_id,
                                        &chat_id,
                                        &user_id,
                                        &task_id,
                                        &receipt_id,
                                        applied,
                                    )
                                    .await;
                            });
                            InboundDispatchResult {
                                ok: true,
                                authorized: true,
                                steered: true,
                                steer_id: Some(steer_id.clone()),
                                steer_status: Some("queued"),
                                session_id: Some(sid.clone()),
                                reply_text: Some(format!(
                                    "💬 插话已排队。会话 `{}`，插话 `{}`。",
                                    short_id(sid),
                                    short_id(&steer_id),
                                )),
                            }
                        }
                        Err(_) => InboundDispatchResult {
                            ok: false,
                            authorized: true,
                            steered: false,
                            steer_id: None,
                            steer_status: Some("undelivered"),
                            session_id: Some(sid.clone()),
                            reply_text: Some("⚠️ 插话未送达，当前任务已停止接收插话。".into()),
                        },
                    };
                }
            }
            start_or_continue_task(state, &cfg, &msg.channel_id, &msg.chat_id, bound_sid, text)
                .await
        }
    }
}

pub async fn route_inbound_callback(
    state: &Arc<WebState>,
    cb: InboundCallback,
) -> InboundDispatchResult {
    let Some(cfg) = state.channels.get_channel_raw(&cb.channel_id).await else {
        return InboundDispatchResult {
            ok: false,
            authorized: false,
            steered: false,
            steer_id: None,
            steer_status: None,
            session_id: None,
            reply_text: None,
        };
    };
    if !cfg.enabled || authorize_inbound(&cfg, &cb.chat_id, &cb.user_id).is_err() {
        return InboundDispatchResult {
            ok: false,
            authorized: false,
            steered: false,
            steer_id: None,
            steer_status: None,
            session_id: None,
            reply_text: None,
        };
    }
    tracing::debug!(
        channel_id = %cb.channel_id,
        chat_id = %cb.chat_id,
        callback_id = ?cb.callback_id,
        request_id = %cb.request_id,
        "routing remote channel callback"
    );
    let _ = state.channels.mark_inbound(&cb.channel_id).await;
    let bound_sid = state
        .channels
        .get_binding(&cb.channel_id, &cb.chat_id)
        .await;
    resolve_approval_from_remote(
        state,
        bound_sid.as_deref(),
        Some(&cb.request_id),
        cb.approved,
        cb.allow_session_scope,
        cb.note,
    )
    .await
}

async fn start_or_continue_task(
    state: &Arc<WebState>,
    cfg: &ChannelConfig,
    channel_id: &str,
    chat_id: &str,
    continue_sid: Option<String>,
    task: String,
) -> InboundDispatchResult {
    let target_sid = continue_sid
        .clone()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| uuid::Uuid::new_v4().to_string());
    let is_continue = continue_sid.is_some();

    let global_mode = state.cfg.read().await.policy.mode;
    let effective_mode = cap_policy_mode(&cfg.default_policy_mode, global_mode);
    let profile = HarnessProfile::parse(&cfg.default_profile);

    state
        .channels
        .register_session_route(&target_sid, channel_id, chat_id)
        .await;

    match spawn_agent_task(
        state,
        StartTaskParams {
            task,
            session_id: continue_sid,
            new_session_id: (!is_continue).then(|| target_sid.clone()),
            provider_id: None,
            model: None,
            reasoning_effort: None,
            mode: Some(effective_mode),
            max_steps: None,
            enable_vision: None,
            skill_ids: Vec::new(),
            practice_skill_id: None,
            virtual_display: cfg.virtual_display,
            profile,
            observe_mode: None,
            attachments: Vec::new(),
            max_prompt_tokens: None,
            approval_timeout_secs: None,
        },
    )
    .await
    {
        Ok((sid_slot, _)) => {
            let actual_sid = sid_slot
                .read()
                .await
                .clone()
                .unwrap_or_else(|| target_sid.clone());
            let _ = state
                .channels
                .set_binding(channel_id, chat_id, &actual_sid)
                .await;
            let verb = if is_continue {
                "继续会话"
            } else {
                "启动新会话"
            };
            let lane_hint = if cfg.virtual_display {
                " · 虚拟屏"
            } else {
                ""
            };
            InboundDispatchResult {
                ok: true,
                authorized: true,
                steered: false,
                steer_id: None,
                steer_status: None,
                session_id: Some(actual_sid.clone()),
                reply_text: Some(format!(
                    "🚀 已{} `{}`{}，完成后将回传结果。",
                    verb,
                    short_id(&actual_sid),
                    lane_hint
                )),
            }
        }
        Err((_, msg)) => {
            state.channels.unregister_session_route(&target_sid).await;
            InboundDispatchResult {
                ok: false,
                authorized: true,
                steered: false,
                steer_id: None,
                steer_status: None,
                session_id: None,
                reply_text: Some(format!("⚠️ 无法启动任务：{}", msg)),
            }
        }
    }
}

async fn resolve_approval_from_remote(
    state: &Arc<WebState>,
    bound_sid: Option<&str>,
    explicit_id: Option<&str>,
    approved: bool,
    allow_session_scope: bool,
    note: Option<String>,
) -> InboundDispatchResult {
    let pending = state.approvals.list_pending().await;
    let target_id = match explicit_id.map(str::trim).filter(|s| !s.is_empty()) {
        Some(id) => id.to_string(),
        None => {
            let matching: Vec<_> = if let Some(sid) = bound_sid {
                let by_sid: Vec<_> = pending.iter().filter(|p| p.session_id == sid).collect();
                if by_sid.is_empty() {
                    pending.iter().collect()
                } else {
                    by_sid
                }
            } else {
                pending.iter().collect()
            };
            if matching.is_empty() {
                return InboundDispatchResult {
                    ok: false,
                    authorized: true,
                    steered: false,
                    steer_id: None,
                    steer_status: None,
                    session_id: bound_sid.map(str::to_string),
                    reply_text: Some("ℹ️ 当前没有待处理的审批请求。".to_string()),
                };
            }
            if matching.len() > 1 {
                let ids: Vec<String> = matching
                    .iter()
                    .map(|p| format!("- `{}`: {}", p.request_id, p.reason))
                    .collect();
                return InboundDispatchResult {
                    ok: false,
                    authorized: true,
                    steered: false,
                    steer_id: None,
                    steer_status: None,
                    session_id: bound_sid.map(str::to_string),
                    reply_text: Some(format!(
                        "⚠️ 当前有 {} 个待审批请求，请附带 ID：\n{}",
                        matching.len(),
                        ids.join("\n")
                    )),
                };
            }
            matching[0].request_id.clone()
        }
    };

    let resolved = state
        .approvals
        .resolve(
            &target_id,
            ApprovalOutcome {
                approved,
                note: note.clone(),
                allow_session_scope,
            },
        )
        .await;
    let reply = if resolved {
        if approved {
            if allow_session_scope {
                format!("🔓 已批准审批 `{}`（本会话同类操作放行）。", target_id)
            } else {
                format!("✅ 已批准审批 `{}`。", target_id)
            }
        } else {
            format!("❌ 已拒绝审批 `{}`。", target_id)
        }
    } else {
        format!("⚠️ 审批请求 `{}` 不存在或已过期。", target_id)
    };
    InboundDispatchResult {
        ok: resolved,
        authorized: true,
        steered: false,
        steer_id: None,
        steer_status: None,
        session_id: bound_sid.map(str::to_string),
        reply_text: Some(reply),
    }
}

async fn build_status_text(state: &Arc<WebState>, bound_sid: Option<&str>) -> String {
    let cfg = state.cfg.read().await.clone();
    let pending = state.approvals.list_pending().await;
    let total_running = state.running_tasks_count().await;

    let mut lines = vec![
        "📡 MinHarness 状态".to_string(),
        format!(
            "• 模型：{} ({}) · 模式：{:?}",
            cfg.model.model, cfg.model.active_provider, cfg.policy.mode
        ),
        format!("• 全局运行中任务：{}", total_running),
    ];
    if let Some(sid) = bound_sid {
        if let Some((task, started_at, vdisp)) = state.running_session_info(sid).await {
            lines.push(format!(
                "• 当前会话：`{}` 运行中（{}，启动于 {}）\n  任务：{}",
                short_id(sid),
                if vdisp { "虚拟屏" } else { "主路径" },
                started_at.format("%H:%M:%S"),
                task.chars().take(80).collect::<String>()
            ));
        } else {
            lines.push(format!(
                "• 当前会话：`{}`（空闲，发消息可继续）",
                short_id(sid)
            ));
        }
    } else {
        lines.push("• 当前会话：未绑定（发消息将创建新会话）".to_string());
    }

    if !pending.is_empty() {
        lines.push(format!("• 待审批请求（{}）：", pending.len()));
        for p in pending.iter().take(5) {
            lines.push(format!(
                "  - `{}` [{}]: {}",
                p.request_id,
                p.kind,
                p.reason.chars().take(80).collect::<String>()
            ));
        }
    }
    lines.join("\n")
}

fn format_help_text() -> String {
    [
        "🤖 MinHarness 远程指令：",
        "• 直接发送文本：启动/继续当前会话，运行中自动转为 steer 插话",
        "• `/new [新任务]`：开启全新会话",
        "• `/stop` / `/stop all`：中止当前绑定任务或全部任务",
        "• `/status`：查看模型、活跃任务与待审批列表",
        "• `/approve [id] [always] [备注]`：批准敏感操作",
        "• `/reject [id] [原因]`：拒绝敏感操作",
    ]
    .join("\n")
}
