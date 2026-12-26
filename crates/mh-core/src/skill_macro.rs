use crate::events::{HarnessEvent, TimestampedEvent};
use anyhow::{anyhow, Result};
use chrono::{DateTime, Utc};
use mh_android::{AndroidKey, GuiAction, UiSnapshot};
use mh_policy::audit_persisted_text;
use serde::{Deserialize, Serialize};
use std::collections::HashSet;

pub const MAX_MACRO_STEPS: usize = 40;
pub const MAX_CRYSTALLIZED_STEPS: usize = 30;
const MIN_SELECTOR_SCORE: i32 = 30;

fn default_true() -> bool {
    true
}

fn default_macro_version() -> u32 {
    1
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
pub struct ElementSelector {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resource_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub content_desc: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub class_short: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub norm_bounds: Option<[u16; 4]>,
    #[serde(default)]
    pub allow_coord_fallback: bool,
}

impl ElementSelector {
    pub fn has_semantic_field(&self) -> bool {
        self.resource_id
            .as_deref()
            .is_some_and(|s| !s.trim().is_empty())
            || self.text.as_deref().is_some_and(|s| !s.trim().is_empty())
            || self
                .content_desc
                .as_deref()
                .is_some_and(|s| !s.trim().is_empty())
    }

    pub fn center_norm(&self) -> Option<(u16, u16)> {
        self.norm_bounds.map(|[x1, y1, x2, y2]| {
            (
                ((x1 as u32 + x2 as u32) / 2).min(1000) as u16,
                ((y1 as u32 + y2 as u32) / 2).min(1000) as u16,
            )
        })
    }

    pub fn summary(&self) -> String {
        if let Some(t) = self.text.as_deref().filter(|s| !s.trim().is_empty()) {
            return format!("\"{}\"", t.trim());
        }
        if let Some(d) = self
            .content_desc
            .as_deref()
            .filter(|s| !s.trim().is_empty())
        {
            return format!("desc:\"{}\"", d.trim());
        }
        if let Some(r) = self.resource_id.as_deref().filter(|s| !s.trim().is_empty()) {
            return format!("id={}", r.trim());
        }
        if let Some((cx, cy)) = self.center_norm() {
            return format!("({},{})", cx, cy);
        }
        "element".to_string()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ResolvedTarget {
    NodeId(u32),
    NormPoint(u16, u16),
}

fn rid_matches(target: &str, candidate: &str) -> bool {
    let t = target.trim();
    let c = candidate.trim();
    if t.is_empty() || c.is_empty() {
        return false;
    }
    if t == c {
        return true;
    }
    let t_suffix = t.rsplit('/').next().unwrap_or(t);
    let c_suffix = c.rsplit('/').next().unwrap_or(c);
    !t_suffix.is_empty() && t_suffix == c_suffix
}

fn manhattan_dist(a: (u16, u16), b: (u16, u16)) -> i32 {
    (a.0 as i32 - b.0 as i32).abs() + (a.1 as i32 - b.1 as i32).abs()
}

/// Resolve an `ElementSelector` against a live `UiSnapshot`.
/// Strictly refuses to match password fields (`node.password == true`).
pub fn resolve_selector(sel: &ElementSelector, snap: &UiSnapshot) -> Option<ResolvedTarget> {
    let saved_center = sel.center_norm();
    let sel_text_low = sel
        .text
        .as_deref()
        .map(|s| s.trim().to_ascii_lowercase())
        .filter(|s| !s.is_empty());
    let sel_desc_low = sel
        .content_desc
        .as_deref()
        .map(|s| s.trim().to_ascii_lowercase())
        .filter(|s| !s.is_empty());
    let sel_class_low = sel
        .class_short
        .as_deref()
        .map(|s| s.trim().to_ascii_lowercase())
        .filter(|s| !s.is_empty());

    let mut best: Option<(i32, i32, u32)> = None; // (score, -dist, node_id)

    for node in &snap.nodes {
        if node.password {
            continue;
        }
        let mut score = 0i32;

        if let Some(ref rid) = sel.resource_id {
            if rid_matches(rid, &node.resource_id) {
                score += 70;
            }
        }

        let node_text_low = node.text.trim().to_ascii_lowercase();
        let node_desc_low = node.content_desc.trim().to_ascii_lowercase();

        let mut text_matched = false;
        if let Some(ref q) = sel_text_low {
            if !node_text_low.is_empty() && node_text_low == *q
                || !node_desc_low.is_empty() && node_desc_low == *q
            {
                score += 60;
                text_matched = true;
            } else if q.chars().count() >= 2
                && ((!node_text_low.is_empty()
                    && (node_text_low.contains(q.as_str()) || q.contains(node_text_low.as_str())))
                    || (!node_desc_low.is_empty()
                        && (node_desc_low.contains(q.as_str())
                            || q.contains(node_desc_low.as_str()))))
            {
                score += 30;
                text_matched = true;
            }
        }
        if !text_matched {
            if let Some(ref q) = sel_desc_low {
                if !node_desc_low.is_empty() && node_desc_low == *q
                    || !node_text_low.is_empty() && node_text_low == *q
                {
                    score += 60;
                } else if q.chars().count() >= 2
                    && ((!node_desc_low.is_empty()
                        && (node_desc_low.contains(q.as_str())
                            || q.contains(node_desc_low.as_str())))
                        || (!node_text_low.is_empty()
                            && (node_text_low.contains(q.as_str())
                                || q.contains(node_text_low.as_str()))))
                {
                    score += 30;
                }
            }
        }

        if score < MIN_SELECTOR_SCORE {
            continue;
        }

        if let Some(ref cls) = sel_class_low {
            if node.class_short.trim().to_ascii_lowercase() == *cls {
                score += 10;
            }
        }
        if node.clickable {
            score += 5;
        }

        let neg_dist = saved_center
            .map(|sc| -manhattan_dist(node.norm_center(), sc))
            .unwrap_or(0);
        let cand = (score, neg_dist, node.id);
        if best.map_or(true, |b| (cand.0, cand.1) > (b.0, b.1)) {
            best = Some(cand);
        }
    }

    if let Some((_, _, node_id)) = best {
        return Some(ResolvedTarget::NodeId(node_id));
    }

    if sel.allow_coord_fallback {
        if let Some((cx, cy)) = saved_center {
            return Some(ResolvedTarget::NormPoint(cx, cy));
        }
    }

    None
}

/// Strictly whitelisted deterministic replay actions (never includes shell/ssh/ksu/dev/pilot/kvm).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum MacroAction {
    LaunchApp {
        query: String,
    },
    OpenUri {
        uri: String,
    },
    Tap {
        selector: ElementSelector,
    },
    DoubleTap {
        selector: ElementSelector,
    },
    LongPress {
        selector: ElementSelector,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        duration_ms: Option<u64>,
    },
    Swipe {
        x1: u16,
        y1: u16,
        x2: u16,
        y2: u16,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        duration_ms: Option<u64>,
    },
    ScrollElement {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        selector: Option<ElementSelector>,
        direction: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        amount: Option<f32>,
    },
    TypeText {
        text: String,
        #[serde(default)]
        clear_first: bool,
        #[serde(default)]
        press_enter: bool,
    },
    PressKey {
        key: AndroidKey,
    },
    WakeScreen,
    Wait {
        seconds: f32,
    },
    ObserveScreen {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        reason: Option<String>,
    },
    ProbeSystem {
        scope: String,
    },
    ReadNotifications {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        limit: Option<u32>,
    },
}

impl MacroAction {
    pub fn op_name(&self) -> &'static str {
        match self {
            Self::LaunchApp { .. } => "launch_app",
            Self::OpenUri { .. } => "open_uri",
            Self::Tap { .. } => "tap",
            Self::DoubleTap { .. } => "double_tap",
            Self::LongPress { .. } => "long_press",
            Self::Swipe { .. } => "swipe",
            Self::ScrollElement { .. } => "scroll_element",
            Self::TypeText { .. } => "type_text",
            Self::PressKey { .. } => "press_key",
            Self::WakeScreen => "wake_screen",
            Self::Wait { .. } => "wait",
            Self::ObserveScreen { .. } => "observe_screen",
            Self::ProbeSystem { .. } => "probe_system",
            Self::ReadNotifications { .. } => "read_notifications",
        }
    }

    pub fn uses_selector(&self) -> bool {
        matches!(
            self,
            Self::Tap { .. }
                | Self::DoubleTap { .. }
                | Self::LongPress { .. }
                | Self::ScrollElement {
                    selector: Some(_),
                    ..
                }
        )
    }

    pub fn is_mutating(&self) -> bool {
        !matches!(
            self,
            Self::Wait { .. }
                | Self::ObserveScreen { .. }
                | Self::ProbeSystem { .. }
                | Self::ReadNotifications { .. }
        )
    }

    pub fn has_unresolved_placeholder(&self) -> bool {
        match self {
            Self::LaunchApp { query } => has_unresolved_placeholder(query),
            Self::OpenUri { uri } => has_unresolved_placeholder(uri),
            Self::TypeText { text, .. } => has_unresolved_placeholder(text),
            Self::ProbeSystem { scope } => has_unresolved_placeholder(scope),
            Self::Tap { selector }
            | Self::DoubleTap { selector }
            | Self::LongPress { selector, .. } => selector_has_placeholder(selector),
            Self::ScrollElement {
                selector: Some(sel),
                direction,
                ..
            } => selector_has_placeholder(sel) || has_unresolved_placeholder(direction),
            Self::ScrollElement { direction, .. } => has_unresolved_placeholder(direction),
            _ => false,
        }
    }
}

fn selector_has_placeholder(sel: &ElementSelector) -> bool {
    sel.text.as_deref().is_some_and(has_unresolved_placeholder)
        || sel
            .content_desc
            .as_deref()
            .is_some_and(has_unresolved_placeholder)
        || sel
            .resource_id
            .as_deref()
            .is_some_and(has_unresolved_placeholder)
}

pub fn has_unresolved_placeholder(s: &str) -> bool {
    let Some(start) = s.find("{{") else {
        return false;
    };
    s[start + 2..].contains("}}")
}

fn extract_placeholders(s: &str, out: &mut HashSet<String>) {
    let mut rest = s;
    while let Some(start) = rest.find("{{") {
        let after = &rest[start + 2..];
        let Some(end) = after.find("}}") else {
            break;
        };
        let name = after[..end].trim();
        if !name.is_empty() {
            out.insert(name.to_string());
        }
        rest = &after[end + 2..];
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct MacroStep {
    #[serde(default)]
    pub label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expect_package: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expect_text: Option<String>,
    pub action: MacroAction,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub settle_ms: Option<u64>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct SkillMacro {
    #[serde(default = "default_macro_version")]
    pub version: u32,
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default)]
    pub auto_complete: bool,
    #[serde(default)]
    pub completion_summary: String,
    #[serde(default)]
    pub params: Vec<String>,
    pub steps: Vec<MacroStep>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_session_id: Option<String>,
    #[serde(default = "Utc::now")]
    pub crystallized_at: DateTime<Utc>,
    #[serde(default)]
    pub replay_count: u32,
    #[serde(default)]
    pub replay_success_count: u32,
    #[serde(default)]
    pub fallback_count: u32,
}

fn check_audited_opt(field: &str, opt: Option<&str>) -> Result<()> {
    if let Some(val) = opt {
        if let Some(reason) = audit_persisted_text(val) {
            return Err(anyhow!(
                "macro {} rejected by security audit: {}",
                field,
                reason
            ));
        }
    }
    Ok(())
}

fn is_sensitive_macro_uri(uri: &str) -> bool {
    let low = uri.trim().to_ascii_lowercase();
    if low.starts_with("alipays:")
        || low.starts_with("alipay:")
        || low.starts_with("weixin://wxpay")
        || low.starts_with("tel:")
        || low.starts_with("sms:")
        || low.starts_with("smsto:")
    {
        return true;
    }
    if low.starts_with("intent:") && low.contains("payment") {
        return true;
    }
    false
}

fn validate_selector(idx: usize, sel: &ElementSelector) -> Result<()> {
    check_audited_opt(
        &format!("step[{}].selector.text", idx + 1),
        sel.text.as_deref(),
    )?;
    check_audited_opt(
        &format!("step[{}].selector.content_desc", idx + 1),
        sel.content_desc.as_deref(),
    )?;
    check_audited_opt(
        &format!("step[{}].selector.resource_id", idx + 1),
        sel.resource_id.as_deref(),
    )?;
    let has_coord = sel.allow_coord_fallback && sel.norm_bounds.is_some();
    if !sel.has_semantic_field() && !has_coord {
        return Err(anyhow!(
            "macro step {} selector needs resource_id/text/content_desc or allow_coord_fallback with norm_bounds",
            idx + 1
        ));
    }
    if let Some([x1, y1, x2, y2]) = sel.norm_bounds {
        if x1 > 1000 || y1 > 1000 || x2 > 1000 || y2 > 1000 {
            return Err(anyhow!(
                "macro step {} selector norm_bounds must be within 0..=1000",
                idx + 1
            ));
        }
    }
    Ok(())
}

/// Statically validate and security-audit a `SkillMacro` before saving or executing.
pub fn validate_and_audit_macro(m: &SkillMacro) -> Result<()> {
    if m.steps.is_empty() || m.steps.len() > MAX_MACRO_STEPS {
        return Err(anyhow!(
            "macro must contain between 1 and {} steps (got {})",
            MAX_MACRO_STEPS,
            m.steps.len()
        ));
    }
    check_audited_opt("completion_summary", Some(&m.completion_summary))?;

    let mut found_params: HashSet<String> = HashSet::new();
    for (idx, step) in m.steps.iter().enumerate() {
        check_audited_opt(&format!("step[{}].label", idx + 1), Some(&step.label))?;
        check_audited_opt(
            &format!("step[{}].expect_package", idx + 1),
            step.expect_package.as_deref(),
        )?;
        check_audited_opt(
            &format!("step[{}].expect_text", idx + 1),
            step.expect_text.as_deref(),
        )?;
        if let Some(ms) = step.settle_ms {
            if ms > 15_000 {
                return Err(anyhow!("macro step {} settle_ms exceeds 15000ms", idx + 1));
            }
        }
        match &step.action {
            MacroAction::LaunchApp { query } => {
                if query.trim().is_empty() {
                    return Err(anyhow!(
                        "macro step {} launch_app query cannot be empty",
                        idx + 1
                    ));
                }
                check_audited_opt(&format!("step[{}].query", idx + 1), Some(query))?;
                extract_placeholders(query, &mut found_params);
            }
            MacroAction::OpenUri { uri } => {
                if uri.trim().is_empty() {
                    return Err(anyhow!("macro step {} open_uri cannot be empty", idx + 1));
                }
                if is_sensitive_macro_uri(uri) {
                    return Err(anyhow!(
                        "macro step {} open_uri uses blocked sensitive scheme",
                        idx + 1
                    ));
                }
                check_audited_opt(&format!("step[{}].uri", idx + 1), Some(uri))?;
                extract_placeholders(uri, &mut found_params);
            }
            MacroAction::Tap { selector }
            | MacroAction::DoubleTap { selector }
            | MacroAction::LongPress { selector, .. } => {
                validate_selector(idx, selector)?;
                if let Some(ref t) = selector.text {
                    extract_placeholders(t, &mut found_params);
                }
                if let Some(ref d) = selector.content_desc {
                    extract_placeholders(d, &mut found_params);
                }
            }
            MacroAction::Swipe { x1, y1, x2, y2, .. } => {
                if *x1 > 1000 || *y1 > 1000 || *x2 > 1000 || *y2 > 1000 {
                    return Err(anyhow!(
                        "macro step {} swipe coordinates must be in 0..=1000",
                        idx + 1
                    ));
                }
            }
            MacroAction::ScrollElement {
                selector,
                direction,
                ..
            } => {
                if let Some(sel) = selector {
                    validate_selector(idx, sel)?;
                }
                check_audited_opt(&format!("step[{}].direction", idx + 1), Some(direction))?;
                extract_placeholders(direction, &mut found_params);
            }
            MacroAction::TypeText { text, .. } => {
                if text.is_empty() {
                    return Err(anyhow!("macro step {} type_text cannot be empty", idx + 1));
                }
                check_audited_opt(&format!("step[{}].text", idx + 1), Some(text))?;
                extract_placeholders(text, &mut found_params);
            }
            MacroAction::Wait { seconds } => {
                if !seconds.is_finite() || !(0.0..=30.0).contains(seconds) {
                    return Err(anyhow!(
                        "macro step {} wait seconds must be finite and in 0..=30",
                        idx + 1
                    ));
                }
            }
            MacroAction::ProbeSystem { scope } => {
                check_audited_opt(&format!("step[{}].scope", idx + 1), Some(scope))?;
                extract_placeholders(scope, &mut found_params);
            }
            MacroAction::PressKey { .. }
            | MacroAction::WakeScreen
            | MacroAction::ObserveScreen { .. }
            | MacroAction::ReadNotifications { .. } => {}
        }
    }
    for p in &m.params {
        if !p.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
            return Err(anyhow!("invalid macro param name '{}'", p));
        }
    }
    let _ = found_params;
    Ok(())
}

#[derive(Debug, Clone)]
struct ParsedUiLine {
    id: u32,
    class_short: String,
    text: Option<String>,
    content_desc: Option<String>,
    resource_id: Option<String>,
    norm_bounds: [u16; 4],
}

impl ParsedUiLine {
    fn to_selector(&self, allow_coord_fallback: bool) -> ElementSelector {
        ElementSelector {
            resource_id: self.resource_id.clone(),
            text: self.text.clone(),
            content_desc: self.content_desc.clone(),
            class_short: Some(self.class_short.clone()),
            norm_bounds: Some(self.norm_bounds),
            allow_coord_fallback,
        }
    }

    fn contains(&self, x: u16, y: u16) -> bool {
        let [x1, y1, x2, y2] = self.norm_bounds;
        x >= x1 && x <= x2 && y >= y1 && y <= y2
    }

    fn area(&self) -> u32 {
        let [x1, y1, x2, y2] = self.norm_bounds;
        (x2.saturating_sub(x1) as u32) * (y2.saturating_sub(y1) as u32)
    }
}

fn parse_norm_bounds_tuple(s: &str) -> Option<[u16; 4]> {
    let parts: Vec<&str> = s.split(',').collect();
    if parts.len() != 4 {
        return None;
    }
    Some([
        parts[0].trim().parse().ok()?,
        parts[1].trim().parse().ok()?,
        parts[2].trim().parse().ok()?,
        parts[3].trim().parse().ok()?,
    ])
}

/// Parse lines produced by `UiSnapshot::to_llm_text()` while skipping any password node.
fn parse_ui_text_nodes(ui_text: &str) -> Vec<ParsedUiLine> {
    let mut nodes = Vec::new();
    for line in ui_text.lines() {
        let trimmed = line.trim();
        if !trimmed.starts_with('[') {
            continue;
        }
        // Hard privacy boundary: never crystallize password elements
        if trimmed.contains("[password]")
            || trimmed.contains(",password")
            || trimmed.contains("***(password)***")
        {
            continue;
        }
        let Some(end_id) = trimmed.find(']') else {
            continue;
        };
        let Ok(id) = trimmed[1..end_id].trim().parse::<u32>() else {
            continue;
        };
        let rest = trimmed[end_id + 1..].trim();
        let Some((class_short, mut after_class)) = rest.split_once(' ') else {
            continue;
        };
        if class_short.is_empty() {
            continue;
        }
        let mut text: Option<String> = None;
        let mut content_desc: Option<String> = None;
        after_class = after_class.trim();
        if let Some(after_q) = after_class.strip_prefix('"') {
            if let Some(end_q) = after_q.rfind("\" ") {
                let raw_label = after_q[..end_q].trim();
                if let Some((t, d)) = raw_label.split_once(" | ") {
                    if !t.trim().is_empty() {
                        text = Some(t.trim().to_string());
                    }
                    if !d.trim().is_empty() {
                        content_desc = Some(d.trim().to_string());
                    }
                } else if !raw_label.is_empty() {
                    text = Some(raw_label.to_string());
                }
                after_class = after_q[end_q + 2..].trim();
            }
        }
        let mut resource_id: Option<String> = None;
        if let Some(id_pos) = after_class.find("id=") {
            let rid_rest = &after_class[id_pos + 3..];
            let rid = rid_rest.split_whitespace().next().unwrap_or("").trim();
            if !rid.is_empty() {
                resource_id = Some(rid.to_string());
            }
        }
        let Some(open_p) = after_class.rfind('(') else {
            continue;
        };
        let Some(rel_close) = after_class[open_p + 1..].find(')') else {
            continue;
        };
        let Some(norm_bounds) =
            parse_norm_bounds_tuple(&after_class[open_p + 1..open_p + 1 + rel_close])
        else {
            continue;
        };
        nodes.push(ParsedUiLine {
            id,
            class_short: class_short.to_string(),
            text,
            content_desc,
            resource_id,
            norm_bounds,
        });
    }
    nodes
}

fn selector_from_target(
    element_id: Option<u32>,
    x: Option<u16>,
    y: Option<u16>,
    nodes: &[ParsedUiLine],
) -> Option<ElementSelector> {
    if let Some(eid) = element_id {
        if let Some(node) = nodes.iter().find(|n| n.id == eid) {
            let mut sel = node.to_selector(false);
            if !sel.has_semantic_field() {
                sel.allow_coord_fallback = true;
            }
            return Some(sel);
        }
    }
    if let (Some(px), Some(py)) = (x, y) {
        if let Some(node) = nodes
            .iter()
            .filter(|n| n.contains(px, py))
            .min_by_key(|n| n.area())
        {
            let mut sel = node.to_selector(false);
            if !sel.has_semantic_field() {
                sel.allow_coord_fallback = true;
            }
            return Some(sel);
        }
        return Some(ElementSelector {
            norm_bounds: Some([px.min(1000), py.min(1000), px.min(1000), py.min(1000)]),
            allow_coord_fallback: true,
            ..Default::default()
        });
    }
    None
}

/// Zero-token deterministic crystallizer that compiles a recorded trajectory into a `SkillMacro`.
pub fn crystallize_macro_from_events(
    events: &[TimestampedEvent],
    source_session_id: Option<String>,
    skill_name: &str,
) -> Result<SkillMacro> {
    let mut current_pkg: Option<String> = None;
    let mut current_nodes: Vec<ParsedUiLine> = Vec::new();
    let mut steps: Vec<MacroStep> = Vec::new();
    let mut needs_llm_synthesis = false;
    let mut done_summary: Option<String> = None;

    for ev in events {
        match &ev.event {
            HarnessEvent::StepObserved {
                foreground_package,
                ui_text,
                ..
            } => {
                let pkg = foreground_package.trim();
                current_pkg = if pkg.is_empty() || pkg == "[PRIVACY_BLOCKED]" {
                    None
                } else {
                    Some(pkg.to_string())
                };
                current_nodes = parse_ui_text_nodes(ui_text);
            }
            HarnessEvent::ActionExecuted {
                ok: true, action, ..
            } => {
                if steps.len() >= MAX_CRYSTALLIZED_STEPS {
                    break;
                }
                match action {
                    GuiAction::Done { summary, .. } => {
                        let s = summary.trim();
                        if !s.is_empty() && audit_persisted_text(s).is_none() {
                            done_summary = Some(s.to_string());
                        }
                    }
                    GuiAction::LaunchApp { query } => {
                        if audit_persisted_text(query).is_none() {
                            steps.push(MacroStep {
                                label: format!("启动 {}", query),
                                expect_package: None,
                                expect_text: None,
                                action: MacroAction::LaunchApp {
                                    query: query.clone(),
                                },
                                settle_ms: None,
                            });
                        }
                    }
                    GuiAction::OpenUri { uri } => {
                        if !is_sensitive_macro_uri(uri) && audit_persisted_text(uri).is_none() {
                            steps.push(MacroStep {
                                label: "打开链接".to_string(),
                                expect_package: None,
                                expect_text: None,
                                action: MacroAction::OpenUri { uri: uri.clone() },
                                settle_ms: None,
                            });
                        }
                    }
                    GuiAction::Tap { element_id, x, y } => {
                        if let Some(sel) = selector_from_target(*element_id, *x, *y, &current_nodes)
                        {
                            steps.push(MacroStep {
                                label: format!("点击 {}", sel.summary()),
                                expect_package: current_pkg.clone(),
                                expect_text: None,
                                action: MacroAction::Tap { selector: sel },
                                settle_ms: None,
                            });
                        }
                    }
                    GuiAction::DoubleTap { element_id, x, y } => {
                        if let Some(sel) = selector_from_target(*element_id, *x, *y, &current_nodes)
                        {
                            steps.push(MacroStep {
                                label: format!("双击 {}", sel.summary()),
                                expect_package: current_pkg.clone(),
                                expect_text: None,
                                action: MacroAction::DoubleTap { selector: sel },
                                settle_ms: None,
                            });
                        }
                    }
                    GuiAction::LongPress {
                        element_id,
                        x,
                        y,
                        duration_ms,
                    } => {
                        if let Some(sel) = selector_from_target(*element_id, *x, *y, &current_nodes)
                        {
                            steps.push(MacroStep {
                                label: format!("长按 {}", sel.summary()),
                                expect_package: current_pkg.clone(),
                                expect_text: None,
                                action: MacroAction::LongPress {
                                    selector: sel,
                                    duration_ms: *duration_ms,
                                },
                                settle_ms: None,
                            });
                        }
                    }
                    GuiAction::Swipe {
                        x1,
                        y1,
                        x2,
                        y2,
                        duration_ms,
                    } => {
                        steps.push(MacroStep {
                            label: format!("滑动 ({},{})→({},{})", x1, y1, x2, y2),
                            expect_package: current_pkg.clone(),
                            expect_text: None,
                            action: MacroAction::Swipe {
                                x1: *x1,
                                y1: *y1,
                                x2: *x2,
                                y2: *y2,
                                duration_ms: *duration_ms,
                            },
                            settle_ms: None,
                        });
                    }
                    GuiAction::ScrollElement {
                        element_id,
                        direction,
                        amount,
                    } => {
                        let sel = element_id.and_then(|eid| {
                            current_nodes
                                .iter()
                                .find(|n| n.id == eid)
                                .map(|n| n.to_selector(false))
                                .filter(|s| s.has_semantic_field())
                        });
                        steps.push(MacroStep {
                            label: format!("滚动 {}", direction),
                            expect_package: current_pkg.clone(),
                            expect_text: None,
                            action: MacroAction::ScrollElement {
                                selector: sel,
                                direction: direction.clone(),
                                amount: *amount,
                            },
                            settle_ms: None,
                        });
                    }
                    GuiAction::TypeText {
                        text,
                        clear_first,
                        press_enter,
                    } => {
                        if !text.is_empty() && audit_persisted_text(text).is_none() {
                            steps.push(MacroStep {
                                label: format!(
                                    "输入 \"{}\"",
                                    text.chars().take(16).collect::<String>()
                                ),
                                expect_package: current_pkg.clone(),
                                expect_text: None,
                                action: MacroAction::TypeText {
                                    text: text.clone(),
                                    clear_first: *clear_first,
                                    press_enter: *press_enter,
                                },
                                settle_ms: None,
                            });
                        }
                    }
                    GuiAction::PressKey { key } => {
                        steps.push(MacroStep {
                            label: format!("按键 {:?}", key),
                            expect_package: None,
                            expect_text: None,
                            action: MacroAction::PressKey { key: *key },
                            settle_ms: None,
                        });
                    }
                    GuiAction::WakeScreen => {
                        steps.push(MacroStep {
                            label: "唤醒屏幕".to_string(),
                            expect_package: None,
                            expect_text: None,
                            action: MacroAction::WakeScreen,
                            settle_ms: None,
                        });
                    }
                    GuiAction::Wait { seconds } => {
                        let prev_wait = matches!(
                            steps.last().map(|s| &s.action),
                            Some(MacroAction::Wait { .. })
                        );
                        if !prev_wait && seconds.is_finite() && *seconds > 0.0 {
                            steps.push(MacroStep {
                                label: format!("等待 {:.1}s", seconds.min(30.0)),
                                expect_package: None,
                                expect_text: None,
                                action: MacroAction::Wait {
                                    seconds: seconds.min(30.0),
                                },
                                settle_ms: None,
                            });
                        }
                    }
                    GuiAction::ObserveScreen { reason } => {
                        let prev_obs = matches!(
                            steps.last().map(|s| &s.action),
                            Some(MacroAction::ObserveScreen { .. })
                        );
                        if !prev_obs {
                            steps.push(MacroStep {
                                label: "观察屏幕".to_string(),
                                expect_package: None,
                                expect_text: None,
                                action: MacroAction::ObserveScreen {
                                    reason: reason.clone(),
                                },
                                settle_ms: None,
                            });
                        }
                    }
                    GuiAction::ProbeSystem { scope } => {
                        needs_llm_synthesis = true;
                        if audit_persisted_text(scope).is_none() {
                            steps.push(MacroStep {
                                label: format!("系统探针 {}", scope),
                                expect_package: None,
                                expect_text: None,
                                action: MacroAction::ProbeSystem {
                                    scope: scope.clone(),
                                },
                                settle_ms: None,
                            });
                        }
                    }
                    GuiAction::ReadNotifications { limit } => {
                        needs_llm_synthesis = true;
                        steps.push(MacroStep {
                            label: "读取通知".to_string(),
                            expect_package: None,
                            expect_text: None,
                            action: MacroAction::ReadNotifications { limit: *limit },
                            settle_ms: None,
                        });
                    }
                    // Ignore internal meta/skill/memory/todo calls without forcing LLM synthesis
                    GuiAction::ListSkills { .. }
                    | GuiAction::LoadSkill { .. }
                    | GuiAction::SaveSkill { .. }
                    | GuiAction::RecordSkillLesson { .. }
                    | GuiAction::UpdateTodo { .. }
                    | GuiAction::MemorySearch { .. }
                    | GuiAction::MemorySave { .. }
                    | GuiAction::MemoryDelete { .. }
                    | GuiAction::MemoryConsolidate { .. }
                    | GuiAction::ReadSpilledOutput { .. }
                    | GuiAction::AskUser { .. }
                    | GuiAction::Fail { .. }
                    | GuiAction::InspectVisual { .. } => {}
                    // Complex/dynamic tools mean the macro should collect state then hand off to LLM
                    _ => {
                        needs_llm_synthesis = true;
                    }
                }
            }
            _ => {}
        }
    }

    if steps.is_empty() {
        return Err(anyhow!(
            "no replayable deterministic steps found in trajectory"
        ));
    }

    let mut param_set: HashSet<String> = HashSet::new();
    for s in &steps {
        match &s.action {
            MacroAction::LaunchApp { query } => extract_placeholders(query, &mut param_set),
            MacroAction::OpenUri { uri } => extract_placeholders(uri, &mut param_set),
            MacroAction::TypeText { text, .. } => extract_placeholders(text, &mut param_set),
            MacroAction::ProbeSystem { scope } => extract_placeholders(scope, &mut param_set),
            _ => {}
        }
    }
    let mut params: Vec<String> = param_set.into_iter().collect();
    params.sort();

    let macro_def = SkillMacro {
        version: 1,
        enabled: true,
        auto_complete: !needs_llm_synthesis,
        completion_summary: if needs_llm_synthesis {
            String::new()
        } else {
            done_summary.unwrap_or_else(|| format!("已完成技能「{}」确定性执行", skill_name))
        },
        params,
        steps,
        source_session_id,
        crystallized_at: Utc::now(),
        replay_count: 0,
        replay_success_count: 0,
        fallback_count: 0,
    };

    validate_and_audit_macro(&macro_def)?;
    Ok(macro_def)
}

pub fn macro_action_to_gui_action(
    action: &MacroAction,
    target: Option<ResolvedTarget>,
) -> Option<GuiAction> {
    match action {
        MacroAction::LaunchApp { query } => Some(GuiAction::LaunchApp {
            query: query.clone(),
        }),
        MacroAction::OpenUri { uri } => Some(GuiAction::OpenUri { uri: uri.clone() }),
        MacroAction::Tap { .. } => match target? {
            ResolvedTarget::NodeId(id) => Some(GuiAction::Tap {
                element_id: Some(id),
                x: None,
                y: None,
            }),
            ResolvedTarget::NormPoint(x, y) => Some(GuiAction::Tap {
                element_id: None,
                x: Some(x),
                y: Some(y),
            }),
        },
        MacroAction::DoubleTap { .. } => match target? {
            ResolvedTarget::NodeId(id) => Some(GuiAction::DoubleTap {
                element_id: Some(id),
                x: None,
                y: None,
            }),
            ResolvedTarget::NormPoint(x, y) => Some(GuiAction::DoubleTap {
                element_id: None,
                x: Some(x),
                y: Some(y),
            }),
        },
        MacroAction::LongPress { duration_ms, .. } => match target? {
            ResolvedTarget::NodeId(id) => Some(GuiAction::LongPress {
                element_id: Some(id),
                x: None,
                y: None,
                duration_ms: *duration_ms,
            }),
            ResolvedTarget::NormPoint(x, y) => Some(GuiAction::LongPress {
                element_id: None,
                x: Some(x),
                y: Some(y),
                duration_ms: *duration_ms,
            }),
        },
        MacroAction::Swipe {
            x1,
            y1,
            x2,
            y2,
            duration_ms,
        } => Some(GuiAction::Swipe {
            x1: *x1,
            y1: *y1,
            x2: *x2,
            y2: *y2,
            duration_ms: *duration_ms,
        }),
        MacroAction::ScrollElement {
            selector,
            direction,
            amount,
        } => {
            let eid = if selector.is_some() {
                match target {
                    Some(ResolvedTarget::NodeId(id)) => Some(id),
                    _ => return None,
                }
            } else {
                None
            };
            Some(GuiAction::ScrollElement {
                element_id: eid,
                direction: direction.clone(),
                amount: *amount,
            })
        }
        MacroAction::TypeText {
            text,
            clear_first,
            press_enter,
        } => Some(GuiAction::TypeText {
            text: text.clone(),
            clear_first: *clear_first,
            press_enter: *press_enter,
        }),
        MacroAction::PressKey { key } => Some(GuiAction::PressKey { key: *key }),
        MacroAction::WakeScreen => Some(GuiAction::WakeScreen),
        MacroAction::Wait { seconds } => Some(GuiAction::Wait { seconds: *seconds }),
        MacroAction::ObserveScreen { reason } => Some(GuiAction::ObserveScreen {
            reason: reason.clone(),
        }),
        MacroAction::ProbeSystem { scope } => Some(GuiAction::ProbeSystem {
            scope: scope.clone(),
        }),
        MacroAction::ReadNotifications { limit } => {
            Some(GuiAction::ReadNotifications { limit: *limit })
        }
    }
}

pub fn node_matches_expect_text(snap: &UiSnapshot, expected: &str) -> bool {
    let q = expected.trim().to_ascii_lowercase();
    if q.is_empty() {
        return true;
    }
    snap.nodes.iter().any(|n| {
        !n.password
            && (n.text.to_ascii_lowercase().contains(&q)
                || n.content_desc.to_ascii_lowercase().contains(&q))
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use mh_android::{Bounds, ScreenSize, UiNode};

    fn make_node(
        id: u32,
        text: &str,
        rid: &str,
        bounds: [u16; 4],
        password: bool,
        clickable: bool,
    ) -> UiNode {
        UiNode {
            id,
            class_short: "TextView".into(),
            text: text.into(),
            content_desc: String::new(),
            resource_id: rid.into(),
            bounds: Bounds {
                left: bounds[0] as i32,
                top: bounds[1] as i32,
                right: bounds[2] as i32,
                bottom: bounds[3] as i32,
            },
            norm_bounds: bounds,
            clickable,
            long_clickable: false,
            scrollable: false,
            checkable: false,
            checked: false,
            editable: password,
            focused: false,
            password,
            enabled: true,
        }
    }

    fn make_snap(nodes: Vec<UiNode>) -> UiSnapshot {
        UiSnapshot {
            foreground_package: "com.android.settings".into(),
            foreground_activity: ".Settings".into(),
            screen: ScreenSize {
                width: 1000,
                height: 1000,
            },
            display_id: 0,
            rotation: 0,
            screen_on: true,
            screen_locked: false,
            keyboard_visible: false,
            nodes,
            state_hash: "hash1".into(),
            capture_ms: 100,
            screenshot_png: None,
            screenshot_mime: None,
            som_annotated: false,
            som_marks: vec![],
        }
    }

    #[test]
    fn selector_scores_semantic_matches_and_blocks_password_nodes() {
        let snap = make_snap(vec![
            make_node(
                1,
                "密码",
                "com.app:id/pwd",
                [100, 100, 900, 200],
                true,
                true,
            ),
            make_node(
                2,
                "显示",
                "android:id/title",
                [100, 300, 500, 380],
                false,
                true,
            ),
            make_node(
                3,
                "显示",
                "android:id/title",
                [100, 700, 500, 780],
                false,
                true,
            ),
        ]);

        // Password node is strictly excluded even on exact resource_id match
        let pwd_sel = ElementSelector {
            resource_id: Some("com.app:id/pwd".into()),
            text: Some("密码".into()),
            ..Default::default()
        };
        assert_eq!(resolve_selector(&pwd_sel, &snap), None);

        // Tie-break picks closest norm_bounds center
        let disp_sel = ElementSelector {
            resource_id: Some("title".into()),
            text: Some("显示".into()),
            norm_bounds: Some([100, 680, 500, 760]),
            ..Default::default()
        };
        assert_eq!(
            resolve_selector(&disp_sel, &snap),
            Some(ResolvedTarget::NodeId(3))
        );

        // Missing element returns None when allow_coord_fallback is false
        let missing_sel = ElementSelector {
            text: Some("不存在".into()),
            norm_bounds: Some([200, 200, 400, 300]),
            allow_coord_fallback: false,
            ..Default::default()
        };
        assert_eq!(resolve_selector(&missing_sel, &snap), None);

        // Returns center coordinate only when allow_coord_fallback is true
        let mut fallback_sel = missing_sel;
        fallback_sel.allow_coord_fallback = true;
        assert_eq!(
            resolve_selector(&fallback_sel, &snap),
            Some(ResolvedTarget::NormPoint(300, 250))
        );
    }

    #[test]
    fn audit_blocks_secrets_payment_uris_and_bad_bounds() {
        let base = SkillMacro {
            version: 1,
            enabled: true,
            auto_complete: true,
            completion_summary: "done".into(),
            params: vec![],
            steps: vec![MacroStep {
                label: "step".into(),
                expect_package: None,
                expect_text: None,
                action: MacroAction::TypeText {
                    text: "sk-1234567890abcdef1234567890".into(),
                    clear_first: false,
                    press_enter: false,
                },
                settle_ms: None,
            }],
            source_session_id: None,
            crystallized_at: Utc::now(),
            replay_count: 0,
            replay_success_count: 0,
            fallback_count: 0,
        };
        assert!(validate_and_audit_macro(&base).is_err());

        let mut pay = base.clone();
        pay.steps[0].action = MacroAction::OpenUri {
            uri: "alipays://platformapi/startapp".into(),
        };
        assert!(validate_and_audit_macro(&pay).is_err());

        let mut wait_bad = base;
        wait_bad.steps[0].action = MacroAction::Wait { seconds: 99.0 };
        assert!(validate_and_audit_macro(&wait_bad).is_err());
    }

    #[test]
    fn crystallizes_pure_gui_and_probe_sessions_accurately() {
        let now = Utc::now();
        let make = |event| TimestampedEvent {
            ts: now,
            session_id: "s1".into(),
            event,
        };

        let ui_text = "[Screen] 1080x2400 (portrait) | App: com.android.settings/.Settings | IME: hidden | Hash: abc\n\
[Elements] (2 nodes, coords normalized 0..1000)\n\
[1] TextView \"***(password)***\" id=com.android.settings:id/pwd (50,100,950,200) [edit,password]\n\
[2] TextView \"显示\" id=android:id/title (100,300,900,400) [click]\n";

        let gui_events = vec![
            make(HarnessEvent::ActionExecuted {
                step: 1,
                action: GuiAction::LaunchApp {
                    query: "设置".into(),
                },
                ok: true,
                output: "ok".into(),
                duration_ms: 100,
            }),
            make(HarnessEvent::StepObserved {
                step: 1,
                foreground_package: "com.android.settings".into(),
                foreground_activity: ".Settings".into(),
                node_count: 2,
                state_hash: "abc".into(),
                capture_ms: 80,
                ui_text: ui_text.into(),
                screenshot_file: None,
            }),
            make(HarnessEvent::ActionExecuted {
                step: 2,
                action: GuiAction::Tap {
                    element_id: Some(2),
                    x: None,
                    y: None,
                },
                ok: true,
                output: "ok".into(),
                duration_ms: 50,
            }),
            make(HarnessEvent::ActionExecuted {
                step: 3,
                action: GuiAction::Tap {
                    element_id: Some(1), // password node must NOT be crystallized
                    x: None,
                    y: None,
                },
                ok: true,
                output: "ok".into(),
                duration_ms: 50,
            }),
            make(HarnessEvent::ActionExecuted {
                step: 4,
                action: GuiAction::Done {
                    summary: "已打开显示设置".into(),
                    action_cards: vec![],
                },
                ok: true,
                output: "done".into(),
                duration_ms: 0,
            }),
        ];

        let m = crystallize_macro_from_events(&gui_events, Some("s1".into()), "打开显示").unwrap();
        assert!(m.auto_complete);
        assert_eq!(m.completion_summary, "已打开显示设置");
        assert_eq!(m.steps.len(), 2);
        assert!(matches!(m.steps[0].action, MacroAction::LaunchApp { .. }));
        match &m.steps[1].action {
            MacroAction::Tap { selector } => {
                assert_eq!(selector.text.as_deref(), Some("显示"));
                assert_eq!(selector.resource_id.as_deref(), Some("android:id/title"));
                assert!(!selector.allow_coord_fallback);
            }
            other => panic!("unexpected step: {:?}", other),
        }
        assert_eq!(
            m.steps[1].expect_package.as_deref(),
            Some("com.android.settings")
        );

        // Trajectory with ProbeSystem sets auto_complete = false (collect then LLM summarize)
        let probe_events = vec![make(HarnessEvent::ActionExecuted {
            step: 1,
            action: GuiAction::ProbeSystem {
                scope: "battery".into(),
            },
            ok: true,
            output: "soh=96%".into(),
            duration_ms: 40,
        })];
        let mp =
            crystallize_macro_from_events(&probe_events, Some("s2".into()), "电池体检").unwrap();
        assert!(!mp.auto_complete);
        assert_eq!(mp.steps.len(), 1);
    }
}
