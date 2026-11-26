use crate::apps::{resolve_package_with_labels, AppEntry};
use crate::bridge::DeviceBridgeClient;
use crate::geek::{
    build_ksu_module_command, build_ksu_module_zip_from_spec, build_probe_script,
    fetch_github_release_asset, sanitize_dest_dir, sanitize_output_zip_path, validate_module_id,
    KsuModuleSpec,
};
use crate::types::{DeviceInfo, GuiAction, ScreenSize, UiSnapshot};
use crate::ui_tree::{compute_state_hash, parse_ui_xml_with_meta, UiTreeOptions};
use anyhow::{anyhow, Context, Result};
use async_trait::async_trait;
use base64::Engine as _;
use serde::{Deserialize, Serialize};
use std::sync::atomic::{AtomicU64, Ordering};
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
        if clear_first {
            let _ = self
                .exec_text(
                    "input keyevent KEYCODE_MOVE_END; input keycombination 113 29; input keyevent KEYCODE_DEL",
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
            let _ = self.exec_text("input keyevent KEYCODE_ENTER", false).await;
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
        let cmd = format!("input text {}", shell_single_quote(&escaped));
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
        self.exec_text("input keyevent KEYCODE_PASTE", false).await?;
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

    async fn launch_package(&self, pkg: &str, known_activity: Option<&str>) -> Result<()> {
        if let Some(comp) = known_activity.filter(|s| s.contains('/')) {
            let cmd = format!(
                "am start -W -n {} >/dev/null 2>&1",
                shell_single_quote(comp)
            );
            if self.exec_text(&cmd, false).await.is_ok() {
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
                    "am start -W -a android.intent.action.MAIN -c android.intent.category.LAUNCHER -n {} >/dev/null 2>&1",
                    shell_single_quote(comp)
                );
                if self.exec_text(&start_cmd, false).await.is_ok() {
                    return Ok(());
                }
            }
        }

        // Fallback to monkey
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

        Ok(DeviceInfo {
            model,
            android_version,
            sdk_int,
            abi,
            screen,
            is_root_available,
            transport: format!("{:?}", self.cfg.transport).to_lowercase(),
            dex_bridge_active,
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
                Ok(format!("launched app {} (query: '{}')", pkg, query))
            }
            GuiAction::OpenUri { uri } => {
                let cmd = format!(
                    "am start -a android.intent.action.VIEW -d {}",
                    shell_single_quote(uri)
                );
                self.exec_text(&cmd, false).await?;
                Ok(format!("opened URI {}", uri))
            }
            GuiAction::Tap { element_id, x, y } => {
                let (px, py, desc) = resolve_target_point(snap, *element_id, *x, *y)?;
                let cmd = format!("input tap {} {}", px, py);
                self.exec_text(&cmd, false).await?;
                Ok(format!("tapped ({}, {}) {}", px, py, desc))
            }
            GuiAction::DoubleTap { element_id, x, y } => {
                let (px, py, desc) = resolve_target_point(snap, *element_id, *x, *y)?;
                let cmd = format!("input tap {x} {y} && sleep 0.08 && input tap {x} {y}", x = px, y = py);
                self.exec_text(&cmd, false).await?;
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
                let cmd = format!("input swipe {} {} {} {} {}", px, py, px, py, dur);
                self.exec_text(&cmd, false).await?;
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
                let cmd = format!("input swipe {} {} {} {} {}", px1, py1, px2, py2, dur);
                self.exec_text(&cmd, false).await?;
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
                let cmd = format!("input swipe {} {} {} {} 320", x1, y1, x2, y2);
                self.exec_text(&cmd, false).await?;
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
                let cmd = format!("input keyevent {}", key.keycode());
                self.exec_text(&cmd, false).await?;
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
            | GuiAction::RecordSkillLesson { .. } => {
                Ok("skill actions are handled by mh-core AgentRunner".to_string())
            }
            GuiAction::AskUser { reason } => Ok(format!("asked user: {}", reason)),
            GuiAction::Done { summary } => Ok(format!("done: {}", summary)),
            GuiAction::Fail { reason } => Ok(format!("failed: {}", reason)),
        }
    }

    async fn run_shell(&self, cmd: &str, as_root: bool) -> Result<String> {
        if as_root && !self.cfg.use_root {
            warn!("root shell requested but use_root=false; running unprivileged");
        }
        self.exec_text(cmd, as_root).await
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
}
