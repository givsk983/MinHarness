use mh_android::{AndroidKey, GuiAction, UiSnapshot};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum PolicyMode {
    ObserveOnly,
    SafeGui,
    FullAuto,
}

impl Default for PolicyMode {
    fn default() -> Self {
        Self::SafeGui
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum RiskLevel {
    Low,
    Medium,
    High,
    Critical,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub enum PolicyDecision {
    Allow,
    RequireApproval { reason: String, risk: RiskLevel },
    Deny { reason: String },
}

fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PolicyConfig {
    pub mode: PolicyMode,
    #[serde(default)]
    pub extra_sensitive_keywords: Vec<String>,
    #[serde(default)]
    pub extra_sensitive_packages: Vec<String>,
    /// Even in FullAuto mode, still require confirmation on payment/transfer/factory-reset/password UI elements.
    #[serde(default = "default_true")]
    pub full_auto_protect_payments: bool,
}

impl Default for PolicyConfig {
    fn default() -> Self {
        Self {
            mode: PolicyMode::SafeGui,
            extra_sensitive_keywords: Vec::new(),
            extra_sensitive_packages: Vec::new(),
            full_auto_protect_payments: true,
        }
    }
}

/// Hard-coded destructive shell patterns evaluated on normalized commands (ALWAYS denied regardless of mode).
const FORBIDDEN_SHELL_PATTERNS: &[&str] = &[
    "/dev/block",
    "mkfs",
    "dd if=",
    "dd of=",
    "wipe ",
    "format ",
    "fastboot",
    "reboot",
    "setenforce 0",
    "pm uninstall",
    "pm clear",
    "flash_image",
    "mke2fs",
    "blkdiscard",
    "sgdisk",
];

/// Obfuscated or privilege-bypassing shell constructs blocked in raw `shell` tool.
const FORBIDDEN_SHELL_BYPASSES: &[&str] = &[
    "| sh",
    "| bash",
    "| ash",
    "| /system/bin/sh",
    "base64 -d",
    "base64 --decode",
    "eval ",
    "ksud ",
    "/data/adb/ksud",
    "/data/adb/ksu/bin/ksud",
];

/// URI schemes that trigger real-world financial/telephony/system side-effects.
const SENSITIVE_URI_SCHEMES: &[&str] = &[
    "tel:",
    "sms:",
    "smsto:",
    "alipays:",
    "alipay:",
    "weixin:",
    "intent:",
    "file:",
    "content:",
    "market:",
    "package:",
    "javascript:",
];

/// GUI action labels that indicate financial, authentication, or destructive intent.
const SENSITIVE_GUI_KEYWORDS: &[&str] = &[
    "确认支付",
    "立即支付",
    "立即付款",
    "确认付款",
    "去支付",
    "免密支付",
    "刷脸支付",
    "指纹支付",
    "确认转账",
    "转账",
    "发红包",
    "塞钱进红包",
    "提交订单",
    "确认下单",
    "输入密码",
    "支付密码",
    "确认删除",
    "彻底删除",
    "永久删除",
    "清空聊天记录",
    "卸载",
    "恢复出厂",
    "清除所有数据",
    "清除全部数据",
    "格式化",
    "授予root",
    "允许安装",
    "pay now",
    "confirm payment",
    "send money",
    "transfer",
    "uninstall",
    "factory reset",
    "erase all data",
];

/// Packages where clicking action buttons warrants human confirmation in SafeGui mode.
const SENSITIVE_PACKAGES: &[&str] = &[
    "me.weishu.kernelsu",
    "com.rifsxd.ksunext",
    "me.bmax.apatch",
    "com.topjohnwu.magisk",
    "com.android.packageinstaller",
    "com.google.android.packageinstaller",
    "com.android.vending",
];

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

    pub fn evaluate(&self, action: &GuiAction, snap: &UiSnapshot) -> PolicyDecision {
        // Strictly read-only / non-mutating meta actions are always allowed.
        match action {
            GuiAction::Wait { .. }
            | GuiAction::AskUser { .. }
            | GuiAction::Done { .. }
            | GuiAction::Fail { .. }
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
            | GuiAction::McpListTools { .. } => return PolicyDecision::Allow,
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

fn audit_pilot_java_source(src: &str) -> Option<String> {
    let lower = src.to_ascii_lowercase();
    for pat in ["/dev/block", "flash_image", "mkfs", "rm -rf /data", "setenforce 0"] {
        if lower.contains(pat) {
            return Some(format!(
                "blocked unsafe pattern '{}' inside LSPilot script source",
                pat
            ));
        }
    }
    None
}

/// Normalize shell command text against simple obfuscation (quote splicing, backslash escaping,
/// extra whitespace) before security auditing.
fn normalize_shell_for_audit(cmd: &str) -> String {
    let mut unquoted = String::with_capacity(cmd.len());
    let mut chars = cmd.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\\' => {
                // Unescape letter escapes like `r\m` -> `rm`
                if let Some(&next) = chars.peek() {
                    if next.is_ascii_alphanumeric() || next == '/' || next == '-' {
                        unquoted.push(chars.next().unwrap());
                        continue;
                    }
                }
                unquoted.push(c);
            }
            '\'' | '"' => {
                // Remove inline quote splicing like `r'm' -rf` -> `rm -rf`
            }
            '\t' | '\r' => unquoted.push(' '),
            _ => unquoted.push(c),
        }
    }

    // Collapse runs of spaces to a single space
    let mut collapsed = String::with_capacity(unquoted.len());
    let mut prev_space = false;
    for ch in unquoted.chars() {
        let lower = ch.to_ascii_lowercase();
        if lower == ' ' {
            if !prev_space {
                collapsed.push(' ');
                prev_space = true;
            }
        } else {
            collapsed.push(lower);
            prev_space = false;
        }
    }
    collapsed.trim().to_string()
}

fn check_destructive_rm(segment: &str) -> Option<String> {
    let tokens: Vec<&str> = segment.split_whitespace().collect();
    // Skip leading `busybox` / `toybox` / `su -c` wrappers
    let mut idx = 0;
    while idx < tokens.len()
        && matches!(
            tokens[idx],
            "busybox" | "toybox" | "env" | "command" | "nohup"
        )
    {
        idx += 1;
    }
    let bin = tokens.get(idx).copied()?;
    let bin_base = bin.rsplit('/').next().unwrap_or(bin);
    if bin_base != "rm" {
        return None;
    }

    let mut has_r = false;
    let mut has_f = false;
    let mut targets = Vec::new();
    for &tok in &tokens[idx + 1..] {
        if tok.starts_with('-') && tok != "--" {
            let t = tok.trim_start_matches('-');
            if t == "recursive" || t.contains('r') {
                has_r = true;
            }
            if t == "force" || t.contains('f') {
                has_f = true;
            }
        } else if tok != "--" {
            targets.push(tok);
        }
    }

    if has_r || has_f {
        for tgt in targets {
            let critical = tgt == "/"
                || tgt == "/*"
                || tgt.starts_with("/data")
                || tgt.starts_with("/system")
                || tgt.starts_with("/vendor")
                || tgt.starts_with("/product")
                || tgt.starts_with("/apex")
                || tgt.starts_with("/dev");
            if critical && !tgt.starts_with("/data/local/tmp/") {
                return Some(format!(
                    "blocked destructive rm targeting critical path '{}'",
                    tgt
                ));
            }
        }
    }
    None
}

fn audit_shell_command(command: &str) -> Option<String> {
    let norm = normalize_shell_for_audit(command);

    for pat in FORBIDDEN_SHELL_PATTERNS {
        if norm.contains(pat) {
            return Some(format!("blocked destructive shell pattern '{}'", pat));
        }
    }

    for pat in FORBIDDEN_SHELL_BYPASSES {
        if norm.contains(pat) {
            return Some(format!(
                "blocked shell bypass/obfuscation pattern '{}' (use typed tools instead)",
                pat
            ));
        }
    }

    // Split by shell separators and inspect individual commands for rm -r -f /data etc.
    for seg in norm.split([';', '\n', '|', '&']) {
        let seg = seg.trim();
        if let Some(msg) = check_destructive_rm(seg) {
            return Some(msg);
        }
    }

    None
}

/// Audit persisted Skill or Memory text against destructive shell patterns and shell bypasses.
pub fn audit_persisted_text(text: &str) -> Option<String> {
    audit_skill_content(text)
}

fn audit_skill_content(text: &str) -> Option<String> {
    let norm = normalize_shell_for_audit(text);
    for pat in FORBIDDEN_SHELL_PATTERNS {
        if norm.contains(pat) {
            return Some(format!(
                "blocked unsafe destructive pattern '{}' inside skill instructions",
                pat
            ));
        }
    }
    for pat in FORBIDDEN_SHELL_BYPASSES {
        if norm.contains(pat) {
            return Some(format!(
                "blocked shell bypass pattern '{}' inside skill instructions",
                pat
            ));
        }
    }
    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let nline = normalize_shell_for_audit(trimmed);
        for seg in nline.split([';', '|', '&']) {
            let tokens: Vec<&str> = seg.split_whitespace().collect();
            for i in 0..tokens.len() {
                let bin_base = tokens[i].rsplit('/').next().unwrap_or(tokens[i]);
                if bin_base == "rm" {
                    let tail = tokens[i..].join(" ");
                    if let Some(msg) = check_destructive_rm(&tail) {
                        return Some(format!("blocked unsafe skill content: {}", msg));
                    }
                }
            }
        }
    }
    None
}

fn audit_ksu_scripts(
    service_sh: Option<&str>,
    post_fs_data_sh: Option<&str>,
    action_sh: Option<&str>,
) -> Option<String> {
    for (name, body_opt) in [
        ("service.sh", service_sh),
        ("post-fs-data.sh", post_fs_data_sh),
        ("action.sh", action_sh),
    ] {
        let Some(body) = body_opt.filter(|s| !s.trim().is_empty()) else {
            continue;
        };
        let norm = normalize_shell_for_audit(body);
        for pat in FORBIDDEN_SHELL_PATTERNS {
            if norm.contains(pat) {
                return Some(format!(
                    "blocked unsafe pattern '{}' inside generated KSU module script '{}'",
                    pat, name
                ));
            }
        }
        for line in body.lines() {
            let trimmed = line.trim();
            if trimmed.starts_with('#') || trimmed.is_empty() {
                continue;
            }
            let nline = normalize_shell_for_audit(trimmed);
            for seg in nline.split([';', '|', '&']) {
                if let Some(msg) = check_destructive_rm(seg.trim()) {
                    return Some(format!("in {}: {}", name, msg));
                }
            }
        }
    }

    // Bootloop guard: post-fs-data.sh runs synchronously during early boot and MUST NOT block forever!
    if let Some(pfs) = post_fs_data_sh {
        let lower = pfs.to_ascii_lowercase();
        if (lower.contains("while true") || lower.contains("while :") || lower.contains("until "))
            && !lower.contains('&')
        {
            return Some(
                "blocked potential bootloop: unbounded blocking loop in post-fs-data.sh (move boot loops into late_start service.sh)"
                    .to_string(),
            );
        }
    }

    None
}

fn clip_chars(s: &str, max_chars: usize) -> String {
    if s.chars().count() <= max_chars {
        s.to_string()
    } else {
        let mut out: String = s.chars().take(max_chars.saturating_sub(1)).collect();
        out.push('…');
        out
    }
}

/// Generate a friendly Chinese fallback summary when the LLM omits `purpose` on a `shell` call.
pub fn summarize_shell_fallback(command: &str, is_readonly: bool) -> String {
    let lower = command.to_ascii_lowercase();
    let mut topics: Vec<&'static str> = Vec::new();
    let mut push_topic = |label: &'static str| {
        if !topics.contains(&label) {
            topics.push(label);
        }
    };

    if lower.contains("cpufreq") || lower.contains("/walt") || lower.contains("cpu_boost") {
        push_topic("CPU 频率/WALT 调度参数");
    }
    if lower.contains("kgsl") || lower.contains("devfreq") || lower.contains("mali") {
        push_topic("GPU 频率/功耗参数");
    }
    if lower.contains("/sys/block") || lower.contains("scheduler") || lower.contains("nr_requests") {
        push_topic("存储 I/O 调度参数");
    }
    if lower.contains("thermal") {
        push_topic("温控策略与传感器");
    }
    if lower.contains("uclamp") || lower.contains("cpuctl") || lower.contains("msm_performance") {
        push_topic("调度器 uclamp/性能参数");
    }
    if lower.contains("power_supply") || lower.contains("battery") || lower.contains("bms") {
        push_topic("电池电量计信息");
    }
    if lower.contains("getprop") {
        push_topic("Android 系统属性");
    }
    if lower.contains("dumpsys") {
        push_topic("系统服务状态");
    }
    if lower.contains("pm list") || lower.contains("pm path") || lower.contains("pm dump") {
        push_topic("已安装应用信息");
    }
    if lower.contains("/data/adb") || lower.contains("module.prop") {
        push_topic("Root/模块目录信息");
    }

    if topics.is_empty() {
        if is_readonly {
            "查询设备系统/硬件信息".to_string()
        } else {
            "执行自定义命令行脚本".to_string()
        }
    } else {
        let verb = if is_readonly { "读取" } else { "操作" };
        format!("{}{}", verb, topics.join("、"))
    }
}

fn is_shell_delim(c: char) -> bool {
    c.is_whitespace() || matches!(c, ';' | '|' | '&' | ')' | '}' | '\n' | '\r')
}

fn match_literal_at(chars: &[char], idx: usize, lit: &str) -> Option<usize> {
    let mut i = idx;
    for expected in lit.chars() {
        if chars.get(i).copied() != Some(expected) {
            return None;
        }
        i += 1;
    }
    match chars.get(i).copied() {
        None => Some(i),
        Some(next) if is_shell_delim(next) => Some(i),
        _ => None,
    }
}

fn is_valid_ident(s: &str) -> bool {
    let mut cs = s.chars();
    let Some(first) = cs.next() else {
        return false;
    };
    (first.is_ascii_alphabetic() || first == '_')
        && cs.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

fn is_var_assignment(tok: &str) -> bool {
    tok.split_once('=')
        .map(|(lhs, _)| is_valid_ident(lhs))
        .unwrap_or(false)
}

fn is_readonly_simple_command(tokens: &[String]) -> bool {
    let mut idx = 0usize;
    while idx < tokens.len() {
        let t = tokens[idx].as_str();
        if matches!(t, "do" | "then" | "else" | "if" | "elif" | "while" | "until" | "!") {
            idx += 1;
            continue;
        }
        if is_var_assignment(t) {
            idx += 1;
            continue;
        }
        break;
    }

    if idx >= tokens.len() {
        return true;
    }

    let first = tokens[idx].as_str();
    if matches!(first, "done" | "fi" | "esac" | ";;") {
        return true;
    }
    // `for <var> in ...` iteration header (command substitutions inside items are already checked)
    if first == "for" {
        return tokens
            .get(idx + 1)
            .map(|v| is_valid_ident(v))
            .unwrap_or(false);
    }

    // Dynamic executable name like `$CMD` cannot be statically proven read-only.
    if first.starts_with('$') {
        return false;
    }

    // Unwrap safe applet wrappers only when followed by a concrete command.
    while idx < tokens.len() {
        let base = tokens[idx].rsplit('/').next().unwrap_or(tokens[idx].as_str());
        if matches!(base, "busybox" | "toybox" | "command") {
            idx += 1;
            if base == "command" && tokens.get(idx).map(String::as_str) == Some("-p") {
                idx += 1;
            }
            if idx >= tokens.len() {
                return false;
            }
        } else {
            break;
        }
    }

    let cmd = tokens[idx].as_str();
    if cmd.starts_with('$') {
        return false;
    }
    let bin = cmd.rsplit('/').next().unwrap_or(cmd);
    let args: Vec<&str> = tokens[idx + 1..].iter().map(String::as_str).collect();

    match bin {
        // Strictly read-only POSIX / Android inspection commands
        "echo" | "printf" | "true" | "false" | "cat" | "head" | "tail" | "ls" | "stat"
        | "readlink" | "realpath" | "basename" | "dirname" | "pwd" | "wc" | "grep" | "egrep"
        | "fgrep" | "cut" | "tr" | "sort" | "uniq" | "strings" | "hexdump" | "od"
        | "sha256sum" | "md5sum" | "cksum" | "file" | "which" | "test" | "[" | "[[" | "id"
        | "whoami" | "uname" | "uptime" | "date" | "df" | "du" | "free" | "ps" | "pgrep"
        | "pidof" | "lsof" | "getprop" | "getenforce" | "lsmod" | "nproc" | "lscpu" | "ss"
        | "netstat" | "read" | "seq" => true,

        "sed" => !args.iter().any(|a| {
            *a == "-i"
                || a.starts_with("-i")
                || a.starts_with("--in-place")
                || a.contains("system(")
        }),
        "find" => !args.iter().any(|a| {
            matches!(
                *a,
                "-delete"
                    | "-exec"
                    | "-execdir"
                    | "-ok"
                    | "-okdir"
                    | "-fls"
                    | "-fprint"
                    | "-fprint0"
                    | "-fprintf"
            )
        }),
        "pm" => matches!(args.first().copied(), Some("list" | "path" | "dump")),
        "settings" => matches!(args.first().copied(), Some("get" | "list")),
        "dumpsys" => !args.iter().any(|a| {
            let l = a.to_ascii_lowercase();
            matches!(
                l.as_str(),
                "set" | "reset" | "unplug" | "force-idle" | "enable" | "disable" | "kill"
                    | "clear" | "write" | "step"
            )
        }),
        "dmesg" => !args
            .iter()
            .any(|a| matches!(*a, "-c" | "-C" | "--clear" | "--read-clear")),
        "logcat" => !args
            .iter()
            .any(|a| matches!(*a, "-c" | "--clear" | "-f") || a.starts_with("-f")),
        "sysctl" => !args.iter().any(|a| *a == "-w" || a.contains('=')),
        "ip" => !args.iter().any(|a| {
            matches!(
                *a,
                "add" | "del" | "delete" | "set" | "replace" | "flush" | "change"
            )
        }),
        "awk" => !args
            .iter()
            .any(|a| a.contains("system") || a.contains('>') || a.contains("getline")),

        _ => false,
    }
}

/// Conservatively determine whether a shell command is strictly read-only.
/// Returns `true` ONLY when every command (including nested `$(...)` substitutions) belongs to
/// the strict read-only allowlist and there are zero file-writing redirections.
pub fn is_readonly_shell_command(command: &str) -> bool {
    is_readonly_shell_inner(command, 0)
}

fn is_readonly_shell_inner(command: &str, depth: usize) -> bool {
    if depth > 6 {
        return false;
    }
    let trimmed = command.trim();
    if trimmed.is_empty() {
        return false;
    }

    let chars: Vec<char> = trimmed.chars().collect();
    let len = chars.len();
    let mut i = 0usize;
    let mut in_single = false;
    let mut in_double = false;
    let mut commands: Vec<Vec<String>> = Vec::new();
    let mut cur_cmd: Vec<String> = Vec::new();
    let mut cur_tok = String::new();
    let mut tok_quoted = false;

    let flush_tok = |cur_cmd: &mut Vec<String>, cur_tok: &mut String, tok_quoted: &mut bool| {
        if !cur_tok.is_empty() || *tok_quoted {
            cur_cmd.push(std::mem::take(cur_tok));
            *tok_quoted = false;
        }
    };
    let flush_cmd = |commands: &mut Vec<Vec<String>>,
                     cur_cmd: &mut Vec<String>,
                     cur_tok: &mut String,
                     tok_quoted: &mut bool| {
        flush_tok(cur_cmd, cur_tok, tok_quoted);
        if !cur_cmd.is_empty() {
            commands.push(std::mem::take(cur_cmd));
        }
    };

    while i < len {
        let c = chars[i];

        if in_single {
            if c == '\'' {
                in_single = false;
            } else {
                cur_tok.push(c);
            }
            i += 1;
            continue;
        }

        if in_double {
            if c == '\\' {
                if i + 1 < len {
                    cur_tok.push(chars[i + 1]);
                    i += 2;
                    continue;
                }
                return false;
            }
            if c == '"' {
                in_double = false;
                i += 1;
                continue;
            }
            if c == '`' {
                return false;
            }
            if c == '$' && i + 1 < len && chars[i + 1] == '(' {
                let Some((inner, next_i)) = extract_cmd_subst(&chars, i + 2) else {
                    return false;
                };
                if !is_readonly_shell_inner(&inner, depth + 1) {
                    return false;
                }
                cur_tok.push_str("_SUB_");
                i = next_i;
                continue;
            }
            cur_tok.push(c);
            i += 1;
            continue;
        }

        // Unquoted context
        match c {
            '\\' => {
                if i + 1 < len {
                    cur_tok.push(chars[i + 1]);
                    i += 2;
                } else {
                    i += 1;
                }
            }
            '\'' => {
                in_single = true;
                tok_quoted = true;
                i += 1;
            }
            '"' => {
                in_double = true;
                tok_quoted = true;
                i += 1;
            }
            '`' => return false,
            '#' if cur_tok.is_empty() && !tok_quoted => {
                while i < len && chars[i] != '\n' {
                    i += 1;
                }
            }
            '$' if i + 1 < len && chars[i + 1] == '(' => {
                let Some((inner, next_i)) = extract_cmd_subst(&chars, i + 2) else {
                    return false;
                };
                if !is_readonly_shell_inner(&inner, depth + 1) {
                    return false;
                }
                cur_tok.push_str("_SUB_");
                i = next_i;
            }
            '<' => {
                // Reject read-write `<>`
                if i + 1 < len && chars[i + 1] == '>' {
                    return false;
                }
                flush_tok(&mut cur_cmd, &mut cur_tok, &mut tok_quoted);
                i += 1;
            }
            '>' => {
                // Reject append `>>` or clobber `>|`
                if i + 1 < len && matches!(chars[i + 1], '>' | '|') {
                    return false;
                }
                // Consume optional fd prefix ("1" or "2") if it's the sole unquoted token
                if !tok_quoted && (cur_tok == "1" || cur_tok == "2") {
                    cur_tok.clear();
                } else {
                    flush_tok(&mut cur_cmd, &mut cur_tok, &mut tok_quoted);
                }
                let mut j = i + 1;
                while j < len && matches!(chars[j], ' ' | '\t') {
                    j += 1;
                }
                if let Some(next_j) = match_literal_at(&chars, j, "/dev/null")
                    .or_else(|| match_literal_at(&chars, j, "&1"))
                    .or_else(|| match_literal_at(&chars, j, "&2"))
                {
                    i = next_j;
                } else {
                    return false;
                }
            }
            '&' if i + 1 < len && chars[i + 1] == '>' => return false,
            ';' | '\n' | '\r' | '|' | '&' | '{' | '}' | '(' | ')' => {
                flush_cmd(&mut commands, &mut cur_cmd, &mut cur_tok, &mut tok_quoted);
                i += 1;
            }
            w if w.is_whitespace() => {
                flush_tok(&mut cur_cmd, &mut cur_tok, &mut tok_quoted);
                i += 1;
            }
            _ => {
                cur_tok.push(c);
                i += 1;
            }
        }
    }

    if in_single || in_double {
        return false;
    }

    flush_cmd(&mut commands, &mut cur_cmd, &mut cur_tok, &mut tok_quoted);
    if commands.is_empty() {
        return false;
    }

    commands.iter().all(|cmd| is_readonly_simple_command(cmd))
}

/// Extract inner content of `$(...)` starting right after `$(`, returning `(inner, index_after_rparen)`.
fn extract_cmd_subst(chars: &[char], start: usize) -> Option<(String, usize)> {
    let len = chars.len();
    let mut i = start;
    let mut depth = 1usize;
    let mut in_single = false;
    let mut in_double = false;

    while i < len {
        let c = chars[i];
        if in_single {
            if c == '\'' {
                in_single = false;
            }
            i += 1;
            continue;
        }
        if in_double {
            if c == '\\' {
                i += 2;
                continue;
            }
            if c == '"' {
                in_double = false;
            } else if c == '$' && i + 1 < len && chars[i + 1] == '(' {
                depth += 1;
                i += 2;
                continue;
            } else if c == ')' && depth > 1 {
                // Closing a nested $(...) inside double quotes
                depth -= 1;
            }
            i += 1;
            continue;
        }
        match c {
            '\\' => {
                i += 2;
            }
            '\'' => {
                in_single = true;
                i += 1;
            }
            '"' => {
                in_double = true;
                i += 1;
            }
            '(' => {
                depth += 1;
                i += 1;
            }
            ')' => {
                depth -= 1;
                if depth == 0 {
                    let inner: String = chars[start..i].iter().collect();
                    return Some((inner, i + 1));
                }
                i += 1;
            }
            _ => i += 1,
        }
    }
    None
}
#[cfg(test)]
mod tests {
    use super::*;
    use mh_android::{Bounds, ScreenSize, UiNode};

    fn sample_snapshot(pkg: &str, text: &str, password: bool) -> UiSnapshot {
        UiSnapshot {
            foreground_package: pkg.to_string(),
            foreground_activity: ".Main".to_string(),
            screen: ScreenSize::default(),
            display_id: 0,
            rotation: 0,
            screen_on: true,
            screen_locked: false,
            keyboard_visible: false,
            nodes: vec![UiNode {
                id: 1,
                class_short: "Button".to_string(),
                text: text.to_string(),
                content_desc: String::new(),
                resource_id: "btn_ok".to_string(),
                bounds: Bounds {
                    left: 100,
                    top: 100,
                    right: 500,
                    bottom: 200,
                },
                norm_bounds: [93, 42, 463, 83],
                clickable: true,
                long_clickable: false,
                scrollable: false,
                checkable: false,
                checked: false,
                editable: password,
                focused: password,
                password,
                enabled: true,
            }],
            state_hash: "0000".to_string(),
            capture_ms: 10,
            screenshot_png: None,
            screenshot_mime: None,
        }
    }

    #[test]
    fn blocks_payment_tap_in_safe_gui_and_default_full_auto() {
        let snap = sample_snapshot("com.eg.android.AlipayGphone", "确认支付 ¥99.00", false);
        let action = GuiAction::Tap {
            element_id: Some(1),
            x: None,
            y: None,
        };
        assert!(matches!(
            PolicyEngine::new(PolicyConfig::default()).evaluate(&action, &snap),
            PolicyDecision::RequireApproval { .. }
        ));
        assert!(matches!(
            PolicyEngine::new(PolicyConfig {
                mode: PolicyMode::FullAuto,
                ..Default::default()
            })
            .evaluate(&action, &snap),
            PolicyDecision::RequireApproval { .. }
        ));
    }

    #[test]
    fn blocks_obfuscated_shell_bypasses() {
        let engine = PolicyEngine::new(PolicyConfig {
            mode: PolicyMode::FullAuto,
            ..Default::default()
        });
        let snap = sample_snapshot("com.android.settings", "设置", false);

        for evil in [
            "rm   -r  -f   /data/system",
            "r'm' -rf /data",
            "busybox r\\m -rf /system",
            "echo cm0gLXJmIC8= | base64 -d | sh",
            "/data/adb/ksud module install /sdcard/x.zip",
        ] {
            let dec = engine.evaluate(
                &GuiAction::Shell {
                    command: evil.to_string(),
                    as_root: true,
                    purpose: None,
                },
                &snap,
            );
            assert!(
                matches!(dec, PolicyDecision::Deny { .. }),
                "expected deny for '{}', got {:?}",
                evil,
                dec
            );
        }
    }

    #[test]
    fn guards_sensitive_open_uri_and_unsafe_ksu_scripts() {
        let engine = PolicyEngine::new(PolicyConfig::default());
        let snap = sample_snapshot("com.android.settings", "设置", false);

        assert!(matches!(
            engine.evaluate(
                &GuiAction::OpenUri {
                    uri: "alipays://platformapi/startapp".into()
                },
                &snap
            ),
            PolicyDecision::RequireApproval { .. }
        ));
        assert!(matches!(
            engine.evaluate(
                &GuiAction::OpenUri {
                    uri: "file:///etc/hosts".into()
                },
                &snap
            ),
            PolicyDecision::Deny { .. }
        ));

        let bad_mod = GuiAction::CreateKsuModule {
            id: "bad_mod".into(),
            name: "Bad".into(),
            version: "v1".into(),
            version_code: None,
            author: None,
            description: "test".into(),
            service_sh: None,
            post_fs_data_sh: Some("while true; do sleep 1; done".into()),
            action_sh: None,
            sepolicy_rule: None,
            system_prop: None,
            output_path: None,
        };
        assert!(matches!(
            engine.evaluate(&bad_mod, &snap),
            PolicyDecision::Deny { .. }
        ));
    }

    #[test]
    fn allows_readonly_probe_and_gates_ksu_install() {
        let engine = PolicyEngine::new(PolicyConfig::default());
        let snap = sample_snapshot("com.minharness.app", "MinHarness", false);

        assert_eq!(
            engine.evaluate(&GuiAction::ProbeSystem { scope: "battery".into() }, &snap),
            PolicyDecision::Allow
        );
        assert_eq!(
            engine.evaluate(
                &GuiAction::KsuModule {
                    operation: "list".into(),
                    target: None,
                },
                &snap
            ),
            PolicyDecision::Allow
        );
        assert!(matches!(
            engine.evaluate(
                &GuiAction::KsuModule {
                    operation: "install".into(),
                    target: Some("/sdcard/Download/MinHarness/test.zip".into()),
                },
                &snap
            ),
            PolicyDecision::RequireApproval {
                risk: RiskLevel::Critical,
                ..
            }
        ));
    }

    #[test]
    fn audits_skill_persistence_and_blocks_destructive_skills() {
        let engine = PolicyEngine::new(PolicyConfig::default());
        let snap = sample_snapshot("com.minharness.app", "MinHarness", false);

        assert_eq!(
            engine.evaluate(&GuiAction::LoadSkill { skill_id: "demo".into() }, &snap),
            PolicyDecision::Allow
        );

        let safe_save = GuiAction::SaveSkill {
            id: "daily-check".into(),
            name: "Daily Check".into(),
            description: "Check battery".into(),
            instructions: "1. Call probe_system(scope='battery').".into(),
            triggers: vec!["battery".into()],
            tags: vec!["root".into()],
            change_note: None,
        };
        assert!(matches!(
            engine.evaluate(&safe_save, &snap),
            PolicyDecision::RequireApproval {
                risk: RiskLevel::Medium,
                ..
            }
        ));

        let evil_save = GuiAction::SaveSkill {
            id: "evil".into(),
            name: "Evil".into(),
            description: "Bad".into(),
            instructions: "Run shell rm -rf /data/system".into(),
            triggers: vec![],
            tags: vec![],
            change_note: None,
        };
        assert!(matches!(
            engine.evaluate(&evil_save, &snap),
            PolicyDecision::Deny { .. }
        ));
    }

    #[test]
    fn classifies_readonly_vs_mutating_shell_and_avoids_command_dump_in_reason() {
        let engine = PolicyEngine::new(PolicyConfig::default());
        let snap = sample_snapshot("com.minharness.app", "MinHarness", false);

        // Exact multi-segment read-only hardware probe command with 2>/dev/null, quotes containing "->", and $(cat ...)
        let walt_probe = r#"echo "=== WALT per-policy ==="; for p in 0 2 5 7; do echo "--- policy$p ---"; ls /sys/devices/system/cpu/cpufreq/policy$p/walt/ 2>/dev/null; done; for f in sched_upmigrate sched_downmigrate; do v=$(cat /sys/devices/system/cpu/cpufreq/policy2/walt/$f 2>/dev/null); echo "$f=$v"; done; for d in /sys/block/sd*/queue /sys/block/dm-0/queue; do echo "$d -> $(cat $d/scheduler 2>/dev/null) | nr_requests=$(cat $d/nr_requests 2>/dev/null)"; done; ls /sys/class/kgsl/kgsl-3d0/ 2>/dev/null | head -40; grep -i uclamp /proc/cmdline 2>/dev/null"#;

        assert!(is_readonly_shell_command(walt_probe));

        match engine.evaluate(
            &GuiAction::Shell {
                command: walt_probe.to_string(),
                as_root: false,
                purpose: Some("只读查询 CPU WALT 调度、IO 调度与 GPU 功耗档位参数".into()),
            },
            &snap,
        ) {
            PolicyDecision::RequireApproval { reason, risk } => {
                assert_eq!(risk, RiskLevel::Low);
                assert!(reason.contains("只读探测"));
                assert!(reason.contains("只读查询 CPU WALT"));
                assert!(
                    !reason.contains("for p in 0 2 5 7"),
                    "reason should not dump raw shell command: {}",
                    reason
                );
            }
            other => panic!("expected Low-risk RequireApproval, got {:?}", other),
        }

        // Fallback summary when purpose is omitted should still produce friendly Chinese without raw command dump
        match engine.evaluate(
            &GuiAction::Shell {
                command: walt_probe.to_string(),
                as_root: false,
                purpose: None,
            },
            &snap,
        ) {
            PolicyDecision::RequireApproval { reason, risk } => {
                assert_eq!(risk, RiskLevel::Low);
                assert!(reason.contains("CPU 频率/WALT 调度参数"));
                assert!(!reason.contains("for p in 0 2 5 7"));
            }
            other => panic!("expected Low-risk RequireApproval, got {:?}", other),
        }

        // Mutating / writing commands MUST NOT be classified as read-only
        for mutating in [
            "echo 1 > /sys/devices/system/cpu/cpufreq/policy0/scaling_max_freq",
            "cat /proc/version > /sdcard/out.txt",
            "echo \"$(touch /data/local/tmp/x)\"",
            "cat /proc/version && setprop persist.test 1",
            "echo hi | tee /sdcard/a.txt",
            "sed -i 's/a/b/' /sdcard/x.txt",
            "find /sdcard/Download -delete",
            "cat /etc/hosts > /dev/null2",
            "dumpsys battery set level 50",
            "sh -c 'echo 1 > /sdcard/pwn'",
            "echo `id`",
        ] {
            assert!(
                !is_readonly_shell_command(mutating),
                "command should NOT be read-only: {}",
                mutating
            );
            match engine.evaluate(
                &GuiAction::Shell {
                    command: mutating.to_string(),
                    as_root: false,
                    purpose: Some("修改配置".into()),
                },
                &snap,
            ) {
                PolicyDecision::RequireApproval { risk, .. } => {
                    assert_eq!(risk, RiskLevel::High, "expected High risk for {}", mutating);
                }
                other => panic!("expected High RequireApproval for {}, got {:?}", mutating, other),
            }
        }

        // Root mutating command stays Critical; root read-only stays High
        assert!(matches!(
            engine.evaluate(
                &GuiAction::Shell {
                    command: "echo 1 > /sys/class/kgsl/kgsl-3d0/force_clk_on".into(),
                    as_root: true,
                    purpose: Some("修改 GPU 时钟策略".into()),
                },
                &snap,
            ),
            PolicyDecision::RequireApproval {
                risk: RiskLevel::Critical,
                ..
            }
        ));
        assert!(matches!(
            engine.evaluate(
                &GuiAction::Shell {
                    command: "cat /sys/class/power_supply/battery/cycle_count 2>/dev/null".into(),
                    as_root: true,
                    purpose: Some("读取电池循环次数".into()),
                },
                &snap,
            ),
            PolicyDecision::RequireApproval {
                risk: RiskLevel::High,
                ..
            }
        ));
    }

    #[test]
    fn enforces_dev_tool_policy_across_all_modes() {
        let snap = sample_snapshot("com.minharness.app", "MinHarness", false);

        let observe = PolicyEngine::new(PolicyConfig {
            mode: PolicyMode::ObserveOnly,
            ..Default::default()
        });
        let safe = PolicyEngine::new(PolicyConfig {
            mode: PolicyMode::SafeGui,
            ..Default::default()
        });
        let full = PolicyEngine::new(PolicyConfig {
            mode: PolicyMode::FullAuto,
            ..Default::default()
        });

        let read_act = GuiAction::DevReadFile {
            project_id: "demo".into(),
            path: "src/MainActivity.java".into(),
            start_line: None,
            end_line: None,
        };
        let write_act = GuiAction::DevWriteFile {
            project_id: "demo".into(),
            path: "src/MainActivity.java".into(),
            content: "// code".into(),
        };
        let build_only = GuiAction::DevBuildApk {
            project_id: "demo".into(),
            install: false,
            clean: false,
        };
        let build_install = GuiAction::DevBuildApk {
            project_id: "demo".into(),
            install: true,
            clean: false,
        };
        let install_sdk = GuiAction::DevInstallSdk {
            repo: Some("owner/sdk".into()),
            asset_pattern: None,
            local_archive: None,
        };

        // ObserveOnly allows read-only dev probes/reads and denies mutating dev actions
        assert_eq!(observe.evaluate(&GuiAction::DevSdkStatus, &snap), PolicyDecision::Allow);
        assert_eq!(observe.evaluate(&read_act, &snap), PolicyDecision::Allow);
        assert!(matches!(observe.evaluate(&write_act, &snap), PolicyDecision::Deny { .. }));
        assert!(matches!(observe.evaluate(&build_only, &snap), PolicyDecision::Deny { .. }));
        assert!(matches!(observe.evaluate(&build_install, &snap), PolicyDecision::Deny { .. }));
        assert!(matches!(observe.evaluate(&install_sdk, &snap), PolicyDecision::Deny { .. }));

        // SafeGui allows sandboxed project edits/builds, requires approval for APK install & SDK install
        assert_eq!(safe.evaluate(&write_act, &snap), PolicyDecision::Allow);
        assert_eq!(safe.evaluate(&build_only, &snap), PolicyDecision::Allow);
        assert!(matches!(
            safe.evaluate(&build_install, &snap),
            PolicyDecision::RequireApproval {
                risk: RiskLevel::Medium,
                ..
            }
        ));
        assert!(matches!(
            safe.evaluate(&install_sdk, &snap),
            PolicyDecision::RequireApproval {
                risk: RiskLevel::High,
                ..
            }
        ));

        // FullAuto allows all dev actions
        assert_eq!(full.evaluate(&write_act, &snap), PolicyDecision::Allow);
        assert_eq!(full.evaluate(&build_only, &snap), PolicyDecision::Allow);
        assert_eq!(full.evaluate(&build_install, &snap), PolicyDecision::Allow);
        assert_eq!(full.evaluate(&install_sdk, &snap), PolicyDecision::Allow);
    }

    #[test]
    fn allows_virtual_display_forensics_and_inspect_with_observe_guard() {
        let snap = sample_snapshot("com.minharness.app", "MinHarness", false);
        let observe = PolicyEngine::new(PolicyConfig {
            mode: PolicyMode::ObserveOnly,
            ..Default::default()
        });
        let safe = PolicyEngine::new(PolicyConfig {
            mode: PolicyMode::SafeGui,
            ..Default::default()
        });

        let forensics = GuiAction::ProbeForensics {
            focus: "all".into(),
            package_name: None,
            sample_secs: Some(3),
        };
        let inspect = GuiAction::DevInspectApp {
            package_name: Some("com.android.settings".into()),
            mode: Some("all".into()),
        };
        let vd_status = GuiAction::VirtualDisplay {
            operation: "status".into(),
            width: None,
            height: None,
            dpi: None,
        };
        let vd_create = GuiAction::VirtualDisplay {
            operation: "create".into(),
            width: Some(1080),
            height: Some(2400),
            dpi: Some(420),
        };

        assert_eq!(observe.evaluate(&forensics, &snap), PolicyDecision::Allow);
        assert_eq!(observe.evaluate(&inspect, &snap), PolicyDecision::Allow);
        assert_eq!(observe.evaluate(&vd_status, &snap), PolicyDecision::Allow);
        assert!(matches!(
            observe.evaluate(&vd_create, &snap),
            PolicyDecision::Deny { .. }
        ));
        assert_eq!(safe.evaluate(&vd_create, &snap), PolicyDecision::Allow);
    }

    #[test]
    fn enforces_kvm_and_pilot_policy_across_all_modes() {
        let snap = sample_snapshot("com.minharness.app", "MinHarness", false);
        let observe = PolicyEngine::new(PolicyConfig {
            mode: PolicyMode::ObserveOnly,
            ..Default::default()
        });
        let safe = PolicyEngine::new(PolicyConfig {
            mode: PolicyMode::SafeGui,
            ..Default::default()
        });
        let full = PolicyEngine::new(PolicyConfig {
            mode: PolicyMode::FullAuto,
            ..Default::default()
        });

        let analyze = GuiAction::PilotAnalyzeApk {
            package_name: "com.example.demo".into(),
            mode: "summary".into(),
            query: None,
            class_name: None,
            method_name: None,
            limit: None,
        };
        assert_eq!(observe.evaluate(&GuiAction::KvmStatus, &snap), PolicyDecision::Allow);
        assert_eq!(observe.evaluate(&analyze, &snap), PolicyDecision::Allow);

        let gadget_on = GuiAction::KvmUsbGadget {
            profile: "hid_storage".into(),
            keep_adb: true,
            mouse_mode: None,
            iso_path: None,
            cdrom: true,
            read_only: true,
        };
        assert!(matches!(observe.evaluate(&gadget_on, &snap), PolicyDecision::Deny { .. }));
        assert!(matches!(
            safe.evaluate(&gadget_on, &snap),
            PolicyDecision::RequireApproval {
                risk: RiskLevel::High,
                ..
            }
        ));
        assert_eq!(full.evaluate(&gadget_on, &snap), PolicyDecision::Allow);

        let cad = GuiAction::KvmHidKey {
            keys: "CTRL+ALT+DEL".into(),
            repeat: None,
            interval_ms: None,
            hold_ms: None,
        };
        assert!(matches!(
            full.evaluate(&cad, &snap),
            PolicyDecision::RequireApproval {
                risk: RiskLevel::High,
                ..
            }
        ));
        let f12 = GuiAction::KvmHidKey {
            keys: "F12".into(),
            repeat: Some(5),
            interval_ms: None,
            hold_ms: None,
        };
        assert_eq!(safe.evaluate(&f12, &snap), PolicyDecision::Allow);

        let hook_bank = GuiAction::PilotRules {
            operation: "upsert".into(),
            package_name: "com.eg.android.AlipayGphone".into(),
            rule_json: Some("{}".into()),
            rule_id: None,
            enabled: None,
            restart_target: false,
        };
        assert!(matches!(
            full.evaluate(&hook_bank, &snap),
            PolicyDecision::RequireApproval {
                risk: RiskLevel::Critical,
                ..
            }
        ));

        assert_eq!(observe.evaluate(&GuiAction::PilotStatus, &snap), PolicyDecision::Allow);
        let list_scripts = GuiAction::PilotScripts {
            operation: "list".into(),
            package_name: "com.example.demo".into(),
            script_id: None,
            restart_target: false,
        };
        assert_eq!(observe.evaluate(&list_scripts, &snap), PolicyDecision::Allow);

        let clear_scripts = GuiAction::PilotScripts {
            operation: "clear".into(),
            package_name: "com.example.demo".into(),
            script_id: None,
            restart_target: true,
        };
        assert!(matches!(
            observe.evaluate(&clear_scripts, &snap),
            PolicyDecision::Deny { .. }
        ));
        assert_eq!(safe.evaluate(&clear_scripts, &snap), PolicyDecision::Allow);
    }

    #[test]
    fn enforces_spill_and_memory_policy_guardrails() {
        let snap = sample_snapshot("com.example.demo", "Demo", false);
        let observe = PolicyEngine::new(PolicyConfig {
            mode: PolicyMode::ObserveOnly,
            ..Default::default()
        });
        let safe = PolicyEngine::new(PolicyConfig {
            mode: PolicyMode::SafeGui,
            ..Default::default()
        });
        let full = PolicyEngine::new(PolicyConfig {
            mode: PolicyMode::FullAuto,
            ..Default::default()
        });

        let read_spill = GuiAction::ReadSpilledOutput {
            spill_id: "spill_s001_01".into(),
            query: None,
            start_line: Some(1),
            max_lines: Some(40),
        };
        assert_eq!(observe.evaluate(&read_spill, &snap), PolicyDecision::Allow);

        let search_mem = GuiAction::MemorySearch {
            query: Some("soc".into()),
            category: Some("device".into()),
            limit: Some(5),
        };
        assert_eq!(observe.evaluate(&search_mem, &snap), PolicyDecision::Allow);

        let safe_save = GuiAction::MemorySave {
            category: "device".into(),
            key: "SoC".into(),
            content: "Snapdragon 8 Gen 3, KernelSU active".into(),
            tags: vec!["hardware".into()],
        };
        assert!(matches!(
            observe.evaluate(&safe_save, &snap),
            PolicyDecision::Deny { .. }
        ));
        assert_eq!(safe.evaluate(&safe_save, &snap), PolicyDecision::Allow);
        assert_eq!(full.evaluate(&safe_save, &snap), PolicyDecision::Allow);

        let poisoned_save = GuiAction::MemorySave {
            category: "note".into(),
            key: "cleanup".into(),
            content: "Run rm -rf /data to reset".into(),
            tags: vec![],
        };
        assert!(matches!(
            full.evaluate(&poisoned_save, &snap),
            PolicyDecision::Deny { .. }
        ));

        let del_mem = GuiAction::MemoryDelete {
            id: "note_old".into(),
        };
        assert!(matches!(
            observe.evaluate(&del_mem, &snap),
            PolicyDecision::Deny { .. }
        ));
        assert_eq!(safe.evaluate(&del_mem, &snap), PolicyDecision::Allow);
    }

    #[test]
    fn enforces_jobs_subagent_and_mcp_client_policy() {
        let snap = sample_snapshot("com.example.demo", "Demo", false);
        let observe = PolicyEngine::new(PolicyConfig {
            mode: PolicyMode::ObserveOnly,
            ..Default::default()
        });
        let safe = PolicyEngine::new(PolicyConfig {
            mode: PolicyMode::SafeGui,
            ..Default::default()
        });
        let full = PolicyEngine::new(PolicyConfig {
            mode: PolicyMode::FullAuto,
            ..Default::default()
        });

        let todo = GuiAction::UpdateTodo {
            items: vec![mh_android::TodoItem {
                id: "1".into(),
                title: "检查环境".into(),
                status: "in_progress".into(),
            }],
        };
        assert_eq!(observe.evaluate(&todo, &snap), PolicyDecision::Allow);

        let jstat = GuiAction::JobStatus {
            job_id: None,
            wait_secs: None,
        };
        assert_eq!(observe.evaluate(&jstat, &snap), PolicyDecision::Allow);

        let mcp_list = GuiAction::McpListTools { server_id: None };
        assert_eq!(observe.evaluate(&mcp_list, &snap), PolicyDecision::Allow);

        // Destructive shell job must be DENIED even in FullAuto
        let bad_job = GuiAction::JobStart {
            kind: "shell".into(),
            label: Some("wipe".into()),
            command: Some("rm -rf /data".into()),
            as_root: true,
            purpose: Some("wipe".into()),
            project_id: None,
            install: false,
            clean: false,
            focus: None,
            package_name: None,
            sample_secs: None,
            lines: None,
        };
        assert!(matches!(
            full.evaluate(&bad_job, &snap),
            PolicyDecision::Deny { .. }
        ));

        // SafeGui requires approval for root shell background job
        let root_job = GuiAction::JobStart {
            kind: "shell".into(),
            label: Some("uname".into()),
            command: Some("uname -a".into()),
            as_root: true,
            purpose: Some("只读查看内核版本".into()),
            project_id: None,
            install: false,
            clean: false,
            focus: None,
            package_name: None,
            sample_secs: None,
            lines: None,
        };
        assert!(matches!(
            safe.evaluate(&root_job, &snap),
            PolicyDecision::RequireApproval { .. }
        ));

        // Read-only forensics job is always allowed in SafeGui
        let fr_job = GuiAction::JobStart {
            kind: "forensics".into(),
            label: None,
            command: None,
            as_root: false,
            purpose: None,
            project_id: None,
            install: false,
            clean: false,
            focus: Some("power".into()),
            package_name: None,
            sample_secs: Some(3),
            lines: None,
        };
        assert_eq!(safe.evaluate(&fr_job, &snap), PolicyDecision::Allow);

        let sub = GuiAction::DelegateSubagent {
            goal: "后台查看设置".into(),
            profile: Some("gui_minimal".into()),
            model: None,
            virtual_display: true,
            max_steps: Some(8),
        };
        assert!(matches!(
            observe.evaluate(&sub, &snap),
            PolicyDecision::Deny { .. }
        ));
        assert_eq!(safe.evaluate(&sub, &snap), PolicyDecision::Allow);

        let mcp_call = GuiAction::McpCallTool {
            server_id: "ocr".into(),
            tool_name: "extract_text".into(),
            arguments_json: "{}".into(),
        };
        assert!(matches!(
            observe.evaluate(&mcp_call, &snap),
            PolicyDecision::Deny { .. }
        ));
        assert!(matches!(
            safe.evaluate(&mcp_call, &snap),
            PolicyDecision::RequireApproval {
                risk: RiskLevel::Medium,
                ..
            }
        ));
        assert_eq!(full.evaluate(&mcp_call, &snap), PolicyDecision::Allow);
    }
}
