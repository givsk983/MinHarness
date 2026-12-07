use super::shell::{parse_foreground, parse_wm_size};
use super::ShellDeviceBackend;
use crate::types::{DeviceInfo, DisplayTarget, UiSnapshot};
use crate::ui_tree::{compute_state_hash, parse_ui_xml_with_meta, UiTreeOptions};
use anyhow::Result;
use std::sync::atomic::Ordering;
use std::time::Instant;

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
}
