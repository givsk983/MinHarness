use crate::apps::{resolve_package_with_labels, AppEntry};
use crate::bridge::{DeviceBridgeClient, VirtualDisplayInfo};
use crate::dev_builder::{
    build_art_java_cmd, clip_utf8_head_tail, merge_apk_with_dex_and_align, parse_manifest_meta,
    render_lsposed_starter_project, render_starter_project, sanitize_rel_path,
    stream_download_github_release_to_file, validate_local_archive_path, validate_package_name,
    validate_project_id, DevConfig, SdkComponentCheck, SdkStatusReport,
};
use crate::dex_analyzer::{analyze_apk_bytes, ApkAnalyzeRequest};
use crate::geek::{
    build_forensics_script, build_ksu_module_command, build_ksu_module_zip_from_spec,
    build_probe_script, fetch_github_release_asset, sanitize_dest_dir, sanitize_output_zip_path,
    validate_module_id, KsuModuleSpec,
};
use crate::pilot::{
    build_cleanup_package_script, build_deploy_script_cmd, build_manage_scripts_script,
    build_pilot_status_script, build_read_pilot_logs_script, build_sync_rules_script,
    normalize_pilot_rule, validate_pilot_id, PilotPackageRules, PilotRule, PILOT_ROOT_DIR,
};
use crate::types::{DeviceInfo, GuiAction, ScreenSize, UiSnapshot};
use crate::ui_tree::{compute_state_hash, parse_ui_xml_with_meta, UiTreeOptions};
use crate::usb_kvm::{
    build_gadget_profile_script, build_hid_shell_write_cmd, build_iso_control_script,
    build_kvm_probe_script, encode_ascii_char, encode_keyboard_report, encode_mouse_abs_report,
    encode_mouse_rel_report, mouse_button_mask, parse_key_combo, write_hid_report_nonblock,
};
use anyhow::{anyhow, Context, Result};
use async_trait::async_trait;
use base64::Engine as _;
use serde::{Deserialize, Serialize};
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::time::{Duration, Instant};
use tokio::process::Command;
use tokio::sync::{OnceCell, RwLock};
use tokio::time::{sleep, timeout};
use tracing::{debug, warn};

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
    async fn execute_action(&self, action: &GuiAction, last_snapshot: &UiSnapshot) -> Result<String>;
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
}

struct CachedPackages {
    fetched_at: Instant,
    packages: Vec<String>,
    labeled_apps: Vec<AppEntry>,
}

pub struct ShellDeviceBackend {
    cfg: DeviceConfig,
    github_proxy: RwLock<Option<String>>,
    packages_cache: RwLock<Option<CachedPackages>>,
    ksu_no_new_privs: OnceCell<bool>,
    bridge: DeviceBridgeClient,
    xml_seq: AtomicU64,
    active_display_id: AtomicU32,
    vdisplay_meta: RwLock<Option<VirtualDisplayInfo>>,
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
        }
    }

    fn input_prefix(&self) -> String {
        let disp = self.active_display_id.load(Ordering::Relaxed);
        if disp > 0 {
            format!("input -d {}", disp)
        } else {
            "input".to_string()
        }
    }

    async fn has_ksu_no_new_privs(&self) -> bool {
        *self
            .ksu_no_new_privs
            .get_or_init(|| async {
                let mut c = Command::new("/system/bin/sh");
                c.args([
                    "-c",
                    "if [ $(id -u) -eq 0 ] && su --help 2>&1 | grep -q ksu-no-new-privs; then echo 1; else echo 0; fi",
                ]);
                c.kill_on_drop(true);
                match timeout(Duration::from_secs(3), c.output()).await {
                    Ok(Ok(o)) => String::from_utf8_lossy(&o.stdout).trim() == "1",
                    _ => false,
                }
            })
            .await
    }

    async fn exec_raw_timeout(
        &self,
        shell_cmd: &str,
        as_root: bool,
        timeout_secs: u64,
    ) -> Result<Vec<u8>> {
        let mut cmd = match self.cfg.transport {
            TransportMode::Adb => {
                let mut c = Command::new(&self.cfg.adb_path);
                if let Some(serial) = self.cfg.serial.as_deref().filter(|s| !s.is_empty()) {
                    c.args(["-s", serial]);
                }
                c.arg("shell");
                if as_root && self.cfg.use_root {
                    c.arg(format!("su -c {}", shell_single_quote(shell_cmd)));
                } else {
                    c.arg(shell_cmd);
                }
                c
            }
            TransportMode::Local => {
                let mut c = Command::new("/system/bin/sh");
                if as_root && self.cfg.use_root {
                    c.args(["-c", shell_cmd]);
                } else {
                    let q = shell_single_quote(shell_cmd);
                    let use_nnp = self.has_ksu_no_new_privs().await;
                    let wrapped = if use_nnp {
                        format!(
                            "if [ $(id -u) -eq 0 ]; then su --ksu-no-new-privs 2000 -c {}; else {}; fi",
                            q, shell_cmd
                        )
                    } else {
                        format!(
                            "if [ $(id -u) -eq 0 ]; then su 2000 -c {}; else {}; fi",
                            q, shell_cmd
                        )
                    };
                    c.args(["-c", &wrapped]);
                }
                c
            }
        };

        cmd.kill_on_drop(true);

        debug!(
            transport = ?self.cfg.transport,
            as_root,
            timeout_secs,
            cmd = shell_cmd,
            "exec device cmd"
        );

        let output = timeout(Duration::from_secs(timeout_secs.max(3)), cmd.output())
            .await
            .map_err(|_| {
                anyhow!(
                    "device command timed out after {}s: {}",
                    timeout_secs,
                    clip_utf8_output(shell_cmd, 120)
                )
            })?
            .with_context(|| format!("failed to spawn command for {:?}", self.cfg.transport))?;

        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr);
            let stdout = String::from_utf8_lossy(&output.stdout);
            return Err(anyhow!(
                "device command failed (exit {:?}): {} {}",
                output.status.code(),
                stderr.trim(),
                stdout.trim()
            ));
        }

        Ok(output.stdout)
    }

    async fn exec_raw(&self, shell_cmd: &str, as_root: bool) -> Result<Vec<u8>> {
        self.exec_raw_timeout(shell_cmd, as_root, self.cfg.command_timeout_secs)
            .await
    }

    async fn exec_text(&self, shell_cmd: &str, as_root: bool) -> Result<String> {
        let bytes = self.exec_raw(shell_cmd, as_root).await?;
        Ok(String::from_utf8_lossy(&bytes).into_owned())
    }

    async fn exec_text_timeout(
        &self,
        shell_cmd: &str,
        as_root: bool,
        timeout_secs: u64,
    ) -> Result<String> {
        let bytes = self.exec_raw_timeout(shell_cmd, as_root, timeout_secs).await?;
        Ok(String::from_utf8_lossy(&bytes).into_owned())
    }

    async fn get_cached_apps(&self, force_refresh: bool) -> Result<(Vec<String>, Vec<AppEntry>)> {
        if !force_refresh {
            if let Some(cached) = self.packages_cache.read().await.as_ref() {
                if cached.fetched_at.elapsed() < PKG_CACHE_TTL {
                    return Ok((cached.packages.clone(), cached.labeled_apps.clone()));
                }
            }
        }
        let (pkgs_res, labeled_res) = tokio::join!(self.list_packages(), self.bridge.list_apps());
        let pkgs = pkgs_res?;
        let labeled = labeled_res.unwrap_or_default();
        *self.packages_cache.write().await = Some(CachedPackages {
            fetched_at: Instant::now(),
            packages: pkgs.clone(),
            labeled_apps: labeled.clone(),
        });
        Ok((pkgs, labeled))
    }

    async fn capture_ui_xml_shell(&self) -> Result<String> {
        let seq = self.xml_seq.fetch_add(1, Ordering::Relaxed);
        let tmp_path = format!("/data/local/tmp/mh_ui_{}_{}.xml", std::process::id(), seq);
        let dump_cmd = format!(
            "rm -f {p} && uiautomator dump {p} >/dev/null 2>&1 && cat {p}; rm -f {p}",
            p = tmp_path
        );
        for attempt in 0..2 {
            if let Ok(xml) = self.exec_text_timeout(&dump_cmd, false, 12).await {
                if xml.contains("<hierarchy") {
                    return Ok(xml);
                }
            }
            if self.cfg.use_root {
                if let Ok(xml) = self.exec_text_timeout(&dump_cmd, true, 12).await {
                    if xml.contains("<hierarchy") {
                        return Ok(xml);
                    }
                }
            }
            if attempt == 0 {
                sleep(Duration::from_millis(220)).await;
            }
        }
        Err(anyhow!(
            "uiautomator dump returned empty XML (screen may be locked, off, or busy animating)"
        ))
    }

    async fn capture_screenshot_shell(&self) -> Option<(Vec<u8>, String)> {
        let result = match self.cfg.transport {
            TransportMode::Adb => {
                let mut c = Command::new(&self.cfg.adb_path);
                if let Some(serial) = self.cfg.serial.as_deref().filter(|s| !s.is_empty()) {
                    c.args(["-s", serial]);
                }
                c.args(["exec-out", "screencap", "-p"]);
                c.kill_on_drop(true);
                timeout(Duration::from_secs(10), c.output())
                    .await
                    .ok()
                    .and_then(|r| r.ok())
                    .filter(|o| o.status.success())
                    .map(|o| o.stdout)
            }
            TransportMode::Local => self.exec_raw_timeout("screencap -p", true, 10).await.ok(),
        };

        result
            .filter(|bytes| bytes.len() > 8 && &bytes[..8] == b"\x89PNG\r\n\x1a\n")
            .map(|b| (b, "image/png".to_string()))
    }

    async fn read_clipboard_impl(&self) -> Result<String> {
        if let Ok(txt) = self.bridge.clip_get().await {
            return Ok(txt);
        }
        let apk_cmd = "APK=$(pm path com.minharness.app 2>/dev/null | head -n 1 | cut -d: -f2); if [ -n \"$APK\" ]; then CLASSPATH=\"$APK\" app_process / com.minharness.app.RootClipboard --get; else exit 2; fi";
        if let Ok(out) = self.exec_text_timeout(apk_cmd, true, 6).await {
            if let Some(b64) = out.trim().strip_prefix("CLIP:") {
                let raw = base64::engine::general_purpose::STANDARD
                    .decode(b64.trim())
                    .unwrap_or_default();
                return Ok(String::from_utf8_lossy(&raw).into_owned());
            }
        }
        Err(anyhow!("clipboard read unavailable on this device"))
    }

    async fn write_clipboard_impl(&self, text: &str) -> Result<()> {
        if self.bridge.clip_set(text).await.is_ok() {
            return Ok(());
        }
        let b64 = base64::engine::general_purpose::STANDARD.encode(text.as_bytes());
        let apk_bridge_cmd = format!(
            "APK=$(pm path com.minharness.app 2>/dev/null | head -n 1 | cut -d: -f2); if [ -n \"$APK\" ]; then CLASSPATH=\"$APK\" app_process / com.minharness.app.RootClipboard {}; else exit 2; fi",
            shell_single_quote(&b64)
        );
        let bridge_ok = self
            .exec_text_timeout(&apk_bridge_cmd, true, 6)
            .await
            .map(|o| o.contains("OK"))
            .unwrap_or(false);

        if !bridge_ok {
            let set_cmd = format!("cmd clipboard set-text {}", shell_single_quote(text));
            let out = self.exec_text_timeout(&set_cmd, true, 6).await?;
            let lower = out.to_lowercase();
            if lower.contains("unknown")
                || lower.contains("error")
                || lower.contains("no shell command")
            {
                return Err(anyhow!("clipboard helper unavailable: {}", out.trim()));
            }
        }
        Ok(())
    }

    async fn type_text_impl(
        &self,
        text: &str,
        clear_first: bool,
        press_enter: bool,
    ) -> Result<String> {
        let inp = self.input_prefix();
        if clear_first {
            let _ = self
                .exec_text(
                    &format!(
                        "{inp} keyevent KEYCODE_MOVE_END; {inp} keycombination 113 29; {inp} keyevent KEYCODE_DEL",
                        inp = inp
                    ),
                    false,
                )
                .await;
        }

        let is_simple_ascii = text.chars().all(|c| {
            c.is_ascii_graphic()
                && !matches!(
                    c,
                    '\'' | '"' | '\\' | '$' | '`' | '&' | ';' | '|' | '(' | ')' | '<' | '>' | '%'
                )
        });

        let method_used = match self.cfg.text_input {
            TextInputMode::Input => {
                self.input_ascii(text).await?;
                "input_text"
            }
            TextInputMode::AdbKeyboard => {
                self.input_via_adb_keyboard(text).await?;
                "adb_keyboard"
            }
            TextInputMode::Clipboard => {
                self.input_via_clipboard(text).await?;
                "clipboard_paste"
            }
            TextInputMode::Auto => {
                if is_simple_ascii {
                    self.input_ascii(text).await?;
                    "input_text"
                } else if self.is_adb_keyboard_active().await {
                    self.input_via_adb_keyboard(text).await?;
                    "adb_keyboard"
                } else if self.input_via_clipboard(text).await.is_ok() {
                    "clipboard_paste"
                } else if text.is_ascii() {
                    self.input_ascii(text).await?;
                    "input_text"
                } else {
                    return Err(anyhow!(
                        "Chinese/Unicode text input failed: neither DeviceBridge/RootClipboard nor ADBKeyboard succeeded."
                    ));
                }
            }
        };

        if press_enter {
            let _ = self
                .exec_text(&format!("{} keyevent KEYCODE_ENTER", inp), false)
                .await;
        }

        Ok(format!(
            "typed {} chars via {}{}",
            text.chars().count(),
            method_used,
            if press_enter { " + ENTER" } else { "" }
        ))
    }

    async fn input_ascii(&self, text: &str) -> Result<()> {
        // Escape `%` first, then spaces to `%s` for Android `input text`
        let escaped = text.replace('%', "%%").replace(' ', "%s");
        let cmd = format!("{} text {}", self.input_prefix(), shell_single_quote(&escaped));
        self.exec_text(&cmd, false).await?;
        Ok(())
    }

    async fn is_adb_keyboard_active(&self) -> bool {
        if let Ok(out) = self
            .exec_text("settings get secure default_input_method", false)
            .await
        {
            return out.contains("ADBKeyboard") || out.contains("adbkeyboard");
        }
        false
    }

    async fn input_via_adb_keyboard(&self, text: &str) -> Result<()> {
        let b64 = base64::engine::general_purpose::STANDARD.encode(text.as_bytes());
        let cmd = format!(
            "am broadcast -a ADB_INPUT_B64 --es msg {}",
            shell_single_quote(&b64)
        );
        self.exec_text(&cmd, false).await?;
        Ok(())
    }

    async fn input_via_clipboard(&self, text: &str) -> Result<()> {
        // Save previous clipboard content when DeviceBridge is active so we don't clobber user's clipboard
        let saved_clip = self.bridge.clip_get().await.ok();
        self.write_clipboard_impl(text).await?;
        sleep(Duration::from_millis(80)).await;
        self.exec_text(&format!("{} keyevent KEYCODE_PASTE", self.input_prefix()), false)
            .await?;
        if let Some(prev) = saved_clip {
            if prev != text {
                sleep(Duration::from_millis(60)).await;
                let _ = self.bridge.clip_set(&prev).await;
            }
        }
        Ok(())
    }

    async fn write_device_file(&self, dest_path: &str, bytes: &[u8]) -> Result<String> {
        let parent = std::path::Path::new(dest_path)
            .parent()
            .and_then(|p| p.to_str())
            .unwrap_or("/sdcard/Download/MinHarness");
        match self.cfg.transport {
            TransportMode::Local => {
                tokio::fs::create_dir_all(parent)
                    .await
                    .with_context(|| format!("failed to mkdir {}", parent))?;
                tokio::fs::write(dest_path, bytes)
                    .await
                    .with_context(|| format!("failed to write {}", dest_path))?;
            }
            TransportMode::Adb => {
                let tmp = std::env::temp_dir().join(format!(
                    "mh_push_{}.bin",
                    std::time::SystemTime::now()
                        .duration_since(std::time::UNIX_EPOCH)
                        .map(|d| d.as_nanos())
                        .unwrap_or(0)
                ));
                tokio::fs::write(&tmp, bytes).await?;
                let _ = self
                    .exec_text(&format!("mkdir -p {}", shell_single_quote(parent)), true)
                    .await;
                let mut c = Command::new(&self.cfg.adb_path);
                if let Some(serial) = self.cfg.serial.as_deref().filter(|s| !s.is_empty()) {
                    c.args(["-s", serial]);
                }
                c.args(["push", tmp.to_string_lossy().as_ref(), dest_path]);
                c.kill_on_drop(true);
                let out = timeout(Duration::from_secs(60), c.output()).await??;
                let _ = tokio::fs::remove_file(&tmp).await;
                if !out.status.success() {
                    return Err(anyhow!(
                        "adb push failed: {}",
                        String::from_utf8_lossy(&out.stderr).trim()
                    ));
                }
            }
        }
        let sha = self
            .exec_text(
                &format!(
                    "sha256sum {} 2>/dev/null | cut -d' ' -f1",
                    shell_single_quote(dest_path)
                ),
                true,
            )
            .await
            .map(|s| s.trim().to_ascii_lowercase())
            .unwrap_or_default();
        Ok(sha)
    }

    async fn read_device_file(&self, src_path: &str) -> Result<Vec<u8>> {
        match self.cfg.transport {
            TransportMode::Local => tokio::fs::read(src_path)
                .await
                .with_context(|| format!("failed to read {}", src_path)),
            TransportMode::Adb => {
                let tmp = std::env::temp_dir().join(format!(
                    "mh_pull_{}.bin",
                    std::time::SystemTime::now()
                        .duration_since(std::time::UNIX_EPOCH)
                        .map(|d| d.as_nanos())
                        .unwrap_or(0)
                ));
                let mut c = Command::new(&self.cfg.adb_path);
                if let Some(serial) = self.cfg.serial.as_deref().filter(|s| !s.is_empty()) {
                    c.args(["-s", serial]);
                }
                c.args(["pull", src_path, tmp.to_string_lossy().as_ref()]);
                c.kill_on_drop(true);
                let out = timeout(Duration::from_secs(60), c.output()).await??;
                if !out.status.success() {
                    let _ = tokio::fs::remove_file(&tmp).await;
                    return Err(anyhow!(
                        "adb pull '{}' failed: {} {}",
                        src_path,
                        String::from_utf8_lossy(&out.stderr).trim(),
                        String::from_utf8_lossy(&out.stdout).trim()
                    ));
                }
                let bytes = tokio::fs::read(&tmp).await;
                let _ = tokio::fs::remove_file(&tmp).await;
                bytes.with_context(|| format!("failed reading pulled temp file for {}", src_path))
            }
        }
    }

    fn dev_sdk_dir(&self) -> &str {
        let s = self.cfg.dev.sdk_dir.trim().trim_end_matches('/');
        if s.is_empty() {
            crate::dev_builder::DEFAULT_DEV_SDK_DIR
        } else {
            s
        }
    }

    fn dev_projects_dir(&self) -> &str {
        let s = self.cfg.dev.projects_dir.trim().trim_end_matches('/');
        if s.is_empty() {
            crate::dev_builder::DEFAULT_DEV_PROJECTS_DIR
        } else {
            s
        }
    }

    fn dev_build_timeout_secs(&self) -> u64 {
        self.cfg.dev.build_timeout_secs.clamp(30, 600)
    }

    async fn probe_dev_sdk_status(&self) -> Result<SdkStatusReport> {
        let sdk_dir = self.dev_sdk_dir().to_string();
        let projects_dir = self.dev_projects_dir().to_string();
        let sdk_q = shell_single_quote(&sdk_dir);
        let proj_q = shell_single_quote(&projects_dir);

        let items = [
            ("aapt2", "bin/aapt2", true),
            ("ecj-art", "dex/ecj-art.jar", false),
            ("d8-art", "dex/d8-art.jar", false),
            ("apksigner-art", "dex/apksigner-art.jar", false),
            ("android.jar", "lib/android.jar", false),
            ("core-lambda-stubs", "lib/core-lambda-stubs.jar", false),
            ("debug.keystore", "keys/debug.keystore", false),
            ("xposed-api-82", "lib/xposed-api-82.jar", false),
        ];

        let mut checks_cmd = String::from("SDK=");
        checks_cmd.push_str(&sdk_q);
        checks_cmd.push_str("; PROJ=");
        checks_cmd.push_str(&proj_q);
        checks_cmd.push_str(
            "; ART=''; for r in /apex/com.android.art/bin/dalvikvm64 /apex/com.android.art/bin/dalvikvm /system/bin/dalvikvm64 /system/bin/dalvikvm /system/bin/app_process64 /system/bin/app_process; do [ -x \"$r\" ] && ART=\"$r\" && break; done; echo \"ART:$ART\"; ",
        );
        for (name, rel, need_exec) in items {
            let cond = if need_exec {
                "[ -x \"$p\" ]"
            } else {
                "[ -s \"$p\" ]"
            };
            checks_cmd.push_str(&format!(
                "p=\"$SDK/{rel}\"; if {cond}; then sz=$(wc -c < \"$p\" 2>/dev/null | tr -d ' '); echo \"ITEM:{name}|{rel}|1|${{sz:-0}}\"; else echo \"ITEM:{name}|{rel}|0|0\"; fi; ",
                rel = rel,
                cond = cond,
                name = name
            ));
        }
        checks_cmd.push_str(
            "if [ -d \"$PROJ\" ]; then for d in \"$PROJ\"/*; do [ -d \"$d\" ] && echo \"PROJ:$(basename \"$d\")\"; done; fi; true",
        );

        let out = self.exec_text_timeout(&checks_cmd, false, 15).await?;
        let mut art_runtime = None;
        let mut components = Vec::new();
        let mut missing = Vec::new();
        let mut projects = Vec::new();
        let mut xposed_ready = false;

        for line in out.lines() {
            let line = line.trim();
            if let Some(rest) = line.strip_prefix("ART:") {
                if !rest.trim().is_empty() {
                    art_runtime = Some(rest.trim().to_string());
                }
            } else if let Some(rest) = line.strip_prefix("ITEM:") {
                let parts: Vec<&str> = rest.splitn(4, '|').collect();
                if parts.len() == 4 {
                    let present = parts[2] == "1";
                    let size_bytes = parts[3].parse::<u64>().unwrap_or(0);
                    if parts[0] == "xposed-api-82" {
                        xposed_ready = present;
                    } else if !present {
                        missing.push(format!("{} ({})", parts[0], parts[1]));
                    }
                    components.push(SdkComponentCheck {
                        name: parts[0].to_string(),
                        rel_path: parts[1].to_string(),
                        present,
                        size_bytes,
                    });
                }
            } else if let Some(p) = line.strip_prefix("PROJ:") {
                let p = p.trim();
                if !p.is_empty() {
                    projects.push(p.to_string());
                }
            }
        }
        if art_runtime.is_none() {
            missing.push("Android ART runtime (dalvikvm/app_process)".to_string());
        }
        let ready = missing.is_empty() && components.len() >= 7;

        Ok(SdkStatusReport {
            sdk_dir,
            projects_dir,
            ready,
            xposed_ready,
            art_runtime,
            components,
            missing,
            projects,
        })
    }

    async fn dev_install_sdk(
        &self,
        repo: Option<&str>,
        asset_pattern: Option<&str>,
        local_archive: Option<&str>,
    ) -> Result<String> {
        let sdk_dir = self.dev_sdk_dir().to_string();
        let sdk_q = shell_single_quote(&sdk_dir);
        let source_note;

        let (archive_on_device, remove_after) = if let Some(local) =
            local_archive.map(str::trim).filter(|s| !s.is_empty())
        {
            let clean = validate_local_archive_path(local)?;
            source_note = format!("local archive: {}", clean);
            (clean, false)
        } else {
            let repo_slug = repo
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .or_else(|| {
                    let cfg_repo = self.cfg.dev.sdk_github_repo.trim();
                    if cfg_repo.is_empty() {
                        None
                    } else {
                        Some(cfg_repo)
                    }
                })
                .ok_or_else(|| {
                    anyhow!(
                        "dev_install_sdk requires either `local_archive` (e.g. /sdcard/Download/minharness-dev-sdk-arm64.tar.gz) or `repo` (owner/repo)"
                    )
                })?;

            let proxy = self.github_proxy.read().await.clone();
            let tmp_local = std::env::temp_dir().join(format!(
                "mh_sdk_dl_{}.archive",
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|d| d.as_nanos())
                    .unwrap_or(0)
            ));
            let dl_target = if self.cfg.transport == TransportMode::Local {
                std::path::PathBuf::from(format!("{}.downloading", sdk_dir))
            } else {
                tmp_local.clone()
            };

            let streamed = stream_download_github_release_to_file(
                repo_slug,
                asset_pattern,
                proxy.as_deref(),
                &dl_target,
            )
            .await?;

            let ext = if streamed.asset_name.to_ascii_lowercase().ends_with(".zip") {
                "zip"
            } else {
                "tar.gz"
            };
            let device_archive = format!("/data/local/tmp/_mh_sdk_install.{}", ext);

            if self.cfg.transport == TransportMode::Local {
                tokio::fs::rename(&dl_target, &device_archive)
                    .await
                    .context("failed staging downloaded SDK archive")?;
            } else {
                let mut c = Command::new(&self.cfg.adb_path);
                if let Some(serial) = self.cfg.serial.as_deref().filter(|s| !s.is_empty()) {
                    c.args(["-s", serial]);
                }
                c.args(["push", dl_target.to_string_lossy().as_ref(), &device_archive]);
                c.kill_on_drop(true);
                let out = timeout(Duration::from_secs(180), c.output()).await??;
                let _ = tokio::fs::remove_file(&dl_target).await;
                if !out.status.success() {
                    return Err(anyhow!(
                        "adb push SDK archive failed: {}",
                        String::from_utf8_lossy(&out.stderr).trim()
                    ));
                }
            }

            if let Some(expected) = streamed.expected_sha256 {
                let got = self
                    .exec_text(
                        &format!(
                            "sha256sum {} 2>/dev/null | cut -d' ' -f1",
                            shell_single_quote(&device_archive)
                        ),
                        false,
                    )
                    .await
                    .map(|s| s.trim().to_ascii_lowercase())
                    .unwrap_or_default();
                if !got.is_empty() && got != expected {
                    let _ = self
                        .exec_text(
                            &format!("rm -f {}", shell_single_quote(&device_archive)),
                            false,
                        )
                        .await;
                    return Err(anyhow!(
                        "SDK archive SHA-256 mismatch: expected {}, got {}",
                        expected,
                        got
                    ));
                }
            }

            source_note = format!(
                "GitHub {} ({}) - {} ({} bytes)",
                streamed.repo, streamed.tag, streamed.asset_name, streamed.bytes_written
            );
            (device_archive, true)
        };

        let arch_q = shell_single_quote(&archive_on_device);
        let lower = archive_on_device.to_ascii_lowercase();
        let extract_step = if lower.ends_with(".zip") {
            format!("unzip -oq {arch_q} -d {sdk_q}")
        } else {
            format!("tar -xzf {arch_q} -C {sdk_q}")
        };

        let install_cmd = format!(
            "mkdir -p {sdk_q} && [ -f {arch_q} ] || {{ echo 'archive not found: {archive_on_device}'; exit 2; }}; \
             {extract_step} && \
             if [ ! -f {sdk_q}/bin/aapt2 ] && [ -d {sdk_q}/mh-sdk ]; then cp -rf {sdk_q}/mh-sdk/* {sdk_q}/ && rm -rf {sdk_q}/mh-sdk; fi && \
             chmod -R a+rX {sdk_q} && \
             chmod 0755 {sdk_q}/bin/* 2>/dev/null || true && \
             chmod 0444 {sdk_q}/dex/*.jar 2>/dev/null || true && \
             mkdir -p {sdk_q}/.art-cache/dalvik-cache && \
             chmod 0777 {sdk_q}/.art-cache {sdk_q}/.art-cache/dalvik-cache",
            sdk_q = sdk_q,
            arch_q = arch_q,
            archive_on_device = archive_on_device,
            extract_step = extract_step
        );

        let res = self.exec_text_timeout(&install_cmd, false, 180).await;
        if remove_after {
            let _ = self
                .exec_text(&format!("rm -f {}", arch_q), false)
                .await;
        }
        res?;

        let status = self.probe_dev_sdk_status().await?;
        Ok(format!(
            "SDK installation finished ({}).\nsdk_dir: {}\nready: {}\nmissing: {}",
            source_note,
            status.sdk_dir,
            status.ready,
            if status.missing.is_empty() {
                "none".to_string()
            } else {
                status.missing.join(", ")
            }
        ))
    }

    #[allow(clippy::too_many_arguments)]
    async fn dev_init_project(
        &self,
        project_id: &str,
        app_name: &str,
        package_name: &str,
        min_sdk: Option<u32>,
        target_sdk: Option<u32>,
        template: Option<&str>,
        target_packages: &[String],
        description: Option<&str>,
    ) -> Result<String> {
        let clean_id = validate_project_id(project_id)?;
        let clean_pkg = validate_package_name(package_name)?;
        let clean_name = app_name.trim();
        if clean_name.is_empty() {
            return Err(anyhow!("app_name cannot be empty"));
        }
        let tpl = template
            .map(|s| s.trim().to_ascii_lowercase())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "app".to_string());
        let proj_root = self.dev_projects_dir().to_string();
        let proj_dir = format!("{}/{}", proj_root, clean_id);
        let manifest_path = format!("{}/AndroidManifest.xml", proj_dir);
        let check = self
            .exec_text(
                &format!(
                    "if [ -e {} ]; then echo EXISTS; fi",
                    shell_single_quote(&manifest_path)
                ),
                false,
            )
            .await?;
        if check.contains("EXISTS") {
            return Err(anyhow!(
                "project '{}' already exists at {} (use dev_read_file/dev_write_file/dev_edit_file)",
                clean_id,
                proj_dir
            ));
        }

        let files = match tpl.as_str() {
            "app" | "standard" => render_starter_project(
                clean_name,
                &clean_pkg,
                min_sdk.unwrap_or(29),
                target_sdk.unwrap_or(35),
            ),
            "lsposed" | "xposed" => {
                let mut clean_targets = Vec::with_capacity(target_packages.len());
                for p in target_packages {
                    let trimmed = p.trim();
                    if !trimmed.is_empty() {
                        clean_targets.push(validate_package_name(trimmed)?);
                    }
                }
                render_lsposed_starter_project(
                    clean_name,
                    &clean_pkg,
                    description,
                    &clean_targets,
                    min_sdk.unwrap_or(29),
                    target_sdk.unwrap_or(35),
                )
            }
            other => {
                return Err(anyhow!(
                    "unsupported project template '{}' (allowed: app, lsposed)",
                    other
                ))
            }
        };
        let mut created = Vec::with_capacity(files.len());
        for (rel, body) in &files {
            let full = format!("{}/{}", proj_dir, rel);
            let _ = self.write_device_file(&full, body.as_bytes()).await?;
            created.push(rel.clone());
        }

        let prep_cmd = format!(
            "mkdir -p {root} {dir}/libs {dir}/build {dir}/dist && chmod 0777 {root} && chmod -R a+rwX {dir}",
            root = shell_single_quote(&proj_root),
            dir = shell_single_quote(&proj_dir)
        );
        let _ = self
            .exec_text(&prep_cmd, self.cfg.transport == TransportMode::Local && self.cfg.use_root)
            .await;

        Ok(format!(
            "Initialized native Android project '{}' ({}, template={}):\n- path: {}\n- package: {}\n- files:\n  - {}",
            clean_id,
            clean_name,
            tpl,
            proj_dir,
            clean_pkg,
            created.join("\n  - ")
        ))
    }

    async fn dev_list_files(&self, project_id: Option<&str>, include_build: bool) -> Result<String> {
        let proj_root = self.dev_projects_dir().to_string();
        match project_id.map(str::trim).filter(|s| !s.is_empty()) {
            None => {
                let cmd = format!(
                    "if [ -d {root} ]; then find {root} -mindepth 1 -maxdepth 1 -type d | sort; else echo '(no projects directory yet)'; fi",
                    root = shell_single_quote(&proj_root)
                );
                let out = self.exec_text(&cmd, false).await?;
                Ok(out.trim().to_string())
            }
            Some(pid) => {
                let clean_id = validate_project_id(pid)?;
                let proj_dir = format!("{}/{}", proj_root, clean_id);
                let prune = if include_build {
                    ""
                } else {
                    "-path './build' -prune -o "
                };
                let cmd = format!(
                    "cd {dir} 2>/dev/null || {{ echo 'project not found: {clean_id}'; exit 2; }}; \
                     find . {prune}-type f -print | sed 's|^\\./||' | sort | head -n 300",
                    dir = shell_single_quote(&proj_dir),
                    clean_id = clean_id,
                    prune = prune
                );
                let out = self.exec_text(&cmd, false).await?;
                Ok(if out.trim().is_empty() {
                    "(empty project)".to_string()
                } else {
                    out.trim().to_string()
                })
            }
        }
    }

    async fn dev_read_file(
        &self,
        project_id: &str,
        rel_path: &str,
        start_line: Option<usize>,
        end_line: Option<usize>,
    ) -> Result<String> {
        let clean_id = validate_project_id(project_id)?;
        let clean_rel = sanitize_rel_path(rel_path)?;
        let full = format!("{}/{}/{}", self.dev_projects_dir(), clean_id, clean_rel);
        let bytes = self.read_device_file(&full).await?;
        let text = String::from_utf8_lossy(&bytes);
        let lines: Vec<&str> = text.lines().collect();
        let total = lines.len();
        if total == 0 {
            return Ok(format!("{} (empty file)", clean_rel));
        }
        let s = start_line.unwrap_or(1).max(1).min(total);
        let e = end_line
            .unwrap_or_else(|| (s + 399).min(total))
            .max(s)
            .min(total);
        let mut out = format!("{} (lines {}-{} of {}):\n", clean_rel, s, e, total);
        for idx in s..=e {
            out.push_str(&format!("{:>4}: {}\n", idx, lines[idx - 1]));
        }
        Ok(clip_utf8_head_tail(&out, 12_000, 4_000))
    }

    async fn dev_write_file(&self, project_id: &str, rel_path: &str, content: &str) -> Result<String> {
        let clean_id = validate_project_id(project_id)?;
        let clean_rel = sanitize_rel_path(rel_path)?;
        let proj_dir = format!("{}/{}", self.dev_projects_dir(), clean_id);
        let full = format!("{}/{}", proj_dir, clean_rel);
        let _ = self.write_device_file(&full, content.as_bytes()).await?;
        let perm_cmd = format!(
            "chmod -R a+rwX {} 2>/dev/null || true",
            shell_single_quote(&proj_dir)
        );
        let _ = self
            .exec_text(&perm_cmd, self.cfg.transport == TransportMode::Local && self.cfg.use_root)
            .await;
        Ok(format!(
            "Wrote {} ({} bytes, {} lines) in project '{}'.",
            clean_rel,
            content.len(),
            content.lines().count(),
            clean_id
        ))
    }

    async fn dev_edit_file(
        &self,
        project_id: &str,
        rel_path: &str,
        old_text: &str,
        new_text: &str,
        replace_all: bool,
    ) -> Result<String> {
        if old_text.is_empty() {
            return Err(anyhow!(
                "old_text cannot be empty; use dev_write_file to create or overwrite a file"
            ));
        }
        let clean_id = validate_project_id(project_id)?;
        let clean_rel = sanitize_rel_path(rel_path)?;
        let proj_dir = format!("{}/{}", self.dev_projects_dir(), clean_id);
        let full = format!("{}/{}", proj_dir, clean_rel);
        let bytes = self.read_device_file(&full).await?;
        let text = String::from_utf8(bytes)
            .map_err(|_| anyhow!("cannot edit non-UTF-8 file '{}'", clean_rel))?;

        let count = text.matches(old_text).count();
        if count == 0 {
            return Err(anyhow!(
                "old_text not found in '{}' (read the file first to match exact text/whitespace)",
                clean_rel
            ));
        }
        if count > 1 && !replace_all {
            return Err(anyhow!(
                "old_text matched {} times in '{}'; include more surrounding lines or pass replace_all=true",
                count,
                clean_rel
            ));
        }
        let updated = if replace_all {
            text.replace(old_text, new_text)
        } else {
            text.replacen(old_text, new_text, 1)
        };
        let _ = self.write_device_file(&full, updated.as_bytes()).await?;
        let perm_cmd = format!(
            "chmod -R a+rwX {} 2>/dev/null || true",
            shell_single_quote(&proj_dir)
        );
        let _ = self
            .exec_text(&perm_cmd, self.cfg.transport == TransportMode::Local && self.cfg.use_root)
            .await;
        Ok(format!(
            "Edited '{}' in project '{}' ({} replacement{}).",
            clean_rel,
            clean_id,
            if replace_all { count } else { 1 },
            if replace_all && count > 1 { "s" } else { "" }
        ))
    }

    async fn dev_build_apk(&self, project_id: &str, install: bool, clean: bool) -> Result<String> {
        let t_total = Instant::now();
        let clean_id = validate_project_id(project_id)?;
        let sdk_dir = self.dev_sdk_dir().to_string();
        let proj_dir = format!("{}/{}", self.dev_projects_dir(), clean_id);
        let timeout_secs = self.dev_build_timeout_secs();

        let status = self.probe_dev_sdk_status().await?;
        if !status.ready {
            return Err(anyhow!(
                "Dev SDK is not ready at '{}'. Missing: {}. Run dev_install_sdk first.",
                sdk_dir,
                status.missing.join(", ")
            ));
        }

        let manifest_path = format!("{}/AndroidManifest.xml", proj_dir);
        let manifest_bytes = self
            .read_device_file(&manifest_path)
            .await
            .with_context(|| format!("missing AndroidManifest.xml in project '{}'", clean_id))?;
        let manifest_str = String::from_utf8_lossy(&manifest_bytes);
        let (pkg_opt, min_sdk_opt) = parse_manifest_meta(&manifest_str);
        let package_name = pkg_opt.unwrap_or_else(|| "unknown.package".to_string());
        let min_sdk = min_sdk_opt.unwrap_or(29).clamp(21, 36);

        let proj_q = shell_single_quote(&proj_dir);
        let sdk_q = shell_single_quote(&sdk_dir);

        // Ensure project permissions allow UID 2000 compiler processes to write build outputs
        let _ = self
            .exec_text(
                &format!("mkdir -p {p}/build {p}/dist && chmod -R a+rwX {p}", p = proj_q),
                self.cfg.transport == TransportMode::Local && self.cfg.use_root,
            )
            .await;

        // Stage 1: aapt2 compile & link (incremental via resource + assets stamp)
        let t1 = Instant::now();
        let clean_flag = if clean { "1" } else { "0" };
        let stage1_cmd = format!(
            "cd {p} && \
             STAMP=$(find AndroidManifest.xml res assets -type f 2>/dev/null | sort | while read -r f; do st=$(stat -c '%s:%Y' \"$f\" 2>/dev/null || ls -ln \"$f\"); echo \"$f:$st\"; done); \
             PREV=$(cat build/.res_stamp 2>/dev/null || true); \
             if [ {clean} = 1 ] || [ ! -s build/base.apk ] || [ ! -d build/gen ] || [ \"$STAMP\" != \"$PREV\" ]; then \
               rm -rf build/res_flat.zip build/gen build/base.apk && \
               mkdir -p build/gen build/classes build/dex dist && \
               {sdk}/bin/aapt2 compile --dir res -o build/res_flat.zip && \
               ASSETS_FLAG=''; [ -d assets ] && ASSETS_FLAG='-A assets'; \
               {sdk}/bin/aapt2 link -I {sdk}/lib/android.jar $ASSETS_FLAG --manifest AndroidManifest.xml --java build/gen -o build/base.apk build/res_flat.zip && \
               printf '%s' \"$STAMP\" > build/.res_stamp && \
               echo 'AAPT2:RAN'; \
             else \
               echo 'AAPT2:CACHED'; \
             fi",
            p = proj_q,
            sdk = sdk_q,
            clean = clean_flag
        );
        let aapt_out = self
            .exec_text_timeout(&stage1_cmd, false, timeout_secs)
            .await
            .map_err(|e| {
                anyhow!(
                    "Build failed at stage [aapt2]:\n{}",
                    clip_utf8_head_tail(&e.to_string(), 1200, 6500)
                )
            })?;
        let aapt_cached = aapt_out.contains("AAPT2:CACHED");
        let aapt_ms = t1.elapsed().as_millis();

        // Stage 2: ECJ compilation on Android ART (includes compileOnly xposed-api-82.jar if installed)
        let t2 = Instant::now();
        let ecj_jar = format!("{}/dex/ecj-art.jar", sdk_dir);
        let ecj_inner = build_art_java_cmd(
            &sdk_dir,
            &ecj_jar,
            "org.eclipse.jdt.internal.compiler.batch.Main",
            "-source 1.8 -target 1.8 -encoding UTF-8 -proc:none -nowarn -bootclasspath \"$BCP\" $CP_FLAG -d build/classes @build/sources.txt",
        );
        let stage2_cmd = format!(
            "cd {p} && \
             rm -rf build/classes && mkdir -p build/classes && \
             find src build/gen -name '*.java' 2>/dev/null | sort > build/sources.txt && \
             [ -s build/sources.txt ] || {{ echo 'No .java source files found under src/ or build/gen/'; exit 2; }}; \
             BCP=\"{sdk}/lib/android.jar:{sdk}/lib/core-lambda-stubs.jar\"; \
             [ -f \"{sdk}/lib/xposed-api-82.jar\" ] && BCP=\"$BCP:{sdk}/lib/xposed-api-82.jar\"; \
             LIBS=''; for j in libs/*.jar; do [ -f \"$j\" ] && LIBS=\"${{LIBS:+$LIBS:}}$j\"; done; \
             CP_FLAG=''; [ -n \"$LIBS\" ] && CP_FLAG=\"-classpath $LIBS\"; \
             {ecj_inner}",
            p = proj_q,
            sdk = sdk_dir,
            ecj_inner = ecj_inner
        );
        self.exec_text_timeout(&stage2_cmd, false, timeout_secs)
            .await
            .map_err(|e| {
                anyhow!(
                    "Build failed at stage [ecj]:\n{}",
                    clip_utf8_head_tail(&e.to_string(), 1200, 6500)
                )
            })?;
        let ecj_ms = t2.elapsed().as_millis();

        // Stage 3: D8 dexing on Android ART (+ optional cached libs/*.jar dexing + compileOnly xposed lib)
        let t3 = Instant::now();
        let d8_jar = format!("{}/dex/d8-art.jar", sdk_dir);
        let xposed_d8_arg = if status.xposed_ready {
            format!(
                " --lib {}",
                shell_single_quote(&format!("{}/lib/xposed-api-82.jar", sdk_dir))
            )
        } else {
            String::new()
        };
        let d8_app_inner = build_art_java_cmd(
            &sdk_dir,
            &d8_jar,
            "com.android.tools.r8.D8",
            &format!(
                "--min-api {} --thread-count 2 --lib {}/lib/android.jar{} --output build/dex @build/classes.txt",
                min_sdk,
                shell_single_quote(&sdk_dir),
                xposed_d8_arg
            ),
        );
        let d8_deps_inner = build_art_java_cmd(
            &sdk_dir,
            &d8_jar,
            "com.android.tools.r8.D8",
            &format!(
                "--min-api {} --thread-count 2 --lib {}/lib/android.jar{} --output build/deps_dex libs/*.jar",
                min_sdk,
                shell_single_quote(&sdk_dir),
                xposed_d8_arg
            ),
        );
        let stage3_cmd = format!(
            "cd {p} && \
             rm -rf build/dex && mkdir -p build/dex && \
             find build/classes -name '*.class' | sort > build/classes.txt && \
             [ -s build/classes.txt ] || {{ echo 'ecj produced no .class files'; exit 2; }}; \
             {d8_app_inner} && \
             if ls libs/*.jar >/dev/null 2>&1; then \
               DSTAMP=$(ls -l libs/*.jar 2>/dev/null); \
               DPREV=$(cat build/deps_dex/.stamp 2>/dev/null || true); \
               if [ {clean} = 1 ] || [ ! -s build/deps_dex/classes.dex ] || [ \"$DSTAMP\" != \"$DPREV\" ]; then \
                 rm -rf build/deps_dex && mkdir -p build/deps_dex && \
                 {d8_deps_inner} && \
                 printf '%s' \"$DSTAMP\" > build/deps_dex/.stamp; \
               fi; \
             else \
               rm -rf build/deps_dex; \
             fi && \
             (ls build/dex/classes*.dex build/deps_dex/classes*.dex 2>/dev/null | sort || true)",
            p = proj_q,
            clean = clean_flag,
            d8_app_inner = d8_app_inner,
            d8_deps_inner = d8_deps_inner
        );
        let dex_list_out = self
            .exec_text_timeout(&stage3_cmd, false, timeout_secs)
            .await
            .map_err(|e| {
                anyhow!(
                    "Build failed at stage [d8]:\n{}",
                    clip_utf8_head_tail(&e.to_string(), 1200, 6500)
                )
            })?;
        let d8_ms = t3.elapsed().as_millis();

        // Stage 4: Pure-Rust ZIP merge + 4B/4KB zipalign
        let t4 = Instant::now();
        let base_apk_path = format!("{}/build/base.apk", proj_dir);
        let base_bytes = self
            .read_device_file(&base_apk_path)
            .await
            .context("failed to read build/base.apk")?;

        let mut dex_entries: Vec<(String, Vec<u8>)> = Vec::new();
        let mut dex_idx = 1usize;
        for line in dex_list_out.lines() {
            let rel = line.trim();
            if rel.ends_with(".dex") {
                let full_dex = format!("{}/{}", proj_dir, rel);
                let dex_bytes = self
                    .read_device_file(&full_dex)
                    .await
                    .with_context(|| format!("failed to read {}", full_dex))?;
                let zip_dex_name = if dex_idx == 1 {
                    "classes.dex".to_string()
                } else {
                    format!("classes{}.dex", dex_idx)
                };
                dex_entries.push((zip_dex_name, dex_bytes));
                dex_idx += 1;
            }
        }
        if dex_entries.is_empty() {
            return Err(anyhow!("Build failed at stage [zip]: d8 produced no .dex files"));
        }

        let aligned_bytes = merge_apk_with_dex_and_align(&base_bytes, &dex_entries)
            .context("Build failed at stage [rust-zipalign]")?;
        let aligned_path = format!("{}/build/aligned.apk", proj_dir);
        let _ = self.write_device_file(&aligned_path, &aligned_bytes).await?;
        let _ = self
            .exec_text(
                &format!(
                    "chmod 0666 {} && chmod 0777 {}/dist",
                    shell_single_quote(&aligned_path),
                    proj_q
                ),
                self.cfg.transport == TransportMode::Local && self.cfg.use_root,
            )
            .await;
        let merge_ms = t4.elapsed().as_millis();

        // Stage 5: APK v2 signing on Android ART
        let t5 = Instant::now();
        let signer_jar = format!("{}/dex/apksigner-art.jar", sdk_dir);
        let out_apk = format!("{}/dist/{}.apk", proj_dir, clean_id);
        let sign_inner = build_art_java_cmd(
            &sdk_dir,
            &signer_jar,
            "com.android.apksigner.ApkSignerTool",
            &format!(
                "sign --ks {sdk}/keys/debug.keystore --ks-type PKCS12 --ks-pass pass:android --key-pass pass:android --v1-signing-enabled true --v2-signing-enabled true --out dist/{id}.apk build/aligned.apk",
                sdk = shell_single_quote(&sdk_dir),
                id = clean_id
            ),
        );
        let stage5_cmd = format!(
            "cd {p} && {sign_inner} && chmod 0644 dist/{id}.apk && wc -c < dist/{id}.apk",
            p = proj_q,
            sign_inner = sign_inner,
            id = clean_id
        );
        let apk_sz_out = self
            .exec_text_timeout(&stage5_cmd, false, timeout_secs)
            .await
            .map_err(|e| {
                anyhow!(
                    "Build failed at stage [apksigner]:\n{}",
                    clip_utf8_head_tail(&e.to_string(), 1200, 6500)
                )
            })?;
        let apk_bytes = apk_sz_out.trim().lines().last().unwrap_or("0").trim();
        let sign_ms = t5.elapsed().as_millis();

        // Stage 6: Optional installation
        let mut install_note = "not requested".to_string();
        if install {
            let install_cmd = format!("pm install -r {}", shell_single_quote(&out_apk));
            let res = match self.exec_text_timeout(&install_cmd, false, 60).await {
                Ok(out) => Ok(out),
                Err(_) if self.cfg.use_root => {
                    self.exec_text_timeout(&install_cmd, true, 60).await
                }
                Err(e) => Err(e),
            };
            match res {
                Ok(out) => {
                    *self.packages_cache.write().await = None;
                    install_note = format!("installed ({})", out.trim());
                }
                Err(e) => {
                    return Err(anyhow!(
                        "APK built at {} ({} bytes), but `pm install -r` failed:\n{}",
                        out_apk,
                        apk_bytes,
                        e
                    ));
                }
            }
        }

        let xposed_note = match self
            .read_device_file(&format!("{}/assets/xposed_init", proj_dir))
            .await
        {
            Ok(bytes) => {
                let entry = String::from_utf8_lossy(&bytes).trim().to_string();
                if entry.is_empty() {
                    String::new()
                } else {
                    format!(
                        "\n- lsposed_module: true (entry: {})\n- activation: Open LSPosed Manager -> Modules -> enable & tick target scope -> force-stop target app",
                        entry
                    )
                }
            }
            Err(_) => String::new(),
        };

        Ok(format!(
            "APK build succeeded for '{}' ({}):\n\
             - apk: {} ({} bytes)\n\
             - stages: aapt2={}ms ({}), ecj={}ms, d8={}ms ({} dex), zip+align={}ms, sign={}ms\n\
             - total: {}ms\n\
             - install: {}{}",
            clean_id,
            package_name,
            out_apk,
            apk_bytes,
            aapt_ms,
            if aapt_cached { "cached" } else { "compiled" },
            ecj_ms,
            d8_ms,
            dex_entries.len(),
            merge_ms,
            sign_ms,
            t_total.elapsed().as_millis(),
            install_note,
            xposed_note
        ))
    }

    async fn dev_inspect_app(
        &self,
        package_name: Option<&str>,
        mode: Option<&str>,
    ) -> Result<String> {
        let m = mode
            .map(|s| s.trim().to_ascii_lowercase())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "all".to_string());
        let want_all = m == "all";
        let want_pkg = want_all || m == "package";
        let want_ui = want_all || m == "ui";
        let want_lsp = want_all || m == "lsposed";
        if !want_pkg && !want_ui && !want_lsp {
            return Err(anyhow!(
                "unsupported dev_inspect_app mode '{}' (allowed: all, ui, package, lsposed)",
                m
            ));
        }

        let clean_pkg = package_name
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(validate_package_name)
            .transpose()?;

        let mut script = String::new();
        if let Some(ref pkg) = clean_pkg {
            script.push_str(&format!("TARGET_PKG={}\n", shell_single_quote(pkg)));
        } else {
            script.push_str(
                r#"TARGET_PKG=$(dumpsys activity activities 2>/dev/null | grep -m 1 -E "topResumedActivity|mResumedActivity" | sed -n 's/.* \([a-zA-Z0-9_.]*\)\/.*/\1/p')
"#,
            );
        }

        if want_pkg {
            script.push_str(
                r#"echo "=== [PACKAGE METADATA] ==="
echo "target_pkg=${TARGET_PKG:-none}"
if [ -n "$TARGET_PKG" ]; then
  dumpsys package "$TARGET_PKG" 2>/dev/null | grep -E "versionName=|versionCode=|codePath=|Activity:" | head -n 30
fi
"#,
            );
        }
        if want_ui {
            script.push_str(
                r#"echo "=== [TOP ACTIVITY & VIEW HIERARCHY] ==="
dumpsys activity top 2>/dev/null | grep -E "ACTIVITY |View Hierarchy:|android\.widget\.|androidx\.|com\.|id/" | head -n 60
"#,
            );
        }
        if want_lsp {
            script.push_str(
                r#"echo "=== [LSPOSED ENVIRONMENT & RECENT MODULE LOGS] ==="
for p in /data/adb/modules/zygisk_lsposed/module.prop /data/adb/modules/riru_lsposed/module.prop; do
  [ -r "$p" ] && echo "--- $p ---" && cat "$p"
done
LATEST_LOG=$(ls -t /data/adb/lspd/log/modules_*.log 2>/dev/null | head -n 1)
if [ -n "$LATEST_LOG" ]; then
  echo "--- tail $LATEST_LOG ---"
  tail -n 35 "$LATEST_LOG" 2>/dev/null
else
  echo "(no modules_*.log found under /data/adb/lspd/log)"
fi
"#,
            );
        }

        let out = self.exec_text_timeout(&script, true, 20).await?;
        Ok(clip_utf8_head_tail(out.trim(), 1200, 7500))
    }

    async fn virtual_display_status_impl(&self) -> Result<serde_json::Value> {
        let active_disp = self.active_display_id.load(Ordering::Relaxed);
        let info = match self.bridge.virtual_display_info().await {
            Ok(i) => i,
            Err(_) => self.vdisplay_meta.read().await.clone().unwrap_or(VirtualDisplayInfo {
                active: false,
                display_id: 0,
                width: 0,
                height: 0,
                dpi: 0,
                flags: 0,
                tier: 0,
            }),
        };
        Ok(serde_json::json!({
            "ok": true,
            "active": info.active,
            "display_id": info.display_id,
            "width": info.width,
            "height": info.height,
            "dpi": info.dpi,
            "flags": info.flags,
            "tier": info.tier,
            "active_display_id": active_disp,
            "routed_to_virtual": active_disp > 0 && active_disp == info.display_id
        }))
    }

    async fn virtual_display_control_impl(
        &self,
        operation: &str,
        width: Option<u32>,
        height: Option<u32>,
        dpi: Option<u32>,
    ) -> Result<serde_json::Value> {
        let op = operation.trim().to_ascii_lowercase();
        match op.as_str() {
            "status" => self.virtual_display_status_impl().await,
            "create" => {
                let info = self.bridge.create_virtual_display(width, height, dpi).await?;
                *self.vdisplay_meta.write().await = Some(info.clone());
                self.active_display_id.store(info.display_id, Ordering::Relaxed);
                self.virtual_display_status_impl().await
            }
            "use_virtual" => {
                let cur = self
                    .bridge
                    .virtual_display_info()
                    .await
                    .ok()
                    .filter(|i| i.active && i.display_id > 0);
                let info = match cur {
                    Some(i) => i,
                    None => {
                        let created = self.bridge.create_virtual_display(width, height, dpi).await?;
                        *self.vdisplay_meta.write().await = Some(created.clone());
                        created
                    }
                };
                self.active_display_id.store(info.display_id, Ordering::Relaxed);
                self.virtual_display_status_impl().await
            }
            "use_main" => {
                self.active_display_id.store(0, Ordering::Relaxed);
                self.virtual_display_status_impl().await
            }
            "destroy" => {
                self.active_display_id.store(0, Ordering::Relaxed);
                let _ = self.bridge.destroy_virtual_display().await;
                *self.vdisplay_meta.write().await = None;
                self.virtual_display_status_impl().await
            }
            other => Err(anyhow!(
                "unsupported virtual_display operation '{}' (allowed: status, create, destroy, use_virtual, use_main)",
                other
            )),
        }
    }

    async fn run_forensics_impl(
        &self,
        focus: &str,
        package_name: Option<&str>,
        sample_secs: u32,
    ) -> Result<String> {
        let secs = sample_secs.clamp(1, 8);
        let script = build_forensics_script(focus, package_name, secs)?;
        let out = self
            .exec_text_timeout(&script, true, secs as u64 + 25)
            .await?;
        Ok(clip_utf8_head_tail(out.trim(), 2000, 9000))
    }

    async fn dev_read_logcat(
        &self,
        package_name: Option<&str>,
        tag: Option<&str>,
        errors_only: bool,
        lines: Option<u32>,
    ) -> Result<String> {
        let count = lines.unwrap_or(120).clamp(10, 500);
        let cmd = if let Some(pkg) = package_name.map(str::trim).filter(|s| !s.is_empty()) {
            let clean_pkg = validate_package_name(pkg)?;
            let pkg_q = shell_single_quote(&clean_pkg);
            if errors_only {
                format!(
                    "PID=$(pidof -s {p} 2>/dev/null || true); \
                     if [ -n \"$PID\" ]; then logcat -d --pid=\"$PID\" -t {n} *:E; \
                     else logcat -d -t {n} *:E; fi",
                    p = pkg_q,
                    n = count
                )
            } else {
                format!(
                    "PID=$(pidof -s {p} 2>/dev/null || true); \
                     if [ -n \"$PID\" ]; then logcat -d --pid=\"$PID\" -t {n}; \
                     else logcat -d -t {n} AndroidRuntime:E System.err:W *:S; fi",
                    p = pkg_q,
                    n = count
                )
            }
        } else if let Some(t) = tag.map(str::trim).filter(|s| !s.is_empty()) {
            if !t
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.'))
            {
                return Err(anyhow!("invalid logcat tag '{}'", t));
            }
            let level = if errors_only { "E" } else { "V" };
            format!(
                "logcat -d -t {n} -s {tag}:{lvl}",
                n = count,
                tag = shell_single_quote(t),
                lvl = level
            )
        } else if errors_only {
            format!("logcat -d -t {n} *:E", n = count)
        } else {
            format!("logcat -d -t {n}", n = count)
        };

        let out = self.exec_text_timeout(&cmd, false, 15).await?;
        let trimmed = out.trim();
        if trimmed.is_empty() {
            Ok("(logcat buffer empty for filter)".to_string())
        } else {
            Ok(clip_utf8_head_tail(trimmed, 500, 6500))
        }
    }

    async fn launch_package(&self, pkg: &str, known_activity: Option<&str>) -> Result<()> {
        let disp_id = self.active_display_id.load(Ordering::Relaxed);
        let disp_flag = if disp_id > 0 {
            format!("--display {} ", disp_id)
        } else {
            String::new()
        };

        if let Some(comp) = known_activity.filter(|s| s.contains('/')) {
            let cmd = format!(
                "am start {}-W -n {} >/dev/null 2>&1",
                disp_flag,
                shell_single_quote(comp)
            );
            if self.exec_text(&cmd, disp_id > 0).await.is_ok() {
                return Ok(());
            }
        }

        // Resolve launcher activity cleanly (avoids monkey's quirky flags/stale state where possible)
        let resolve_cmd = format!(
            "cmd package resolve-activity --brief {} 2>/dev/null | tail -n 1",
            shell_single_quote(pkg)
        );
        if let Ok(resolved) = self.exec_text(&resolve_cmd, false).await {
            let comp = resolved.trim();
            if comp.contains('/') && !comp.contains(' ') && !comp.contains("No activity") {
                let start_cmd = format!(
                    "am start {}-W -a android.intent.action.MAIN -c android.intent.category.LAUNCHER -n {} >/dev/null 2>&1",
                    disp_flag,
                    shell_single_quote(comp)
                );
                if self.exec_text(&start_cmd, disp_id > 0).await.is_ok() {
                    return Ok(());
                }
            }
        }

        if disp_id > 0 {
            // Try DeviceBridge app list to locate launcher component; monkey does not target virtual displays
            if let Ok(apps) = self.bridge.list_apps().await {
                if let Some(comp) = apps
                    .into_iter()
                    .find(|a| a.package == pkg)
                    .and_then(|a| a.launcher_activity)
                {
                    let start_cmd = format!(
                        "am start --display {} -W -n {} >/dev/null 2>&1",
                        disp_id,
                        shell_single_quote(&comp)
                    );
                    self.exec_text(&start_cmd, true).await?;
                    return Ok(());
                }
            }
            return Err(anyhow!(
                "could not resolve launcher activity for '{}' on virtual display #{}",
                pkg,
                disp_id
            ));
        }

        // Fallback to monkey on main display
        let monkey_cmd = format!(
            "monkey -p {} -c android.intent.category.LAUNCHER 1 >/dev/null 2>&1",
            shell_single_quote(pkg)
        );
        self.exec_text(&monkey_cmd, false).await?;
        Ok(())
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
        let info = self.bridge.virtual_display_info().await?;
        if !info.active || info.display_id == 0 {
            return Err(anyhow!("virtual display is not active"));
        }
        self.bridge.screenshot_on_display(80, info.display_id).await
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
        let probe = concat!(
            "getprop ro.product.model; echo '---MH---'; ",
            "getprop ro.build.version.release; echo '---MH---'; ",
            "getprop ro.build.version.sdk; echo '---MH---'; ",
            "getprop ro.product.cpu.abi; echo '---MH---'; ",
            "wm size"
        );
        let out = self.exec_text(probe, false).await?;
        let parts: Vec<&str> = out.split("---MH---").collect();
        let model = parts
            .first()
            .map(|s| s.trim())
            .unwrap_or("unknown")
            .to_string();
        let android_version = parts
            .get(1)
            .map(|s| s.trim())
            .unwrap_or("unknown")
            .to_string();
        let sdk_int = parts
            .get(2)
            .and_then(|s| s.trim().parse::<u32>().ok())
            .unwrap_or(0);
        let abi = parts
            .get(3)
            .map(|s| s.trim())
            .unwrap_or("unknown")
            .to_string();
        let screen = parse_wm_size(parts.get(4).copied().unwrap_or("")).unwrap_or_default();

        let is_root_available = if self.cfg.use_root {
            self.exec_text("id -u", true)
                .await
                .map(|s| s.trim() == "0")
                .unwrap_or(false)
        } else {
            false
        };

        let dex_bridge_active = self.bridge.is_connected().await;
        let active_display_id = self.active_display_id.load(Ordering::Relaxed);

        Ok(DeviceInfo {
            model,
            android_version,
            sdk_int,
            abi,
            screen,
            is_root_available,
            transport: format!("{:?}", self.cfg.transport).to_lowercase(),
            dex_bridge_active,
            active_display_id,
        })
    }

    async fn list_packages(&self) -> Result<Vec<String>> {
        let out = self.exec_text("pm list packages", false).await?;
        let mut pkgs: Vec<String> = out
            .lines()
            .filter_map(|line| line.trim().strip_prefix("package:"))
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .collect();
        pkgs.sort();
        Ok(pkgs)
    }

    async fn observe(&self, capture_screenshot: bool) -> Result<UiSnapshot> {
        let t0 = Instant::now();
        let disp_id = self.active_display_id.load(Ordering::Relaxed);

        if disp_id > 0 {
            let act_cmd = format!(
                "dumpsys activity activities 2>/dev/null | grep -A 8 -E 'Display #{}' | grep -m 2 -E 'topResumedActivity|mResumedActivity|ResumedActivity'",
                disp_id
            );
            let (ui_res, ss_res, act_res) = tokio::join!(
                self.bridge.dump_ui_on_display(disp_id),
                async {
                    if capture_screenshot {
                        self.bridge.screenshot_on_display(78, disp_id).await.ok()
                    } else {
                        None
                    }
                },
                self.exec_text(&act_cmd, false)
            );
            let (xml, bridge_pkg, bridge_disp) = ui_res?;
            let raw_screen = bridge_disp
                .as_ref()
                .map(|d| d.screen)
                .unwrap_or_default();
            let act_text = act_res.unwrap_or_default();
            let (mut fg_pkg, fg_act) = parse_foreground(&act_text, "");
            if fg_pkg == "unknown" {
                if let Some(bp) = bridge_pkg {
                    fg_pkg = bp;
                } else {
                    fg_pkg = "virtual_display".to_string();
                }
            }
            let parsed = parse_ui_xml_with_meta(
                &xml,
                &UiTreeOptions {
                    max_nodes: 150,
                    screen: raw_screen,
                },
            )?;
            let rotation = bridge_disp.as_ref().map(|d| d.rotation).unwrap_or(0);
            let state_hash = compute_state_hash(&fg_pkg, &fg_act, &parsed.nodes);
            let (screenshot_png, screenshot_mime) = match ss_res {
                Some((b, m)) => (Some(b), Some(m)),
                None => (None, None),
            };
            return Ok(UiSnapshot {
                foreground_package: fg_pkg,
                foreground_activity: fg_act,
                screen: raw_screen,
                display_id: disp_id,
                rotation,
                screen_on: true,
                screen_locked: false,
                keyboard_visible: false,
                nodes: parsed.nodes,
                state_hash,
                capture_ms: t0.elapsed().as_millis() as u64,
                screenshot_png,
                screenshot_mime,
            });
        }

        let meta_cmd = concat!(
            "wm size; echo '---MH---'; ",
            "dumpsys activity activities | grep -m 3 -E 'topResumedActivity|mResumedActivity|ResumedActivity'; echo '---MH---'; ",
            "dumpsys window | grep -m 4 -E 'mCurrentFocus|mFocusedApp|mShowingLockscreen|isStatusBarKeyguard|mDreamingLockscreen'; echo '---MH---'; ",
            "dumpsys input_method | grep -m 3 -E 'mInputShown|mIsInputViewShown'; echo '---MH---'; ",
            "dumpsys power | grep -m 2 -E 'mWakefulness=|Display Power: state='"
        );

        // Fast path: try persistent DEX bridge first (typically ~100-250ms total!)
        let bridge_ui = self.bridge.dump_ui().await;
        if let Ok((xml, bridge_pkg, bridge_disp)) = bridge_ui {
            let (meta_res, ss_res) = tokio::join!(self.exec_text(meta_cmd, false), async {
                if capture_screenshot {
                    match self.bridge.screenshot(78).await {
                        Ok(pair) => Some(pair),
                        Err(_) => self.capture_screenshot_shell().await,
                    }
                } else {
                    None
                }
            });

            let meta_text = meta_res.unwrap_or_default();
            let parts: Vec<&str> = meta_text.split("---MH---").collect();
            let raw_screen = bridge_disp
                .as_ref()
                .map(|d| d.screen)
                .or_else(|| parse_wm_size(parts.first().copied().unwrap_or("")))
                .unwrap_or_default();
            let (mut fg_pkg, fg_act) = parse_foreground(
                parts.get(1).copied().unwrap_or(""),
                parts.get(2).copied().unwrap_or(""),
            );
            if fg_pkg == "unknown" {
                if let Some(bp) = bridge_pkg {
                    fg_pkg = bp;
                }
            }
            let win_sec = parts.get(2).copied().unwrap_or("");
            let ime_sec = parts.get(3).copied().unwrap_or("");
            let pwr_sec = parts.get(4).copied().unwrap_or("");
            let keyboard_visible = ime_sec.contains("mInputShown=true")
                || ime_sec.contains("mIsInputViewShown=true");
            let screen_on = bridge_disp
                .as_ref()
                .map(|d| d.screen_on)
                .unwrap_or_else(|| !pwr_sec.contains("Asleep") && !pwr_sec.contains("state=OFF"));
            let screen_locked = bridge_disp
                .as_ref()
                .map(|d| d.screen_locked)
                .unwrap_or_else(|| {
                    win_sec.contains("mShowingLockscreen=true")
                        || win_sec.contains("isStatusBarKeyguard=true")
                });

            let parsed = parse_ui_xml_with_meta(
                &xml,
                &UiTreeOptions {
                    max_nodes: 150,
                    screen: raw_screen,
                },
            )?;
            let rotation = bridge_disp
                .as_ref()
                .map(|d| d.rotation)
                .unwrap_or(parsed.rotation);
            let effective_screen = if bridge_disp.is_some() {
                raw_screen
            } else {
                parsed.effective_screen
            };
            let state_hash = compute_state_hash(&fg_pkg, &fg_act, &parsed.nodes);
            let (screenshot_png, screenshot_mime) = match ss_res {
                Some((b, m)) => (Some(b), Some(m)),
                None => (None, None),
            };

            return Ok(UiSnapshot {
                foreground_package: fg_pkg,
                foreground_activity: fg_act,
                screen: effective_screen,
                display_id: 0,
                rotation,
                screen_on,
                screen_locked,
                keyboard_visible,
                nodes: parsed.nodes,
                state_hash,
                capture_ms: t0.elapsed().as_millis() as u64,
                screenshot_png,
                screenshot_mime,
            });
        }

        // Fallback shell path: run meta + XML dump + screenshot CONCURRENTLY (saves ~0.8-1.2s per step!)
        let (meta_res, xml_res, ss_res) = tokio::join!(
            self.exec_text(meta_cmd, false),
            self.capture_ui_xml_shell(),
            async {
                if capture_screenshot {
                    self.capture_screenshot_shell().await
                } else {
                    None
                }
            }
        );

        let meta_text = meta_res.unwrap_or_default();
        let parts: Vec<&str> = meta_text.split("---MH---").collect();

        let raw_screen = parse_wm_size(parts.first().copied().unwrap_or("")).unwrap_or_default();
        let (fg_pkg, fg_act) = parse_foreground(
            parts.get(1).copied().unwrap_or(""),
            parts.get(2).copied().unwrap_or(""),
        );
        let win_sec = parts.get(2).copied().unwrap_or("");
        let ime_section = parts.get(3).copied().unwrap_or("");
        let pwr_sec = parts.get(4).copied().unwrap_or("");
        let keyboard_visible = ime_section.contains("mInputShown=true")
            || ime_section.contains("mIsInputViewShown=true");
        let screen_on = !pwr_sec.contains("Asleep") && !pwr_sec.contains("state=OFF");
        let screen_locked = win_sec.contains("mShowingLockscreen=true")
            || win_sec.contains("isStatusBarKeyguard=true");

        let xml = xml_res?;
        let parsed = parse_ui_xml_with_meta(
            &xml,
            &UiTreeOptions {
                max_nodes: 150,
                screen: raw_screen,
            },
        )?;
        let state_hash = compute_state_hash(&fg_pkg, &fg_act, &parsed.nodes);
        let (screenshot_png, screenshot_mime) = match ss_res {
            Some((b, m)) => (Some(b), Some(m)),
            None => (None, None),
        };

        let capture_ms = t0.elapsed().as_millis() as u64;
        Ok(UiSnapshot {
            foreground_package: fg_pkg,
            foreground_activity: fg_act,
            screen: parsed.effective_screen,
            display_id: 0,
            rotation: parsed.rotation,
            screen_on,
            screen_locked,
            keyboard_visible,
            nodes: parsed.nodes,
            state_hash,
            capture_ms,
            screenshot_png,
            screenshot_mime,
        })
    }

    async fn execute_action(&self, action: &GuiAction, snap: &UiSnapshot) -> Result<String> {
        let disp_id = self.active_display_id.load(Ordering::Relaxed);
        let inp = self.input_prefix();
        match action {
            GuiAction::LaunchApp { query } => {
                let (installed, labeled) = self.get_cached_apps(false).await?;
                let resolved = resolve_package_with_labels(query, &labeled, &installed);
                let (pkg, act) = match resolved {
                    Some(pair) => pair,
                    None => {
                        // Cache miss: refresh installed packages once (handles newly installed apps)
                        let (fresh_pkgs, fresh_labeled) = self.get_cached_apps(true).await?;
                        resolve_package_with_labels(query, &fresh_labeled, &fresh_pkgs)
                            .ok_or_else(|| {
                                anyhow!("could not find installed app matching '{}'", query)
                            })?
                    }
                };
                self.launch_package(&pkg, act.as_deref()).await?;
                Ok(format!(
                    "launched app {} (query: '{}', display={})",
                    pkg,
                    query,
                    if disp_id > 0 {
                        format!(" #{}", disp_id)
                    } else {
                        " main".to_string()
                    }
                ))
            }
            GuiAction::OpenUri { uri } => {
                let disp_flag = if disp_id > 0 {
                    format!("--display {} ", disp_id)
                } else {
                    String::new()
                };
                let cmd = format!(
                    "am start {}-a android.intent.action.VIEW -d {}",
                    disp_flag,
                    shell_single_quote(uri)
                );
                self.exec_text(&cmd, disp_id > 0).await?;
                Ok(format!("opened URI {}", uri))
            }
            GuiAction::Tap { element_id, x, y } => {
                let (px, py, desc) = resolve_target_point(snap, *element_id, *x, *y)?;
                let cmd = format!("{} tap {} {}", inp, px, py);
                self.exec_text(&cmd, disp_id > 0).await?;
                Ok(format!("tapped ({}, {}) {}", px, py, desc))
            }
            GuiAction::DoubleTap { element_id, x, y } => {
                let (px, py, desc) = resolve_target_point(snap, *element_id, *x, *y)?;
                let cmd = format!(
                    "{inp} tap {x} {y} && sleep 0.08 && {inp} tap {x} {y}",
                    inp = inp,
                    x = px,
                    y = py
                );
                self.exec_text(&cmd, disp_id > 0).await?;
                Ok(format!("double-tapped ({}, {}) {}", px, py, desc))
            }
            GuiAction::LongPress {
                element_id,
                x,
                y,
                duration_ms,
            } => {
                let (px, py, desc) = resolve_target_point(snap, *element_id, *x, *y)?;
                let dur = duration_ms.unwrap_or(700).clamp(300, 3000);
                let cmd = format!("{} swipe {} {} {} {} {}", inp, px, py, px, py, dur);
                self.exec_text(&cmd, disp_id > 0).await?;
                Ok(format!("long-pressed ({}, {}) for {}ms {}", px, py, dur, desc))
            }
            GuiAction::Swipe {
                x1,
                y1,
                x2,
                y2,
                duration_ms,
            } => {
                let (px1, py1) = snap.norm_to_pixel(*x1, *y1);
                let (px2, py2) = snap.norm_to_pixel(*x2, *y2);
                let dur = duration_ms.unwrap_or(320).clamp(80, 2500);
                let cmd = format!("{} swipe {} {} {} {} {}", inp, px1, py1, px2, py2, dur);
                self.exec_text(&cmd, disp_id > 0).await?;
                Ok(format!(
                    "swiped ({},{}) -> ({},{}) in {}ms",
                    px1, py1, px2, py2, dur
                ))
            }
            GuiAction::ScrollElement {
                element_id,
                direction,
                amount,
            } => {
                let (l, t, r, b) = if let Some(id) = element_id {
                    let node = snap.find_node(*id).ok_or_else(|| {
                        anyhow!("scroll element_id [{}] not found in current UI snapshot", id)
                    })?;
                    (node.bounds.left, node.bounds.top, node.bounds.right, node.bounds.bottom)
                } else {
                    (0, 0, snap.screen.width as i32, snap.screen.height as i32)
                };
                let w = (r - l).max(100);
                let h = (b - t).max(100);
                let cx = l + w / 2;
                let cy = t + h / 2;
                let frac = amount.unwrap_or(0.6).clamp(0.2, 0.85) as f64;
                let dx = ((w as f64) * frac / 2.0) as i32;
                let dy = ((h as f64) * frac / 2.0) as i32;
                let dir = direction.trim().to_ascii_lowercase();
                let (x1, y1, x2, y2) = match dir.as_str() {
                    "down" => (cx, cy + dy, cx, cy - dy), // reveal content below
                    "up" => (cx, cy - dy, cx, cy + dy),   // reveal content above
                    "right" => (cx + dx, cy, cx - dx, cy), // reveal content to right
                    "left" => (cx - dx, cy, cx + dx, cy),  // reveal content to left
                    other => return Err(anyhow!("invalid scroll direction '{}'", other)),
                };
                let cmd = format!("{} swipe {} {} {} {} 320", inp, x1, y1, x2, y2);
                self.exec_text(&cmd, disp_id > 0).await?;
                Ok(format!(
                    "scrolled {} ({},{}) -> ({},{})",
                    dir, x1, y1, x2, y2
                ))
            }
            GuiAction::TypeText {
                text,
                clear_first,
                press_enter,
            } => self.type_text_impl(text, *clear_first, *press_enter).await,
            GuiAction::PressKey { key } => {
                let cmd = format!("{} keyevent {}", inp, key.keycode());
                self.exec_text(&cmd, disp_id > 0).await?;
                Ok(format!("pressed {:?}", key))
            }
            GuiAction::WakeScreen => {
                self.exec_text("input keyevent KEYCODE_WAKEUP", false).await?;
                sleep(Duration::from_millis(250)).await;
                Ok("sent KEYCODE_WAKEUP to wake display".to_string())
            }
            GuiAction::InspectVisual { reason } => Ok(format!(
                "visual inspection requested ({}); attaching current screenshot",
                reason
            )),
            GuiAction::ReadNotifications { limit } => {
                let lim = limit.unwrap_or(10).clamp(1, 30);
                let script = format!(
                    r#"dumpsys notification --noredact 2>/dev/null | grep -E "NotificationRecord\(|android\.title=|android\.text=|android\.subText=" | head -n {}"#,
                    lim * 4
                );
                let out = self.run_shell(&script, true).await?;
                if out.trim().is_empty() {
                    Ok("No active notifications found.".to_string())
                } else {
                    Ok(clip_utf8_output(&out, 4500))
                }
            }
            GuiAction::Clipboard { operation, text } => {
                match operation.trim().to_ascii_lowercase().as_str() {
                    "get" => {
                        let content = self.read_clipboard_impl().await?;
                        Ok(if content.is_empty() {
                            "(clipboard is empty)".to_string()
                        } else {
                            clip_utf8_output(&content, 2000)
                        })
                    }
                    "set" => {
                        let t = text
                            .as_deref()
                            .ok_or_else(|| anyhow!("clipboard set requires 'text'"))?;
                        self.write_clipboard_impl(t).await?;
                        Ok(format!("wrote {} chars to clipboard", t.chars().count()))
                    }
                    other => Err(anyhow!(
                        "unsupported clipboard operation '{}' (expected 'get' or 'set')",
                        other
                    )),
                }
            }
            GuiAction::Wait { seconds } => {
                let clamped = seconds.clamp(0.2, 15.0);
                sleep(Duration::from_secs_f32(clamped)).await;
                Ok(format!("waited {:.1}s", clamped))
            }
            GuiAction::Shell {
                command,
                as_root,
                ..
            } => {
                let out = self.exec_text_timeout(command, *as_root, 60).await?;
                Ok(clip_utf8_output(&out, 6000))
            }
            GuiAction::ProbeSystem { scope } => {
                let script = build_probe_script(scope);
                let out = self.exec_text_timeout(&script, true, 30).await?;
                Ok(clip_utf8_output(&out, 9500))
            }
            GuiAction::CreateKsuModule {
                id,
                name,
                version,
                version_code,
                author,
                description,
                service_sh,
                post_fs_data_sh,
                action_sh,
                sepolicy_rule,
                system_prop,
                output_path,
            } => {
                let clean_id = validate_module_id(id)?;
                let dest = sanitize_output_zip_path(output_path.as_deref(), &clean_id)?;
                let zip_bytes = build_ksu_module_zip_from_spec(&KsuModuleSpec {
                    id: &clean_id,
                    name,
                    version,
                    version_code: version_code.unwrap_or(1),
                    author: author.as_deref().unwrap_or("MinHarness"),
                    description,
                    service_sh: service_sh.as_deref(),
                    post_fs_data_sh: post_fs_data_sh.as_deref(),
                    action_sh: action_sh.as_deref(),
                    sepolicy_rule: sepolicy_rule.as_deref(),
                    system_prop: system_prop.as_deref(),
                })?;
                let sha = self.write_device_file(&dest, &zip_bytes).await?;
                Ok(format!(
                    "Created flashable KernelSU/Magisk module ZIP:\n- id: {}\n- name: {} ({})\n- path: {}\n- size: {} bytes\n- sha256: {}\nYou can ask the user to inspect it or call ksu_module(operation=\"install\", target=\"{}\") for human-approved flashing.",
                    clean_id,
                    name,
                    version,
                    dest,
                    zip_bytes.len(),
                    if sha.is_empty() { "(unavailable)" } else { &sha },
                    dest
                ))
            }
            GuiAction::KsuModule { operation, target } => {
                let cmd = build_ksu_module_command(operation, target.as_deref())?;
                let out = self.exec_text_timeout(&cmd, true, 60).await?;
                Ok(if out.trim().is_empty() {
                    format!("ksud module {} completed successfully.", operation)
                } else {
                    out
                })
            }
            GuiAction::DownloadGithubRelease {
                repo,
                asset_pattern,
                dest_dir,
            } => {
                let dir = sanitize_dest_dir(dest_dir.as_deref())?;
                let proxy = self.github_proxy.read().await.clone();
                let dl =
                    fetch_github_release_asset(repo, asset_pattern.as_deref(), proxy.as_deref())
                        .await?;
                let safe_name = dl
                    .asset_name
                    .chars()
                    .map(|c| {
                        if c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_') {
                            c
                        } else {
                            '_'
                        }
                    })
                    .collect::<String>();
                let dest_path = format!("{}/{}", dir, safe_name);
                let sha = self.write_device_file(&dest_path, &dl.bytes).await?;

                let verify_note = match (&dl.expected_sha256, sha.is_empty()) {
                    (Some(expected), false) if expected == &sha => "VERIFIED against GitHub digest",
                    (Some(expected), false) => {
                        let _ = self
                            .exec_text(&format!("rm -f {}", shell_single_quote(&dest_path)), true)
                            .await;
                        return Err(anyhow!(
                            "SHA-256 mismatch for {}: expected {}, got {} (deleted corrupted file)",
                            dl.asset_name,
                            expected,
                            sha
                        ));
                    }
                    _ => "computed locally (no upstream GitHub digest provided)",
                };

                Ok(format!(
                    "Downloaded GitHub release asset:\n- repo: {} ({})\n- asset: {}\n- url: {}\n- saved_path: {}\n- size: {} bytes\n- sha256: {} ({})",
                    dl.repo,
                    dl.tag,
                    dl.asset_name,
                    dl.download_url,
                    dest_path,
                    dl.bytes.len(),
                    if sha.is_empty() { "(unavailable)" } else { &sha },
                    verify_note
                ))
            }
            GuiAction::ListSkills { .. }
            | GuiAction::LoadSkill { .. }
            | GuiAction::SaveSkill { .. }
            | GuiAction::RecordSkillLesson { .. }
            | GuiAction::ReadSpilledOutput { .. }
            | GuiAction::MemorySave { .. }
            | GuiAction::MemorySearch { .. }
            | GuiAction::MemoryDelete { .. }
            | GuiAction::UpdateTodo { .. }
            | GuiAction::JobStart { .. }
            | GuiAction::JobStatus { .. }
            | GuiAction::JobCancel { .. }
            | GuiAction::DelegateSubagent { .. }
            | GuiAction::McpListTools { .. }
            | GuiAction::McpCallTool { .. } => {
                Ok("core harness actions are handled by mh-core AgentRunner".to_string())
            }
            GuiAction::DevSdkStatus => {
                let st = self.probe_dev_sdk_status().await?;
                let comps: Vec<String> = st
                    .components
                    .iter()
                    .map(|c| {
                        format!(
                            "  - {}: {} ({} bytes)",
                            c.name,
                            if c.present { "OK" } else { "MISSING" },
                            c.size_bytes
                        )
                    })
                    .collect();
                Ok(format!(
                    "Dev SDK Status:\n- sdk_dir: {}\n- projects_dir: {}\n- ready: {}\n- xposed_ready: {}\n- art_runtime: {}\n- components:\n{}\n- missing: {}\n- projects: {}",
                    st.sdk_dir,
                    st.projects_dir,
                    st.ready,
                    st.xposed_ready,
                    st.art_runtime.as_deref().unwrap_or("none"),
                    comps.join("\n"),
                    if st.missing.is_empty() {
                        "none".to_string()
                    } else {
                        st.missing.join(", ")
                    },
                    if st.projects.is_empty() {
                        "(none)".to_string()
                    } else {
                        st.projects.join(", ")
                    }
                ))
            }
            GuiAction::DevInstallSdk {
                repo,
                asset_pattern,
                local_archive,
            } => {
                self.dev_install_sdk(
                    repo.as_deref(),
                    asset_pattern.as_deref(),
                    local_archive.as_deref(),
                )
                .await
            }
            GuiAction::DevInitProject {
                project_id,
                app_name,
                package_name,
                min_sdk,
                target_sdk,
                template,
                target_packages,
                description,
            } => {
                self.dev_init_project(
                    project_id,
                    app_name,
                    package_name,
                    *min_sdk,
                    *target_sdk,
                    template.as_deref(),
                    target_packages,
                    description.as_deref(),
                )
                .await
            }
            GuiAction::DevListFiles {
                project_id,
                include_build,
            } => self.dev_list_files(project_id.as_deref(), *include_build).await,
            GuiAction::DevReadFile {
                project_id,
                path,
                start_line,
                end_line,
            } => {
                self.dev_read_file(project_id, path, *start_line, *end_line)
                    .await
            }
            GuiAction::DevWriteFile {
                project_id,
                path,
                content,
            } => self.dev_write_file(project_id, path, content).await,
            GuiAction::DevEditFile {
                project_id,
                path,
                old_text,
                new_text,
                replace_all,
            } => {
                self.dev_edit_file(project_id, path, old_text, new_text, *replace_all)
                    .await
            }
            GuiAction::DevBuildApk {
                project_id,
                install,
                clean,
            } => self.dev_build_apk(project_id, *install, *clean).await,
            GuiAction::DevReadLogcat {
                package_name,
                tag,
                errors_only,
                lines,
            } => {
                self.dev_read_logcat(
                    package_name.as_deref(),
                    tag.as_deref(),
                    *errors_only,
                    *lines,
                )
                .await
            }
            GuiAction::DevInspectApp { package_name, mode } => {
                self.dev_inspect_app(package_name.as_deref(), mode.as_deref())
                    .await
            }
            GuiAction::VirtualDisplay {
                operation,
                width,
                height,
                dpi,
            } => {
                let v = self
                    .virtual_display_control_impl(operation, *width, *height, *dpi)
                    .await?;
                Ok(serde_json::to_string_pretty(&v)?)
            }
            GuiAction::ProbeForensics {
                focus,
                package_name,
                sample_secs,
            } => {
                self.run_forensics_impl(focus, package_name.as_deref(), sample_secs.unwrap_or(3))
                    .await
            }
            GuiAction::KvmStatus => {
                let st = self.kvm_status().await?;
                Ok(serde_json::to_string_pretty(&st)?)
            }
            GuiAction::KvmUsbGadget {
                profile,
                keep_adb,
                mouse_mode,
                iso_path,
                cdrom,
                read_only,
            } => {
                self.kvm_control_gadget(
                    profile,
                    *keep_adb,
                    mouse_mode.as_deref(),
                    iso_path.as_deref(),
                    *cdrom,
                    *read_only,
                )
                .await
            }
            GuiAction::KvmIso {
                operation,
                path,
                cdrom,
                read_only,
                size_mb,
            } => {
                self.kvm_control_iso(operation, path.as_deref(), *cdrom, *read_only, *size_mb)
                    .await
            }
            GuiAction::KvmCaptureCamera { lens, quality, .. } => {
                let (bytes, mime, w, h) = self
                    .capture_camera_frame(lens, quality.unwrap_or(82))
                    .await?;
                Ok(format!(
                    "captured camera frame ({}x{}, {} bytes, {})",
                    w,
                    h,
                    bytes.len(),
                    mime
                ))
            }
            GuiAction::KvmHidKey { .. }
            | GuiAction::KvmHidType { .. }
            | GuiAction::KvmHidMouse { .. } => self.kvm_send_hid(action).await,
            GuiAction::PilotStatus => {
                let st = self.pilot_status().await?;
                Ok(serde_json::to_string_pretty(&st)?)
            }
            GuiAction::PilotAnalyzeApk {
                package_name,
                mode,
                query,
                class_name,
                method_name,
                limit,
            } => {
                self.pilot_analyze_apk(
                    package_name,
                    &ApkAnalyzeRequest {
                        mode: mode.clone(),
                        query: query.clone(),
                        class_name: class_name.clone(),
                        method_name: method_name.clone(),
                        limit: limit.unwrap_or(30),
                    },
                )
                .await
            }
            GuiAction::PilotRules {
                operation,
                package_name,
                rule_json,
                rule_id,
                enabled,
                restart_target,
            } => {
                let res = self
                    .pilot_rules_manage(
                        operation,
                        package_name,
                        rule_json.as_deref(),
                        rule_id.as_deref(),
                        *enabled,
                        *restart_target,
                    )
                    .await?;
                Ok(serde_json::to_string_pretty(&res)?)
            }
            GuiAction::PilotScripts {
                operation,
                package_name,
                script_id,
                restart_target,
            } => {
                let res = self
                    .pilot_scripts_manage(
                        operation,
                        package_name,
                        script_id.as_deref(),
                        *restart_target,
                    )
                    .await?;
                Ok(serde_json::to_string_pretty(&res)?)
            }
            GuiAction::PilotDeployScript {
                package_name,
                script_id,
                class_name,
                java_source,
                restart_target,
            } => {
                self.pilot_deploy_script(
                    package_name,
                    script_id,
                    class_name.as_deref(),
                    java_source,
                    *restart_target,
                )
                .await
            }
            GuiAction::PilotReadLogs {
                package_name,
                lines,
            } => {
                self.pilot_read_logs(package_name, lines.unwrap_or(100))
                    .await
            }
            GuiAction::AskUser { reason, .. } => Ok(format!("asked user: {}", reason)),
            GuiAction::Done { summary, .. } => Ok(format!("done: {}", summary)),
            GuiAction::Fail { reason } => Ok(format!("failed: {}", reason)),
        }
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
        let _ = self
            .exec_text_timeout(
                "pm grant com.minharness.app android.permission.CAMERA >/dev/null 2>&1 || true",
                true,
                5,
            )
            .await;
        self.bridge.camera_capture(lens, quality.clamp(50, 95)).await
    }

    async fn kvm_status(&self) -> Result<serde_json::Value> {
        let script = build_kvm_probe_script();
        let raw = self.exec_text_timeout(&script, true, 15).await?;
        let mut kernel = String::new();
        let mut kernel_config = String::new();
        let mut usb_config = String::new();
        let mut persist_usb_config = String::new();
        let mut usb_state = String::new();
        let mut usb_controller = String::new();
        let mut gadget_root = String::new();
        let mut gadget_udc = String::new();
        let mut udc_state = String::new();
        let mut gadget_functions = String::new();
        let mut gadget_linked = String::new();
        let mut backup_exists = false;
        let mut hid_devices = Vec::new();
        let mut active_iso = String::new();
        let mut iso_files = Vec::new();

        for line in raw.lines() {
            let t = line.trim();
            if let Some(v) = t.strip_prefix("kernel=") {
                kernel = v.to_string();
            } else if let Some(v) = t.strip_prefix("kernel_config=") {
                kernel_config = v.to_string();
            } else if let Some(v) = t.strip_prefix("usb_config=") {
                usb_config = v.to_string();
            } else if let Some(v) = t.strip_prefix("persist_usb_config=") {
                persist_usb_config = v.to_string();
            } else if let Some(v) = t.strip_prefix("usb_state=") {
                usb_state = v.to_string();
            } else if let Some(v) = t.strip_prefix("usb_controller=") {
                usb_controller = v.to_string();
            } else if let Some(v) = t.strip_prefix("gadget_root=") {
                gadget_root = v.to_string();
            } else if let Some(v) = t.strip_prefix("gadget_udc=") {
                gadget_udc = v.to_string();
            } else if let Some(v) = t.strip_prefix("udc_state=") {
                udc_state = v.to_string();
            } else if let Some(v) = t.strip_prefix("gadget_functions=") {
                gadget_functions = v.to_string();
            } else if let Some(v) = t.strip_prefix("gadget_linked=") {
                gadget_linked = v.to_string();
            } else if let Some(v) = t.strip_prefix("backup_exists=") {
                backup_exists = v.trim() == "1";
            } else if let Some(v) = t.strip_prefix("hid_devices=") {
                for seg in v.split(';').filter(|s| !s.trim().is_empty()) {
                    if let Some(dev) = seg.split_whitespace().last() {
                        if dev.starts_with("/dev/hidg") {
                            hid_devices.push(dev.to_string());
                        }
                    }
                }
            } else if t.starts_with("lun_path=") {
                if let Some(idx) = t.find("file=") {
                    let rest = &t[idx + 5..];
                    let f = rest.split(" cdrom=").next().unwrap_or("").trim();
                    if !f.is_empty() && !f.starts_with("cdrom=") {
                        active_iso = f.to_string();
                    }
                }
            } else if t.ends_with(".iso")
                || t.ends_with(".ISO")
                || t.ends_with(".img")
                || t.ends_with(".IMG")
            {
                if let Some(fname) = t.split_whitespace().last() {
                    iso_files.push(fname.to_string());
                }
            }
        }

        let cams = self.bridge.camera_info().await.ok();
        let f_hid_supported = kernel_config.contains("CONFIG_USB_CONFIGFS_F_HID=y")
            || kernel_config.contains("CONFIG_USB_CONFIGFS_F_HID=m")
            || kernel_config.contains("CONFIG_USB_F_HID=y")
            || kernel_config.contains("CONFIG_USB_F_HID=m")
            || !hid_devices.is_empty()
            || gadget_linked.contains("hid.");
        let f_mass_supported = kernel_config.contains("CONFIG_USB_CONFIGFS_F_MASS_STORAGE=y")
            || kernel_config.contains("CONFIG_USB_CONFIGFS_F_MASS_STORAGE=m")
            || kernel_config.contains("CONFIG_USB_CONFIGFS_MASS_STORAGE=y")
            || kernel_config.contains("CONFIG_USB_CONFIGFS_MASS_STORAGE=m")
            || kernel_config.contains("CONFIG_USB_F_MASS_STORAGE=y")
            || kernel_config.contains("CONFIG_USB_F_MASS_STORAGE=m")
            || gadget_functions.contains("mass_storage")
            || gadget_linked.contains("mass_storage");
        let kvm_active = !hid_devices.is_empty()
            || gadget_linked.contains("hid.mh_")
            || gadget_linked.contains("mass_storage.mh0")
            || (backup_exists && gadget_udc.is_empty());

        Ok(serde_json::json!({
            "ok": true,
            "kernel": kernel,
            "kernel_config": kernel_config,
            "f_hid_supported": f_hid_supported,
            "f_mass_storage_supported": f_mass_supported,
            "hid_ready": !hid_devices.is_empty(),
            "kvm_active": kvm_active,
            "backup_exists": backup_exists,
            "hid_devices": hid_devices,
            "usb_config": usb_config,
            "persist_usb_config": persist_usb_config,
            "usb_state": usb_state,
            "usb_controller": usb_controller,
            "gadget_root": gadget_root,
            "gadget_udc": gadget_udc,
            "udc_state": udc_state,
            "linked_functions": gadget_linked,
            "active_iso": active_iso,
            "iso_dir": crate::usb_kvm::DEFAULT_ISO_DIR,
            "iso_files": iso_files,
            "cameras": cams.and_then(|v| v.get("cameras").cloned()).unwrap_or_else(|| serde_json::json!([])),
            "raw_report": raw
        }))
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
        if profile.trim().eq_ignore_ascii_case("restore") {
            crate::usb_kvm::emergency_release_all_hid();
        }
        let script = build_gadget_profile_script(
            profile,
            keep_adb,
            mouse_mode.unwrap_or("rel"),
            iso_path,
            cdrom,
            read_only,
        )?;
        self.exec_text_timeout(&script, true, 25).await
    }

    async fn kvm_control_iso(
        &self,
        operation: &str,
        path: Option<&str>,
        cdrom: bool,
        read_only: bool,
        size_mb: Option<u32>,
    ) -> Result<String> {
        let script = build_iso_control_script(operation, path, cdrom, read_only, size_mb)?;
        self.exec_text_timeout(&script, true, 30).await
    }

    async fn kvm_send_hid(&self, action: &GuiAction) -> Result<String> {
        match action {
            GuiAction::KvmHidKey {
                keys,
                repeat,
                interval_ms,
                hold_ms,
            } => {
                let (modifier, keycodes) = parse_key_combo(keys)?;
                let down = encode_keyboard_report(modifier, &keycodes);
                let up = [0u8; 8];
                let rep = repeat.unwrap_or(1).clamp(1, 25);
                let hold = hold_ms.unwrap_or(45).clamp(15, 1000);
                let gap = interval_ms.unwrap_or(90).clamp(25, 1000);
                for i in 0..rep {
                    self.write_hid_packet("/dev/hidg0", &down).await?;
                    sleep(Duration::from_millis(hold)).await;
                    self.write_hid_packet("/dev/hidg0", &up).await?;
                    if i + 1 < rep {
                        sleep(Duration::from_millis(gap)).await;
                    }
                }
                Ok(format!("sent HID key '{}' ({}x)", keys, rep))
            }
            GuiAction::KvmHidType {
                text,
                press_enter,
                char_delay_ms,
            } => {
                let delay = char_delay_ms.unwrap_or(10).clamp(2, 120);
                let mut sent = 0usize;
                let mut skipped = 0usize;
                let up = [0u8; 8];
                for ch in text.chars().take(2048) {
                    if let Some((m, kc)) = encode_ascii_char(ch) {
                        let down = encode_keyboard_report(m, &[kc]);
                        self.write_hid_packet("/dev/hidg0", &down).await?;
                        sleep(Duration::from_millis(delay)).await;
                        self.write_hid_packet("/dev/hidg0", &up).await?;
                        sleep(Duration::from_millis(delay)).await;
                        sent += 1;
                    } else {
                        skipped += 1;
                    }
                }
                if sent == 0 && skipped > 0 {
                    return Err(anyhow!(
                        "USB HID physical keyboard only supports ASCII characters ({} non-ASCII chars skipped); send ASCII/English text or commands instead",
                        skipped
                    ));
                }
                if *press_enter {
                    let down = encode_keyboard_report(0, &[0x28]);
                    self.write_hid_packet("/dev/hidg0", &down).await?;
                    sleep(Duration::from_millis(35)).await;
                    self.write_hid_packet("/dev/hidg0", &up).await?;
                }
                Ok(format!(
                    "typed {} ASCII chars via HID keyboard (skipped {} non-ASCII){}",
                    sent,
                    skipped,
                    if *press_enter { " + ENTER" } else { "" }
                ))
            }
            GuiAction::KvmHidMouse {
                operation,
                dx,
                dy,
                x,
                y,
                wheel,
                button,
                repeat,
                interval_ms,
            } => {
                let mouse_dev = self.resolve_hid_mouse_device().await?;
                let op = operation.trim().to_ascii_lowercase();
                let btn = mouse_button_mask(button.as_deref());
                let wh = wheel.unwrap_or(0);
                match op.as_str() {
                    "move" => {
                        let rpt = encode_mouse_rel_report(
                            0,
                            dx.unwrap_or(0).clamp(-127, 127) as i8,
                            dy.unwrap_or(0).clamp(-127, 127) as i8,
                            0,
                        );
                        self.write_hid_packet(&mouse_dev, &rpt).await?;
                        Ok(format!("moved mouse ({},{})", dx.unwrap_or(0), dy.unwrap_or(0)))
                    }
                    "jiggle" => {
                        let rep = repeat.unwrap_or(3).clamp(1, 30);
                        let gap = interval_ms.unwrap_or(600).clamp(250, 5000);
                        let right = encode_mouse_rel_report(0, 8, 0, 0);
                        let left = encode_mouse_rel_report(0, -8, 0, 0);
                        for i in 0..rep {
                            self.write_hid_packet(&mouse_dev, &right).await?;
                            sleep(Duration::from_millis(40)).await;
                            self.write_hid_packet(&mouse_dev, &left).await?;
                            if i + 1 < rep {
                                sleep(Duration::from_millis(gap)).await;
                            }
                        }
                        Ok(format!(
                            "jiggled HID mouse ({}x pulses, interval={}ms, zero net drift)",
                            rep, gap
                        ))
                    }
                    "click" | "double_click" => {
                        let clicks = if op == "double_click" { 2 } else { 1 };
                        for i in 0..clicks {
                            let down = encode_mouse_rel_report(btn, 0, 0, 0);
                            let up = [0u8; 4];
                            self.write_hid_packet(&mouse_dev, &down).await?;
                            sleep(Duration::from_millis(45)).await;
                            self.write_hid_packet(&mouse_dev, &up).await?;
                            if i + 1 < clicks {
                                sleep(Duration::from_millis(80)).await;
                            }
                        }
                        Ok(format!("sent HID mouse {} ({})", op, button.as_deref().unwrap_or("left")))
                    }
                    "scroll" => {
                        let rpt = encode_mouse_rel_report(0, 0, 0, wh);
                        self.write_hid_packet(&mouse_dev, &rpt).await?;
                        Ok(format!("scrolled HID mouse wheel={}", wh))
                    }
                    "abs_move" | "abs_click" => {
                        let nx = x.ok_or_else(|| anyhow!("abs_move/abs_click requires x (0..1000)"))?;
                        let ny = y.ok_or_else(|| anyhow!("abs_move/abs_click requires y (0..1000)"))?;
                        let mv = encode_mouse_abs_report(0, nx, ny, 0);
                        self.write_hid_packet(&mouse_dev, &mv).await?;
                        if op == "abs_click" {
                            sleep(Duration::from_millis(25)).await;
                            let down = encode_mouse_abs_report(btn, nx, ny, 0);
                            self.write_hid_packet(&mouse_dev, &down).await?;
                            sleep(Duration::from_millis(45)).await;
                            let up = encode_mouse_abs_report(0, nx, ny, 0);
                            self.write_hid_packet(&mouse_dev, &up).await?;
                        }
                        Ok(format!("sent HID {} at ({},{})", op, nx, ny))
                    }
                    other => Err(anyhow!("unsupported mouse operation '{}'", other)),
                }
            }
            _ => Err(anyhow!("not a HID action")),
        }
    }

    async fn pilot_status(&self) -> Result<serde_json::Value> {
        let script = build_pilot_status_script(self.dev_sdk_dir());
        let raw = self.exec_text_timeout(&script, true, 12).await?;

        let mut root_uid = String::new();
        let mut root_manager = "none".to_string();
        let mut zygisk_detected = false;
        let mut lsposed_installed = false;
        let mut lsposed_active = false;
        let mut minharness_module_seen = false;
        let mut sdk_ready = false;
        let mut sdk_dir = self.dev_sdk_dir().to_string();
        let mut foreground_package = String::new();

        #[derive(Default)]
        struct PkgHookSummary {
            rules_total: u32,
            rules_enabled: u32,
            scripts: Vec<serde_json::Value>,
        }
        let mut pkg_map: std::collections::BTreeMap<String, PkgHookSummary> =
            std::collections::BTreeMap::new();

        for line in raw.lines() {
            let t = line.trim();
            if let Some(v) = t.strip_prefix("root_uid=") {
                root_uid = v.trim().to_string();
            } else if let Some(v) = t.strip_prefix("root_manager=") {
                root_manager = v.trim().to_string();
            } else if let Some(v) = t.strip_prefix("zygisk_detected=") {
                zygisk_detected = v.trim() == "1";
            } else if let Some(v) = t.strip_prefix("lsposed_installed=") {
                lsposed_installed = v.trim() == "1";
            } else if let Some(v) = t.strip_prefix("lsposed_active=") {
                lsposed_active = v.trim() == "1";
            } else if let Some(v) = t.strip_prefix("minharness_module_seen=") {
                minharness_module_seen = v.trim() == "1";
            } else if let Some(v) = t.strip_prefix("sdk_ready=") {
                sdk_ready = v.trim() == "1";
            } else if let Some(v) = t.strip_prefix("sdk_dir=") {
                if !v.trim().is_empty() {
                    sdk_dir = v.trim().to_string();
                }
            } else if let Some(v) = t.strip_prefix("foreground_package=") {
                foreground_package = v.trim().to_string();
            } else if let Some(v) = t.strip_prefix("rule_pkg=") {
                let parts: Vec<&str> = v.splitn(3, '|').collect();
                if parts.len() == 3 {
                    let pkg = parts[0].trim().to_string();
                    let total = parts[1].trim().parse::<u32>().unwrap_or(0);
                    let enabled = parts[2].trim().parse::<u32>().unwrap_or(0);
                    if !pkg.is_empty() {
                        let entry = pkg_map.entry(pkg).or_default();
                        entry.rules_total = total;
                        entry.rules_enabled = enabled;
                    }
                }
            } else if let Some(v) = t.strip_prefix("script_entry=") {
                let parts: Vec<&str> = v.splitn(3, '|').collect();
                if parts.len() == 3 {
                    let pkg = parts[0].trim().to_string();
                    let sid = parts[1].trim().to_string();
                    let cls = parts[2].trim().to_string();
                    if !pkg.is_empty() && !sid.is_empty() {
                        let entry = pkg_map.entry(pkg).or_default();
                        entry.scripts.push(serde_json::json!({
                            "script_id": sid,
                            "class_name": cls,
                        }));
                    }
                }
            }
        }

        let configured_packages: Vec<serde_json::Value> = pkg_map
            .into_iter()
            .filter(|(_, info)| info.rules_total > 0 || !info.scripts.is_empty())
            .map(|(pkg, info)| {
                serde_json::json!({
                    "package_name": pkg,
                    "rules_total": info.rules_total,
                    "rules_enabled": info.rules_enabled,
                    "scripts": info.scripts,
                })
            })
            .collect();

        let installed_apps: Vec<serde_json::Value> =
            match timeout(Duration::from_secs(3), self.get_cached_apps(false)).await {
                Ok(Ok((pkgs, labeled))) => {
                    if !labeled.is_empty() {
                        let mut sorted: Vec<AppEntry> = labeled
                            .into_iter()
                            .filter(|a| a.package != "com.minharness.app")
                            .collect();
                        sorted.sort_by(|a, b| {
                            a.label
                                .to_lowercase()
                                .cmp(&b.label.to_lowercase())
                                .then_with(|| a.package.cmp(&b.package))
                        });
                        sorted.dedup_by(|a, b| a.package == b.package);
                        sorted
                            .into_iter()
                            .take(150)
                            .map(|a| {
                                serde_json::json!({
                                    "package": a.package,
                                    "label": a.label,
                                })
                            })
                            .collect()
                    } else {
                        let mut sorted: Vec<String> = pkgs
                            .into_iter()
                            .filter(|p| p != "com.minharness.app")
                            .collect();
                        sorted.sort();
                        sorted.dedup();
                        sorted
                            .into_iter()
                            .take(150)
                            .map(|p| {
                                serde_json::json!({
                                    "package": p,
                                    "label": p,
                                })
                            })
                            .collect()
                    }
                }
                _ => Vec::new(),
            };

        let root_ready = root_uid == "0";
        Ok(serde_json::json!({
            "ok": true,
            "root_ready": root_ready,
            "root_manager": root_manager,
            "zygisk_detected": zygisk_detected,
            "lsposed_installed": lsposed_installed,
            "lsposed_active": lsposed_active,
            "minharness_module_seen": minharness_module_seen,
            "sdk_ready": sdk_ready,
            "sdk_dir": sdk_dir,
            "foreground_package": foreground_package,
            "configured_packages": configured_packages,
            "installed_apps": installed_apps,
            "raw_report": clip_utf8_output(&raw, 4000),
        }))
    }

    async fn pilot_analyze_apk(&self, package_name: &str, req: &ApkAnalyzeRequest) -> Result<String> {
        let pkg = validate_package_name(package_name)?;
        let pm_out = self
            .exec_text_timeout(
                &format!("pm path {} 2>/dev/null | head -n 1 | cut -d: -f2", shell_single_quote(&pkg)),
                false,
                10,
            )
            .await?;
        let apk_path = pm_out.trim().to_string();
        if apk_path.is_empty() {
            return Err(anyhow!("package '{}' not found or has no APK path", pkg));
        }
        let apk_bytes = self.read_device_file(&apk_path).await?;
        let req_clone = req.clone();
        let report = tokio::task::spawn_blocking(move || analyze_apk_bytes(&apk_bytes, &req_clone))
            .await
            .map_err(|e| anyhow!("APK analyzer task failed: {}", e))??;
        Ok(clip_utf8_output(&report, 11000))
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
        let pkg = validate_package_name(package_name)?;
        let op = operation.trim().to_ascii_lowercase();
        let canonical = format!("{}/rules/{}.json", PILOT_ROOT_DIR, pkg);
        let existing_raw = self
            .exec_text_timeout(
                &format!("cat {} 2>/dev/null || true", shell_single_quote(&canonical)),
                true,
                8,
            )
            .await
            .unwrap_or_default();

        let mut pkg_rules: PilotPackageRules = if existing_raw.trim().is_empty() {
            PilotPackageRules {
                package_name: pkg.clone(),
                rules: Vec::new(),
            }
        } else {
            serde_json::from_str(&existing_raw).unwrap_or_else(|_| PilotPackageRules {
                package_name: pkg.clone(),
                rules: Vec::new(),
            })
        };
        pkg_rules.package_name = pkg.clone();

        let mut sync_out = String::new();
        match op.as_str() {
            "list" => {}
            "upsert" => {
                let raw_rule = rule_json
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .ok_or_else(|| anyhow!("pilot_rules(operation='upsert') requires 'rule_json'"))?;
                let parsed: PilotRule = serde_json::from_str(raw_rule)
                    .with_context(|| "invalid PilotRule JSON")?;
                let norm = normalize_pilot_rule(parsed)?;
                if let Some(pos) = pkg_rules.rules.iter().position(|r| r.id == norm.id) {
                    pkg_rules.rules[pos] = norm;
                } else {
                    pkg_rules.rules.push(norm);
                }
                let payload = serde_json::to_string_pretty(&pkg_rules)?;
                let script = build_sync_rules_script(&pkg, &payload)?;
                sync_out = self.exec_text_timeout(&script, true, 15).await?;
            }
            "toggle" => {
                let rid = validate_pilot_id(
                    rule_id.ok_or_else(|| anyhow!("toggle requires rule_id"))?,
                    "rule_id",
                )?;
                let target = pkg_rules
                    .rules
                    .iter_mut()
                    .find(|r| r.id == rid)
                    .ok_or_else(|| anyhow!("rule '{}' not found for {}", rid, pkg))?;
                target.enabled = enabled.unwrap_or(!target.enabled);
                let payload = serde_json::to_string_pretty(&pkg_rules)?;
                let script = build_sync_rules_script(&pkg, &payload)?;
                sync_out = self.exec_text_timeout(&script, true, 15).await?;
            }
            "delete" => {
                let rid = validate_pilot_id(
                    rule_id.ok_or_else(|| anyhow!("delete requires rule_id"))?,
                    "rule_id",
                )?;
                let before = pkg_rules.rules.len();
                pkg_rules.rules.retain(|r| r.id != rid);
                if pkg_rules.rules.len() == before {
                    return Err(anyhow!("rule '{}' not found for {}", rid, pkg));
                }
                let payload = serde_json::to_string_pretty(&pkg_rules)?;
                let script = build_sync_rules_script(&pkg, &payload)?;
                sync_out = self.exec_text_timeout(&script, true, 15).await?;
            }
            "clear" => {
                pkg_rules.rules.clear();
                let payload = serde_json::to_string_pretty(&pkg_rules)?;
                let script = build_sync_rules_script(&pkg, &payload)?;
                sync_out = self.exec_text_timeout(&script, true, 15).await?;
            }
            other => {
                return Err(anyhow!(
                    "unsupported pilot_rules operation '{}' (expected list, upsert, toggle, delete, or clear)",
                    other
                ));
            }
        }

        if restart_target && op != "list" {
            let pkg_q = shell_single_quote(&pkg);
            let _ = self
                .exec_text_timeout(
                    &format!(
                        "am force-stop {p} >/dev/null 2>&1 || true; sleep 0.3; monkey -p {p} -c android.intent.category.LAUNCHER 1 >/dev/null 2>&1 || true",
                        p = pkg_q
                    ),
                    true,
                    12,
                )
                .await;
        }

        Ok(serde_json::json!({
            "ok": true,
            "package_name": pkg,
            "operation": op,
            "rules": pkg_rules.rules,
            "sync_output": sync_out.trim(),
            "restarted": restart_target && op != "list"
        }))
    }

    async fn pilot_deploy_script(
        &self,
        package_name: &str,
        script_id: &str,
        class_name: Option<&str>,
        java_source: &str,
        restart_target: bool,
    ) -> Result<String> {
        let cls = class_name
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("com.minharness.pilot.PilotScript");
        let cmd = build_deploy_script_cmd(
            self.dev_sdk_dir(),
            package_name,
            script_id,
            cls,
            java_source,
        )?;
        let out = self
            .exec_text_timeout(&cmd, true, self.dev_build_timeout_secs())
            .await?;
        if restart_target {
            let pkg = validate_package_name(package_name)?;
            let pkg_q = shell_single_quote(&pkg);
            let _ = self
                .exec_text_timeout(
                    &format!(
                        "am force-stop {p} >/dev/null 2>&1 || true; sleep 0.3; monkey -p {p} -c android.intent.category.LAUNCHER 1 >/dev/null 2>&1 || true",
                        p = pkg_q
                    ),
                    true,
                    12,
                )
                .await;
        }
        Ok(clip_utf8_output(&out, 6000))
    }

    async fn pilot_read_logs(&self, package_name: &str, lines: u32) -> Result<String> {
        let script = build_read_pilot_logs_script(package_name, lines)?;
        let out = self.exec_text_timeout(&script, true, 12).await?;
        Ok(clip_utf8_output(&out, 8500))
    }

    async fn pilot_scripts_manage(
        &self,
        operation: &str,
        package_name: &str,
        script_id: Option<&str>,
        restart_target: bool,
    ) -> Result<serde_json::Value> {
        let pkg = validate_package_name(package_name)?;
        let op = operation.trim().to_ascii_lowercase();
        let script = build_manage_scripts_script(&op, &pkg, script_id)?;
        let out = self.exec_text_timeout(&script, true, 15).await?;

        let mut scripts = Vec::new();
        if op == "list" {
            for line in out.lines() {
                let t = line.trim();
                if let Some(v) = t.strip_prefix("script=") {
                    let parts: Vec<&str> = v.splitn(3, '|').collect();
                    if parts.len() == 3 {
                        scripts.push(serde_json::json!({
                            "script_id": parts[0].trim(),
                            "class_name": parts[1].trim(),
                            "synced": parts[2].trim() == "1",
                        }));
                    }
                }
            }
        }

        if restart_target && op != "list" {
            let pkg_q = shell_single_quote(&pkg);
            let _ = self
                .exec_text_timeout(
                    &format!(
                        "am force-stop {p} >/dev/null 2>&1 || true; sleep 0.3; monkey -p {p} -c android.intent.category.LAUNCHER 1 >/dev/null 2>&1 || true",
                        p = pkg_q
                    ),
                    true,
                    12,
                )
                .await;
        }

        Ok(serde_json::json!({
            "ok": true,
            "package_name": pkg,
            "operation": op,
            "scripts": scripts,
            "output": out.trim(),
            "restarted": restart_target && op != "list"
        }))
    }

    async fn pilot_cleanup_package(
        &self,
        package_name: &str,
        force_stop: bool,
    ) -> Result<serde_json::Value> {
        let pkg = validate_package_name(package_name)?;
        let script = build_cleanup_package_script(&pkg, force_stop)?;
        let out = self.exec_text_timeout(&script, true, 15).await?;
        Ok(serde_json::json!({
            "ok": true,
            "package_name": pkg,
            "force_stopped": force_stop,
            "output": out.trim(),
        }))
    }
}

impl ShellDeviceBackend {
    async fn write_hid_packet(&self, dev_path: &str, report: &[u8]) -> Result<()> {
        if self.cfg.transport == TransportMode::Local {
            if let Ok(()) = write_hid_report_nonblock(dev_path, report, 350) {
                return Ok(());
            }
        }
        let cmd = build_hid_shell_write_cmd(dev_path, report);
        self.exec_text_timeout(&cmd, true, 5).await?;
        Ok(())
    }

    async fn resolve_hid_mouse_device(&self) -> Result<String> {
        let probe = self
            .exec_text_timeout(
                "if [ -e /dev/hidg1 ]; then echo /dev/hidg1; elif [ -e /dev/hidg0 ]; then echo /dev/hidg0; fi",
                true,
                5,
            )
            .await?;
        let dev = probe.trim().to_string();
        if dev.is_empty() {
            return Err(anyhow!(
                "no /dev/hidg* mouse device found (enable USB HID gadget profile first)"
            ));
        }
        Ok(dev)
    }
}

pub fn clip_utf8_output(out: &str, max_bytes: usize) -> String {
    if out.len() <= max_bytes {
        return out.to_string();
    }
    let mut end = max_bytes;
    while end > 0 && !out.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}...\n[truncated {} bytes]", &out[..end], out.len() - end)
}

fn resolve_target_point(
    snap: &UiSnapshot,
    element_id: Option<u32>,
    x: Option<u16>,
    y: Option<u16>,
) -> Result<(i32, i32, String)> {
    if let Some(id) = element_id {
        let node = snap
            .find_node(id)
            .ok_or_else(|| anyhow!("element_id [{}] not found in current UI snapshot", id))?;
        let (cx, cy) = node.bounds.center();
        let label = node.display_label();
        return Ok((cx, cy, format!("[{}] '{}'", id, label)));
    }
    if let (Some(nx), Some(ny)) = (x, y) {
        let (px, py) = snap.norm_to_pixel(nx, ny);
        return Ok((px, py, format!("norm({},{})", nx, ny)));
    }
    Err(anyhow!("tap/long_press requires either element_id or (x, y)"))
}

fn parse_wm_size(output: &str) -> Option<ScreenSize> {
    let mut physical = None;
    let mut override_sz = None;
    for line in output.lines() {
        let line = line.trim();
        if let Some(rest) = line.strip_prefix("Override size:") {
            override_sz = parse_wxh(rest.trim());
        } else if let Some(rest) = line.strip_prefix("Physical size:") {
            physical = parse_wxh(rest.trim());
        }
    }
    override_sz.or(physical)
}

fn parse_wxh(s: &str) -> Option<ScreenSize> {
    let (w, h) = s.split_once('x')?;
    Some(ScreenSize {
        width: w.trim().parse().ok()?,
        height: h.trim().parse().ok()?,
    })
}

fn parse_foreground(activities_out: &str, window_out: &str) -> (String, String) {
    for source in [activities_out, window_out] {
        for token in source.split_whitespace() {
            let cleaned = token.trim_matches(|c: char| matches!(c, '{' | '}' | ',' | ']'));
            if let Some((pkg, act)) = cleaned.split_once('/') {
                if pkg.contains('.') && !pkg.contains(':') && !act.is_empty() {
                    return (pkg.to_string(), act.to_string());
                }
            }
        }
    }
    ("unknown".to_string(), "unknown".to_string())
}

pub fn shell_single_quote(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('\'');
    for ch in s.chars() {
        if ch == '\'' {
            out.push_str("'\\''");
        } else {
            out.push(ch);
        }
    }
    out.push('\'');
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_wm_size_override_over_physical() {
        let out = "Physical size: 1440x3200\nOverride size: 1080x2400\n";
        let sz = parse_wm_size(out).unwrap();
        assert_eq!(sz, ScreenSize { width: 1080, height: 2400 });
    }

    #[test]
    fn parses_android_16_foreground_activity() {
        let out = "  topResumedActivity=ActivityRecord{a1b2c3 u0 com.android.settings/.homepage.SettingsHomepageActivity t42}";
        let (pkg, act) = parse_foreground(out, "");
        assert_eq!(pkg, "com.android.settings");
        assert_eq!(act, ".homepage.SettingsHomepageActivity");
    }

    #[test]
    fn quotes_shell_strings_safely() {
        assert_eq!(shell_single_quote("it's ok"), "'it'\\''s ok'");
    }

    #[tokio::test]
    #[ignore = "requires physical ADB device with /data/local/tmp/mh-sdk installed"]
    async fn adb_live_dev_smoke_test() {
        let serial = std::env::var("MH_ADB_SMOKE_SERIAL").ok();
        let adb_path = std::env::var("ADB_PATH")
            .unwrap_or_else(|_| "/Users/yunhe/Library/Android/sdk/platform-tools/adb".to_string());
        let cfg = DeviceConfig {
            transport: TransportMode::Adb,
            serial,
            adb_path,
            use_root: true,
            ..Default::default()
        };
        let backend = ShellDeviceBackend::new(cfg);
        let empty_snap = UiSnapshot::empty_unavailable("smoke");

        // Pre-clean
        let _ = backend
            .exec_text("pm uninstall com.minharness.smoke >/dev/null 2>&1 || true; rm -rf /data/local/tmp/mh-projects/mh_smoke", false)
            .await;

        let st = backend.dev_sdk_status().await.expect("dev_sdk_status");
        println!("SDK Status: {}", serde_json::to_string_pretty(&st).unwrap());
        assert_eq!(st["ready"], true, "SDK not ready: {}", st);

        let init_out = backend
            .execute_action(
                &GuiAction::DevInitProject {
                    project_id: "mh_smoke".into(),
                    app_name: "MH Smoke".into(),
                    package_name: "com.minharness.smoke".into(),
                    min_sdk: Some(29),
                    target_sdk: Some(35),
                    template: None,
                    target_packages: vec![],
                    description: None,
                },
                &empty_snap,
            )
            .await
            .expect("DevInitProject");
        println!("{}", init_out);

        let build_out = backend
            .execute_action(
                &GuiAction::DevBuildApk {
                    project_id: "mh_smoke".into(),
                    install: true,
                    clean: true,
                },
                &empty_snap,
            )
            .await
            .expect("DevBuildApk");
        println!("{}", build_out);
        assert!(build_out.contains("installed (Success)"), "unexpected install output: {}", build_out);

        // Verify APK signature directly on Android 16 ART
        let verify_cmd = build_art_java_cmd(
            "/data/local/tmp/mh-sdk",
            "/data/local/tmp/mh-sdk/dex/apksigner-art.jar",
            "com.android.apksigner.ApkSignerTool",
            "verify --verbose /data/local/tmp/mh-projects/mh_smoke/dist/mh_smoke.apk",
        );
        let verify_out = backend.exec_text_timeout(&verify_cmd, false, 30).await.expect("apksigner verify on device");
        println!("On-device apksigner verify:\n{}", verify_out);
        assert!(verify_out.contains("Verifies"));

        let launch_out = backend
            .execute_action(
                &GuiAction::LaunchApp {
                    query: "com.minharness.smoke".into(),
                },
                &empty_snap,
            )
            .await
            .expect("LaunchApp");
        println!("{}", launch_out);
        sleep(Duration::from_millis(1200)).await;

        let logcat_out = backend
            .execute_action(
                &GuiAction::DevReadLogcat {
                    package_name: Some("com.minharness.smoke".into()),
                    tag: None,
                    errors_only: true,
                    lines: Some(60),
                },
                &empty_snap,
            )
            .await
            .expect("DevReadLogcat");
        println!("Logcat errors check:\n{}", logcat_out);
        assert!(!logcat_out.contains("FATAL EXCEPTION"));

        // Cleanup temporary smoke app & project
        let _ = backend
            .exec_text("am force-stop com.minharness.smoke >/dev/null 2>&1 || true; pm uninstall com.minharness.smoke >/dev/null 2>&1 || true; rm -rf /data/local/tmp/mh-projects/mh_smoke", false)
            .await;
    }

    #[tokio::test]
    #[ignore = "requires physical ADB device with MinHarness APK + root"]
    async fn adb_live_vdisplay_smoke_test() {
        let serial = std::env::var("MH_ADB_SMOKE_SERIAL").ok();
        let adb_path = std::env::var("ADB_PATH")
            .unwrap_or_else(|_| "/Users/yunhe/Library/Android/sdk/platform-tools/adb".to_string());
        let cfg = DeviceConfig {
            transport: TransportMode::Adb,
            serial,
            adb_path,
            use_root: true,
            ..Default::default()
        };
        let backend = ShellDeviceBackend::new(cfg);

        let created = backend
            .virtual_display_control("create", Some(1080), Some(2400), Some(420))
            .await
            .expect("vdisplay create");
        println!("vdisplay created: {}", serde_json::to_string_pretty(&created).unwrap());
        let disp_id = created["display_id"].as_u64().unwrap_or(0) as u32;
        assert!(disp_id > 0, "expected display_id > 0, got {}", created);
        assert_eq!(created["active"], true);

        let empty_snap = UiSnapshot::empty_unavailable("vdisplay");
        let launch_out = backend
            .execute_action(
                &GuiAction::LaunchApp {
                    query: "com.android.settings".into(),
                },
                &empty_snap,
            )
            .await
            .expect("launch settings on virtual display");
        println!("launch_out: {}", launch_out);
        sleep(Duration::from_millis(1600)).await;

        let snap = backend.observe(true).await.expect("observe virtual display");
        println!(
            "vdisplay snap: display_id={} pkg={} nodes={} ss_bytes={}",
            snap.display_id,
            snap.foreground_package,
            snap.nodes.len(),
            snap.screenshot_png.as_ref().map(|b| b.len()).unwrap_or(0)
        );
        assert_eq!(snap.display_id, disp_id);
        assert!(!snap.nodes.is_empty(), "expected UI nodes on virtual display");
        let ss = snap
            .screenshot_png
            .as_ref()
            .expect("expected virtual display screenshot");
        assert!(ss.len() > 2 && ss[0] == 0xFF && ss[1] == 0xD8, "expected JPEG screenshot");

        let scroll_out = backend
            .execute_action(
                &GuiAction::ScrollElement {
                    element_id: None,
                    direction: "down".into(),
                    amount: Some(0.5),
                },
                &snap,
            )
            .await
            .expect("scroll on virtual display");
        println!("vdisplay scroll_out: {}", scroll_out);

        let destroyed = backend
            .virtual_display_control("destroy", None, None, None)
            .await
            .expect("vdisplay destroy");
        assert_eq!(destroyed["active"], false);
        assert_eq!(backend.active_display_id().await, 0);
    }

    #[tokio::test]
    #[ignore = "requires physical ADB device with /data/local/tmp/mh-sdk (xposed-api-82.jar)"]
    async fn adb_live_lsposed_smoke_test() {
        let serial = std::env::var("MH_ADB_SMOKE_SERIAL").ok();
        let adb_path = std::env::var("ADB_PATH")
            .unwrap_or_else(|_| "/Users/yunhe/Library/Android/sdk/platform-tools/adb".to_string());
        let cfg = DeviceConfig {
            transport: TransportMode::Adb,
            serial,
            adb_path,
            use_root: true,
            ..Default::default()
        };
        let backend = ShellDeviceBackend::new(cfg);
        let empty_snap = UiSnapshot::empty_unavailable("lsposed");

        let _ = backend
            .exec_text("rm -rf /data/local/tmp/mh-projects/mh_lsp_smoke", false)
            .await;

        let st = backend.dev_sdk_status().await.expect("dev_sdk_status");
        assert_eq!(st["ready"], true, "SDK not ready: {}", st);
        assert_eq!(st["xposed_ready"], true, "xposed-api-82.jar missing: {}", st);

        let init_out = backend
            .execute_action(
                &GuiAction::DevInitProject {
                    project_id: "mh_lsp_smoke".into(),
                    app_name: "MH LSP Smoke".into(),
                    package_name: "com.minharness.lsp.smoke".into(),
                    min_sdk: Some(29),
                    target_sdk: Some(35),
                    template: Some("lsposed".into()),
                    target_packages: vec!["com.android.settings".into()],
                    description: Some("Smoke test LSPosed module".into()),
                },
                &empty_snap,
            )
            .await
            .expect("DevInitProject lsposed");
        println!("{}", init_out);

        let build_out = backend
            .execute_action(
                &GuiAction::DevBuildApk {
                    project_id: "mh_lsp_smoke".into(),
                    install: false,
                    clean: true,
                },
                &empty_snap,
            )
            .await
            .expect("DevBuildApk lsposed");
        println!("{}", build_out);
        assert!(build_out.contains("lsposed_module: true"));

        let zip_list = backend
            .exec_text("unzip -l /data/local/tmp/mh-projects/mh_lsp_smoke/dist/mh_lsp_smoke.apk", false)
            .await
            .expect("unzip -l");
        assert!(zip_list.contains("assets/xposed_init"), "missing assets/xposed_init:\n{}", zip_list);

        let verify_cmd = build_art_java_cmd(
            "/data/local/tmp/mh-sdk",
            "/data/local/tmp/mh-sdk/dex/apksigner-art.jar",
            "com.android.apksigner.ApkSignerTool",
            "verify --verbose /data/local/tmp/mh-projects/mh_lsp_smoke/dist/mh_lsp_smoke.apk",
        );
        let verify_out = backend.exec_text_timeout(&verify_cmd, false, 30).await.expect("apksigner verify");
        assert!(verify_out.contains("Verifies"), "verify failed: {}", verify_out);

        // Confirm HookEntry.java was compiled and Xposed API stubs were compileOnly (not bundled into classes.dex)
        let hook_grep = backend
            .exec_text("unzip -p /data/local/tmp/mh-projects/mh_lsp_smoke/dist/mh_lsp_smoke.apk classes.dex | strings | grep -c 'HookEntry\\.java' || true", false)
            .await
            .expect("check HookEntry compiled into classes.dex");
        assert!(
            hook_grep.trim().parse::<u32>().unwrap_or(0) >= 1,
            "HookEntry.java should be present in classes.dex, got '{}'",
            hook_grep.trim()
        );
        let dex_grep = backend
            .exec_text("unzip -p /data/local/tmp/mh-projects/mh_lsp_smoke/dist/mh_lsp_smoke.apk classes.dex | strings | grep -cE 'XposedHelpers\\.java|XposedBridge\\.java' || true", false)
            .await
            .expect("check compileOnly");
        assert_eq!(dex_grep.trim(), "0", "Xposed API stubs should not be bundled in classes.dex");

        let inspect_out = backend
            .execute_action(
                &GuiAction::DevInspectApp {
                    package_name: Some("com.android.settings".into()),
                    mode: Some("all".into()),
                },
                &empty_snap,
            )
            .await
            .expect("DevInspectApp");
        println!("DevInspectApp:\n{}", inspect_out);
        assert!(inspect_out.contains("com.android.settings"));

        let _ = backend
            .exec_text("rm -rf /data/local/tmp/mh-projects/mh_lsp_smoke", false)
            .await;
    }
}
