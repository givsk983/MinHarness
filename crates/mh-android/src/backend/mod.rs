mod actions;
mod dev;
mod kvm;
mod observe;
mod personal;
mod pilot;
mod shell;
mod vdisplay;
#[cfg(test)]
mod tests;

pub use shell::{clip_utf8_output, shell_single_quote};

use crate::apps::AppEntry;
use crate::bridge::{DeviceBridgeClient, VirtualDisplayInfo};
use crate::dev_builder::DevConfig;
use crate::dex_analyzer::ApkAnalyzeRequest;
use crate::types::{DeviceInfo, DisplayTarget, GuiAction, UiSnapshot, VDisplayFrameResult};
use anyhow::{anyhow, Result};
use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::time::{Duration, Instant};
use tokio::sync::{Mutex, OnceCell, RwLock};
use tracing::warn;

const PKG_CACHE_TTL: Duration = Duration::from_secs(300);

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum TransportMode {
    Adb,
    Local,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum TextInputMode {
    Auto,
    Clipboard,
    AdbKeyboard,
    Input,
}

fn default_true() -> bool {
    true
}

fn default_cmd_timeout() -> u64 {
    25
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DeviceConfig {
    pub transport: TransportMode,
    pub serial: Option<String>,
    pub adb_path: String,
    pub use_root: bool,
    pub text_input: TextInputMode,
    pub capture_screenshots: bool,
    #[serde(default = "default_true")]
    pub enable_dex_bridge: bool,
    #[serde(default = "default_cmd_timeout")]
    pub command_timeout_secs: u64,
    #[serde(default)]
    pub github_proxy: Option<String>,
    #[serde(default)]
    pub dev: DevConfig,
}

impl Default for DeviceConfig {
    fn default() -> Self {
        Self {
            transport: if cfg!(target_os = "android") {
                TransportMode::Local
            } else {
                TransportMode::Adb
            },
            serial: None,
            adb_path: "adb".to_string(),
            use_root: true,
            text_input: TextInputMode::Auto,
            capture_screenshots: true,
            enable_dex_bridge: true,
            command_timeout_secs: 25,
            github_proxy: None,
            dev: DevConfig::default(),
        }
    }
}

#[async_trait]
pub trait DeviceBackend: Send + Sync {
    async fn device_info(&self) -> Result<DeviceInfo>;
    async fn list_packages(&self) -> Result<Vec<String>>;
    async fn observe(&self, capture_screenshot: bool) -> Result<UiSnapshot>;
    async fn observe_on(&self, _target: DisplayTarget, capture_screenshot: bool) -> Result<UiSnapshot> {
        self.observe(capture_screenshot).await
    }
    async fn observe_som_on(&self, target: DisplayTarget) -> Result<UiSnapshot> {
        let mut snap = self.observe_on(target, true).await?;
        snap.som_marks = crate::som::select_som_marks(&snap.nodes, snap.screen);
        snap.som_annotated = false;
        Ok(snap)
    }
    async fn execute_action(&self, action: &GuiAction, last_snapshot: &UiSnapshot) -> Result<String>;
    async fn execute_action_on(
        &self,
        _target: DisplayTarget,
        action: &GuiAction,
        last_snapshot: &UiSnapshot,
    ) -> Result<String> {
        self.execute_action(action, last_snapshot).await
    }
    async fn ensure_virtual_display(
        &self,
        width: Option<u32>,
        height: Option<u32>,
        dpi: Option<u32>,
    ) -> Result<VirtualDisplayInfo> {
        let val = self
            .virtual_display_control("use_virtual", width, height, dpi)
            .await?;
        let display_id = val.get("display_id").and_then(|v| v.as_u64()).unwrap_or(0) as u32;
        Ok(VirtualDisplayInfo {
            active: val.get("active").and_then(|v| v.as_bool()).unwrap_or(true),
            display_id,
            width: val.get("width").and_then(|v| v.as_u64()).unwrap_or(1080) as u32,
            height: val.get("height").and_then(|v| v.as_u64()).unwrap_or(2400) as u32,
            dpi: val.get("dpi").and_then(|v| v.as_u64()).unwrap_or(420) as u32,
            flags: val.get("flags").and_then(|v| v.as_u64()).unwrap_or(0) as u32,
            tier: val.get("tier").and_then(|v| v.as_u64()).unwrap_or(0) as u8,
        })
    }
    async fn foreground_package_on(&self, target: DisplayTarget) -> Result<Option<String>> {
        let snap = self.observe_on(target, false).await?;
        let pkg = snap.foreground_package.trim().to_string();
        if pkg.is_empty() || pkg == "unknown" || pkg == "virtual_display" {
            Ok(None)
        } else {
            Ok(Some(pkg))
        }
    }
    async fn run_shell(&self, cmd: &str, as_root: bool) -> Result<String>;
    async fn update_runtime_config(&self, _github_proxy: Option<String>) {}
    async fn dev_sdk_status(&self) -> Result<serde_json::Value> {
        Ok(serde_json::json!({
            "ok": false,
            "ready": false,
            "xposed_ready": false,
            "error": "dev SDK status unavailable on this backend"
        }))
    }
    async fn active_display_id(&self) -> u32 {
        0
    }
    async fn set_active_display_id(&self, _display_id: u32) -> Result<()> {
        Ok(())
    }
    async fn virtual_display_status(&self) -> Result<serde_json::Value> {
        Ok(serde_json::json!({
            "ok": false,
            "active": false,
            "display_id": 0,
            "active_display_id": 0,
            "error": "virtual display unavailable on this backend"
        }))
    }
    async fn virtual_display_control(
        &self,
        _operation: &str,
        _width: Option<u32>,
        _height: Option<u32>,
        _dpi: Option<u32>,
    ) -> Result<serde_json::Value> {
        Err(anyhow!("virtual display unavailable on this backend"))
    }
    async fn virtual_display_screenshot(&self) -> Result<(Vec<u8>, String)> {
        Err(anyhow!("virtual display screenshot unavailable on this backend"))
    }
    async fn virtual_display_screenshot_with_options(
        &self,
        _quality: u8,
        _max_dim: u32,
        _since_seq: Option<u64>,
    ) -> Result<VDisplayFrameResult> {
        let (bytes, mime) = self.virtual_display_screenshot().await?;
        Ok(VDisplayFrameResult::Frame {
            bytes,
            mime,
            frame_seq: 0,
            display_id: 0,
            width: 0,
            height: 0,
        })
    }
    async fn run_forensics(
        &self,
        _focus: &str,
        _package_name: Option<&str>,
        _sample_secs: u32,
    ) -> Result<String> {
        Err(anyhow!("forensics unavailable on this backend"))
    }
    async fn capture_camera_frame(
        &self,
        _lens: &str,
        _quality: u8,
    ) -> Result<(Vec<u8>, String, u32, u32)> {
        Err(anyhow!("camera capture unavailable on this backend"))
    }
    async fn kvm_status(&self) -> Result<serde_json::Value> {
        Ok(serde_json::json!({
            "ok": false,
            "error": "KVM unavailable on this backend"
        }))
    }
    async fn kvm_control_gadget(
        &self,
        _profile: &str,
        _keep_adb: bool,
        _mouse_mode: Option<&str>,
        _iso_path: Option<&str>,
        _cdrom: bool,
        _read_only: bool,
    ) -> Result<String> {
        Err(anyhow!("USB gadget control unavailable on this backend"))
    }
    async fn kvm_control_iso(
        &self,
        _operation: &str,
        _path: Option<&str>,
        _cdrom: bool,
        _read_only: bool,
        _size_mb: Option<u32>,
    ) -> Result<String> {
        Err(anyhow!("ISO control unavailable on this backend"))
    }
    async fn kvm_send_hid(&self, _action: &GuiAction) -> Result<String> {
        Err(anyhow!("USB HID injection unavailable on this backend"))
    }
    async fn pilot_status(&self) -> Result<serde_json::Value> {
        Err(anyhow!("LSPilot status unavailable on this backend"))
    }
    async fn pilot_analyze_apk(&self, _package_name: &str, _req: &ApkAnalyzeRequest) -> Result<String> {
        Err(anyhow!("APK analysis unavailable on this backend"))
    }
    async fn pilot_rules_manage(
        &self,
        _operation: &str,
        _package_name: &str,
        _rule_json: Option<&str>,
        _rule_id: Option<&str>,
        _enabled: Option<bool>,
        _restart_target: bool,
    ) -> Result<serde_json::Value> {
        Err(anyhow!("LSPilot rules management unavailable on this backend"))
    }
    async fn pilot_scripts_manage(
        &self,
        _operation: &str,
        _package_name: &str,
        _script_id: Option<&str>,
        _restart_target: bool,
    ) -> Result<serde_json::Value> {
        Err(anyhow!("LSPilot scripts management unavailable on this backend"))
    }
    async fn pilot_deploy_script(
        &self,
        _package_name: &str,
        _script_id: &str,
        _class_name: Option<&str>,
        _java_source: &str,
        _restart_target: bool,
    ) -> Result<String> {
        Err(anyhow!("LSPilot script deployment unavailable on this backend"))
    }
    async fn pilot_read_logs(&self, _package_name: &str, _lines: u32) -> Result<String> {
        Err(anyhow!("LSPilot log reader unavailable on this backend"))
    }
    async fn pilot_cleanup_package(&self, _package_name: &str, _force_stop: bool) -> Result<serde_json::Value> {
        Err(anyhow!("LSPilot package cleanup unavailable on this backend"))
    }
    async fn calendar_list_events(
        &self,
        _start_ms: i64,
        _end_ms: i64,
        _query: Option<&str>,
        _limit: usize,
    ) -> Result<serde_json::Value> {
        Err(anyhow!("calendar_list_events unavailable on this backend"))
    }
    async fn contacts_search(&self, _query: &str, _limit: usize) -> Result<serde_json::Value> {
        Err(anyhow!("contacts_search unavailable on this backend"))
    }
    async fn local_docs_search(
        &self,
        _allowlist: &[String],
        _query: Option<&str>,
        _subdir: Option<&str>,
        _limit: usize,
    ) -> Result<serde_json::Value> {
        Err(anyhow!("local_docs_search unavailable on this backend"))
    }
    async fn local_docs_read(
        &self,
        _allowlist: &[String],
        _path: &str,
        _max_chars: usize,
    ) -> Result<serde_json::Value> {
        Err(anyhow!("local_docs_read unavailable on this backend"))
    }
    async fn pdf_render_page(
        &self,
        _allowlist: &[String],
        _path: &str,
        _page_index: u32,
    ) -> Result<(Vec<u8>, String, u32, u32)> {
        Err(anyhow!("pdf_render_page unavailable on this backend"))
    }
}

pub(super) struct CachedPackages {
    pub(super) fetched_at: Instant,
    pub(super) packages: Vec<String>,
    pub(super) labeled_apps: Vec<AppEntry>,
}

pub struct ShellDeviceBackend {
    pub(super) cfg: DeviceConfig,
    pub(super) github_proxy: RwLock<Option<String>>,
    pub(super) packages_cache: RwLock<Option<CachedPackages>>,
    pub(super) ksu_no_new_privs: OnceCell<bool>,
    pub(super) bridge: DeviceBridgeClient,
    pub(super) xml_seq: AtomicU64,
    pub(super) active_display_id: AtomicU32,
    pub(super) vdisplay_meta: RwLock<Option<VirtualDisplayInfo>>,
    pub(super) clipboard_lock: Mutex<()>,
}

impl ShellDeviceBackend {
    pub fn new(cfg: DeviceConfig) -> Self {
        let proxy = cfg.github_proxy.clone();
        let bridge = DeviceBridgeClient::new(cfg.clone());
        Self {
            cfg,
            github_proxy: RwLock::new(proxy),
            packages_cache: RwLock::new(None),
            ksu_no_new_privs: OnceCell::new(),
            bridge,
            xml_seq: AtomicU64::new(1),
            active_display_id: AtomicU32::new(0),
            vdisplay_meta: RwLock::new(None),
            clipboard_lock: Mutex::new(()),
        }
    }
}

#[async_trait]
impl DeviceBackend for ShellDeviceBackend {
    async fn update_runtime_config(&self, github_proxy: Option<String>) {
        *self.github_proxy.write().await = github_proxy.filter(|s| !s.trim().is_empty());
    }

    async fn dev_sdk_status(&self) -> Result<serde_json::Value> {
        let report = self.probe_dev_sdk_status().await?;
        let mut val = serde_json::to_value(report)?;
        if let Some(obj) = val.as_object_mut() {
            obj.insert("ok".to_string(), serde_json::Value::Bool(true));
        }
        Ok(val)
    }

    async fn active_display_id(&self) -> u32 {
        self.active_display_id.load(Ordering::Relaxed)
    }

    async fn set_active_display_id(&self, display_id: u32) -> Result<()> {
        self.active_display_id.store(display_id, Ordering::Relaxed);
        Ok(())
    }

    async fn virtual_display_status(&self) -> Result<serde_json::Value> {
        self.virtual_display_status_impl().await
    }

    async fn virtual_display_control(
        &self,
        operation: &str,
        width: Option<u32>,
        height: Option<u32>,
        dpi: Option<u32>,
    ) -> Result<serde_json::Value> {
        self.virtual_display_control_impl(operation, width, height, dpi)
            .await
    }

    async fn virtual_display_screenshot(&self) -> Result<(Vec<u8>, String)> {
        self.virtual_display_screenshot_impl().await
    }

    async fn virtual_display_screenshot_with_options(
        &self,
        quality: u8,
        max_dim: u32,
        since_seq: Option<u64>,
    ) -> Result<VDisplayFrameResult> {
        self.virtual_display_screenshot_with_options_impl(quality, max_dim, since_seq)
            .await
    }

    async fn run_forensics(
        &self,
        focus: &str,
        package_name: Option<&str>,
        sample_secs: u32,
    ) -> Result<String> {
        self.run_forensics_impl(focus, package_name, sample_secs).await
    }

    async fn device_info(&self) -> Result<DeviceInfo> {
        self.device_info_impl().await
    }

    async fn list_packages(&self) -> Result<Vec<String>> {
        self.list_packages_impl().await
    }

    async fn observe(&self, capture_screenshot: bool) -> Result<UiSnapshot> {
        self.observe_impl(capture_screenshot).await
    }

    async fn observe_on(&self, target: DisplayTarget, capture_screenshot: bool) -> Result<UiSnapshot> {
        self.observe_on_impl(target, capture_screenshot).await
    }

    async fn observe_som_on(&self, target: DisplayTarget) -> Result<UiSnapshot> {
        self.observe_som_on_impl(target).await
    }

    async fn execute_action(&self, action: &GuiAction, last_snapshot: &UiSnapshot) -> Result<String> {
        self.execute_action_impl(action, last_snapshot).await
    }

    async fn execute_action_on(
        &self,
        target: DisplayTarget,
        action: &GuiAction,
        last_snapshot: &UiSnapshot,
    ) -> Result<String> {
        self.execute_action_on_impl(target, action, last_snapshot).await
    }

    async fn ensure_virtual_display(
        &self,
        width: Option<u32>,
        height: Option<u32>,
        dpi: Option<u32>,
    ) -> Result<VirtualDisplayInfo> {
        self.ensure_virtual_display_impl(width, height, dpi).await
    }

    async fn foreground_package_on(&self, target: DisplayTarget) -> Result<Option<String>> {
        self.foreground_package_on_impl(target).await
    }

    async fn run_shell(&self, cmd: &str, as_root: bool) -> Result<String> {
        if as_root && !self.cfg.use_root {
            warn!("root shell requested but use_root=false; running unprivileged");
        }
        self.exec_text(cmd, as_root).await
    }

    async fn capture_camera_frame(
        &self,
        lens: &str,
        quality: u8,
    ) -> Result<(Vec<u8>, String, u32, u32)> {
        self.capture_camera_frame_impl(lens, quality).await
    }

    async fn kvm_status(&self) -> Result<serde_json::Value> {
        self.kvm_status_impl().await
    }

    async fn kvm_control_gadget(
        &self,
        profile: &str,
        keep_adb: bool,
        mouse_mode: Option<&str>,
        iso_path: Option<&str>,
        cdrom: bool,
        read_only: bool,
    ) -> Result<String> {
        self.kvm_control_gadget_impl(profile, keep_adb, mouse_mode, iso_path, cdrom, read_only)
            .await
    }

    async fn kvm_control_iso(
        &self,
        operation: &str,
        path: Option<&str>,
        cdrom: bool,
        read_only: bool,
        size_mb: Option<u32>,
    ) -> Result<String> {
        self.kvm_control_iso_impl(operation, path, cdrom, read_only, size_mb)
            .await
    }

    async fn kvm_send_hid(&self, action: &GuiAction) -> Result<String> {
        self.kvm_send_hid_impl(action).await
    }

    async fn pilot_status(&self) -> Result<serde_json::Value> {
        self.pilot_status_impl().await
    }

    async fn pilot_analyze_apk(&self, package_name: &str, req: &ApkAnalyzeRequest) -> Result<String> {
        self.pilot_analyze_apk_impl(package_name, req).await
    }

    async fn pilot_rules_manage(
        &self,
        operation: &str,
        package_name: &str,
        rule_json: Option<&str>,
        rule_id: Option<&str>,
        enabled: Option<bool>,
        restart_target: bool,
    ) -> Result<serde_json::Value> {
        self.pilot_rules_manage_impl(
            operation,
            package_name,
            rule_json,
            rule_id,
            enabled,
            restart_target,
        )
        .await
    }

    async fn pilot_scripts_manage(
        &self,
        operation: &str,
        package_name: &str,
        script_id: Option<&str>,
        restart_target: bool,
    ) -> Result<serde_json::Value> {
        self.pilot_scripts_manage_impl(operation, package_name, script_id, restart_target)
            .await
    }

    async fn pilot_deploy_script(
        &self,
        package_name: &str,
        script_id: &str,
        class_name: Option<&str>,
        java_source: &str,
        restart_target: bool,
    ) -> Result<String> {
        self.pilot_deploy_script_impl(
            package_name,
            script_id,
            class_name,
            java_source,
            restart_target,
        )
        .await
    }

    async fn pilot_read_logs(&self, package_name: &str, lines: u32) -> Result<String> {
        self.pilot_read_logs_impl(package_name, lines).await
    }

    async fn pilot_cleanup_package(
        &self,
        package_name: &str,
        force_stop: bool,
    ) -> Result<serde_json::Value> {
        self.pilot_cleanup_package_impl(package_name, force_stop)
            .await
    }

    async fn calendar_list_events(
        &self,
        start_ms: i64,
        end_ms: i64,
        query: Option<&str>,
        limit: usize,
    ) -> Result<serde_json::Value> {
        self.calendar_list_events_impl(start_ms, end_ms, query, limit)
            .await
    }

    async fn contacts_search(&self, query: &str, limit: usize) -> Result<serde_json::Value> {
        self.contacts_search_impl(query, limit).await
    }

    async fn local_docs_search(
        &self,
        allowlist: &[String],
        query: Option<&str>,
        subdir: Option<&str>,
        limit: usize,
    ) -> Result<serde_json::Value> {
        self.local_docs_search_impl(allowlist, query, subdir, limit)
            .await
    }

    async fn local_docs_read(
        &self,
        allowlist: &[String],
        path: &str,
        max_chars: usize,
    ) -> Result<serde_json::Value> {
        self.local_docs_read_impl(allowlist, path, max_chars).await
    }

    async fn pdf_render_page(
        &self,
        allowlist: &[String],
        path: &str,
        page_index: u32,
    ) -> Result<(Vec<u8>, String, u32, u32)> {
        self.pdf_render_page_impl(allowlist, path, page_index).await
    }
}
