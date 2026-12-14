use super::{CachedPackages, DeviceBackend, ShellDeviceBackend, TransportMode, TextInputMode, PKG_CACHE_TTL};
use crate::apps::AppEntry;
use crate::types::{DisplayTarget, ScreenSize, UiSnapshot};
use anyhow::{anyhow, Context, Result};
use base64::Engine as _;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};
use tokio::process::Command;
use tokio::time::{sleep, timeout};
use tracing::debug;

impl ShellDeviceBackend {
    pub(super) fn input_prefix_for(display_id: u32) -> String {
        if display_id > 0 {
            format!("input -d {}", display_id)
        } else {
            "input".to_string()
        }
    }

    pub(super) async fn has_ksu_no_new_privs(&self) -> bool {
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

    pub(super) async fn exec_raw_timeout(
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
            "exec device cmd"
        );

        let output = timeout(Duration::from_secs(timeout_secs.max(3)), cmd.output())
            .await
            .map_err(|_| {
                anyhow!(
                    "device command timed out after {}s",
                    timeout_secs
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

    pub(super) async fn exec_raw(&self, shell_cmd: &str, as_root: bool) -> Result<Vec<u8>> {
        self.exec_raw_timeout(shell_cmd, as_root, self.cfg.command_timeout_secs)
            .await
    }

    pub(super) async fn exec_text(&self, shell_cmd: &str, as_root: bool) -> Result<String> {
        let bytes = self.exec_raw(shell_cmd, as_root).await?;
        Ok(String::from_utf8_lossy(&bytes).into_owned())
    }

    pub(super) async fn exec_text_timeout(
        &self,
        shell_cmd: &str,
        as_root: bool,
        timeout_secs: u64,
    ) -> Result<String> {
        let bytes = self.exec_raw_timeout(shell_cmd, as_root, timeout_secs).await?;
        Ok(String::from_utf8_lossy(&bytes).into_owned())
    }

    pub(super) async fn get_cached_apps(&self, force_refresh: bool) -> Result<(Vec<String>, Vec<AppEntry>)> {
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

    pub(super) async fn capture_ui_xml_shell(&self) -> Result<String> {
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

    pub(super) async fn capture_screenshot_shell(&self) -> Option<(Vec<u8>, String)> {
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

    pub(super) async fn read_clipboard_impl(&self) -> Result<String> {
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

    pub(super) async fn write_clipboard_impl(&self, text: &str) -> Result<()> {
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

    pub(super) async fn type_text_impl(
        &self,
        display_id: u32,
        text: &str,
        clear_first: bool,
        press_enter: bool,
    ) -> Result<String> {
        let inp = Self::input_prefix_for(display_id);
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
                self.input_ascii(display_id, text).await?;
                "input_text"
            }
            TextInputMode::AdbKeyboard => {
                self.input_via_adb_keyboard(text).await?;
                "adb_keyboard"
            }
            TextInputMode::Clipboard => {
                self.input_via_clipboard(display_id, text).await?;
                "clipboard_paste"
            }
            TextInputMode::Auto => {
                if is_simple_ascii {
                    self.input_ascii(display_id, text).await?;
                    "input_text"
                } else if self.is_adb_keyboard_active().await {
                    self.input_via_adb_keyboard(text).await?;
                    "adb_keyboard"
                } else if self.input_via_clipboard(display_id, text).await.is_ok() {
                    "clipboard_paste"
                } else if text.is_ascii() {
                    self.input_ascii(display_id, text).await?;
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

    pub(super) async fn input_ascii(&self, display_id: u32, text: &str) -> Result<()> {
        // Escape `%` first, then spaces to `%s` for Android `input text`
        let escaped = text.replace('%', "%%").replace(' ', "%s");
        let cmd = format!(
            "{} text {}",
            Self::input_prefix_for(display_id),
            shell_single_quote(&escaped)
        );
        self.exec_text(&cmd, false).await?;
        Ok(())
    }

    pub(super) async fn is_adb_keyboard_active(&self) -> bool {
        if let Ok(out) = self
            .exec_text("settings get secure default_input_method", false)
            .await
        {
            return out.contains("ADBKeyboard") || out.contains("adbkeyboard");
        }
        false
    }

    pub(super) async fn input_via_adb_keyboard(&self, text: &str) -> Result<()> {
        let b64 = base64::engine::general_purpose::STANDARD.encode(text.as_bytes());
        let cmd = format!(
            "am broadcast -a ADB_INPUT_B64 --es msg {}",
            shell_single_quote(&b64)
        );
        self.exec_text(&cmd, false).await?;
        Ok(())
    }

    pub(super) async fn input_via_clipboard(&self, display_id: u32, text: &str) -> Result<()> {
        let _clip_guard = self.clipboard_lock.lock().await;
        // Save previous clipboard content when DeviceBridge is active so we don't clobber user's clipboard
        let saved_clip = self.bridge.clip_get().await.ok();
        self.write_clipboard_impl(text).await?;
        sleep(Duration::from_millis(80)).await;
        self.exec_text(
            &format!("{} keyevent KEYCODE_PASTE", Self::input_prefix_for(display_id)),
            false,
        )
        .await?;
        if let Some(prev) = saved_clip {
            if prev != text {
                sleep(Duration::from_millis(60)).await;
                let _ = self.bridge.clip_set(&prev).await;
            }
        }
        Ok(())
    }

    pub(super) async fn write_device_file(&self, dest_path: &str, bytes: &[u8]) -> Result<String> {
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

    pub(super) async fn read_device_file(&self, src_path: &str) -> Result<Vec<u8>> {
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

    pub(super) async fn foreground_package_on_impl(
        &self,
        target: DisplayTarget,
    ) -> Result<Option<String>> {
        let disp_id = target.display_id();
        let out = self.exec_text(ACTIVITY_FOCUS, false).await?;
        let (pkg, _) = foreground_on(disp_id, &out, "");
        if pkg.is_empty() || pkg == "unknown" {
            Ok(None)
        } else {
            Ok(Some(pkg))
        }
    }

    pub(super) async fn launch_package(
        &self,
        disp_id: u32,
        pkg: &str,
        known_activity: Option<&str>,
    ) -> Result<()> {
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

pub(super) fn resolve_target_point(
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

pub(super) fn parse_wm_size(output: &str) -> Option<ScreenSize> {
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

pub(super) fn parse_wxh(s: &str) -> Option<ScreenSize> {
    let (w, h) = s.split_once('x')?;
    Some(ScreenSize {
        width: w.trim().parse().ok()?,
        height: h.trim().parse().ok()?,
    })
}

// Keep section headers: Android can list a secondary launcher before display 0.
pub(super) const ACTIVITY_FOCUS: &str = "dumpsys activity activities 2>/dev/null | grep -E 'Display #[0-9]+|topResumedActivity|mResumedActivity|ResumedActivity'";

pub(super) fn parse_foreground(activities_out: &str, window_out: &str) -> (String, String) {
    foreground_on(0, activities_out, window_out)
}

pub(super) fn foreground_on(id: u32, activities: &str, windows: &str) -> (String, String) {
    for (source, header) in [(activities, "Display #"), (windows, "Display: mDisplayId=")] {
        let scoped = source
            .lines()
            .any(|line| line.trim_start().starts_with(header));
        // Legacy single-display output is usable only for the main display.
        let mut selected = !scoped && id == 0;
        for line in source.lines().map(str::trim_start) {
            if let Some(rest) = line.strip_prefix(header) {
                selected = rest
                    .split(|c: char| !c.is_ascii_digit())
                    .next()
                    .and_then(|n| n.parse::<u32>().ok())
                    == Some(id);
                continue;
            }
            // The final global summary can refer to a different display.
            if !selected || (scoped && line.starts_with("ResumedActivity:")) {
                continue;
            }
            for token in line.split_whitespace() {
                let cleaned = token.trim_matches(|c: char| matches!(c, '{' | '}' | ',' | ']'));
                if let Some((pkg, act)) = cleaned.split_once('/') {
                    if pkg.contains('.') && !pkg.contains(':') && !act.is_empty() {
                        return (pkg.to_string(), act.to_string());
                    }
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
