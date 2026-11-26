use crate::types::{Bounds, ScreenSize, UiNode};
use anyhow::{Context, Result};
use quick_xml::events::{BytesStart, Event};
use quick_xml::Reader;
use std::collections::HashSet;

#[derive(Debug, Clone)]
pub struct UiTreeOptions {
    pub max_nodes: usize,
    pub screen: ScreenSize,
}

impl Default for UiTreeOptions {
    fn default() -> Self {
        Self {
            max_nodes: 150,
            screen: ScreenSize::default(),
        }
    }
}

#[derive(Debug, Clone)]
pub struct ParsedUiTree {
    pub nodes: Vec<UiNode>,
    pub rotation: u8,
    pub effective_screen: ScreenSize,
}

#[derive(Debug, Clone)]
struct AncestorFlags {
    clickable: bool,
    long_clickable: bool,
    scrollable: bool,
    ignore_subtree: bool,
}

/// Strip raw XML 1.0 illegal ASCII control chars emitted by some OEM/third-party apps
/// so `quick-xml` never fails on malformed UI text.
fn sanitize_xml_control_chars(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for ch in raw.chars() {
        let code = ch as u32;
        if code == 0x09 || code == 0x0A || code == 0x0D || code >= 0x20 {
            out.push(ch);
        }
    }
    out
}

/// Parse Android `uiautomator dump` XML into a pruned, numbered list of interactive/meaningful nodes
/// plus rotation & effective oriented screen dimensions.
pub fn parse_ui_xml_with_meta(xml: &str, opts: &UiTreeOptions) -> Result<ParsedUiTree> {
    let cleaned = sanitize_xml_control_chars(xml);
    let trimmed = extract_xml_slice(&cleaned);
    let mut reader = Reader::from_str(trimmed);
    reader.config_mut().trim_text(true);

    let mut rotation: u8 = 0;
    let mut effective_screen = opts.screen;
    let mut raw_nodes: Vec<UiNode> = Vec::with_capacity(128);
    let mut seen: HashSet<(String, String, [i32; 4])> = HashSet::with_capacity(128);
    let mut stack: Vec<AncestorFlags> = Vec::with_capacity(24);
    let mut buf = Vec::with_capacity(4096);

    loop {
        match reader.read_event_into(&mut buf) {
            Ok(Event::Start(ref e)) => {
                if e.name().as_ref() == b"hierarchy" {
                    for attr in e.attributes().flatten() {
                        if attr.key.as_ref() == b"rotation" {
                            if let Ok(v) = attr.unescape_value() {
                                if let Ok(r) = v.trim().parse::<u8>() {
                                    rotation = r % 4;
                                    effective_screen = opts.screen.oriented(rotation);
                                }
                            }
                        }
                    }
                } else if e.name().as_ref() == b"node" {
                    let anc = stack.last().cloned().unwrap_or(AncestorFlags {
                        clickable: false,
                        long_clickable: false,
                        scrollable: false,
                        ignore_subtree: false,
                    });
                    let flags = parse_node_element(
                        e,
                        &anc,
                        effective_screen,
                        &mut raw_nodes,
                        &mut seen,
                    )?;
                    stack.push(flags);
                }
            }
            Ok(Event::Empty(ref e)) => {
                if e.name().as_ref() == b"node" {
                    let anc = stack.last().cloned().unwrap_or(AncestorFlags {
                        clickable: false,
                        long_clickable: false,
                        scrollable: false,
                        ignore_subtree: false,
                    });
                    let _ = parse_node_element(
                        e,
                        &anc,
                        effective_screen,
                        &mut raw_nodes,
                        &mut seen,
                    )?;
                }
            }
            Ok(Event::End(ref e)) => {
                if e.name().as_ref() == b"node" {
                    stack.pop();
                }
            }
            Ok(Event::Eof) => break,
            Err(err) => {
                return Err(err).context("failed to parse Android uiautomator XML");
            }
            _ => {}
        }
        buf.clear();
    }

    // Drop empty generic layout wrappers when they already wrap at least one labeled/interactive child.
    let kept_snapshot = raw_nodes.clone();
    raw_nodes.retain(|cand| {
        let is_empty_container = is_generic_container(&cand.class_short)
            && cand.text.is_empty()
            && cand.content_desc.is_empty()
            && !cand.scrollable
            && !cand.editable
            && !cand.checkable;
        if !is_empty_container {
            return true;
        }
        let has_covered_child = kept_snapshot.iter().any(|other| {
            let other_meaningful = !other.text.is_empty()
                || !other.content_desc.is_empty()
                || other.checkable
                || other.editable;
            other_meaningful
                && other.bounds != cand.bounds
                && other.bounds.left >= cand.bounds.left
                && other.bounds.top >= cand.bounds.top
                && other.bounds.right <= cand.bounds.right
                && other.bounds.bottom <= cand.bounds.bottom
        });
        !has_covered_child
    });

    // Attach adjacent unlabeled Switch/CheckBox toggle labels from same horizontal row so LLMs don't
    // have to match Y-coordinates manually (e.g., `[11] Switch "锁定刷新率" [unchecked]`).
    annotate_row_switches(&mut raw_nodes);

    // Prioritize nodes with text/desc or interactive flags if exceeding max_nodes
    if raw_nodes.len() > opts.max_nodes {
        raw_nodes.sort_by_key(|n| {
            let has_label = !n.text.is_empty() || !n.content_desc.is_empty();
            let priority = match (has_label, n.clickable || n.editable || n.checkable) {
                (true, true) => 0,
                (true, false) => 1,
                (false, true) => 2,
                (false, false) => 3,
            };
            (priority, n.bounds.top, n.bounds.left)
        });
        raw_nodes.truncate(opts.max_nodes);
        raw_nodes.sort_by_key(|n| (n.bounds.top, n.bounds.left));
    }

    for (idx, node) in raw_nodes.iter_mut().enumerate() {
        node.id = (idx + 1) as u32;
    }

    Ok(ParsedUiTree {
        nodes: raw_nodes,
        rotation,
        effective_screen,
    })
}

/// Convenience wrapper preserving original signature.
pub fn parse_ui_xml(xml: &str, opts: &UiTreeOptions) -> Result<Vec<UiNode>> {
    Ok(parse_ui_xml_with_meta(xml, opts)?.nodes)
}

fn annotate_row_switches(nodes: &mut [UiNode]) {
    let snapshot: Vec<(Bounds, String)> = nodes
        .iter()
        .filter(|n| !n.checkable && (!n.text.is_empty() || !n.content_desc.is_empty()))
        .map(|n| (n.bounds, n.display_label()))
        .collect();

    for node in nodes.iter_mut() {
        if !node.checkable || !node.text.is_empty() || !node.content_desc.is_empty() {
            continue;
        }
        let (_, cy) = node.bounds.center();
        let row_tol = (node.bounds.height().max(48) as i32) * 3 / 4;
        // Pick the closest non-overlapping label to the left on the same horizontal band
        let mut best: Option<(i32, &str)> = None;
        for (b, label) in &snapshot {
            let (_, lcy) = b.center();
            let dy = (lcy - cy).abs();
            if dy <= row_tol && b.right <= node.bounds.right && b.left < node.bounds.left {
                let score = dy * 2 + (node.bounds.left - b.right).max(0) / 8;
                if best.map(|(bs, _)| score < bs).unwrap_or(true) {
                    best = Some((score, label.as_str()));
                }
            }
        }
        if let Some((_, lbl)) = best {
            node.content_desc = lbl.to_string();
        }
    }
}

fn extract_xml_slice(raw: &str) -> &str {
    let start = raw
        .find("<?xml")
        .or_else(|| raw.find("<hierarchy"))
        .unwrap_or(0);
    let end = raw
        .rfind("</hierarchy>")
        .map(|i| i + "</hierarchy>".len())
        .unwrap_or(raw.len());
    if start < end {
        &raw[start..end]
    } else {
        raw
    }
}

fn parse_node_element(
    e: &BytesStart<'_>,
    anc: &AncestorFlags,
    screen: ScreenSize,
    out: &mut Vec<UiNode>,
    seen: &mut HashSet<(String, String, [i32; 4])>,
) -> Result<AncestorFlags> {
    let mut text = String::new();
    let mut content_desc = String::new();
    let mut resource_id = String::new();
    let mut class_name = String::new();
    let mut package_name = String::new();
    let mut bounds_str = String::new();
    let mut clickable = false;
    let mut long_clickable = false;
    let mut scrollable = false;
    let mut checkable = false;
    let mut checked = false;
    let mut focused = false;
    let mut password = false;
    let mut enabled = true;
    let mut editable_attr = false;

    for attr in e.attributes().flatten() {
        let key = attr.key.as_ref();
        let val = attr.unescape_value().unwrap_or_default();
        match key {
            b"text" => text = val.trim().to_string(),
            b"content-desc" => content_desc = val.trim().to_string(),
            b"resource-id" => resource_id = shorten_resource_id(&val),
            b"class" => class_name = val.to_string(),
            b"package" => package_name = val.to_string(),
            b"bounds" => bounds_str = val.to_string(),
            b"clickable" => clickable = val == "true",
            b"long-clickable" => long_clickable = val == "true",
            b"scrollable" => scrollable = val == "true",
            b"checkable" => checkable = val == "true",
            b"checked" => checked = val == "true",
            b"focused" => focused = val == "true",
            b"password" => password = val == "true",
            b"enabled" => enabled = val == "true",
            b"editable" => editable_attr = val == "true",
            _ => {}
        }
    }

    // Never expose MinHarness's own floating control overlay to the LLM so it won't tap itself!
    let ignore_subtree = anc.ignore_subtree
        || content_desc.starts_with("minharness_overlay")
        || (package_name == "com.minharness.app" && resource_id.starts_with("mh_overlay"));

    let class_short = shorten_class(&class_name);
    let editable = editable_attr
        || class_short.contains("EditText")
        || class_name.contains("AutoCompleteTextView")
        || class_name.contains("SearchAutoComplete");

    let own_flags = AncestorFlags {
        clickable: clickable || anc.clickable,
        long_clickable: long_clickable || anc.long_clickable,
        scrollable: scrollable || anc.scrollable,
        ignore_subtree,
    };

    if ignore_subtree {
        return Ok(own_flags);
    }

    let Some(bounds) = parse_bounds(&bounds_str) else {
        return Ok(own_flags);
    };

    if !bounds.is_valid() || is_offscreen(&bounds, screen) {
        return Ok(own_flags);
    }

    let has_label = !text.is_empty() || !content_desc.is_empty();
    let is_container = is_generic_container(&class_short);
    let is_compose_icon = clickable
        && !has_label
        && is_icon_sized(&bounds, screen);

    // Effective clickability: inherit from clickable parent container for labeled leaf elements
    let eff_clickable = clickable || (has_label && anc.clickable);
    let eff_long_clickable = long_clickable || (has_label && anc.long_clickable);

    // Keep node if:
    // 1. It has human-readable text or content-desc
    // 2. It is editable, checkable, or a non-container directly clickable widget (e.g. icon button)
    // 3. It is a directly clickable container with a resource_id (not huge background)
    // 4. It is a Compose/icon-sized clickable View even without resource_id (prevents dropping icon-only Compose buttons)
    // 5. It is scrollable
    let keep = has_label
        || editable
        || checkable
        || (clickable && !is_container)
        || (clickable && is_container && !resource_id.is_empty() && !is_huge_background(&bounds, screen))
        || is_compose_icon
        || (scrollable && (!resource_id.is_empty() || !is_huge_background(&bounds, screen)));

    if !keep {
        return Ok(own_flags);
    }

    // Redact sensitive password field contents immediately at parse time
    let safe_text = if password && !text.is_empty() {
        "***".to_string()
    } else {
        text
    };

    let dedup_key = (
        safe_text.clone(),
        content_desc.clone(),
        [bounds.left, bounds.top, bounds.right, bounds.bottom],
    );
    if !seen.insert(dedup_key) {
        return Ok(own_flags);
    }

    let norm_bounds = bounds.to_normalized(screen);
    out.push(UiNode {
        id: 0,
        class_short,
        text: safe_text,
        content_desc,
        resource_id,
        bounds,
        norm_bounds,
        clickable: eff_clickable,
        long_clickable: eff_long_clickable,
        scrollable,
        checkable,
        checked,
        editable,
        focused,
        password,
        enabled,
    });

    Ok(own_flags)
}

pub fn parse_bounds(s: &str) -> Option<Bounds> {
    let inner = s.strip_prefix('[')?.strip_suffix(']')?;
    let (p1, p2) = inner.split_once("][")?;
    let (l, t) = p1.split_once(',')?;
    let (r, b) = p2.split_once(',')?;
    Some(Bounds {
        left: l.parse().ok()?,
        top: t.parse().ok()?,
        right: r.parse().ok()?,
        bottom: b.parse().ok()?,
    })
}

fn shorten_class(class_name: &str) -> String {
    class_name
        .rsplit('.')
        .next()
        .unwrap_or(class_name)
        .to_string()
}

fn shorten_resource_id(res_id: &str) -> String {
    if res_id.is_empty() {
        return String::new();
    }
    res_id
        .split_once(":id/")
        .map(|(_, id)| id.to_string())
        .unwrap_or_else(|| res_id.to_string())
}

fn is_generic_container(class_short: &str) -> bool {
    matches!(
        class_short,
        "View"
            | "ViewGroup"
            | "FrameLayout"
            | "LinearLayout"
            | "RelativeLayout"
            | "ConstraintLayout"
            | "CoordinatorLayout"
            | "RecyclerView"
            | "ListView"
            | "ScrollView"
            | "HorizontalScrollView"
    )
}

fn is_icon_sized(b: &Bounds, s: ScreenSize) -> bool {
    let w = b.width();
    let h = b.height();
    let max_dim = (s.width.min(s.height) as i32 / 4).max(200);
    w >= 24 && h >= 24 && w <= max_dim && h <= max_dim
}

fn is_offscreen(b: &Bounds, s: ScreenSize) -> bool {
    let w = s.width as i32;
    let h = s.height as i32;
    b.right <= 0 || b.bottom <= 0 || b.left >= w || b.top >= h
}

fn is_huge_background(b: &Bounds, s: ScreenSize) -> bool {
    let area = (b.width() as u64) * (b.height() as u64);
    let screen_area = (s.width as u64).max(1) * (s.height as u64).max(1);
    area * 100 / screen_area >= 75
}

fn is_volatile_status_bar_node(n: &UiNode) -> bool {
    // Top 4.2% of screen typically holds ticking clock / battery % / network speed
    if n.norm_bounds[3] > 45 {
        return false;
    }
    let t = n.text.trim();
    if t.is_empty() {
        return false;
    }
    // Clock "15:12", percentage "98%", network "5G", speed "12.4K/s"
    let looks_clock = t.len() <= 8 && t.contains(':') && t.chars().all(|c| c.is_ascii_digit() || c == ':');
    let looks_pct = t.ends_with('%') && t.len() <= 5;
    let looks_speed = t.ends_with("/s") || t.ends_with("B/s");
    looks_clock || looks_pct || looks_speed
}

/// Fast deterministic 64-bit FNV-1a hash for UI state stuck-detection.
/// Excludes volatile status-bar clocks/percentages and includes toggle/focus states.
pub fn compute_state_hash(pkg: &str, act: &str, nodes: &[UiNode]) -> String {
    let mut hash: u64 = 0xcbf29ce484222325;
    let feed = |h: &mut u64, bytes: &[u8]| {
        for &b in bytes {
            *h ^= b as u64;
            *h = h.wrapping_mul(0x100000001b3);
        }
        *h ^= 0xff;
        *h = h.wrapping_mul(0x100000001b3);
    };

    feed(&mut hash, pkg.as_bytes());
    feed(&mut hash, act.as_bytes());
    for n in nodes {
        if is_volatile_status_bar_node(n) {
            continue;
        }
        feed(&mut hash, n.text.as_bytes());
        feed(&mut hash, n.content_desc.as_bytes());
        feed(&mut hash, n.resource_id.as_bytes());
        let state_bits: u8 = ((n.checked as u8) << 0)
            | ((n.focused as u8) << 1)
            | ((n.enabled as u8) << 2);
        feed(&mut hash, &[state_bits]);
        for coord in n.norm_bounds {
            feed(&mut hash, &coord.to_le_bytes());
        }
    }
    format!("{:016x}", hash)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_prunes_and_inherits_clickability() {
        let xml = r#"UI hierchary dumped to: /dev/stdout
<?xml version='1.0' encoding='UTF-8' standalone='yes' ?>
<hierarchy rotation="0">
  <node index="0" text="" resource-id="" class="android.widget.FrameLayout" clickable="false" enabled="true" bounds="[0,0][1080,2400]">
    <node index="0" text="" resource-id="" class="android.widget.LinearLayout" clickable="true" enabled="true" bounds="[0,200][1080,350]">
      <node index="0" text="网络和互联网" resource-id="android:id/title" class="android.widget.TextView" clickable="false" enabled="true" bounds="[180,220][760,290]" />
    </node>
    <node index="1" text="secret123" resource-id="com.app:id/pwd" class="android.widget.EditText" clickable="true" password="true" enabled="true" bounds="[100,400][980,500]" />
    <node index="2" text="" resource-id="" class="android.view.View" clickable="false" enabled="true" bounds="[0,0][0,0]" />
  </node>
</hierarchy>"#;

        let opts = UiTreeOptions {
            max_nodes: 100,
            screen: ScreenSize {
                width: 1080,
                height: 2400,
            },
        };
        let nodes = parse_ui_xml(xml, &opts).unwrap();
        assert_eq!(nodes.len(), 2);

        assert_eq!(nodes[0].id, 1);
        assert_eq!(nodes[0].text, "网络和互联网");
        assert!(nodes[0].clickable, "should inherit clickability from parent LinearLayout");
        assert_eq!(nodes[0].resource_id, "title");

        assert_eq!(nodes[1].id, 2);
        assert_eq!(nodes[1].text, "***", "password text must be redacted");
        assert!(nodes[1].editable);
        assert!(nodes[1].password);
    }

    #[test]
    fn handles_landscape_rotation_and_swaps_screen_dimensions() {
        let xml = r#"<?xml version='1.0' encoding='UTF-8' standalone='yes' ?>
<hierarchy rotation="1">
  <node index="0" text="横屏右侧按钮" resource-id="" class="android.widget.Button" clickable="true" enabled="true" bounds="[2000,500][2300,650]" />
</hierarchy>"#;

        let opts = UiTreeOptions {
            max_nodes: 100,
            screen: ScreenSize {
                width: 1080,
                height: 2400,
            },
        };
        let parsed = parse_ui_xml_with_meta(xml, &opts).unwrap();
        assert_eq!(parsed.rotation, 1);
        assert_eq!(
            parsed.effective_screen,
            ScreenSize {
                width: 2400,
                height: 1080
            }
        );
        assert_eq!(parsed.nodes.len(), 1, "right-side landscape node must not be pruned!");
        assert!(parsed.nodes[0].norm_bounds[0] > 800);
    }

    #[test]
    fn annotates_row_switch_and_changes_state_hash_on_toggle() {
        let xml_off = r#"<?xml version='1.0' encoding='UTF-8' ?>
<hierarchy rotation="0">
  <node text="锁定刷新率" resource-id="android:id/title" class="android.widget.TextView" clickable="true" enabled="true" bounds="[86,249][400,300]" />
  <node text="" resource-id="android:id/switch_widget" class="android.widget.Switch" checkable="true" checked="false" clickable="true" enabled="true" bounds="[800,249][980,300]" />
</hierarchy>"#;
        let xml_on = xml_off.replace("checked=\"false\"", "checked=\"true\"");
        let opts = UiTreeOptions::default();

        let n_off = parse_ui_xml(xml_off, &opts).unwrap();
        let n_on = parse_ui_xml(&xml_on, &opts).unwrap();
        assert_eq!(n_off[1].content_desc, "锁定刷新率");

        let h_off = compute_state_hash("com.android.settings", ".Sub", &n_off);
        let h_on = compute_state_hash("com.android.settings", ".Sub", &n_on);
        assert_ne!(h_off, h_on, "toggling a switch must change state_hash");
    }

    #[test]
    fn ignores_control_chars_and_status_bar_clock_noise() {
        let xml1 = "<hierarchy rotation=\"0\"><node text=\"15:12\" class=\"android.widget.TextView\" bounds=\"[20,10][120,60]\" /><node text=\"标题\x08测试\" class=\"android.widget.TextView\" bounds=\"[100,400][500,480]\" /></hierarchy>";
        let xml2 = xml1.replace("15:12", "15:13");
        let opts = UiTreeOptions::default();

        let n1 = parse_ui_xml(xml1, &opts).unwrap();
        let n2 = parse_ui_xml(&xml2, &opts).unwrap();
        assert_eq!(n1[1].text, "标题测试");
        assert_eq!(
            compute_state_hash("pkg", "act", &n1),
            compute_state_hash("pkg", "act", &n2)
        );
    }

    #[test]
    fn parses_bounds_accurately() {
        let b = parse_bounds("[108,240][972,480]").unwrap();
        assert_eq!(b.center(), (540, 360));
        let norm = b.to_normalized(ScreenSize {
            width: 1080,
            height: 2400,
        });
        assert_eq!(norm, [100, 100, 900, 200]);
    }
}
