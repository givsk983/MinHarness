use super::{ShellDeviceBackend, TransportMode};
use crate::types::GuiAction;
use crate::usb_kvm::{
    build_gadget_profile_script, build_hid_shell_write_cmd, build_iso_control_script,
    build_kvm_probe_script, encode_ascii_char, encode_keyboard_report, encode_mouse_abs_report,
    encode_mouse_rel_report, mouse_button_mask, parse_key_combo, write_hid_report_nonblock,
};
use anyhow::{anyhow, Result};
use std::time::Duration;
use tokio::time::sleep;

impl ShellDeviceBackend {
    pub(super) async fn kvm_status_impl(&self) -> Result<serde_json::Value> {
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

    pub(super) async fn kvm_control_gadget_impl(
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

    pub(super) async fn kvm_control_iso_impl(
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

    pub(super) async fn kvm_send_hid_impl(&self, action: &GuiAction) -> Result<String> {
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

    pub(super) async fn write_hid_packet(&self, dev_path: &str, report: &[u8]) -> Result<()> {
        if self.cfg.transport == TransportMode::Local {
            if let Ok(()) = write_hid_report_nonblock(dev_path, report, 350) {
                return Ok(());
            }
        }
        let cmd = build_hid_shell_write_cmd(dev_path, report);
        self.exec_text_timeout(&cmd, true, 5).await?;
        Ok(())
    }

    pub(super) async fn resolve_hid_mouse_device(&self) -> Result<String> {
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
