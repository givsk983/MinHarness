use crate::apps::AppEntry;
use crate::backend::{shell_single_quote, DeviceConfig, TransportMode};
use crate::som::SomMark;
use crate::types::{ScreenSize, VDisplayFrameResult};
use anyhow::{anyhow, Context, Result};
use base64::Engine as _;
use serde_json::{json, Value};
use std::process::Stdio;
use std::time::{Duration, Instant};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::{Child, ChildStdin, ChildStdout, Command};
use tokio::sync::Mutex;
use tokio::time::timeout;
use tracing::{debug, info, warn};

const BRIDGE_CLASS: &str = "com.minharness.app.DeviceBridge";

#[derive(Debug, Clone)]
pub struct BridgeDisplayInfo {
    pub screen: ScreenSize,
    pub rotation: u8,
    pub screen_on: bool,
    pub screen_locked: bool,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct VirtualDisplayInfo {
    pub active: bool,
    pub display_id: u32,
    pub width: u32,
    pub height: u32,
    pub dpi: u32,
    pub flags: u32,
    pub tier: u8,
}

struct BridgeProcess {
    child: Child,
    stdin: ChildStdin,
    stdout: BufReader<ChildStdout>,
}

/// Persistent resident `app_process` DEX bridge (`com.minharness.app.DeviceBridge`) over NDJSON stdio.
/// Eliminates ~2s JVM cold-starts on `uiautomator dump`, `screencap`, `RootClipboard`, and app label lookup.
/// Automatically falls back to shell commands when APK is absent or any OEM ROM blocks a reflection API.
pub struct DeviceBridgeClient {
    cfg: DeviceConfig,
    proc: Mutex<Option<BridgeProcess>>,
    disabled_until: Mutex<Option<Instant>>,
}

impl DeviceBridgeClient {
    pub fn new(cfg: DeviceConfig) -> Self {
        Self {
            cfg,
            proc: Mutex::new(None),
            disabled_until: Mutex::new(None),
        }
    }

    pub async fn is_connected(&self) -> bool {
        self.proc.lock().await.is_some()
    }

    async fn is_in_cooldown(&self) -> bool {
        if let Some(until) = *self.disabled_until.lock().await {
            if Instant::now() < until {
                return true;
            }
        }
        false
    }

    async fn set_cooldown(&self, secs: u64) {
        *self.disabled_until.lock().await = Some(Instant::now() + Duration::from_secs(secs));
    }

    async fn spawn_bridge(&self) -> Result<BridgeProcess> {
        let launch_script = format!(
            "APK=$(pm path com.minharness.app 2>/dev/null | head -n 1 | cut -d: -f2); \
             [ -n \"$APK\" ] || exit 42; \
             exec env CLASSPATH=\"$APK\" app_process / {}",
            BRIDGE_CLASS
        );

        let mut cmd = match self.cfg.transport {
            TransportMode::Adb => {
                let mut c = Command::new(&self.cfg.adb_path);
                if let Some(serial) = self.cfg.serial.as_deref().filter(|s| !s.is_empty()) {
                    c.args(["-s", serial]);
                }
                c.arg("shell");
                if self.cfg.use_root {
                    c.arg(format!("su -c {}", shell_single_quote(&launch_script)));
                } else {
                    c.arg(&launch_script);
                }
                c
            }
            TransportMode::Local => {
                let mut c = Command::new("/system/bin/sh");
                c.args(["-c", &launch_script]);
                c
            }
        };

        cmd.stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true);

        let mut child = cmd
            .spawn()
            .context("failed to spawn persistent DeviceBridge process")?;
        let stdin = child
            .stdin
            .take()
            .ok_or_else(|| anyhow!("DeviceBridge missing stdin"))?;
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| anyhow!("DeviceBridge missing stdout"))?;

        let mut proc = BridgeProcess {
            child,
            stdin,
            stdout: BufReader::new(stdout),
        };

        // Wait for initial ready banner (within 4s)
        let mut line = String::new();
        let read_res = timeout(Duration::from_secs(4), proc.stdout.read_line(&mut line)).await;
        match read_res {
            Ok(Ok(n)) if n > 0 => {
                let trimmed = line.trim();
                if let Ok(v) = serde_json::from_str::<Value>(trimmed) {
                    if v.get("ready").and_then(|b| b.as_bool()) == Some(true) {
                        info!(
                            ui_ok = v.get("ui_automation").and_then(|b| b.as_bool()).unwrap_or(false),
                            "persistent DeviceBridge connected"
                        );
                        return Ok(proc);
                    }
                }
                let _ = proc.child.kill().await;
                Err(anyhow!("unexpected DeviceBridge handshake: {}", trimmed))
            }
            _ => {
                let _ = proc.child.kill().await;
                Err(anyhow!("DeviceBridge handshake timed out or exited"))
            }
        }
    }

    pub async fn call(&self, req: Value, timeout_ms: u64) -> Result<Value> {
        if !self.cfg.enable_dex_bridge || self.is_in_cooldown().await {
            return Err(anyhow!("DeviceBridge disabled or in cooldown"));
        }

        let mut guard = self.proc.lock().await;
        if guard.is_none() {
            match self.spawn_bridge().await {
                Ok(p) => *guard = Some(p),
                Err(err) => {
                    debug!(error = %err, "DeviceBridge unavailable; falling back to shell for 60s");
                    self.set_cooldown(60).await;
                    return Err(err);
                }
            }
        }

        let proc = guard.as_mut().unwrap();
        let mut payload = serde_json::to_string(&req)?;
        payload.push('\n');

        let rpc_res = timeout(Duration::from_millis(timeout_ms), async {
            proc.stdin.write_all(payload.as_bytes()).await?;
            proc.stdin.flush().await?;
            let mut line = String::new();
            let n = proc.stdout.read_line(&mut line).await?;
            if n == 0 {
                return Err(anyhow!("DeviceBridge EOF"));
            }
            let val: Value = serde_json::from_str(line.trim())
                .with_context(|| format!("invalid JSON from DeviceBridge: {}", line.trim()))?;
            Ok::<Value, anyhow::Error>(val)
        })
        .await;

        match rpc_res {
            Ok(Ok(val)) => {
                if val.get("ok").and_then(|b| b.as_bool()) == Some(true) {
                    Ok(val)
                } else {
                    let msg = val
                        .get("error")
                        .and_then(|e| e.as_str())
                        .unwrap_or("bridge op failed");
                    Err(anyhow!("DeviceBridge error: {}", msg))
                }
            }
            Ok(Err(err)) => {
                warn!(error = %err, "DeviceBridge transport error; dropping connection");
                if let Some(mut dead) = guard.take() {
                    let _ = dead.child.kill().await;
                }
                self.set_cooldown(15).await;
                Err(err)
            }
            Err(_) => {
                warn!(timeout_ms, "DeviceBridge RPC timed out; resetting process");
                if let Some(mut dead) = guard.take() {
                    let _ = dead.child.kill().await;
                }
                self.set_cooldown(15).await;
                Err(anyhow!("DeviceBridge RPC timed out after {}ms", timeout_ms))
            }
        }
    }

    pub async fn create_virtual_display(
        &self,
        width: Option<u32>,
        height: Option<u32>,
        dpi: Option<u32>,
    ) -> Result<VirtualDisplayInfo> {
        let mut req = json!({ "op": "vdisplay_create" });
        if let Some(w) = width {
            req["width"] = json!(w);
        }
        if let Some(h) = height {
            req["height"] = json!(h);
        }
        if let Some(d) = dpi {
            req["dpi"] = json!(d);
        }
        let v = self.call(req, 6000).await?;
        parse_vdisplay_info(&v)
    }

    pub async fn virtual_display_info(&self) -> Result<VirtualDisplayInfo> {
        let v = self.call(json!({ "op": "vdisplay_info" }), 2500).await?;
        parse_vdisplay_info(&v)
    }

    pub async fn destroy_virtual_display(&self) -> Result<()> {
        let _ = self.call(json!({ "op": "vdisplay_destroy" }), 2500).await?;
        Ok(())
    }

    pub async fn virtual_display_screenshot(
        &self,
        quality: u8,
        max_dim: u32,
        since_seq: Option<u64>,
    ) -> Result<VDisplayFrameResult> {
        let v = self
            .call(
                json!({
                    "op": "vdisplay_screenshot",
                    "quality": quality.clamp(30, 95),
                    "max_dim": max_dim.clamp(240, 2160),
                    "since_seq": since_seq.unwrap_or(0)
                }),
                2500,
            )
            .await?;
        let state = v.get("state").and_then(|s| s.as_str()).unwrap_or("");
        let display_id = v.get("display_id").and_then(|x| x.as_u64()).unwrap_or(0) as u32;
        let width = v.get("width").and_then(|x| x.as_u64()).unwrap_or(0) as u32;
        let height = v.get("height").and_then(|x| x.as_u64()).unwrap_or(0) as u32;
        let frame_seq = v.get("frame_seq").and_then(|x| x.as_u64()).unwrap_or(0);
        match state {
            "inactive" => Ok(VDisplayFrameResult::Inactive),
            "waiting_frame" => Ok(VDisplayFrameResult::WaitingFrame {
                display_id,
                width,
                height,
            }),
            "unchanged" => Ok(VDisplayFrameResult::Unchanged {
                frame_seq,
                display_id,
                width,
                height,
            }),
            "frame" => {
                let b64 = v
                    .get("b64")
                    .and_then(|s| s.as_str())
                    .ok_or_else(|| anyhow!("missing b64 in vdisplay_screenshot"))?;
                let mime = v
                    .get("mime")
                    .and_then(|s| s.as_str())
                    .unwrap_or("image/jpeg")
                    .to_string();
                let bytes = base64::engine::general_purpose::STANDARD
                    .decode(b64)
                    .context("invalid base64 screenshot from bridge")?;
                Ok(VDisplayFrameResult::Frame {
                    bytes,
                    mime,
                    frame_seq,
                    display_id,
                    width,
                    height,
                })
            }
            other => Err(anyhow!("unexpected vdisplay_screenshot state '{}'", other)),
        }
    }

    pub async fn dump_ui(&self) -> Result<(String, Option<String>, Option<BridgeDisplayInfo>)> {
        self.dump_ui_on_display(0).await
    }

    pub async fn dump_ui_on_display(
        &self,
        display_id: u32,
    ) -> Result<(String, Option<String>, Option<BridgeDisplayInfo>)> {
        let v = self
            .call(json!({ "op": "dump_ui", "display_id": display_id }), 4500)
            .await?;
        let xml = v
            .get("xml")
            .and_then(|s| s.as_str())
            .ok_or_else(|| anyhow!("missing xml in dump_ui"))?
            .to_string();
        let fg_pkg = v
            .get("package")
            .and_then(|s| s.as_str())
            .filter(|s| !s.is_empty())
            .map(|s| s.to_string());
        let disp = parse_display_info(&v);
        Ok((xml, fg_pkg, disp))
    }

    pub async fn screenshot(&self, jpeg_quality: u8) -> Result<(Vec<u8>, String)> {
        self.screenshot_on_display(jpeg_quality, 0).await
    }

    pub async fn screenshot_on_display(
        &self,
        jpeg_quality: u8,
        display_id: u32,
    ) -> Result<(Vec<u8>, String)> {
        let v = self
            .call(
                json!({
                    "op": "screenshot",
                    "quality": jpeg_quality,
                    "display_id": display_id
                }),
                4500,
            )
            .await?;
        let b64 = v
            .get("b64")
            .and_then(|s| s.as_str())
            .ok_or_else(|| anyhow!("missing b64 in screenshot"))?;
        let mime = v
            .get("mime")
            .and_then(|s| s.as_str())
            .unwrap_or("image/jpeg")
            .to_string();
        let bytes = base64::engine::general_purpose::STANDARD
            .decode(b64)
            .context("invalid base64 screenshot from bridge")?;
        Ok((bytes, mime))
    }

    pub async fn screenshot_som_on_display(
        &self,
        jpeg_quality: u8,
        display_id: u32,
        src_screen: ScreenSize,
        marks: &[SomMark],
    ) -> Result<(Vec<u8>, String, usize)> {
        let marks_json: Vec<Value> = marks.iter().map(SomMark::to_bridge_json).collect();
        let v = self
            .call(
                json!({
                    "op": "screenshot_som",
                    "quality": jpeg_quality,
                    "display_id": display_id,
                    "src_width": src_screen.width,
                    "src_height": src_screen.height,
                    "marks": marks_json
                }),
                5500,
            )
            .await?;
        let b64 = v
            .get("b64")
            .and_then(|s| s.as_str())
            .ok_or_else(|| anyhow!("missing b64 in screenshot_som"))?;
        let mime = v
            .get("mime")
            .and_then(|s| s.as_str())
            .unwrap_or("image/jpeg")
            .to_string();
        let som_count = v
            .get("som_count")
            .and_then(|n| n.as_u64())
            .map(|n| n as usize)
            .unwrap_or(marks.len());
        let bytes = base64::engine::general_purpose::STANDARD
            .decode(b64)
            .context("invalid base64 SoM screenshot from bridge")?;
        Ok((bytes, mime, som_count))
    }

    pub async fn clip_get(&self) -> Result<String> {
        let v = self.call(json!({ "op": "clip_get" }), 2000).await?;
        Ok(v.get("text")
            .and_then(|s| s.as_str())
            .unwrap_or("")
            .to_string())
    }

    pub async fn clip_set(&self, text: &str) -> Result<()> {
        let _ = self
            .call(json!({ "op": "clip_set", "text": text }), 2000)
            .await?;
        Ok(())
    }

    pub async fn list_apps(&self) -> Result<Vec<AppEntry>> {
        let v = self.call(json!({ "op": "list_apps" }), 6000).await?;
        let arr = v
            .get("apps")
            .and_then(|a| a.as_array())
            .ok_or_else(|| anyhow!("missing apps array from bridge"))?;
        let mut out = Vec::with_capacity(arr.len());
        for item in arr {
            let pkg = item.get("package").and_then(|s| s.as_str()).unwrap_or("");
            let label = item.get("label").and_then(|s| s.as_str()).unwrap_or("");
            let act = item
                .get("activity")
                .and_then(|s| s.as_str())
                .filter(|s| !s.is_empty())
                .map(|s| s.to_string());
            if !pkg.is_empty() {
                out.push(AppEntry {
                    package: pkg.to_string(),
                    label: label.to_string(),
                    launcher_activity: act,
                });
            }
        }
        Ok(out)
    }

    pub async fn display_info(&self) -> Result<BridgeDisplayInfo> {
        let v = self.call(json!({ "op": "display_info" }), 2000).await?;
        parse_display_info(&v).ok_or_else(|| anyhow!("incomplete display_info"))
    }

    pub async fn camera_info(&self) -> Result<Value> {
        self.call(json!({ "op": "camera_info" }), 3500).await
    }

    pub async fn camera_capture(
        &self,
        lens: &str,
        quality: u8,
    ) -> Result<(Vec<u8>, String, u32, u32)> {
        let v = self
            .call(
                json!({
                    "op": "camera_capture",
                    "lens": lens,
                    "quality": quality
                }),
                10000,
            )
            .await?;
        let b64 = v
            .get("b64")
            .and_then(|s| s.as_str())
            .ok_or_else(|| anyhow!("missing b64 in camera_capture"))?;
        let mime = v
            .get("mime")
            .and_then(|s| s.as_str())
            .unwrap_or("image/jpeg")
            .to_string();
        let width = v.get("width").and_then(|x| x.as_u64()).unwrap_or(0) as u32;
        let height = v.get("height").and_then(|x| x.as_u64()).unwrap_or(0) as u32;
        let bytes = base64::engine::general_purpose::STANDARD
            .decode(b64)
            .context("invalid base64 image from camera_capture")?;
        Ok((bytes, mime, width, height))
    }

    pub async fn calendar_list_events(
        &self,
        start_ms: i64,
        end_ms: i64,
        query: Option<&str>,
        limit: usize,
    ) -> Result<Value> {
        let mut req = json!({
            "op": "calendar_list_events",
            "start_ms": start_ms,
            "end_ms": end_ms,
            "limit": limit.clamp(1, 30)
        });
        if let Some(q) = query.map(str::trim).filter(|s| !s.is_empty()) {
            req["query"] = json!(q);
        }
        self.call(req, 6000).await
    }

    pub async fn contacts_search(&self, query: &str, limit: usize) -> Result<Value> {
        let q = query.trim();
        if q.is_empty() {
            return Err(anyhow!(
                "contacts_search requires a non-empty query; full contacts export is forbidden"
            ));
        }
        self.call(
            json!({
                "op": "contacts_search",
                "query": q,
                "limit": limit.clamp(1, 10)
            }),
            6000,
        )
        .await
    }

    pub async fn pdf_render_page(
        &self,
        file_path: &str,
        page_index: u32,
        max_width: u32,
        quality: u8,
    ) -> Result<(Vec<u8>, String, u32, u32)> {
        let v = self
            .call(
                json!({
                    "op": "pdf_render_page",
                    "file_path": file_path,
                    "page_index": page_index,
                    "max_width": max_width,
                    "quality": quality
                }),
                10000,
            )
            .await?;
        let b64 = v
            .get("b64")
            .and_then(|s| s.as_str())
            .ok_or_else(|| anyhow!("missing b64 in pdf_render_page"))?;
        let mime = v
            .get("mime")
            .and_then(|s| s.as_str())
            .unwrap_or("image/jpeg")
            .to_string();
        let width = v.get("width").and_then(|x| x.as_u64()).unwrap_or(0) as u32;
        let height = v.get("height").and_then(|x| x.as_u64()).unwrap_or(0) as u32;
        let bytes = base64::engine::general_purpose::STANDARD
            .decode(b64)
            .context("invalid base64 image from pdf_render_page")?;
        Ok((bytes, mime, width, height))
    }
}

fn parse_vdisplay_info(v: &Value) -> Result<VirtualDisplayInfo> {
    Ok(VirtualDisplayInfo {
        active: v.get("active").and_then(|x| x.as_bool()).unwrap_or(false),
        display_id: v.get("display_id").and_then(|x| x.as_u64()).unwrap_or(0) as u32,
        width: v.get("width").and_then(|x| x.as_u64()).unwrap_or(0) as u32,
        height: v.get("height").and_then(|x| x.as_u64()).unwrap_or(0) as u32,
        dpi: v.get("dpi").and_then(|x| x.as_u64()).unwrap_or(0) as u32,
        flags: v.get("flags").and_then(|x| x.as_u64()).unwrap_or(0) as u32,
        tier: v.get("tier").and_then(|x| x.as_u64()).unwrap_or(0) as u8,
    })
}

fn parse_display_info(v: &Value) -> Option<BridgeDisplayInfo> {
    let width = v.get("width").and_then(|x| x.as_u64())? as u32;
    let height = v.get("height").and_then(|x| x.as_u64())? as u32;
    if width == 0 || height == 0 {
        return None;
    }
    Some(BridgeDisplayInfo {
        screen: ScreenSize { width, height },
        rotation: v.get("rotation").and_then(|x| x.as_u64()).unwrap_or(0) as u8,
        screen_on: v.get("screen_on").and_then(|x| x.as_bool()).unwrap_or(true),
        screen_locked: v
            .get("screen_locked")
            .and_then(|x| x.as_bool())
            .unwrap_or(false),
    })
}
