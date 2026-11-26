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
            | GuiAction::ProbeSystem { .. } => return PolicyDecision::Allow,
            GuiAction::KsuModule { operation, .. } if operation.eq_ignore_ascii_case("list") => {
                return PolicyDecision::Allow;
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

        // Shell commands always pass through the hardened anti-bypass denylist first (even in FullAuto).
        if let GuiAction::Shell { command, as_root } = action {
            if let Some(reason) = audit_shell_command(command) {
                return PolicyDecision::Deny { reason };
            }
            return match self.cfg.mode {
                PolicyMode::ObserveOnly => PolicyDecision::Deny {
                    reason: "shell execution disabled in observe_only mode".to_string(),
                },
                PolicyMode::SafeGui => PolicyDecision::RequireApproval {
                    reason: format!(
                        "shell command requires approval ({}): {}",
                        if *as_root { "root" } else { "shell" },
                        command
                    ),
                    risk: if *as_root {
                        RiskLevel::Critical
                    } else {
                        RiskLevel::High
                    },
                },
                PolicyMode::FullAuto => {
                    if *as_root {
                        PolicyDecision::RequireApproval {
                            reason: format!("root shell always requires approval: {}", command),
                            risk: RiskLevel::Critical,
                        }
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
                                    "target element '{}' matched sensitive keyword '{}'",
                                    node.display_label(),
                                    hit
                                ),
                                risk: RiskLevel::High,
                            };
                        }
                        if node.password {
                            return PolicyDecision::RequireApproval {
                                reason:
                                    "interacting with a password field requires user confirmation"
                                        .to_string(),
                                risk: RiskLevel::High,
                            };
                        }
                    }

                    if self.cfg.mode == PolicyMode::SafeGui
                        && self.is_sensitive_package(&snap.foreground_package)
                    {
                        return PolicyDecision::RequireApproval {
                            reason: format!(
                                "clicking inside privileged/sensitive app '{}' requires confirmation",
                                snap.foreground_package
                            ),
                            risk: RiskLevel::High,
                        };
                    }
                }
                GuiAction::TypeText { .. } => {
                    if snap.nodes.iter().any(|n| n.focused && n.password) {
                        return PolicyDecision::RequireApproval {
                            reason: "focused input is a password field; confirm before typing"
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
                            reason: "submitting a focused password field requires confirmation"
                                .to_string(),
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

#[cfg(test)]
mod tests {
    use super::*;
    use mh_android::{Bounds, ScreenSize, UiNode};

    fn sample_snapshot(pkg: &str, text: &str, password: bool) -> UiSnapshot {
        UiSnapshot {
            foreground_package: pkg.to_string(),
            foreground_activity: ".Main".to_string(),
            screen: ScreenSize::default(),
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
}
