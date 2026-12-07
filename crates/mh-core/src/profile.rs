use serde::{Deserialize, Serialize};

/// Scenario profile controlling which system prompt sections and tool subsets
/// are exposed to the model (inspired by DeepSeek Harness official bundles).
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum HarnessProfile {
    #[default]
    Full,
    Assistant,
    GuiMinimal,
    Lspilot,
    Kvm,
    Dev,
}

impl HarnessProfile {
    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "full" | "all" | "default" => Some(Self::Full),
            "assistant" | "chat" | "daily" | "lite" => Some(Self::Assistant),
            "gui_minimal" | "gui-minimal" | "gui" | "minimal" => Some(Self::GuiMinimal),
            "lspilot" | "pilot" | "re" | "hook" => Some(Self::Lspilot),
            "kvm" | "usb_kvm" | "hid" => Some(Self::Kvm),
            "dev" | "studio" | "android_dev" => Some(Self::Dev),
            _ => None,
        }
    }

    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Full => "full",
            Self::Assistant => "assistant",
            Self::GuiMinimal => "gui_minimal",
            Self::Lspilot => "lspilot",
            Self::Kvm => "kvm",
            Self::Dev => "dev",
        }
    }

    pub fn label_zh(&self) -> &'static str {
        match self {
            Self::Full => "全能模式 (Full)",
            Self::Assistant => "日常助手 (Assistant)",
            Self::GuiMinimal => "轻量日常 GUI",
            Self::Lspilot => "LSPilot 逆向与 Hook",
            Self::Kvm => "L3 物理 AI KVM",
            Self::Dev => "端上 App / 模块开发",
        }
    }

    /// Whether this profile skips initial screen observation on startup unless forced.
    pub fn prefers_lazy_observe(&self) -> bool {
        matches!(self, Self::Assistant)
    }

    /// Whether native web search & fetch tools are exposed.
    pub fn include_web_tools(&self) -> bool {
        matches!(
            self,
            Self::Full | Self::Assistant | Self::Dev | Self::Lspilot
        )
    }

    /// Whether read-only structured personal data tools (calendar, contacts, local_docs) are exposed.
    pub fn include_personal_data(&self) -> bool {
        matches!(self, Self::Full | Self::Assistant)
    }

    /// Whether generic Root `shell` and hardware/forensics probes are included.
    pub fn include_root_shell(&self, cfg_shell: bool) -> bool {
        cfg_shell && matches!(self, Self::Full | Self::Lspilot | Self::Dev)
    }

    /// Whether KernelSU module creation/management and GitHub release tools are included.
    pub fn include_ksu(&self, cfg_shell: bool) -> bool {
        cfg_shell && matches!(self, Self::Full | Self::Lspilot)
    }

    /// Whether clipboard read/write tools are included.
    pub fn include_clipboard(&self, cfg_shell: bool) -> bool {
        cfg_shell && matches!(self, Self::Full | Self::Kvm | Self::Lspilot | Self::Dev)
    }

    /// Whether notification reading is included.
    pub fn include_notifications(&self, cfg_shell: bool) -> bool {
        cfg_shell && matches!(self, Self::Full | Self::Lspilot)
    }

    /// Whether L3 Physical AI KVM tools are included.
    pub fn include_kvm(&self, cfg_shell: bool) -> bool {
        cfg_shell && matches!(self, Self::Full | Self::Kvm)
    }

    /// Whether LSPilot static DEX analysis, rules, scripts, and logs tools are included.
    pub fn include_lspilot(&self, cfg_shell: bool) -> bool {
        cfg_shell && matches!(self, Self::Full | Self::Lspilot)
    }

    /// Whether full on-device zero-Gradle Android APK builder studio tools are included.
    pub fn include_dev_studio(&self, cfg_dev: bool) -> bool {
        cfg_dev && matches!(self, Self::Full | Self::Dev)
    }

    /// Whether read-only `dev_inspect_app` and `dev_read_logcat` helpers are included.
    pub fn include_dev_inspect_and_logcat(&self, cfg_shell: bool, cfg_dev: bool) -> bool {
        match self {
            Self::Full | Self::Dev => cfg_dev,
            Self::Lspilot => cfg_shell || cfg_dev,
            Self::Assistant | Self::GuiMinimal | Self::Kvm => false,
        }
    }

    /// Whether `pilot_deploy_script` single-DEX hot deployment is included.
    pub fn include_pilot_deploy(&self, cfg_shell: bool, cfg_dev: bool) -> bool {
        (cfg_shell || cfg_dev) && matches!(self, Self::Full | Self::Lspilot)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_profile_aliases_and_scopes_capabilities() {
        assert_eq!(HarnessProfile::parse("full"), Some(HarnessProfile::Full));
        assert_eq!(HarnessProfile::parse("assistant"), Some(HarnessProfile::Assistant));
        assert_eq!(HarnessProfile::parse("chat"), Some(HarnessProfile::Assistant));
        assert_eq!(HarnessProfile::parse("GUI"), Some(HarnessProfile::GuiMinimal));
        assert_eq!(
            HarnessProfile::parse("gui-minimal"),
            Some(HarnessProfile::GuiMinimal)
        );
        assert_eq!(HarnessProfile::parse("pilot"), Some(HarnessProfile::Lspilot));
        assert_eq!(HarnessProfile::parse("kvm"), Some(HarnessProfile::Kvm));
        assert_eq!(HarnessProfile::parse("studio"), Some(HarnessProfile::Dev));
        assert_eq!(HarnessProfile::parse("unknown"), None);

        let asst = HarnessProfile::Assistant;
        assert!(asst.prefers_lazy_observe());
        assert!(asst.include_personal_data());
        assert!(!asst.include_root_shell(true));
        assert!(!asst.include_kvm(true));
        assert!(!asst.include_lspilot(true));
        assert!(!asst.include_dev_studio(true));
        assert!(!asst.include_dev_inspect_and_logcat(true, true));

        let gui = HarnessProfile::GuiMinimal;
        assert!(!gui.include_personal_data());
        assert!(!gui.include_root_shell(true));
        assert!(!gui.include_kvm(true));
        assert!(!gui.include_lspilot(true));
        assert!(!gui.include_dev_studio(true));

        let kvm = HarnessProfile::Kvm;
        assert!(kvm.include_kvm(true));
        assert!(kvm.include_clipboard(true));
        assert!(!kvm.include_lspilot(true));
        assert!(!kvm.include_dev_studio(true));

        let pilot = HarnessProfile::Lspilot;
        assert!(pilot.include_lspilot(true));
        assert!(pilot.include_pilot_deploy(true, false));
        assert!(pilot.include_dev_inspect_and_logcat(true, false));
        assert!(!pilot.include_dev_studio(true));
        assert!(!pilot.include_kvm(true));

        let dev = HarnessProfile::Dev;
        assert!(dev.include_dev_studio(true));
        assert!(dev.include_root_shell(true));
        assert!(!dev.include_kvm(true));
        assert!(!dev.include_lspilot(true));
    }
}
