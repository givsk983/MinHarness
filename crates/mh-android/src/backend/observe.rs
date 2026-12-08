use super::shell::{parse_foreground, parse_wm_size};
use super::ShellDeviceBackend;
use crate::bridge::BridgeDisplayInfo;
use crate::som::{select_som_marks, SomMark};
use crate::types::{DeviceInfo, DisplayTarget, ScreenSize, UiSnapshot};
use crate::ui_tree::{compute_state_hash, parse_ui_xml_with_meta, UiTreeOptions};
use anyhow::Result;
use std::sync::atomic::Ordering;
use std::time::Instant;

struct MainMetaParsed {
    raw_screen: ScreenSize,
    fg_pkg: String,
    fg_act: String,
    keyboard_visible: bool,
    screen_on: bool,
    screen_locked: bool,
}

fn parse_main_meta_section(meta_text: &str, bridge_disp: Option<&BridgeDisplayInfo>, bridge_pkg: Option<String>) -> MainMetaParsed {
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
    let keyboard_visible =
        ime_sec.contains("mInputShown=true") || ime_sec.contains("mIsInputViewShown=true");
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

    MainMetaParsed {
        raw_screen,
        fg_pkg,
        fg_act,
        keyboard_visible,
        screen_on,
        screen_locked,
    }
}

impl ShellDeviceBackend {
    pub(super) async fn device_info_impl(&self) -> Result<DeviceInfo> {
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

        Ok(crate::types::DeviceInfo {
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

    pub(super) async fn list_packages_impl(&self) -> Result<Vec<String>> {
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

    pub(super) async fn observe_impl(&self, capture_screenshot: bool) -> Result<UiSnapshot> {
        let target = DisplayTarget::from_display_id(self.active_display_id.load(Ordering::Relaxed));
        self.observe_on_impl(target, capture_screenshot).await
    }

    pub(super) async fn observe_on_impl(
        &self,
        target: DisplayTarget,
        capture_screenshot: bool,
    ) -> Result<UiSnapshot> {
        self.observe_on_inner(target, capture_screenshot, false).await
    }

    pub(super) async fn observe_som_on_impl(&self, target: DisplayTarget) -> Result<UiSnapshot> {
        self.observe_on_inner(target, true, true).await
    }

    async fn capture_som_or_plain_screenshot(
        &self,
        disp_id: u32,
        screen: ScreenSize,
        screen_on: bool,
        marks: &[SomMark],
    ) -> (Option<Vec<u8>>, Option<String>, bool) {
        if screen_on && !marks.is_empty() {
            match self
                .bridge
                .screenshot_som_on_display(82, disp_id, screen, marks)
                .await
            {
                Ok((b, m, drawn)) => return (Some(b), Some(m), drawn > 0),
                Err(err) => {
                    tracing::warn!(error = %err, "DeviceBridge screenshot_som failed; falling back to plain screenshot");
                }
            }
        }
        let plain = if disp_id > 0 {
            self.bridge.screenshot_on_display(78, disp_id).await.ok()
        } else {
            match self.bridge.screenshot(78).await {
                Ok(pair) => Some(pair),
                Err(_) => self.capture_screenshot_shell().await,
            }
        };
        match plain {
            Some((b, m)) => (Some(b), Some(m), false),
            None => (None, None, false),
        }
    }

    async fn observe_on_inner(
        &self,
        target: DisplayTarget,
        capture_screenshot: bool,
        som_overlay: bool,
    ) -> Result<UiSnapshot> {
        let t0 = Instant::now();
        let disp_id = target.display_id();

        if disp_id > 0 {
            let act_cmd = format!(
                "dumpsys activity activities 2>/dev/null | grep -A 8 -E 'Display #{}' | grep -m 2 -E 'topResumedActivity|mResumedActivity|ResumedActivity'",
                disp_id
            );
            let (ui_res, ss_res, act_res) = tokio::join!(
                self.bridge.dump_ui_on_display(disp_id),
                async {
                    if capture_screenshot && !som_overlay {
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
            let (som_marks, screenshot_png, screenshot_mime, som_annotated) = if som_overlay {
                let marks = select_som_marks(&parsed.nodes, raw_screen);
                let (b, m, ann) = self
                    .capture_som_or_plain_screenshot(disp_id, raw_screen, true, &marks)
                    .await;
                (marks, b, m, ann)
            } else {
                match ss_res {
                    Some((b, m)) => (Vec::new(), Some(b), Some(m), false),
                    None => (Vec::new(), None, None, false),
                }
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
                som_annotated,
                som_marks,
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
                if capture_screenshot && !som_overlay {
                    match self.bridge.screenshot(78).await {
                        Ok(pair) => Some(pair),
                        Err(_) => self.capture_screenshot_shell().await,
                    }
                } else {
                    None
                }
            });

            let meta_text = meta_res.unwrap_or_default();
            let meta = parse_main_meta_section(&meta_text, bridge_disp.as_ref(), bridge_pkg);

            let parsed = parse_ui_xml_with_meta(
                &xml,
                &UiTreeOptions {
                    max_nodes: 150,
                    screen: meta.raw_screen,
                },
            )?;
            let rotation = bridge_disp
                .as_ref()
                .map(|d| d.rotation)
                .unwrap_or(parsed.rotation);
            let effective_screen = if bridge_disp.is_some() {
                meta.raw_screen
            } else {
                parsed.effective_screen
            };
            let state_hash = compute_state_hash(&meta.fg_pkg, &meta.fg_act, &parsed.nodes);
            let (som_marks, screenshot_png, screenshot_mime, som_annotated) = if som_overlay {
                let marks = select_som_marks(&parsed.nodes, effective_screen);
                let (b, m, ann) = self
                    .capture_som_or_plain_screenshot(0, effective_screen, meta.screen_on, &marks)
                    .await;
                (marks, b, m, ann)
            } else {
                match ss_res {
                    Some((b, m)) => (Vec::new(), Some(b), Some(m), false),
                    None => (Vec::new(), None, None, false),
                }
            };

            return Ok(UiSnapshot {
                foreground_package: meta.fg_pkg,
                foreground_activity: meta.fg_act,
                screen: effective_screen,
                display_id: 0,
                rotation,
                screen_on: meta.screen_on,
                screen_locked: meta.screen_locked,
                keyboard_visible: meta.keyboard_visible,
                nodes: parsed.nodes,
                state_hash,
                capture_ms: t0.elapsed().as_millis() as u64,
                screenshot_png,
                screenshot_mime,
                som_annotated,
                som_marks,
            });
        }

        // Fallback shell path: run meta + XML dump + screenshot CONCURRENTLY (saves ~0.8-1.2s per step!)
        let (meta_res, xml_res, ss_res) = tokio::join!(
            self.exec_text(meta_cmd, false),
            self.capture_ui_xml_shell(),
            async {
                if capture_screenshot || som_overlay {
                    self.capture_screenshot_shell().await
                } else {
                    None
                }
            }
        );

        let meta_text = meta_res.unwrap_or_default();
        let meta = parse_main_meta_section(&meta_text, None, None);

        let xml = xml_res?;
        let parsed = parse_ui_xml_with_meta(
            &xml,
            &UiTreeOptions {
                max_nodes: 150,
                screen: meta.raw_screen,
            },
        )?;
        let state_hash = compute_state_hash(&meta.fg_pkg, &meta.fg_act, &parsed.nodes);
        let som_marks = if som_overlay {
            select_som_marks(&parsed.nodes, parsed.effective_screen)
        } else {
            Vec::new()
        };
        let (screenshot_png, screenshot_mime) = match ss_res {
            Some((b, m)) => (Some(b), Some(m)),
            None => (None, None),
        };

        let capture_ms = t0.elapsed().as_millis() as u64;
        Ok(UiSnapshot {
            foreground_package: meta.fg_pkg,
            foreground_activity: meta.fg_act,
            screen: parsed.effective_screen,
            display_id: 0,
            rotation: parsed.rotation,
            screen_on: meta.screen_on,
            screen_locked: meta.screen_locked,
            keyboard_visible: meta.keyboard_visible,
            nodes: parsed.nodes,
            state_hash,
            capture_ms,
            screenshot_png,
            screenshot_mime,
            som_annotated: false,
            som_marks,
        })
    }
}
