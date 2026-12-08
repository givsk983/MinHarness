use crate::types::{Bounds, ScreenSize, UiNode, UiSnapshot};
use serde::{Deserialize, Serialize};
use std::fmt::Write as _;

pub const MAX_SOM_MARKS: usize = 60;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SomMark {
    pub id: u32,
    pub bounds: Bounds,
    pub norm_bounds: [u16; 4],
    /// Visual category: "edit" | "click" | "scroll" | "info"
    pub kind: String,
}

impl SomMark {
    pub fn norm_center(&self) -> (u16, u16) {
        let [x1, y1, x2, y2] = self.norm_bounds;
        (
            ((x1 as u32 + x2 as u32) / 2) as u16,
            ((y1 as u32 + y2 as u32) / 2) as u16,
        )
    }

    /// Minimal coordinate + tag payload passed to Android `DeviceBridge` (never carries node text/passwords).
    pub fn to_bridge_json(&self) -> serde_json::Value {
        serde_json::json!({
            "id": self.id,
            "l": self.bounds.left,
            "t": self.bounds.top,
            "r": self.bounds.right,
            "b": self.bounds.bottom,
            "k": self.kind,
        })
    }
}

/// Select up to `MAX_SOM_MARKS` non-huge visible UI nodes for Set-of-Mark screenshot boxing,
/// preserving exact `UiNode::id` values 1:1 so `tap(element_id=N)` works seamlessly.
pub fn select_som_marks(nodes: &[UiNode], screen: ScreenSize) -> Vec<SomMark> {
    let screen_area = (screen.width as u64).max(1) * (screen.height as u64).max(1);
    let allow_huge = nodes.len() <= 3;

    let mut candidates: Vec<(u8, SomMark)> = Vec::with_capacity(nodes.len());
    for n in nodes {
        if !n.bounds.is_valid() {
            continue;
        }
        let area = (n.bounds.width() as u64) * (n.bounds.height() as u64);
        if !allow_huge && (area * 100 / screen_area) >= 85 {
            continue;
        }
        let (priority, kind) = if n.editable {
            (0u8, "edit")
        } else if n.clickable || n.long_clickable || n.checkable {
            (0u8, "click")
        } else if n.scrollable {
            (1u8, "scroll")
        } else {
            (2u8, "info")
        };
        candidates.push((
            priority,
            SomMark {
                id: n.id,
                bounds: n.bounds,
                norm_bounds: n.norm_bounds,
                kind: kind.to_string(),
            },
        ));
    }

    if candidates.len() > MAX_SOM_MARKS {
        candidates.sort_by_key(|(prio, m)| (*prio, m.bounds.top, m.bounds.left));
        candidates.truncate(MAX_SOM_MARKS);
    }

    let mut out: Vec<SomMark> = candidates.into_iter().map(|(_, m)| m).collect();
    out.sort_by_key(|m| m.id);
    out
}

/// Format a compact legend mapping SoM mark numbers to centers and redacted display labels.
pub fn format_som_legend(snap: &UiSnapshot, marks: &[SomMark]) -> String {
    if snap.is_privacy_blocked() || marks.is_empty() {
        return String::new();
    }
    let mut out = String::from("SoM Element Index (use `tap(element_id=N)` directly):");
    for m in marks.iter().take(40) {
        let (cx, cy) = m.norm_center();
        if let Some(node) = snap.find_node(m.id) {
            let label = node.display_label();
            if label.is_empty() {
                let _ = write!(out, "\n  [{}]@({},{}) {}", m.id, cx, cy, node.class_short);
            } else {
                let clean = label.replace('\n', " ");
                let clipped = clip_chars(&clean, 40);
                let _ = write!(out, "\n  [{}]@({},{}) \"{}\"", m.id, cx, cy, clipped);
            }
        } else {
            let _ = write!(out, "\n  [{}]@({},{}) {}", m.id, cx, cy, m.kind);
        }
    }
    if marks.len() > 40 {
        let _ = write!(out, "\n  ... (+{} more marks)", marks.len() - 40);
    }
    out
}

fn clip_chars(s: &str, max_chars: usize) -> String {
    if s.chars().count() <= max_chars {
        s.to_string()
    } else {
        let mut t: String = s.chars().take(max_chars.saturating_sub(1)).collect();
        t.push('…');
        t
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::backend::DeviceBackend;
    use crate::types::{DeviceInfo, DisplayTarget, GuiAction};
    use async_trait::async_trait;

    fn make_node(
        id: u32,
        bounds: Bounds,
        clickable: bool,
        editable: bool,
        scrollable: bool,
        text: &str,
        password: bool,
    ) -> UiNode {
        let screen = ScreenSize {
            width: 1080,
            height: 2400,
        };
        UiNode {
            id,
            class_short: if editable {
                "EditText".into()
            } else if scrollable {
                "RecyclerView".into()
            } else {
                "Button".into()
            },
            text: text.into(),
            content_desc: String::new(),
            resource_id: format!("res_{}", id),
            bounds,
            norm_bounds: bounds.to_normalized(screen),
            clickable,
            long_clickable: false,
            scrollable,
            checkable: false,
            checked: false,
            editable,
            focused: false,
            password,
            enabled: true,
        }
    }

    #[test]
    fn som_select_marks_preserves_node_ids_filters_huge_containers_and_caps_at_max() {
        let screen = ScreenSize {
            width: 1080,
            height: 2400,
        };
        let mut nodes = Vec::new();
        // Node 1: huge background container (>=85% screen) -> must be skipped when nodes.len() > 3
        nodes.push(make_node(
            1,
            Bounds {
                left: 0,
                top: 0,
                right: 1080,
                bottom: 2350,
            },
            false,
            false,
            true,
            "",
            false,
        ));
        // Nodes 2..=81: mix of clickable (odd) and info-only (even)
        for id in 2..=81u32 {
            let y = ((id - 2) as i32) * 28;
            let clickable = id % 2 == 1;
            let editable = id == 4;
            nodes.push(make_node(
                id,
                Bounds {
                    left: 40,
                    top: y,
                    right: 400,
                    bottom: y + 24,
                },
                clickable,
                editable,
                false,
                &format!("item_{}", id),
                false,
            ));
        }

        let marks = select_som_marks(&nodes, screen);
        assert_eq!(marks.len(), MAX_SOM_MARKS);
        assert!(
            marks.iter().all(|m| m.id != 1),
            "huge container node 1 must be filtered"
        );
        // Priority 0 items (all odd clickable ids + editable id 4) should all survive truncation
        assert!(marks.iter().any(|m| m.id == 4 && m.kind == "edit"));
        assert!(marks.iter().any(|m| m.id == 79 && m.kind == "click"));
        // Output must be sorted by UiNode id ascending
        assert!(marks.windows(2).all(|w| w[0].id < w[1].id));
    }

    #[test]
    fn som_mark_payload_and_legend_redact_passwords() {
        let screen = ScreenSize {
            width: 1080,
            height: 2400,
        };
        let pwd_node = make_node(
            7,
            Bounds {
                left: 100,
                top: 400,
                right: 980,
                bottom: 500,
            },
            true,
            true,
            false,
            "SuperSecretPass999",
            true,
        );
        let snap = UiSnapshot {
            foreground_package: "com.example.login".into(),
            foreground_activity: ".LoginActivity".into(),
            screen,
            display_id: 0,
            rotation: 0,
            screen_on: true,
            screen_locked: false,
            keyboard_visible: false,
            nodes: vec![pwd_node],
            state_hash: "h_login".into(),
            capture_ms: 5,
            screenshot_png: None,
            screenshot_mime: None,
            som_annotated: false,
            som_marks: Vec::new(),
        };

        let marks = select_som_marks(&snap.nodes, screen);
        assert_eq!(marks.len(), 1);
        assert_eq!(marks[0].id, 7);
        assert_eq!(marks[0].kind, "edit");
        let bridge_json = marks[0].to_bridge_json().to_string();
        assert!(!bridge_json.contains("SuperSecretPass999"));
        assert_eq!(marks[0].to_bridge_json()["id"], 7);

        let legend = format_som_legend(&snap, &marks);
        assert!(!legend.contains("SuperSecretPass999"));
        assert!(legend.contains("[7]"));
        assert!(legend.contains("***(password)***"));

        // Privacy-blocked snapshot must yield empty legend
        let blocked = UiSnapshot::privacy_blocked("com.icbc");
        assert!(format_som_legend(&blocked, &marks).is_empty());
    }

    struct FallbackAdbDevice;

    #[async_trait]
    impl DeviceBackend for FallbackAdbDevice {
        async fn device_info(&self) -> anyhow::Result<DeviceInfo> {
            anyhow::bail!("unused")
        }
        async fn list_packages(&self) -> anyhow::Result<Vec<String>> {
            Ok(vec![])
        }
        async fn observe(&self, capture_screenshot: bool) -> anyhow::Result<UiSnapshot> {
            let screen = ScreenSize {
                width: 1080,
                height: 2400,
            };
            let n = make_node(
                3,
                Bounds {
                    left: 200,
                    top: 600,
                    right: 600,
                    bottom: 720,
                },
                true,
                false,
                false,
                "登录",
                false,
            );
            Ok(UiSnapshot {
                foreground_package: "com.example.app".into(),
                foreground_activity: ".Main".into(),
                screen,
                display_id: 0,
                rotation: 0,
                screen_on: true,
                screen_locked: false,
                keyboard_visible: false,
                nodes: vec![n],
                state_hash: "h_adb".into(),
                capture_ms: 12,
                screenshot_png: if capture_screenshot {
                    Some(vec![0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A])
                } else {
                    None
                },
                screenshot_mime: if capture_screenshot {
                    Some("image/png".into())
                } else {
                    None
                },
                som_annotated: false,
                som_marks: Vec::new(),
            })
        }
        async fn execute_action(
            &self,
            _action: &GuiAction,
            _last_snapshot: &UiSnapshot,
        ) -> anyhow::Result<String> {
            Ok("ok".into())
        }
        async fn run_shell(&self, _cmd: &str, _as_root: bool) -> anyhow::Result<String> {
            Ok(String::new())
        }
    }

    #[tokio::test]
    async fn som_adb_fallback_defaults_to_lossless_with_marks() {
        let dev = FallbackAdbDevice;
        let snap = dev.observe_som_on(DisplayTarget::Main).await.unwrap();
        assert!(!snap.som_annotated);
        assert_eq!(snap.som_marks.len(), 1);
        assert_eq!(snap.som_marks[0].id, 3);
        assert_eq!(snap.screenshot_mime_type(), "image/png");
        assert_eq!(
            snap.screenshot_png.as_deref(),
            Some(&[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A][..])
        );
        let legend = format_som_legend(&snap, &snap.som_marks);
        assert!(legend.contains("[3]@(370,275) \"登录\""));
    }
}
