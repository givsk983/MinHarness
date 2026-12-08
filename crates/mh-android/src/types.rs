use crate::som::SomMark;
use serde::{Deserialize, Serialize};
use std::fmt::Write as _;

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Hash, Default)]
#[serde(rename_all = "snake_case")]
pub enum DisplayTarget {
    #[default]
    Main,
    Virtual(u32),
}

#[derive(Debug, Clone)]
pub enum VDisplayFrameResult {
    Frame {
        bytes: Vec<u8>,
        mime: String,
        frame_seq: u64,
        display_id: u32,
        width: u32,
        height: u32,
    },
    Unchanged {
        frame_seq: u64,
        display_id: u32,
        width: u32,
        height: u32,
    },
    WaitingFrame {
        display_id: u32,
        width: u32,
        height: u32,
    },
    Inactive,
}

impl DisplayTarget {
    pub fn display_id(self) -> u32 {
        match self {
            Self::Main => 0,
            Self::Virtual(id) => id,
        }
    }

    pub fn is_virtual(self) -> bool {
        matches!(self, Self::Virtual(id) if id > 0)
    }

    pub fn from_display_id(display_id: u32) -> Self {
        if display_id > 0 {
            Self::Virtual(display_id)
        } else {
            Self::Main
        }
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub struct ScreenSize {
    pub width: u32,
    pub height: u32,
}

impl Default for ScreenSize {
    fn default() -> Self {
        Self {
            width: 1080,
            height: 2400,
        }
    }
}

impl ScreenSize {
    /// Return effective oriented dimensions given Android Surface rotation (0, 1, 2, 3).
    pub fn oriented(self, rotation: u8) -> Self {
        let is_landscape = matches!(rotation % 4, 1 | 3);
        if is_landscape && self.width < self.height {
            Self {
                width: self.height,
                height: self.width,
            }
        } else if !is_landscape && self.width > self.height {
            // Preserve native landscape panels (tablets) unless explicitly rotated; only swap when
            // rotation is 1/3 and raw size was portrait.
            self
        } else {
            self
        }
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub struct Bounds {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}

impl Bounds {
    pub fn width(&self) -> i32 {
        (self.right - self.left).max(0)
    }

    pub fn height(&self) -> i32 {
        (self.bottom - self.top).max(0)
    }

    pub fn is_valid(&self) -> bool {
        self.right > self.left && self.bottom > self.top
    }

    pub fn center(&self) -> (i32, i32) {
        ((self.left + self.right) / 2, (self.top + self.bottom) / 2)
    }

    pub fn contains(&self, x: i32, y: i32) -> bool {
        x >= self.left && x <= self.right && y >= self.top && y <= self.bottom
    }

    pub fn to_normalized(&self, screen: ScreenSize) -> [u16; 4] {
        let w = screen.width.max(1) as f64;
        let h = screen.height.max(1) as f64;
        let norm = |val: i32, max_dim: f64| -> u16 {
            ((val as f64 / max_dim) * 1000.0).round().clamp(0.0, 1000.0) as u16
        };
        [
            norm(self.left, w),
            norm(self.top, h),
            norm(self.right, w),
            norm(self.bottom, h),
        ]
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct UiNode {
    pub id: u32,
    pub class_short: String,
    pub text: String,
    pub content_desc: String,
    pub resource_id: String,
    pub bounds: Bounds,
    pub norm_bounds: [u16; 4],
    pub clickable: bool,
    pub long_clickable: bool,
    pub scrollable: bool,
    pub checkable: bool,
    pub checked: bool,
    pub editable: bool,
    pub focused: bool,
    pub password: bool,
    pub enabled: bool,
}

impl UiNode {
    pub fn display_label(&self) -> String {
        if self.password {
            return "***(password)***".to_string();
        }
        match (!self.text.is_empty(), !self.content_desc.is_empty()) {
            (true, true) if self.text != self.content_desc => {
                format!("{} | {}", self.text, self.content_desc)
            }
            (true, _) => self.text.clone(),
            (false, true) => self.content_desc.clone(),
            (false, false) => String::new(),
        }
    }

    pub fn norm_center(&self) -> (u16, u16) {
        let [x1, y1, x2, y2] = self.norm_bounds;
        (((x1 as u32 + x2 as u32) / 2) as u16, ((y1 as u32 + y2 as u32) / 2) as u16)
    }
}

fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UiSnapshot {
    pub foreground_package: String,
    pub foreground_activity: String,
    pub screen: ScreenSize,
    #[serde(default)]
    pub display_id: u32,
    #[serde(default)]
    pub rotation: u8,
    #[serde(default = "default_true")]
    pub screen_on: bool,
    #[serde(default)]
    pub screen_locked: bool,
    pub keyboard_visible: bool,
    pub nodes: Vec<UiNode>,
    pub state_hash: String,
    pub capture_ms: u64,
    #[serde(skip)]
    pub screenshot_png: Option<Vec<u8>>,
    /// MIME type of `screenshot_png` (defaults to `"image/png"`, bridge may return `"image/jpeg"`).
    #[serde(skip)]
    pub screenshot_mime: Option<String>,
    #[serde(default)]
    pub som_annotated: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub som_marks: Vec<SomMark>,
}

impl UiSnapshot {
    pub fn empty_unavailable(reason: &str) -> Self {
        Self {
            foreground_package: "unavailable".to_string(),
            foreground_activity: reason.to_string(),
            screen: ScreenSize::default(),
            display_id: 0,
            rotation: 0,
            screen_on: false,
            screen_locked: true,
            keyboard_visible: false,
            nodes: Vec::new(),
            state_hash: "unavailable".to_string(),
            capture_ms: 0,
            screenshot_png: None,
            screenshot_mime: None,
            som_annotated: false,
            som_marks: Vec::new(),
        }
    }

    pub fn empty_unobserved() -> Self {
        Self {
            foreground_package: "unobserved".to_string(),
            foreground_activity: String::new(),
            screen: ScreenSize::default(),
            display_id: 0,
            rotation: 0,
            screen_on: true,
            screen_locked: false,
            keyboard_visible: false,
            nodes: Vec::new(),
            state_hash: "unobserved".to_string(),
            capture_ms: 0,
            screenshot_png: None,
            screenshot_mime: None,
            som_annotated: false,
            som_marks: Vec::new(),
        }
    }

    pub fn privacy_blocked(package: &str) -> Self {
        Self {
            foreground_package: package.to_string(),
            foreground_activity: "[PRIVACY_BLOCKED]".to_string(),
            screen: ScreenSize::default(),
            display_id: 0,
            rotation: 0,
            screen_on: true,
            screen_locked: false,
            keyboard_visible: false,
            nodes: Vec::new(),
            state_hash: format!("privacy_blocked:{}", package),
            capture_ms: 0,
            screenshot_png: None,
            screenshot_mime: None,
            som_annotated: false,
            som_marks: Vec::new(),
        }
    }

    pub fn is_privacy_blocked(&self) -> bool {
        self.state_hash.starts_with("privacy_blocked:")
    }

    pub fn screenshot_mime_type(&self) -> &str {
        self.screenshot_mime.as_deref().unwrap_or("image/png")
    }

    pub fn find_node(&self, id: u32) -> Option<&UiNode> {
        self.nodes.iter().find(|n| n.id == id)
    }

    pub fn find_node_at_norm(&self, x: u16, y: u16) -> Option<&UiNode> {
        let px = ((x as f64 / 1000.0) * self.screen.width as f64).round() as i32;
        let py = ((y as f64 / 1000.0) * self.screen.height as f64).round() as i32;
        // Prefer smallest bounding box containing (px, py)
        self.nodes
            .iter()
            .filter(|n| n.bounds.contains(px, py))
            .min_by_key(|n| (n.bounds.width() as i64) * (n.bounds.height() as i64))
    }

    pub fn norm_to_pixel(&self, x: u16, y: u16) -> (i32, i32) {
        let px = ((x.min(1000) as f64 / 1000.0) * self.screen.width as f64).round() as i32;
        let py = ((y.min(1000) as f64 / 1000.0) * self.screen.height as f64).round() as i32;
        (px, py)
    }

    /// Compact single-line summary used during context compaction of historical turns.
    pub fn to_compact_summary(&self) -> String {
        let labels: Vec<String> = self
            .nodes
            .iter()
            .filter_map(|n| {
                let l = n.display_label();
                if l.is_empty() {
                    None
                } else {
                    Some(truncate_str(&l.replace('\n', " "), 24))
                }
            })
            .take(8)
            .collect();
        let disp_tag = if self.display_id > 0 {
            format!(" [VirtualDisplay #{}]", self.display_id)
        } else {
            String::new()
        };
        format!(
            "[CompactScreen]{} App: {}/{} | {} nodes | Key text: {}",
            disp_tag,
            self.foreground_package,
            self.foreground_activity,
            self.nodes.len(),
            labels.join(" · ")
        )
    }

    /// Render a token-efficient structured text representation optimized for LLM reasoning.
    pub fn to_llm_text(&self) -> String {
        if self.state_hash.starts_with("privacy_blocked:") {
            return format!(
                "[Privacy Guard Active] App '{}' is in `privacy_blocked_packages`. Screen UI hierarchy and screenshots are blocked from leaving this device. Ask the user directly or switch away from this protected app.",
                self.foreground_package
            );
        }
        let mut out = String::with_capacity(self.nodes.len() * 72 + 200);
        let ime = if self.keyboard_visible {
            "visible"
        } else {
            "hidden"
        };
        let orient = if self.screen.width > self.screen.height {
            "landscape"
        } else {
            "portrait"
        };
        let disp_note = if self.display_id > 0 {
            format!(" | VirtualDisplay #{}", self.display_id)
        } else {
            String::new()
        };
        let lock_note = if !self.screen_on {
            " | SCREEN_OFF"
        } else if self.screen_locked {
            " | LOCKED"
        } else {
            ""
        };
        let _ = writeln!(
            out,
            "[Screen] {}x{} ({}){} | App: {}/{} | IME: {}{} | Hash: {}",
            self.screen.width,
            self.screen.height,
            orient,
            disp_note,
            self.foreground_package,
            self.foreground_activity,
            ime,
            lock_note,
            &self.state_hash[..self.state_hash.len().min(12)]
        );
        let _ = writeln!(
            out,
            "[Elements] ({} nodes, coords normalized 0..1000)",
            self.nodes.len()
        );

        for n in &self.nodes {
            let mut flags = Vec::with_capacity(6);
            if n.clickable {
                flags.push("click");
            }
            if n.long_clickable {
                flags.push("long");
            }
            if n.editable {
                flags.push("edit");
            }
            if n.scrollable {
                flags.push("scroll");
            }
            if n.checkable {
                flags.push(if n.checked { "checked" } else { "unchecked" });
            }
            if n.focused {
                flags.push("focused");
            }
            if n.password {
                flags.push("password");
            }
            if !n.enabled {
                flags.push("disabled");
            }

            let label = n.display_label();
            let _ = write!(out, "[{}] {}", n.id, n.class_short);
            if !label.is_empty() {
                let compact = truncate_str(&label.replace('\n', " "), 80);
                let _ = write!(out, " \"{}\"", compact);
            }
            if !n.resource_id.is_empty() {
                let _ = write!(out, " id={}", n.resource_id);
            }
            let [x1, y1, x2, y2] = n.norm_bounds;
            let _ = write!(out, " ({},{},{},{})", x1, y1, x2, y2);
            if !flags.is_empty() {
                let _ = write!(out, " [{}]", flags.join(","));
            }
            out.push('\n');
        }
        out
    }
}

fn truncate_str(s: &str, max_chars: usize) -> String {
    if s.chars().count() <= max_chars {
        s.to_string()
    } else {
        let mut t: String = s.chars().take(max_chars.saturating_sub(1)).collect();
        t.push('…');
        t
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DeviceInfo {
    pub model: String,
    pub android_version: String,
    pub sdk_int: u32,
    pub abi: String,
    pub screen: ScreenSize,
    pub is_root_available: bool,
    pub transport: String,
    #[serde(default)]
    pub dex_bridge_active: bool,
    #[serde(default)]
    pub active_display_id: u32,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum AndroidKey {
    Back,
    Home,
    Enter,
    Recents,
    Delete,
    Tab,
    Power,
    VolumeUp,
    VolumeDown,
}

impl AndroidKey {
    pub fn keycode(&self) -> &'static str {
        match self {
            AndroidKey::Back => "KEYCODE_BACK",
            AndroidKey::Home => "KEYCODE_HOME",
            AndroidKey::Enter => "KEYCODE_ENTER",
            AndroidKey::Recents => "KEYCODE_APP_SWITCH",
            AndroidKey::Delete => "KEYCODE_DEL",
            AndroidKey::Tab => "KEYCODE_TAB",
            AndroidKey::Power => "KEYCODE_POWER",
            AndroidKey::VolumeUp => "KEYCODE_VOLUME_UP",
            AndroidKey::VolumeDown => "KEYCODE_VOLUME_DOWN",
        }
    }

    pub fn keycode_int(&self) -> i32 {
        match self {
            AndroidKey::Back => 4,
            AndroidKey::Home => 3,
            AndroidKey::Enter => 66,
            AndroidKey::Recents => 187,
            AndroidKey::Delete => 67,
            AndroidKey::Tab => 61,
            AndroidKey::Power => 26,
            AndroidKey::VolumeUp => 24,
            AndroidKey::VolumeDown => 25,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "action", rename_all = "snake_case")]
pub enum GuiAction {
    LaunchApp {
        query: String,
    },
    OpenUri {
        uri: String,
    },
    Tap {
        element_id: Option<u32>,
        x: Option<u16>,
        y: Option<u16>,
    },
    DoubleTap {
        element_id: Option<u32>,
        x: Option<u16>,
        y: Option<u16>,
    },
    LongPress {
        element_id: Option<u32>,
        x: Option<u16>,
        y: Option<u16>,
        duration_ms: Option<u64>,
    },
    Swipe {
        x1: u16,
        y1: u16,
        x2: u16,
        y2: u16,
        duration_ms: Option<u64>,
    },
    ScrollElement {
        #[serde(default)]
        element_id: Option<u32>,
        direction: String,
        #[serde(default)]
        amount: Option<f32>,
    },
    TypeText {
        text: String,
        #[serde(default)]
        clear_first: bool,
        #[serde(default)]
        press_enter: bool,
    },
    PressKey {
        key: AndroidKey,
    },
    WakeScreen,
    ObserveScreen {
        #[serde(default)]
        reason: Option<String>,
    },
    InspectVisual {
        #[serde(default)]
        reason: String,
    },
    ReadNotifications {
        #[serde(default)]
        limit: Option<u32>,
    },
    Clipboard {
        operation: String,
        #[serde(default)]
        text: Option<String>,
    },
    Wait {
        seconds: f32,
    },
    AskUser {
        reason: String,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        options: Vec<String>,
    },
    WebFetch {
        url: String,
        #[serde(default)]
        max_chars: Option<usize>,
    },
    WebSearch {
        query: String,
        #[serde(default)]
        count: Option<u32>,
    },
    Done {
        summary: String,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        action_cards: Vec<ActionCard>,
    },
    Fail {
        reason: String,
    },
    Shell {
        command: String,
        #[serde(default)]
        as_root: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        purpose: Option<String>,
    },
    ProbeSystem {
        #[serde(default = "default_probe_scope")]
        scope: String,
    },
    CreateKsuModule {
        id: String,
        name: String,
        version: String,
        #[serde(default)]
        version_code: Option<u32>,
        #[serde(default)]
        author: Option<String>,
        description: String,
        #[serde(default)]
        service_sh: Option<String>,
        #[serde(default)]
        post_fs_data_sh: Option<String>,
        #[serde(default)]
        action_sh: Option<String>,
        #[serde(default)]
        sepolicy_rule: Option<String>,
        #[serde(default)]
        system_prop: Option<String>,
        #[serde(default)]
        output_path: Option<String>,
    },
    KsuModule {
        operation: String,
        #[serde(default)]
        target: Option<String>,
    },
    DownloadGithubRelease {
        repo: String,
        #[serde(default)]
        asset_pattern: Option<String>,
        #[serde(default)]
        dest_dir: Option<String>,
    },
    ListSkills {
        #[serde(default)]
        query: Option<String>,
    },
    LoadSkill {
        skill_id: String,
    },
    SaveSkill {
        id: String,
        name: String,
        description: String,
        instructions: String,
        #[serde(default)]
        triggers: Vec<String>,
        #[serde(default)]
        tags: Vec<String>,
        #[serde(default)]
        change_note: Option<String>,
    },
    RecordSkillLesson {
        skill_id: String,
        lesson: String,
        #[serde(default)]
        kind: String,
    },
    DevSdkStatus,
    DevInstallSdk {
        #[serde(default)]
        repo: Option<String>,
        #[serde(default)]
        asset_pattern: Option<String>,
        #[serde(default)]
        local_archive: Option<String>,
    },
    DevInitProject {
        project_id: String,
        app_name: String,
        package_name: String,
        #[serde(default)]
        min_sdk: Option<u32>,
        #[serde(default)]
        target_sdk: Option<u32>,
        #[serde(default)]
        template: Option<String>,
        #[serde(default)]
        target_packages: Vec<String>,
        #[serde(default)]
        description: Option<String>,
    },
    DevListFiles {
        #[serde(default)]
        project_id: Option<String>,
        #[serde(default)]
        include_build: bool,
    },
    DevReadFile {
        project_id: String,
        path: String,
        #[serde(default)]
        start_line: Option<usize>,
        #[serde(default)]
        end_line: Option<usize>,
    },
    DevWriteFile {
        project_id: String,
        path: String,
        content: String,
    },
    DevEditFile {
        project_id: String,
        path: String,
        old_text: String,
        new_text: String,
        #[serde(default)]
        replace_all: bool,
    },
    DevBuildApk {
        project_id: String,
        #[serde(default)]
        install: bool,
        #[serde(default)]
        clean: bool,
    },
    DevReadLogcat {
        #[serde(default)]
        package_name: Option<String>,
        #[serde(default)]
        tag: Option<String>,
        #[serde(default)]
        errors_only: bool,
        #[serde(default)]
        lines: Option<u32>,
    },
    DevInspectApp {
        #[serde(default)]
        package_name: Option<String>,
        #[serde(default)]
        mode: Option<String>,
    },
    VirtualDisplay {
        operation: String,
        #[serde(default)]
        width: Option<u32>,
        #[serde(default)]
        height: Option<u32>,
        #[serde(default)]
        dpi: Option<u32>,
    },
    ProbeForensics {
        #[serde(default = "default_forensics_focus")]
        focus: String,
        #[serde(default)]
        package_name: Option<String>,
        #[serde(default)]
        sample_secs: Option<u32>,
    },
    KvmStatus,
    KvmUsbGadget {
        profile: String,
        #[serde(default)]
        keep_adb: bool,
        #[serde(default)]
        mouse_mode: Option<String>,
        #[serde(default)]
        iso_path: Option<String>,
        #[serde(default = "default_true")]
        cdrom: bool,
        #[serde(default = "default_true")]
        read_only: bool,
    },
    KvmIso {
        operation: String,
        #[serde(default)]
        path: Option<String>,
        #[serde(default = "default_true")]
        cdrom: bool,
        #[serde(default = "default_true")]
        read_only: bool,
        #[serde(default)]
        size_mb: Option<u32>,
    },
    KvmCaptureCamera {
        #[serde(default = "default_camera_lens")]
        lens: String,
        #[serde(default)]
        reason: String,
        #[serde(default)]
        quality: Option<u8>,
    },
    KvmHidKey {
        keys: String,
        #[serde(default)]
        repeat: Option<u32>,
        #[serde(default)]
        interval_ms: Option<u64>,
        #[serde(default)]
        hold_ms: Option<u64>,
    },
    KvmHidType {
        text: String,
        #[serde(default)]
        press_enter: bool,
        #[serde(default)]
        char_delay_ms: Option<u64>,
    },
    KvmHidMouse {
        operation: String,
        #[serde(default)]
        dx: Option<i16>,
        #[serde(default)]
        dy: Option<i16>,
        #[serde(default)]
        x: Option<u16>,
        #[serde(default)]
        y: Option<u16>,
        #[serde(default)]
        wheel: Option<i8>,
        #[serde(default)]
        button: Option<String>,
        #[serde(default)]
        repeat: Option<u32>,
        #[serde(default)]
        interval_ms: Option<u64>,
    },
    PilotAnalyzeApk {
        package_name: String,
        #[serde(default = "default_pilot_analyze_mode")]
        mode: String,
        #[serde(default)]
        query: Option<String>,
        #[serde(default)]
        class_name: Option<String>,
        #[serde(default)]
        method_name: Option<String>,
        #[serde(default)]
        limit: Option<usize>,
    },
    PilotStatus,
    PilotRules {
        operation: String,
        package_name: String,
        #[serde(default)]
        rule_json: Option<String>,
        #[serde(default)]
        rule_id: Option<String>,
        #[serde(default)]
        enabled: Option<bool>,
        #[serde(default)]
        restart_target: bool,
    },
    PilotScripts {
        operation: String,
        package_name: String,
        #[serde(default)]
        script_id: Option<String>,
        #[serde(default)]
        restart_target: bool,
    },
    PilotDeployScript {
        package_name: String,
        script_id: String,
        #[serde(default)]
        class_name: Option<String>,
        java_source: String,
        #[serde(default)]
        restart_target: bool,
    },
    PilotReadLogs {
        package_name: String,
        #[serde(default)]
        lines: Option<u32>,
    },
    ReadSpilledOutput {
        spill_id: String,
        #[serde(default)]
        query: Option<String>,
        #[serde(default)]
        start_line: Option<usize>,
        #[serde(default)]
        max_lines: Option<usize>,
    },
    MemorySave {
        #[serde(default = "default_memory_category")]
        category: String,
        key: String,
        content: String,
        #[serde(default)]
        tags: Vec<String>,
    },
    MemorySearch {
        #[serde(default)]
        query: Option<String>,
        #[serde(default)]
        category: Option<String>,
        #[serde(default)]
        limit: Option<usize>,
    },
    MemoryDelete {
        id: String,
    },
    MemoryConsolidate {
        #[serde(default)]
        mode: Option<String>,
        #[serde(default)]
        dry_run: bool,
    },
    CalendarListEvents {
        #[serde(default)]
        start: Option<String>,
        #[serde(default)]
        end: Option<String>,
        #[serde(default)]
        query: Option<String>,
        #[serde(default)]
        limit: Option<usize>,
    },
    ContactsSearch {
        query: String,
        #[serde(default)]
        limit: Option<usize>,
    },
    LocalDocsSearch {
        #[serde(default)]
        query: Option<String>,
        #[serde(default)]
        subdir: Option<String>,
        #[serde(default)]
        limit: Option<usize>,
    },
    LocalDocsRead {
        path: String,
        #[serde(default)]
        page: Option<u32>,
        #[serde(default)]
        max_chars: Option<usize>,
    },
    SchedulerList,
    SchedulerUpsert {
        #[serde(default)]
        id: Option<String>,
        name: String,
        trigger_type: String,
        #[serde(default)]
        cron_expr: Option<String>,
        #[serde(default)]
        missed_policy: Option<String>,
        #[serde(default)]
        event_rule_json: Option<String>,
        prompt: String,
        #[serde(default)]
        profile: Option<String>,
        #[serde(default)]
        display_target: Option<String>,
        #[serde(default)]
        policy_mode: Option<String>,
        #[serde(default)]
        cooldown_secs: Option<u64>,
        #[serde(default)]
        quiet_hours: Option<String>,
        #[serde(default)]
        max_runs_per_day: Option<u32>,
        #[serde(default)]
        max_prompt_tokens: Option<u64>,
        #[serde(default)]
        approval_timeout_secs: Option<u64>,
        #[serde(default = "default_true_bool")]
        enabled: bool,
    },
    SchedulerDelete {
        id: String,
    },
    SchedulerToggle {
        id: String,
        enabled: bool,
    },
    UpdateTodo {
        items: Vec<TodoItem>,
    },
    JobStart {
        kind: String,
        #[serde(default)]
        label: Option<String>,
        #[serde(default)]
        command: Option<String>,
        #[serde(default)]
        as_root: bool,
        #[serde(default)]
        purpose: Option<String>,
        #[serde(default)]
        project_id: Option<String>,
        #[serde(default)]
        install: bool,
        #[serde(default)]
        clean: bool,
        #[serde(default)]
        focus: Option<String>,
        #[serde(default)]
        package_name: Option<String>,
        #[serde(default)]
        sample_secs: Option<u32>,
        #[serde(default)]
        lines: Option<u32>,
    },
    JobStatus {
        #[serde(default)]
        job_id: Option<String>,
        #[serde(default)]
        wait_secs: Option<u64>,
    },
    JobCancel {
        job_id: String,
    },
    DelegateSubagent {
        goal: String,
        #[serde(default)]
        profile: Option<String>,
        #[serde(default)]
        model: Option<String>,
        #[serde(default)]
        virtual_display: bool,
        #[serde(default)]
        max_steps: Option<u32>,
    },
    McpListTools {
        #[serde(default)]
        server_id: Option<String>,
        #[serde(default)]
        group: Option<String>,
        #[serde(default)]
        tag: Option<String>,
        #[serde(default)]
        refresh: bool,
    },
    McpCallTool {
        server_id: String,
        tool_name: String,
        #[serde(default)]
        arguments_json: String,
    },
    SshListHosts {
        #[serde(default)]
        group: Option<String>,
        #[serde(default)]
        tag: Option<String>,
    },
    SshExec {
        host_id: String,
        command: String,
        #[serde(default)]
        timeout_secs: Option<u64>,
        #[serde(default)]
        purpose: Option<String>,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ActionCard {
    pub label: String,
    pub prompt: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<String>,
}

fn default_todo_status() -> String {
    "pending".to_string()
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct TodoItem {
    pub id: String,
    pub title: String,
    #[serde(default = "default_todo_status")]
    pub status: String,
}

fn default_probe_scope() -> String {
    "all".to_string()
}

fn default_forensics_focus() -> String {
    "all".to_string()
}

fn default_camera_lens() -> String {
    "back".to_string()
}

fn default_pilot_analyze_mode() -> String {
    "summary".to_string()
}

fn default_memory_category() -> String {
    "note".to_string()
}

fn default_true_bool() -> bool {
    true
}

impl GuiAction {
    /// Returns true for non-GUI system/root tools that do not mutate the screen hierarchy,
    /// so the agent loop can skip settle sleep & UI dump and avoid false stuck-GUI warnings.
    pub fn is_system_tool(&self) -> bool {
        matches!(
            self,
            GuiAction::Shell { .. }
                | GuiAction::ProbeSystem { .. }
                | GuiAction::ProbeForensics { .. }
                | GuiAction::CreateKsuModule { .. }
                | GuiAction::KsuModule { .. }
                | GuiAction::DownloadGithubRelease { .. }
                | GuiAction::ReadNotifications { .. }
                | GuiAction::Clipboard { .. }
                | GuiAction::ListSkills { .. }
                | GuiAction::LoadSkill { .. }
                | GuiAction::SaveSkill { .. }
                | GuiAction::RecordSkillLesson { .. }
                | GuiAction::DevSdkStatus
                | GuiAction::DevInstallSdk { .. }
                | GuiAction::DevInitProject { .. }
                | GuiAction::DevListFiles { .. }
                | GuiAction::DevReadFile { .. }
                | GuiAction::DevWriteFile { .. }
                | GuiAction::DevEditFile { .. }
                | GuiAction::DevBuildApk { .. }
                | GuiAction::DevReadLogcat { .. }
                | GuiAction::DevInspectApp { .. }
                | GuiAction::VirtualDisplay { .. }
                | GuiAction::KvmStatus
                | GuiAction::KvmUsbGadget { .. }
                | GuiAction::KvmIso { .. }
                | GuiAction::KvmCaptureCamera { .. }
                | GuiAction::KvmHidKey { .. }
                | GuiAction::KvmHidType { .. }
                | GuiAction::KvmHidMouse { .. }
                | GuiAction::PilotAnalyzeApk { .. }
                | GuiAction::PilotStatus
                | GuiAction::PilotRules { .. }
                | GuiAction::PilotScripts { .. }
                | GuiAction::PilotDeployScript { .. }
                | GuiAction::PilotReadLogs { .. }
                | GuiAction::ReadSpilledOutput { .. }
                | GuiAction::MemorySave { .. }
                | GuiAction::MemorySearch { .. }
                | GuiAction::MemoryDelete { .. }
                | GuiAction::MemoryConsolidate { .. }
                | GuiAction::CalendarListEvents { .. }
                | GuiAction::ContactsSearch { .. }
                | GuiAction::LocalDocsSearch { .. }
                | GuiAction::LocalDocsRead { .. }
                | GuiAction::SchedulerList
                | GuiAction::SchedulerUpsert { .. }
                | GuiAction::SchedulerDelete { .. }
                | GuiAction::SchedulerToggle { .. }
                | GuiAction::UpdateTodo { .. }
                | GuiAction::JobStart { .. }
                | GuiAction::JobStatus { .. }
                | GuiAction::JobCancel { .. }
                | GuiAction::DelegateSubagent { .. }
                | GuiAction::McpListTools { .. }
                | GuiAction::McpCallTool { .. }
                | GuiAction::SshListHosts { .. }
                | GuiAction::SshExec { .. }
                | GuiAction::WebFetch { .. }
                | GuiAction::WebSearch { .. }
        )
    }

    /// Returns true if this action references an element_id from a snapshot.
    pub fn uses_element_id(&self) -> bool {
        matches!(
            self,
            GuiAction::Tap {
                element_id: Some(_),
                ..
            } | GuiAction::DoubleTap {
                element_id: Some(_),
                ..
            } | GuiAction::LongPress {
                element_id: Some(_),
                ..
            } | GuiAction::ScrollElement {
                element_id: Some(_),
                ..
            }
        )
    }

    /// Returns true if this action physically touches the screen (used for floating overlay avoidance).
    pub fn target_norm_point(&self, snap: &UiSnapshot) -> Option<(u16, u16)> {
        match self {
            GuiAction::Tap { element_id, x, y }
            | GuiAction::DoubleTap { element_id, x, y }
            | GuiAction::LongPress {
                element_id, x, y, ..
            } => {
                if let Some(id) = element_id {
                    snap.find_node(*id).map(|n| n.norm_center())
                } else {
                    x.zip(*y)
                }
            }
            GuiAction::Swipe { x1, y1, .. } => Some((*x1, *y1)),
            GuiAction::ScrollElement { element_id, .. } => element_id
                .and_then(|id| snap.find_node(id))
                .map(|n| n.norm_center())
                .or(Some((500, 500))),
            _ => None,
        }
    }

    /// Compact signature string for cycle / repetition detection.
    pub fn action_signature(&self) -> String {
        match self {
            GuiAction::LaunchApp { query } => format!("launch:{}", query.to_lowercase()),
            GuiAction::OpenUri { uri } => format!("uri:{}", uri),
            GuiAction::Tap { element_id, x, y } => format!("tap:{:?}:{:?},{:?}", element_id, x, y),
            GuiAction::DoubleTap { element_id, x, y } => {
                format!("dtap:{:?}:{:?},{:?}", element_id, x, y)
            }
            GuiAction::LongPress {
                element_id, x, y, ..
            } => format!("lpress:{:?}:{:?},{:?}", element_id, x, y),
            GuiAction::Swipe { x1, y1, x2, y2, .. } => {
                format!("swipe:{},{},{},{}", x1, y1, x2, y2)
            }
            GuiAction::ScrollElement {
                element_id,
                direction,
                ..
            } => format!("scroll:{:?}:{}", element_id, direction),
            GuiAction::TypeText { text, .. } => format!("type:{}", text.len()),
            GuiAction::PressKey { key } => format!("key:{:?}", key),
            GuiAction::Wait { .. } => "wait".to_string(),
            GuiAction::ObserveScreen { .. } => "observe_screen".to_string(),
            GuiAction::InspectVisual { .. } => "visual".to_string(),
            GuiAction::WakeScreen => "wake".to_string(),
            GuiAction::ReadNotifications { .. } => "notifs".to_string(),
            GuiAction::Clipboard { operation, .. } => format!("clip:{}", operation),
            GuiAction::Shell { command, .. } => format!("shell:{}", command),
            GuiAction::ProbeSystem { scope } => format!("probe:{}", scope),
            GuiAction::CreateKsuModule { id, .. } => format!("mkmod:{}", id),
            GuiAction::KsuModule { operation, target } => {
                format!("ksumod:{}:{:?}", operation, target)
            }
            GuiAction::DownloadGithubRelease { repo, .. } => format!("gh:{}", repo),
            GuiAction::ListSkills { query } => format!("skills:list:{:?}", query),
            GuiAction::LoadSkill { skill_id } => format!("skills:load:{}", skill_id),
            GuiAction::SaveSkill { id, .. } => format!("skills:save:{}", id),
            GuiAction::RecordSkillLesson { skill_id, .. } => {
                format!("skills:lesson:{}", skill_id)
            }
            GuiAction::DevSdkStatus => "dev:sdk_status".to_string(),
            GuiAction::DevInstallSdk {
                repo,
                local_archive,
                ..
            } => format!("dev:install_sdk:{:?}:{:?}", repo, local_archive),
            GuiAction::DevInitProject { project_id, .. } => format!("dev:init:{}", project_id),
            GuiAction::DevListFiles { project_id, .. } => format!("dev:list:{:?}", project_id),
            GuiAction::DevReadFile {
                project_id, path, ..
            } => format!("dev:read:{}:{}", project_id, path),
            GuiAction::DevWriteFile {
                project_id, path, ..
            } => format!("dev:write:{}:{}", project_id, path),
            GuiAction::DevEditFile {
                project_id, path, ..
            } => format!("dev:edit:{}:{}", project_id, path),
            GuiAction::DevBuildApk {
                project_id,
                install,
                ..
            } => format!("dev:build:{}:{}", project_id, install),
            GuiAction::DevReadLogcat { package_name, .. } => {
                format!("dev:logcat:{:?}", package_name)
            }
            GuiAction::DevInspectApp {
                package_name, mode, ..
            } => format!("dev:inspect:{:?}:{:?}", package_name, mode),
            GuiAction::VirtualDisplay { operation, .. } => format!("vdisplay:{}", operation),
            GuiAction::ProbeForensics {
                focus,
                package_name,
                ..
            } => format!("forensics:{}:{:?}", focus, package_name),
            GuiAction::KvmStatus => "kvm:status".to_string(),
            GuiAction::KvmUsbGadget { profile, .. } => format!("kvm:gadget:{}", profile),
            GuiAction::KvmIso { operation, path, .. } => format!("kvm:iso:{}:{:?}", operation, path),
            GuiAction::KvmCaptureCamera { lens, .. } => format!("kvm:camera:{}", lens),
            GuiAction::KvmHidKey { keys, .. } => format!("kvm:key:{}", keys),
            GuiAction::KvmHidType { text, .. } => format!("kvm:type:{}", text.len()),
            GuiAction::KvmHidMouse { operation, .. } => format!("kvm:mouse:{}", operation),
            GuiAction::PilotAnalyzeApk {
                package_name, mode, ..
            } => format!("pilot:analyze:{}:{}", package_name, mode),
            GuiAction::PilotStatus => "pilot:status".to_string(),
            GuiAction::PilotRules {
                operation,
                package_name,
                ..
            } => format!("pilot:rules:{}:{}", package_name, operation),
            GuiAction::PilotScripts {
                operation,
                package_name,
                script_id,
                ..
            } => format!("pilot:scripts:{}:{}:{:?}", package_name, operation, script_id),
            GuiAction::PilotDeployScript {
                package_name,
                script_id,
                ..
            } => format!("pilot:script:{}:{}", package_name, script_id),
            GuiAction::PilotReadLogs { package_name, .. } => format!("pilot:logs:{}", package_name),
            GuiAction::ReadSpilledOutput {
                spill_id,
                query,
                start_line,
                ..
            } => format!("spill:read:{}:{:?}:{:?}", spill_id, query, start_line),
            GuiAction::MemorySave { category, key, .. } => {
                format!("memory:save:{}:{}", category, key)
            }
            GuiAction::MemorySearch {
                query, category, ..
            } => format!("memory:search:{:?}:{:?}", category, query),
            GuiAction::MemoryDelete { id } => format!("memory:delete:{}", id),
            GuiAction::MemoryConsolidate { mode, dry_run } => format!(
                "memory:consolidate:{}:{}",
                mode.as_deref().unwrap_or("local"),
                dry_run
            ),
            GuiAction::CalendarListEvents {
                start, end, query, ..
            } => format!("personal:calendar:{:?}:{:?}:{:?}", start, end, query),
            GuiAction::ContactsSearch { query, .. } => {
                format!("personal:contacts:{}", query.trim().len())
            }
            GuiAction::LocalDocsSearch { query, subdir, .. } => {
                format!("personal:docs_search:{:?}:{:?}", subdir, query)
            }
            GuiAction::LocalDocsRead { path, page, .. } => {
                format!("personal:docs_read:{}:{:?}", path.trim(), page)
            }
            GuiAction::SchedulerList => "scheduler:list".to_string(),
            GuiAction::SchedulerUpsert {
                name, trigger_type, ..
            } => format!("scheduler:upsert:{}:{}", trigger_type, name.trim()),
            GuiAction::SchedulerDelete { id } => format!("scheduler:delete:{}", id.trim()),
            GuiAction::SchedulerToggle { id, enabled } => {
                format!("scheduler:toggle:{}:{}", id.trim(), enabled)
            }
            GuiAction::UpdateTodo { items } => format!("todo:update:{}", items.len()),
            GuiAction::JobStart { kind, label, .. } => format!("job:start:{}:{:?}", kind, label),
            GuiAction::JobStatus { job_id, .. } => format!("job:status:{:?}", job_id),
            GuiAction::JobCancel { job_id } => format!("job:cancel:{}", job_id),
            GuiAction::DelegateSubagent {
                goal,
                profile,
                virtual_display,
                ..
            } => format!("subagent:{:?}:{}:{}", profile, virtual_display, goal.len()),
            GuiAction::McpListTools {
                server_id,
                group,
                tag,
                ..
            } => format!("mcp:list:{:?}:{:?}:{:?}", server_id, group, tag),
            GuiAction::McpCallTool {
                server_id,
                tool_name,
                ..
            } => format!("mcp:call:{}:{}", server_id, tool_name),
            GuiAction::SshListHosts { group, tag } => {
                format!("ssh:list:{:?}:{:?}", group, tag)
            }
            GuiAction::SshExec {
                host_id, command, ..
            } => format!("ssh:exec:{}:{}", host_id, command),
            GuiAction::AskUser { .. } => "ask_user".to_string(),
            GuiAction::WebFetch { url, .. } => format!("web:fetch:{}", url),
            GuiAction::WebSearch { query, .. } => format!("web:search:{}", query),
            GuiAction::Done { .. } => "done".to_string(),
            GuiAction::Fail { .. } => "fail".to_string(),
        }
    }

    /// Map a `GuiAction::JobStart` into the exact underlying `GuiAction` so `mh-policy` and
    /// `mh-core`'s background `JobManager` always evaluate and execute the identical action.
    pub fn resolve_job_inner_action(&self) -> std::result::Result<GuiAction, String> {
        let GuiAction::JobStart {
            kind,
            command,
            as_root,
            purpose,
            project_id,
            install,
            clean,
            focus,
            package_name,
            sample_secs,
            lines,
            ..
        } = self
        else {
            return Err("not a job_start action".to_string());
        };

        match kind.trim().to_ascii_lowercase().as_str() {
            "shell" => {
                let cmd = command
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .ok_or_else(|| "job_start(kind='shell') requires 'command'".to_string())?;
                Ok(GuiAction::Shell {
                    command: cmd.to_string(),
                    as_root: *as_root,
                    purpose: purpose.clone(),
                })
            }
            "dev_build_apk" | "build_apk" => {
                let pid = project_id
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .ok_or_else(|| "job_start(kind='dev_build_apk') requires 'project_id'".to_string())?;
                Ok(GuiAction::DevBuildApk {
                    project_id: pid.to_string(),
                    install: *install,
                    clean: *clean,
                })
            }
            "forensics" | "probe_forensics" => Ok(GuiAction::ProbeForensics {
                focus: focus
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .unwrap_or("all")
                    .to_string(),
                package_name: package_name.clone(),
                sample_secs: *sample_secs,
            }),
            "logcat" | "dev_read_logcat" => Ok(GuiAction::DevReadLogcat {
                package_name: package_name.clone(),
                tag: None,
                errors_only: false,
                lines: *lines,
            }),
            other => Err(format!(
                "unsupported job_start kind '{}' (expected shell | dev_build_apk | forensics | logcat)",
                other
            )),
        }
    }
}
