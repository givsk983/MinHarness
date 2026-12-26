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

fn default_local_docs_allowlist() -> Vec<String> {
    mh_android::local_docs::default_local_docs_allowlist()
}

pub fn default_privacy_blocked_packages() -> Vec<String> {
    [
        "com.agilebits.onepassword",
        "com.x8bit.bitwarden",
        "keepass2android.keepass2android",
        "com.kunzisoft.keepass.free",
        "com.google.android.apps.authenticator2",
        "com.beemdevelopment.aegis",
        "com.authy.authy",
        "com.azure.authenticator",
        "com.lastpass.lpandroid",
        "com.dashlane",
        "com.icbc",
        "com.chinamworld.main",
        "com.android.bankabc",
        "com.chinamworld.bocmbci",
        "cmb.pb",
        "com.pingan.paces.ccms",
        "com.bankcomm.Bankcomm",
        "cn.com.spdb.mobilebank.per",
        "com.ecitic.bank.mobile",
        "com.cib.cibmb",
    ]
    .iter()
    .map(|s| (*s).to_string())
    .collect()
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
    /// Apps whose UI tree and screenshots must never leave the device.
    #[serde(default = "default_privacy_blocked_packages")]
    pub privacy_blocked_packages: Vec<String>,
    /// Redact common API keys, Bearer tokens, SMS OTP codes, card numbers, and ID numbers before LLM upload.
    #[serde(default)]
    pub redact_pii_before_llm: bool,
    /// Enable read-only calendar access (`calendar_list_events`).
    #[serde(default = "default_true")]
    pub allow_calendar_read: bool,
    /// Enable read-only keyword contacts search (`contacts_search`).
    #[serde(default = "default_true")]
    pub allow_contacts_read: bool,
    /// Enable read-only sandboxed local document search/read (`local_docs_*`).
    #[serde(default = "default_true")]
    pub allow_local_docs_read: bool,
    /// Directory allowlist enforced on all `local_docs_*` reads and searches.
    #[serde(default = "default_local_docs_allowlist")]
    pub local_docs_allowlist: Vec<String>,
}

impl Default for PolicyConfig {
    fn default() -> Self {
        Self {
            mode: PolicyMode::SafeGui,
            extra_sensitive_keywords: Vec::new(),
            extra_sensitive_packages: Vec::new(),
            full_auto_protect_payments: true,
            privacy_blocked_packages: default_privacy_blocked_packages(),
            redact_pii_before_llm: false,
            allow_calendar_read: true,
            allow_contacts_read: true,
            allow_local_docs_read: true,
            local_docs_allowlist: default_local_docs_allowlist(),
        }
    }
}

/// Hard-coded destructive shell patterns evaluated on normalized commands (ALWAYS denied regardless of mode).
pub(crate) const FORBIDDEN_SHELL_PATTERNS: &[&str] = &[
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
    ".auth_token",
    "tls/key.pem",
    "minharness.toml",
];

/// Obfuscated or privilege-bypassing shell constructs blocked in raw `shell` tool.
pub(crate) const FORBIDDEN_SHELL_BYPASSES: &[&str] = &[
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
pub(crate) const SENSITIVE_URI_SCHEMES: &[&str] = &[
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
pub(crate) const SENSITIVE_GUI_KEYWORDS: &[&str] = &[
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
pub(crate) const SENSITIVE_PACKAGES: &[&str] = &[
    "me.weishu.kernelsu",
    "com.rifsxd.ksunext",
    "me.bmax.apatch",
    "com.topjohnwu.magisk",
    "com.android.packageinstaller",
    "com.google.android.packageinstaller",
    "com.android.vending",
];

