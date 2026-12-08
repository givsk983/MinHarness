use super::ShellDeviceBackend;
use crate::bridge::VirtualDisplayInfo;
use crate::types::VDisplayFrameResult;
use anyhow::{anyhow, Result};
use std::sync::atomic::Ordering;

impl ShellDeviceBackend {
    pub(super) async fn virtual_display_status_impl(&self) -> Result<serde_json::Value> {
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

    pub(super) async fn ensure_virtual_display_impl(
        &self,
        width: Option<u32>,
        height: Option<u32>,
        dpi: Option<u32>,
    ) -> Result<VirtualDisplayInfo> {
        let cur = self
            .bridge
            .virtual_display_info()
            .await
            .ok()
            .filter(|i| i.active && i.display_id > 0);
        if let Some(info) = cur {
            *self.vdisplay_meta.write().await = Some(info.clone());
            return Ok(info);
        }
        let created = self.bridge.create_virtual_display(width, height, dpi).await?;
        *self.vdisplay_meta.write().await = Some(created.clone());
        Ok(created)
    }

    pub(super) async fn virtual_display_control_impl(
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

    pub(super) async fn virtual_display_screenshot_with_options_impl(
        &self,
        quality: u8,
        max_dim: u32,
        since_seq: Option<u64>,
    ) -> Result<VDisplayFrameResult> {
        if !self.bridge.is_connected().await {
            return Ok(VDisplayFrameResult::Inactive);
        }
        self.bridge
            .virtual_display_screenshot(quality.clamp(30, 95), max_dim.clamp(240, 2160), since_seq)
            .await
    }

    pub(super) async fn virtual_display_screenshot_impl(&self) -> Result<(Vec<u8>, String)> {
        match self
            .virtual_display_screenshot_with_options_impl(80, 1080, None)
            .await?
        {
            VDisplayFrameResult::Frame { bytes, mime, .. } => Ok((bytes, mime)),
            VDisplayFrameResult::Unchanged { .. } => {
                Err(anyhow!("unexpected unchanged state without since_seq"))
            }
            VDisplayFrameResult::WaitingFrame { .. } => {
                Err(anyhow!("virtual display has no rendered frame yet; launch an app first"))
            }
            VDisplayFrameResult::Inactive => Err(anyhow!("virtual display is not active")),
        }
    }

    pub(super) async fn capture_camera_frame_impl(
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
}
