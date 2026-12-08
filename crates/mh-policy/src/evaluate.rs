use crate::config::{
    PolicyConfig, PolicyDecision, PolicyMode, RiskLevel, SENSITIVE_GUI_KEYWORDS,
    SENSITIVE_PACKAGES, SENSITIVE_URI_SCHEMES,
};
use crate::network::validate_outbound_url;
use crate::shell_audit::{
    audit_ksu_scripts, audit_persisted_text, audit_pilot_java_source, audit_shell_command,
    audit_skill_content, audit_ssh_command, clip_chars, has_privilege_escalation,
    is_readonly_shell_command, summarize_shell_fallback,
};
use mh_android::{AndroidKey, GuiAction, UiSnapshot};

pub struct PolicyEngine {
    cfg: PolicyConfig,
}

impl PolicyEngine {
    pub fn new(cfg: PolicyConfig) -> Self {
        Self { cfg }
    }

    pub fn mode(&self) -> PolicyMode {
        self.cfg.mode
    }

    pub fn is_privacy_blocked_package(&self, pkg: &str) -> bool {
        let p = pkg.trim();
        if p.is_empty() {
            return false;
        }
        let p_low = p.to_ascii_lowercase();
        self.cfg.privacy_blocked_packages.iter().any(|pat| {
            let pat_low = pat.trim().to_ascii_lowercase();
            if pat_low.is_empty() {
                false
            } else if let Some(prefix) = pat_low.strip_suffix('*') {
                p_low.starts_with(prefix)
            } else {
                p_low == pat_low
            }
        })
    }

    pub fn redact_pii_enabled(&self) -> bool {
        self.cfg.redact_pii_before_llm
    }

    pub fn local_docs_allowlist(&self) -> &[String] {
        &self.cfg.local_docs_allowlist
    }

    pub fn evaluate(&self, action: &GuiAction, snap: &UiSnapshot) -> PolicyDecision {
        // Native web_fetch enforces hard SSRF boundaries across ALL policy modes.
        match action {
            GuiAction::WebFetch { url, .. } => {
                return match validate_outbound_url(url) {
                    Ok(_) => PolicyDecision::Allow,
                    Err(reason) => PolicyDecision::Deny { reason },
                };
            }
            GuiAction::WebSearch { query, .. } => {
                if query.trim().is_empty() {
                    return PolicyDecision::Deny {
                        reason: "web_search query cannot be empty".to_string(),
                    };
                }
                return PolicyDecision::Allow;
            }
            _ => {}
        }

        // Strictly read-only / non-mutating meta actions are always allowed.
        match action {
            GuiAction::Wait { .. }
            | GuiAction::AskUser { .. }
            | GuiAction::Done { .. }
            | GuiAction::Fail { .. }
            | GuiAction::ObserveScreen { .. }
            | GuiAction::InspectVisual { .. }
            | GuiAction::WakeScreen
            | GuiAction::ProbeSystem { .. }
            | GuiAction::ProbeForensics { .. }
            | GuiAction::ListSkills { .. }
            | GuiAction::LoadSkill { .. }
            | GuiAction::DevSdkStatus
            | GuiAction::DevListFiles { .. }
            | GuiAction::DevReadFile { .. }
            | GuiAction::DevReadLogcat { .. }
            | GuiAction::DevInspectApp { .. }
            | GuiAction::KvmStatus
            | GuiAction::PilotStatus
            | GuiAction::PilotAnalyzeApk { .. }
            | GuiAction::PilotReadLogs { .. }
            | GuiAction::ReadSpilledOutput { .. }
            | GuiAction::MemorySearch { .. }
            | GuiAction::UpdateTodo { .. }
            | GuiAction::JobStatus { .. }
            | GuiAction::SchedulerList
            | GuiAction::McpListTools { .. }
            | GuiAction::SshListHosts { .. } => return PolicyDecision::Allow,
            GuiAction::KsuModule { operation, .. } if operation.eq_ignore_ascii_case("list") => {
                return PolicyDecision::Allow;
            }
            GuiAction::VirtualDisplay { operation, .. }
                if operation.eq_ignore_ascii_case("status") =>
            {
                return PolicyDecision::Allow;
            }
            GuiAction::KvmIso { operation, .. } if operation.eq_ignore_ascii_case("list") => {
                return PolicyDecision::Allow;
            }
            GuiAction::PilotRules { operation, .. }
                if operation.eq_ignore_ascii_case("list") =>
            {
                return PolicyDecision::Allow;
            }
            GuiAction::PilotScripts { operation, .. }
                if operation.eq_ignore_ascii_case("list") =>
            {
                return PolicyDecision::Allow;
            }
            _ => {}
        }

        // L3 Physical AI KVM (USB HID / Mass Storage ISO / Camera Vision)
        match action {
            GuiAction::KvmCaptureCamera { .. } => {
                return match self.cfg.mode {
                    PolicyMode::ObserveOnly => PolicyDecision::RequireApproval {
                        reason: "L3 物理 KVM 需要调用本机摄像头拍摄外部设备屏幕，请确认".to_string(),
                        risk: RiskLevel::Medium,
                    },
                    PolicyMode::SafeGui | PolicyMode::FullAuto => PolicyDecision::Allow,
                };
            }
            GuiAction::KvmUsbGadget { profile, .. } => {
                if profile.eq_ignore_ascii_case("restore") {
                    return match self.cfg.mode {
                        PolicyMode::ObserveOnly => PolicyDecision::Deny {
                            reason: "USB gadget modifications are disabled in observe_only mode"
                                .to_string(),
                        },
                        PolicyMode::SafeGui | PolicyMode::FullAuto => PolicyDecision::Allow,
                    };
                }
                return match self.cfg.mode {
                    PolicyMode::ObserveOnly => PolicyDecision::Deny {
                        reason: "USB gadget modifications are disabled in observe_only mode"
                            .to_string(),
                    },
                    PolicyMode::SafeGui => PolicyDecision::RequireApproval {
                        reason: format!(
                            "切换 USB-C 为「{}」物理 KVM 设备（HID 键鼠 / 镜像光驱，可能暂时重连 ADB）",
                            profile
                        ),
                        risk: RiskLevel::High,
                    },
                    PolicyMode::FullAuto => PolicyDecision::Allow,
                };
            }
            GuiAction::KvmIso {
                operation, path, ..
            } => {
                let op = operation.to_ascii_lowercase();
                return match self.cfg.mode {
                    PolicyMode::ObserveOnly => PolicyDecision::Deny {
                        reason: "ISO image operations are disabled in observe_only mode"
                            .to_string(),
                    },
                    PolicyMode::SafeGui => PolicyDecision::RequireApproval {
                        reason: format!(
                            "USB 虚拟光驱/镜像操作「{}」{}",
                            op,
                            path.as_deref().unwrap_or("")
                        ),
                        risk: if op == "create_img" {
                            RiskLevel::High
                        } else {
                            RiskLevel::Medium
                        },
                    },
                    PolicyMode::FullAuto => PolicyDecision::Allow,
                };
            }
            GuiAction::KvmHidKey { keys, .. } => {
                if self.cfg.mode == PolicyMode::ObserveOnly {
                    return PolicyDecision::Deny {
                        reason: "USB HID injection is disabled in observe_only mode".to_string(),
                    };
                }
                let upper = keys.to_ascii_uppercase();
                let dangerous_combo = (upper.contains("CTRL")
                    && upper.contains("ALT")
                    && (upper.contains("DEL") || upper.contains("F")))
                    || (upper.contains("ALT") && upper.contains("F4"));
                if dangerous_combo {
                    return PolicyDecision::RequireApproval {
                        reason: format!("即将向目标主机发送高危物理组合键: {}", keys),
                        risk: RiskLevel::High,
                    };
                }
                return PolicyDecision::Allow;
            }
            GuiAction::KvmHidType { .. } | GuiAction::KvmHidMouse { .. } => {
                return match self.cfg.mode {
                    PolicyMode::ObserveOnly => PolicyDecision::Deny {
                        reason: "USB HID injection is disabled in observe_only mode".to_string(),
                    },
                    PolicyMode::SafeGui | PolicyMode::FullAuto => PolicyDecision::Allow,
                };
            }
            GuiAction::PilotRules {
                operation,
                package_name,
                ..
            } => {
                if self.cfg.mode == PolicyMode::ObserveOnly {
                    return PolicyDecision::Deny {
                        reason: "LSPilot rule changes are disabled in observe_only mode"
                            .to_string(),
                    };
                }
                if self.is_sensitive_pilot_target(package_name) {
                    return PolicyDecision::RequireApproval {
                        reason: format!(
                            "对高敏/支付/Root 管理应用（{}）下发 LSPilot Hook 规则（{}）需显式确认",
                            package_name, operation
                        ),
                        risk: RiskLevel::Critical,
                    };
                }
                return match self.cfg.mode {
                    PolicyMode::SafeGui => PolicyDecision::RequireApproval {
                        reason: format!(
                            "对应用 {} 下发 LSPilot 动态 Hook 规则（{}）",
                            package_name, operation
                        ),
                        risk: RiskLevel::High,
                    },
                    PolicyMode::FullAuto => PolicyDecision::Allow,
                    PolicyMode::ObserveOnly => unreachable!(),
                };
            }
            GuiAction::PilotDeployScript {
                package_name,
                script_id,
                java_source,
                ..
            } => {
                if let Some(violation) = audit_pilot_java_source(java_source) {
                    return PolicyDecision::Deny { reason: violation };
                }
                if self.cfg.mode == PolicyMode::ObserveOnly {
                    return PolicyDecision::Deny {
                        reason: "LSPilot dynamic script deployment is disabled in observe_only mode"
                            .to_string(),
                    };
                }
                if self.is_sensitive_pilot_target(package_name) {
                    return PolicyDecision::RequireApproval {
                        reason: format!(
                            "向高敏/支付/Root 管理应用（{}）热注入动态 DEX Hook 脚本「{}」需显式确认",
                            package_name, script_id
                        ),
                        risk: RiskLevel::Critical,
                    };
                }
                return match self.cfg.mode {
                    PolicyMode::SafeGui => PolicyDecision::RequireApproval {
                        reason: format!(
                            "编译并热部署 LSPilot 动态 DEX 脚本「{}」到应用 {}",
                            script_id, package_name
                        ),
                        risk: RiskLevel::High,
                    },
                    PolicyMode::FullAuto => PolicyDecision::Allow,
                    PolicyMode::ObserveOnly => unreachable!(),
                };
            }
            GuiAction::PilotScripts {
                operation,
                package_name,
                ..
            } => {
                if self.cfg.mode == PolicyMode::ObserveOnly {
                    return PolicyDecision::Deny {
                        reason: "LSPilot dynamic script modifications are disabled in observe_only mode"
                            .to_string(),
                    };
                }
                let op = operation.trim().to_ascii_lowercase();
                if op == "delete" || op == "clear" {
                    return PolicyDecision::Allow;
                }
                return match self.cfg.mode {
                    PolicyMode::SafeGui => PolicyDecision::RequireApproval {
                        reason: format!(
                            "对应用 {} 执行 LSPilot 脚本操作（{}）",
                            package_name, operation
                        ),
                        risk: RiskLevel::Medium,
                    },
                    PolicyMode::FullAuto => PolicyDecision::Allow,
                    PolicyMode::ObserveOnly => unreachable!(),
                };
            }
            _ => {}
        }

        if let GuiAction::VirtualDisplay { .. } = action {
            return match self.cfg.mode {
                PolicyMode::ObserveOnly => PolicyDecision::Deny {
                    reason: "creating or switching virtual displays is disabled in observe_only mode"
                        .to_string(),
                },
                PolicyMode::SafeGui | PolicyMode::FullAuto => PolicyDecision::Allow,
            };
        }

        // Skill cultivation / persistence guardrails (defends against prompt-injection poisoning)
        match action {
            GuiAction::SaveSkill {
                id,
                name,
                instructions,
                ..
            } => {
                if let Some(violation) = audit_skill_content(instructions) {
                    return PolicyDecision::Deny { reason: violation };
                }
                return match self.cfg.mode {
                    PolicyMode::ObserveOnly => PolicyDecision::Deny {
                        reason: "saving or mutating skills is disabled in observe_only mode"
                            .to_string(),
                    },
                    PolicyMode::SafeGui => PolicyDecision::RequireApproval {
                        reason: format!("保存/进化 Skill「{}」({})", name, id),
                        risk: RiskLevel::Medium,
                    },
                    PolicyMode::FullAuto => PolicyDecision::Allow,
                };
            }
            GuiAction::RecordSkillLesson {
                skill_id: _,
                lesson,
                ..
            } => {
                if let Some(violation) = audit_skill_content(lesson) {
                    return PolicyDecision::Deny { reason: violation };
                }
                return match self.cfg.mode {
                    PolicyMode::ObserveOnly => PolicyDecision::Deny {
                        reason: "recording skill lessons is disabled in observe_only mode"
                            .to_string(),
                    },
                    PolicyMode::SafeGui | PolicyMode::FullAuto => PolicyDecision::Allow,
                };
            }
            _ => {}
        }

        // Persistent device/app memory guardrails (defends against prompt-injection memory poisoning)
        match action {
            GuiAction::MemorySave { key, content, .. } => {
                if let Some(violation) = audit_persisted_text(content).or_else(|| audit_persisted_text(key)) {
                    return PolicyDecision::Deny { reason: violation };
                }
                return match self.cfg.mode {
                    PolicyMode::ObserveOnly => PolicyDecision::Deny {
                        reason: "saving memories is disabled in observe_only mode".to_string(),
                    },
                    PolicyMode::SafeGui | PolicyMode::FullAuto => PolicyDecision::Allow,
                };
            }
            GuiAction::MemoryDelete { .. } => {
                return match self.cfg.mode {
                    PolicyMode::ObserveOnly => PolicyDecision::Deny {
                        reason: "deleting memories is disabled in observe_only mode".to_string(),
                    },
                    PolicyMode::SafeGui | PolicyMode::FullAuto => PolicyDecision::Allow,
                };
            }
            GuiAction::MemoryConsolidate { dry_run, .. } => {
                return match self.cfg.mode {
                    PolicyMode::ObserveOnly if !*dry_run => PolicyDecision::Deny {
                        reason: "mutating memory consolidation is disabled in observe_only mode"
                            .to_string(),
                    },
                    _ => PolicyDecision::Allow,
                };
            }
            GuiAction::SchedulerUpsert {
                name,
                trigger_type,
                prompt,
                ..
            } => {
                if let Some(violation) = audit_persisted_text(prompt).or_else(|| audit_persisted_text(name)) {
                    return PolicyDecision::Deny { reason: violation };
                }
                return match self.cfg.mode {
                    PolicyMode::ObserveOnly => PolicyDecision::Deny {
                        reason: "creating or updating scheduled autonomy jobs is disabled in observe_only mode"
                            .to_string(),
                    },
                    PolicyMode::SafeGui => PolicyDecision::RequireApproval {
                        reason: format!(
                            "创建/更新主动定时或前哨任务「{}」(trigger={})",
                            name.trim(),
                            trigger_type.trim()
                        ),
                        risk: RiskLevel::Medium,
                    },
                    PolicyMode::FullAuto => PolicyDecision::Allow,
                };
            }
            GuiAction::SchedulerDelete { id } => {
                return match self.cfg.mode {
                    PolicyMode::ObserveOnly => PolicyDecision::Deny {
                        reason: "deleting scheduled jobs is disabled in observe_only mode"
                            .to_string(),
                    },
                    PolicyMode::SafeGui => PolicyDecision::RequireApproval {
                        reason: format!("删除主动定时任务 '{}'", id.trim()),
                        risk: RiskLevel::Medium,
                    },
                    PolicyMode::FullAuto => PolicyDecision::Allow,
                };
            }
            GuiAction::SchedulerToggle { id, enabled } => {
                return match self.cfg.mode {
                    PolicyMode::ObserveOnly => PolicyDecision::Deny {
                        reason: "toggling scheduled jobs is disabled in observe_only mode"
                            .to_string(),
                    },
                    PolicyMode::SafeGui => PolicyDecision::RequireApproval {
                        reason: format!(
                            "{}主动定时任务 '{}'",
                            if *enabled { "启用" } else { "暂停" },
                            id.trim()
                        ),
                        risk: RiskLevel::Medium,
                    },
                    PolicyMode::FullAuto => PolicyDecision::Allow,
                };
            }
            _ => {}
        }

        // Background Jobs, Subagents, and External MCP Clients
        match action {
            GuiAction::JobStart { .. } => {
                return match action.resolve_job_inner_action() {
                    Ok(inner) => self.evaluate(&inner, snap),
                    Err(reason) => PolicyDecision::Deny { reason },
                };
            }
            GuiAction::JobCancel { .. } => {
                return match self.cfg.mode {
                    PolicyMode::ObserveOnly => PolicyDecision::Deny {
                        reason: "cancelling background jobs is disabled in observe_only mode"
                            .to_string(),
                    },
                    PolicyMode::SafeGui | PolicyMode::FullAuto => PolicyDecision::Allow,
                };
            }
            GuiAction::DelegateSubagent { .. } => {
                return match self.cfg.mode {
                    PolicyMode::ObserveOnly => PolicyDecision::Deny {
                        reason: "delegating subagents is disabled in observe_only mode"
                            .to_string(),
                    },
                    PolicyMode::SafeGui | PolicyMode::FullAuto => PolicyDecision::Allow,
                };
            }
            GuiAction::McpCallTool {
                server_id,
                tool_name,
                ..
            } => {
                return match self.cfg.mode {
                    PolicyMode::ObserveOnly => PolicyDecision::Deny {
                        reason: "calling external MCP tools is disabled in observe_only mode"
                            .to_string(),
                    },
                    PolicyMode::SafeGui => PolicyDecision::RequireApproval {
                        reason: format!(
                            "调用外部 MCP 服务 '{}' 的工具 '{}'",
                            server_id, tool_name
                        ),
                        risk: RiskLevel::Medium,
                    },
                    PolicyMode::FullAuto => PolicyDecision::Allow,
                };
            }
            GuiAction::SshExec {
                host_id,
                command,
                purpose,
                ..
            } => {
                let clean_host = host_id.trim();
                let clean_cmd = command.trim();
                if clean_host.is_empty() || clean_cmd.is_empty() {
                    return PolicyDecision::Deny {
                        reason: "ssh_exec requires non-empty host_id and command".to_string(),
                    };
                }
                if let Some(reason) = audit_ssh_command(clean_cmd) {
                    return PolicyDecision::Deny { reason };
                }
                if self.cfg.mode == PolicyMode::ObserveOnly {
                    return PolicyDecision::Deny {
                        reason: "remote SSH execution is disabled in observe_only mode".to_string(),
                    };
                }
                let readonly = is_readonly_shell_command(clean_cmd);
                let priv_esc = has_privilege_escalation(clean_cmd);
                let human_purpose = purpose
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(|s| clip_chars(s, 140))
                    .unwrap_or_else(|| summarize_shell_fallback(clean_cmd, readonly));

                return match self.cfg.mode {
                    PolicyMode::ObserveOnly => unreachable!(),
                    PolicyMode::SafeGui => {
                        if readonly && !priv_esc {
                            PolicyDecision::RequireApproval {
                                reason: format!(
                                    "【SSH 只读诊断 · {}】{}\n静态检测：远程只读诊断命令，未发现写入或系统变更，可勾选本会话同类放行。",
                                    clean_host, human_purpose
                                ),
                                risk: RiskLevel::Low,
                            }
                        } else {
                            let risk = if priv_esc {
                                RiskLevel::Critical
                            } else {
                                RiskLevel::High
                            };
                            PolicyDecision::RequireApproval {
                                reason: format!(
                                    "【SSH 变更命令 · {}】{}\n静态检测：远程命令可能写入文件、变更服务或提权，需逐次人工确认。",
                                    clean_host, human_purpose
                                ),
                                risk,
                            }
                        }
                    }
                    PolicyMode::FullAuto => {
                        if priv_esc {
                            PolicyDecision::RequireApproval {
                                reason: format!(
                                    "【SSH 提权操作 · {}】{}\n静态检测：远程命令包含 sudo/doas/su 提权，全自动模式下仍需人工确认。",
                                    clean_host, human_purpose
                                ),
                                risk: RiskLevel::Critical,
                            }
                        } else {
                            PolicyDecision::Allow
                        }
                    }
                };
            }
            _ => {}
        }

        // Privacy-sensitive system readers
        match action {
            GuiAction::ReadNotifications { .. } => {
                return match self.cfg.mode {
                    PolicyMode::ObserveOnly => PolicyDecision::Deny {
                        reason: "reading private notifications disabled in observe_only mode"
                            .to_string(),
                    },
                    PolicyMode::SafeGui => PolicyDecision::RequireApproval {
                        reason: "读取系统通知栏内容（可能包含验证码或个人私密消息）".to_string(),
                        risk: RiskLevel::Medium,
                    },
                    PolicyMode::FullAuto => PolicyDecision::Allow,
                };
            }
            GuiAction::Clipboard { operation, .. } => {
                let is_get = operation.eq_ignore_ascii_case("get");
                return match self.cfg.mode {
                    PolicyMode::ObserveOnly => PolicyDecision::Deny {
                        reason: "clipboard access disabled in observe_only mode".to_string(),
                    },
                    PolicyMode::SafeGui if is_get => PolicyDecision::RequireApproval {
                        reason: "读取系统剪贴板内容（可能包含密码或隐私文本）".to_string(),
                        risk: RiskLevel::Medium,
                    },
                    PolicyMode::SafeGui | PolicyMode::FullAuto => PolicyDecision::Allow,
                };
            }
            GuiAction::CalendarListEvents { .. } => {
                if !self.cfg.allow_calendar_read {
                    return PolicyDecision::Deny {
                        reason: "calendar_list_events is disabled by policy.allow_calendar_read=false".to_string(),
                    };
                }
                return match self.cfg.mode {
                    PolicyMode::SafeGui => PolicyDecision::RequireApproval {
                        reason: "读取设备日历日程（只读，不修改日历）".to_string(),
                        risk: RiskLevel::Medium,
                    },
                    PolicyMode::ObserveOnly | PolicyMode::FullAuto => PolicyDecision::Allow,
                };
            }
            GuiAction::ContactsSearch { query, .. } => {
                if !self.cfg.allow_contacts_read {
                    return PolicyDecision::Deny {
                        reason: "contacts_search is disabled by policy.allow_contacts_read=false".to_string(),
                    };
                }
                if query.trim().is_empty() {
                    return PolicyDecision::Deny {
                        reason: "contacts_search requires a non-empty keyword query (bulk contact export is forbidden)".to_string(),
                    };
                }
                return match self.cfg.mode {
                    PolicyMode::SafeGui => PolicyDecision::RequireApproval {
                        reason: format!("按关键词 '{}' 查询通讯录（只读，最多 10 条）", query.trim()),
                        risk: RiskLevel::Medium,
                    },
                    PolicyMode::ObserveOnly | PolicyMode::FullAuto => PolicyDecision::Allow,
                };
            }
            GuiAction::LocalDocsSearch { subdir, .. } => {
                if !self.cfg.allow_local_docs_read {
                    return PolicyDecision::Deny {
                        reason: "local_docs_search is disabled by policy.allow_local_docs_read=false".to_string(),
                    };
                }
                if let Some(sd) = subdir.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
                    if let Some(msg) = mh_android::local_docs::is_forbidden_doc_path_syntax(sd) {
                        return PolicyDecision::Deny { reason: msg };
                    }
                    if !mh_android::local_docs::path_matches_allowlist_lexical(
                        sd,
                        &self.cfg.local_docs_allowlist,
                    ) {
                        return PolicyDecision::Deny {
                            reason: format!(
                                "access denied: '{}' is outside configured local_docs_allowlist",
                                sd
                            ),
                        };
                    }
                }
                return match self.cfg.mode {
                    PolicyMode::SafeGui => PolicyDecision::RequireApproval {
                        reason: "检索本机白名单文档目录（只读）".to_string(),
                        risk: RiskLevel::Medium,
                    },
                    PolicyMode::ObserveOnly | PolicyMode::FullAuto => PolicyDecision::Allow,
                };
            }
            GuiAction::LocalDocsRead { path, .. } => {
                if !self.cfg.allow_local_docs_read {
                    return PolicyDecision::Deny {
                        reason: "local_docs_read is disabled by policy.allow_local_docs_read=false".to_string(),
                    };
                }
                if let Some(msg) = mh_android::local_docs::is_forbidden_doc_path_syntax(path) {
                    return PolicyDecision::Deny { reason: msg };
                }
                if !mh_android::local_docs::path_matches_allowlist_lexical(
                    path,
                    &self.cfg.local_docs_allowlist,
                ) {
                    return PolicyDecision::Deny {
                        reason: format!(
                            "access denied: '{}' is outside configured local_docs_allowlist",
                            path.trim()
                        ),
                    };
                }
                return match self.cfg.mode {
                    PolicyMode::SafeGui => PolicyDecision::RequireApproval {
                        reason: format!("读取本机文档 '{}'（只读，受目录白名单保护）", path.trim()),
                        risk: RiskLevel::Medium,
                    },
                    PolicyMode::ObserveOnly | PolicyMode::FullAuto => PolicyDecision::Allow,
                };
            }
            _ => {}
        }

        // Typed geek KernelSU / GitHub tools have dedicated safety guardrails.
        match action {
            GuiAction::CreateKsuModule {
                service_sh,
                post_fs_data_sh,
                action_sh,
                ..
            } => {
                // Static security audit of generated boot scripts BEFORE packaging
                if let Some(violation) = audit_ksu_scripts(
                    service_sh.as_deref(),
                    post_fs_data_sh.as_deref(),
                    action_sh.as_deref(),
                ) {
                    return PolicyDecision::Deny { reason: violation };
                }
                return match self.cfg.mode {
                    PolicyMode::ObserveOnly => PolicyDecision::Deny {
                        reason: "module packaging disabled in observe_only mode".to_string(),
                    },
                    PolicyMode::SafeGui | PolicyMode::FullAuto => PolicyDecision::Allow,
                };
            }
            GuiAction::DownloadGithubRelease {
                repo,
                asset_pattern,
                ..
            } => {
                return match self.cfg.mode {
                    PolicyMode::ObserveOnly => PolicyDecision::Deny {
                        reason: "downloads disabled in observe_only mode".to_string(),
                    },
                    PolicyMode::SafeGui => PolicyDecision::RequireApproval {
                        reason: format!(
                            "从 GitHub 仓库 {} 下载最新 Release{}",
                            repo,
                            asset_pattern
                                .as_deref()
                                .filter(|s| !s.is_empty())
                                .map(|p| format!("（匹配 '{}'）", p))
                                .unwrap_or_default()
                        ),
                        risk: RiskLevel::Medium,
                    },
                    PolicyMode::FullAuto => PolicyDecision::Allow,
                };
            }
            GuiAction::KsuModule { operation, target } => {
                let op = operation.to_ascii_lowercase();
                let tgt = target.as_deref().unwrap_or("");
                return match self.cfg.mode {
                    PolicyMode::ObserveOnly => PolicyDecision::Deny {
                        reason: "KernelSU module changes disabled in observe_only mode".to_string(),
                    },
                    PolicyMode::SafeGui => PolicyDecision::RequireApproval {
                        reason: format!("KernelSU 模块操作: {} {}", op, tgt),
                        risk: if op == "install" || op == "uninstall" {
                            RiskLevel::Critical
                        } else {
                            RiskLevel::High
                        },
                    },
                    PolicyMode::FullAuto => {
                        // Flashing a module always requires explicit human approval even in FullAuto
                        if op == "install" {
                            PolicyDecision::RequireApproval {
                                reason: format!("刷入 KernelSU 模块需确认: {}", tgt),
                                risk: RiskLevel::Critical,
                            }
                        } else {
                            PolicyDecision::Allow
                        }
                    }
                };
            }
            _ => {}
        }

        // Sandboxed on-device Android app development tools (jailed to projects_dir / sdk_dir)
        match action {
            GuiAction::DevInitProject { .. }
            | GuiAction::DevWriteFile { .. }
            | GuiAction::DevEditFile { .. } => {
                return match self.cfg.mode {
                    PolicyMode::ObserveOnly => PolicyDecision::Deny {
                        reason: "project file creation/editing is disabled in observe_only mode"
                            .to_string(),
                    },
                    PolicyMode::SafeGui | PolicyMode::FullAuto => PolicyDecision::Allow,
                };
            }
            GuiAction::DevBuildApk {
                project_id,
                install,
                ..
            } => {
                return match self.cfg.mode {
                    PolicyMode::ObserveOnly => PolicyDecision::Deny {
                        reason: "APK compilation/installation is disabled in observe_only mode"
                            .to_string(),
                    },
                    PolicyMode::SafeGui if *install => PolicyDecision::RequireApproval {
                        reason: format!("编译并安装原生应用「{}」到本机", project_id),
                        risk: RiskLevel::Medium,
                    },
                    PolicyMode::SafeGui | PolicyMode::FullAuto => PolicyDecision::Allow,
                };
            }
            GuiAction::DevInstallSdk {
                repo,
                local_archive,
                ..
            } => {
                let src = local_archive
                    .as_deref()
                    .filter(|s| !s.trim().is_empty())
                    .or(repo.as_deref().filter(|s| !s.trim().is_empty()))
                    .unwrap_or("configured SDK source");
                return match self.cfg.mode {
                    PolicyMode::ObserveOnly => PolicyDecision::Deny {
                        reason: "SDK installation is disabled in observe_only mode".to_string(),
                    },
                    PolicyMode::SafeGui => PolicyDecision::RequireApproval {
                        reason: format!("下载并安装本地原生编译工具链（{}）", src),
                        risk: RiskLevel::High,
                    },
                    PolicyMode::FullAuto => PolicyDecision::Allow,
                };
            }
            _ => {}
        }

        // Shell commands always pass through the hardened anti-bypass denylist first (even in FullAuto).
        if let GuiAction::Shell {
            command,
            as_root,
            purpose,
        } = action
        {
            if let Some(reason) = audit_shell_command(command) {
                return PolicyDecision::Deny { reason };
            }
            let readonly = is_readonly_shell_command(command);
            let human_purpose = purpose
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(|s| clip_chars(s, 140))
                .unwrap_or_else(|| summarize_shell_fallback(command, readonly));

            return match self.cfg.mode {
                PolicyMode::ObserveOnly => PolicyDecision::Deny {
                    reason: "shell execution disabled in observe_only mode".to_string(),
                },
                PolicyMode::SafeGui => {
                    let (risk, reason) = match (*as_root, readonly) {
                        (false, true) => (
                            RiskLevel::Low,
                            format!(
                                "【只读探测】{}\n静态检测：普通 Shell 权限，仅包含只读查询，未发现写入或系统修改，可放心批准。",
                                human_purpose
                            ),
                        ),
                        (false, false) => (
                            RiskLevel::High,
                            format!(
                                "【自定义 Shell 命令】{}\n静态检测：普通 Shell 权限，可能写入文件或变更状态，请核对下方完整命令。",
                                human_purpose
                            ),
                        ),
                        (true, true) => (
                            RiskLevel::High,
                            format!(
                                "【Root 只读探测】{}\n静态检测：将以 Root 权限执行，虽仅检测到只读查询，仍建议核对下方命令。",
                                human_purpose
                            ),
                        ),
                        (true, false) => (
                            RiskLevel::Critical,
                            format!(
                                "【Root 变更操作】{}\n静态检测：将以 Root 权限执行且可能修改系统/文件，请务必仔细核对下方命令。",
                                human_purpose
                            ),
                        ),
                    };
                    PolicyDecision::RequireApproval { reason, risk }
                }
                PolicyMode::FullAuto => {
                    if *as_root {
                        let (risk, reason) = if readonly {
                            (
                                RiskLevel::High,
                                format!(
                                    "【Root 只读探测】{}\n静态检测：全自动模式下 Root 命令仍需确认；未发现写入操作，请核对下方命令。",
                                    human_purpose
                                ),
                            )
                        } else {
                            (
                                RiskLevel::Critical,
                                format!(
                                    "【Root 变更操作】{}\n静态检测：全自动模式下 Root 命令始终需确认，可能修改系统/文件，请仔细核对下方命令。",
                                    human_purpose
                                ),
                            )
                        };
                        PolicyDecision::RequireApproval { reason, risk }
                    } else {
                        PolicyDecision::Allow
                    }
                }
            };
        }

        if self.cfg.mode == PolicyMode::ObserveOnly {
            return PolicyDecision::Deny {
                reason: "mutating GUI actions are disabled in observe_only mode".to_string(),
            };
        }

        // OpenUri guardrails
        if let GuiAction::OpenUri { uri } = action {
            let lower = uri.trim().to_ascii_lowercase();
            if lower.starts_with("javascript:") || lower.starts_with("file:") {
                return PolicyDecision::Deny {
                    reason: format!("blocked unsafe URI scheme '{}'", uri),
                };
            }
            if self.cfg.mode == PolicyMode::SafeGui
                && SENSITIVE_URI_SCHEMES.iter().any(|s| lower.starts_with(s))
            {
                return PolicyDecision::RequireApproval {
                    reason: format!("打开敏感深度链接 URI 需确认: {}", uri),
                    risk: RiskLevel::High,
                };
            }
            return PolicyDecision::Allow;
        }

        // Check sensitive element / password interactions (active in SafeGui, and optionally in FullAuto)
        let enforce_sensitive_gui =
            self.cfg.mode == PolicyMode::SafeGui || self.cfg.full_auto_protect_payments;

        if enforce_sensitive_gui {
            match action {
                GuiAction::Tap { element_id, x, y }
                | GuiAction::DoubleTap { element_id, x, y }
                | GuiAction::LongPress {
                    element_id, x, y, ..
                } => {
                    let target_node = element_id
                        .and_then(|id| snap.find_node(id))
                        .or_else(|| x.zip(*y).and_then(|(nx, ny)| snap.find_node_at_norm(nx, ny)));

                    if let Some(node) = target_node {
                        let combined = format!(
                            "{} {} {}",
                            node.text, node.content_desc, node.resource_id
                        )
                        .to_lowercase();
                        if let Some(hit) = self.match_sensitive_keyword(&combined) {
                            return PolicyDecision::RequireApproval {
                                reason: format!(
                                    "即将点击敏感控件「{}」（命中关键词：{}），请确认",
                                    node.display_label(),
                                    hit
                                ),
                                risk: RiskLevel::High,
                            };
                        }
                        if node.password {
                            return PolicyDecision::RequireApproval {
                                reason: "即将操作密码输入框，请确认或手动接管输入".to_string(),
                                risk: RiskLevel::High,
                            };
                        }
                    }

                    if self.cfg.mode == PolicyMode::SafeGui
                        && self.is_sensitive_package(&snap.foreground_package)
                    {
                        return PolicyDecision::RequireApproval {
                            reason: format!(
                                "即将在高权限/敏感应用（{}）内执行点击，请确认",
                                snap.foreground_package
                            ),
                            risk: RiskLevel::High,
                        };
                    }
                }
                GuiAction::TypeText { .. } => {
                    if snap.nodes.iter().any(|n| n.focused && n.password) {
                        return PolicyDecision::RequireApproval {
                            reason: "当前焦点位于密码输入框，请确认是否允许输入或手动接管"
                                .to_string(),
                            risk: RiskLevel::High,
                        };
                    }
                }
                GuiAction::PressKey {
                    key: AndroidKey::Enter,
                } => {
                    if snap.nodes.iter().any(|n| n.focused && n.password) {
                        return PolicyDecision::RequireApproval {
                            reason: "即将在密码输入框内按回车提交，请确认".to_string(),
                            risk: RiskLevel::High,
                        };
                    }
                }
                _ => {}
            }
        }

        PolicyDecision::Allow
    }

    fn match_sensitive_keyword(&self, haystack_lower: &str) -> Option<String> {
        for kw in SENSITIVE_GUI_KEYWORDS {
            if haystack_lower.contains(&kw.to_lowercase()) {
                return Some((*kw).to_string());
            }
        }
        for kw in &self.cfg.extra_sensitive_keywords {
            if !kw.is_empty() && haystack_lower.contains(&kw.to_lowercase()) {
                return Some(kw.clone());
            }
        }
        None
    }

    fn is_sensitive_package(&self, pkg: &str) -> bool {
        SENSITIVE_PACKAGES
            .iter()
            .any(|p| p.eq_ignore_ascii_case(pkg))
            || self
                .cfg
                .extra_sensitive_packages
                .iter()
                .any(|p| p.eq_ignore_ascii_case(pkg))
    }

    fn is_sensitive_pilot_target(&self, pkg: &str) -> bool {
        if self.is_sensitive_package(pkg) {
            return true;
        }
        let lower = pkg.to_ascii_lowercase();
        [
            "alipay",
            "egame",
            "wallet",
            "bank",
            "unionpay",
            "paypal",
            "biometric",
            "keyguard",
            "systemui",
        ]
        .iter()
        .any(|kw| lower.contains(kw))
    }
}
