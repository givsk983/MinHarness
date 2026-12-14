use crate::cron::resolve_tz_offset_secs;
use crate::store::{RunBlock, ScheduledJob, TriggerType};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::sync::Mutex;

pub const SELF_PACKAGE_NAME: &str = "com.minharness.app";

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum SentinelEvent {
    Notification {
        package: String,
        #[serde(default)]
        title: String,
        #[serde(default)]
        text: String,
        #[serde(default)]
        key: Option<String>,
        #[serde(default)]
        posted_at_ms: i64,
    },
    Battery {
        level: u8,
        charging: bool,
        #[serde(default)]
        status: String,
        #[serde(default)]
        temp_c: Option<f32>,
    },
    Usb {
        action: String,
        #[serde(default)]
        vendor_id: Option<String>,
        #[serde(default)]
        product_id: Option<String>,
        #[serde(default)]
        product: Option<String>,
        #[serde(default)]
        devpath: Option<String>,
    },
    Wifi {
        connected: bool,
        #[serde(default)]
        ssid: Option<String>,
        #[serde(default)]
        bssid: Option<String>,
    },
}

impl SentinelEvent {
    pub fn trigger_type(&self) -> TriggerType {
        match self {
            Self::Notification { .. } => TriggerType::Notification,
            Self::Battery { .. } => TriggerType::Battery,
            Self::Usb { .. } => TriggerType::Usb,
            Self::Wifi { .. } => TriggerType::Wifi,
        }
    }

    pub fn dedup_key(&self) -> String {
        match self {
            Self::Notification {
                package,
                title,
                text,
                key,
                ..
            } => {
                if let Some(k) = key.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
                    format!("notif:{}:{}", package.to_ascii_lowercase(), k)
                } else {
                    let text = text.trim();
                    format!(
                        "notif:{}:{}:{}",
                        package.to_ascii_lowercase(),
                        title.trim(),
                        &text[..text.floor_char_boundary(48)]
                    )
                }
            }
            Self::Battery {
                level, charging, ..
            } => format!("bat:{}:{}", charging, level / 5),
            Self::Usb {
                action,
                vendor_id,
                product_id,
                devpath,
                ..
            } => format!(
                "usb:{}:{}:{}:{}",
                action.to_ascii_lowercase(),
                vendor_id.as_deref().unwrap_or(""),
                product_id.as_deref().unwrap_or(""),
                devpath.as_deref().unwrap_or("")
            ),
            Self::Wifi {
                connected, ssid, ..
            } => format!(
                "wifi:{}:{}",
                connected,
                ssid.as_deref().unwrap_or("").trim().to_ascii_lowercase()
            ),
        }
    }

    pub fn describe(&self) -> String {
        match self {
            Self::Notification {
                package,
                title,
                text,
                ..
            } => format!(
                "[Notification from {}] {} — {}",
                package,
                title.trim(),
                text.trim()
            ),
            Self::Battery {
                level,
                charging,
                status,
                temp_c,
            } => format!(
                "[Battery] level={}% charging={} status={} temp={}",
                level,
                charging,
                if status.is_empty() { "unknown" } else { status },
                temp_c
                    .map(|t| format!("{:.1}C", t))
                    .unwrap_or_else(|| "n/a".into())
            ),
            Self::Usb {
                action,
                vendor_id,
                product_id,
                product,
                ..
            } => format!(
                "[USB {}] vid={} pid={} product={}",
                action,
                vendor_id.as_deref().unwrap_or("-"),
                product_id.as_deref().unwrap_or("-"),
                product.as_deref().unwrap_or("-")
            ),
            Self::Wifi {
                connected,
                ssid,
                bssid,
            } => format!(
                "[Wi-Fi {}] ssid={} bssid={}",
                if *connected {
                    "connected"
                } else {
                    "disconnected"
                },
                ssid.as_deref().unwrap_or("-"),
                bssid.as_deref().unwrap_or("-")
            ),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct EventRule {
    pub packages: Vec<String>,
    pub keywords: Vec<String>,
    pub exclude_keywords: Vec<String>,
    pub battery_below: Option<u8>,
    pub battery_above: Option<u8>,
    pub temp_above_c: Option<f32>,
    pub charging: Option<bool>,
    pub usb_action: Option<String>,
    pub usb_vendor_id: Option<String>,
    pub usb_product_id: Option<String>,
    pub usb_product_contains: Option<String>,
    pub wifi_ssid: Option<String>,
    /// `"connected"` or `"disconnected"`
    pub wifi_state: Option<String>,
}

impl EventRule {
    pub fn matches(&self, event: &SentinelEvent) -> bool {
        match event {
            SentinelEvent::Notification {
                package,
                title,
                text,
                ..
            } => {
                if !self.packages.is_empty()
                    && !self
                        .packages
                        .iter()
                        .any(|p| pkg_matches(package, p.trim()))
                {
                    return false;
                }
                let hay = format!("{}\n{}", title, text).to_ascii_lowercase();
                if !self.exclude_keywords.is_empty()
                    && self
                        .exclude_keywords
                        .iter()
                        .filter(|k| !k.trim().is_empty())
                        .any(|k| hay.contains(&k.trim().to_ascii_lowercase()))
                {
                    return false;
                }
                if !self.keywords.is_empty()
                    && !self
                        .keywords
                        .iter()
                        .filter(|k| !k.trim().is_empty())
                        .any(|k| hay.contains(&k.trim().to_ascii_lowercase()))
                {
                    return false;
                }
                true
            }
            SentinelEvent::Battery {
                level,
                charging,
                temp_c,
                ..
            } => {
                if let Some(req) = self.charging {
                    if *charging != req {
                        return false;
                    }
                }
                if let Some(thresh) = self.battery_below {
                    if *level > thresh {
                        return false;
                    }
                }
                if let Some(thresh) = self.battery_above {
                    if *level < thresh {
                        return false;
                    }
                }
                if let Some(max_t) = self.temp_above_c {
                    let Some(cur_t) = temp_c else {
                        return false;
                    };
                    if *cur_t < max_t {
                        return false;
                    }
                }
                // Require at least one battery condition to prevent matching every 60s noise
                self.charging.is_some()
                    || self.battery_below.is_some()
                    || self.battery_above.is_some()
                    || self.temp_above_c.is_some()
            }
            SentinelEvent::Usb {
                action,
                vendor_id,
                product_id,
                product,
                ..
            } => {
                if let Some(req) = self.usb_action.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
                    if !action.eq_ignore_ascii_case(req) {
                        return false;
                    }
                }
                if let Some(vid) = self
                    .usb_vendor_id
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                {
                    if !vendor_id
                        .as_deref()
                        .is_some_and(|v| v.eq_ignore_ascii_case(vid))
                    {
                        return false;
                    }
                }
                if let Some(pid) = self
                    .usb_product_id
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                {
                    if !product_id
                        .as_deref()
                        .is_some_and(|v| v.eq_ignore_ascii_case(pid))
                    {
                        return false;
                    }
                }
                if let Some(sub) = self
                    .usb_product_contains
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                {
                    if !product
                        .as_deref()
                        .is_some_and(|p| p.to_ascii_lowercase().contains(&sub.to_ascii_lowercase()))
                    {
                        return false;
                    }
                }
                true
            }
            SentinelEvent::Wifi { connected, ssid, .. } => {
                if let Some(st) = self
                    .wifi_state
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                {
                    let want_conn = matches!(
                        st.to_ascii_lowercase().as_str(),
                        "connected" | "up" | "true" | "enter"
                    );
                    if *connected != want_conn {
                        return false;
                    }
                }
                if let Some(want_ssid) = self
                    .wifi_ssid
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                {
                    if !ssid
                        .as_deref()
                        .is_some_and(|s| s.trim_matches('"').eq_ignore_ascii_case(want_ssid))
                    {
                        return false;
                    }
                }
                true
            }
        }
    }
}

fn pkg_matches(actual: &str, pattern: &str) -> bool {
    let a = actual.trim().to_ascii_lowercase();
    let p = pattern.trim().to_ascii_lowercase();
    if p.is_empty() {
        return false;
    }
    if let Some(prefix) = p.strip_suffix(".*") {
        a == prefix || a.starts_with(&format!("{}.", prefix))
    } else if let Some(prefix) = p.strip_suffix('*') {
        a.starts_with(prefix)
    } else {
        a == p
    }
}

#[derive(Debug, Clone)]
pub struct SentinelMatch {
    pub job: ScheduledJob,
    pub context_summary: String,
}

#[derive(Debug, Clone, Default)]
pub struct SentinelEvalReport {
    pub matched: Vec<SentinelMatch>,
    pub dropped_reason: Option<String>,
    pub skipped_guards: Vec<String>,
}

#[derive(Default)]
pub struct SentinelEvaluator {
    dedup_seen: Mutex<HashMap<String, DateTime<Utc>>>,
}

impl SentinelEvaluator {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn evaluate(
        &self,
        jobs: &[ScheduledJob],
        event: &SentinelEvent,
        privacy_blocked_packages: &[String],
        now_utc: DateTime<Utc>,
    ) -> SentinelEvalReport {
        self.evaluate_with_tz(jobs, event, privacy_blocked_packages, now_utc, None)
    }

    pub fn evaluate_with_tz(
        &self,
        jobs: &[ScheduledJob],
        event: &SentinelEvent,
        privacy_blocked_packages: &[String],
        now_utc: DateTime<Utc>,
        default_tz_override: Option<i32>,
    ) -> SentinelEvalReport {
        let mut report = SentinelEvalReport::default();

        // Hard anti-loop and privacy boundary for notifications
        if let SentinelEvent::Notification { ref package, .. } = event {
            if pkg_matches(package, SELF_PACKAGE_NAME) {
                report.dropped_reason = Some(format!(
                    "anti_loop: ignored self notification from {}",
                    SELF_PACKAGE_NAME
                ));
                return report;
            }
            if privacy_blocked_packages
                .iter()
                .any(|p| pkg_matches(package, p))
            {
                report.dropped_reason = Some(format!(
                    "privacy_blocked_package: blocked notification from {}",
                    package
                ));
                return report;
            }
        }

        let target_type = event.trigger_type();
        let ev_dedup = event.dedup_key();
        let desc = event.describe();

        for job in jobs {
            if !job.enabled || job.trigger_type != target_type {
                continue;
            }
            let rule: EventRule = job
                .event_rule_json
                .as_deref()
                .filter(|s| !s.trim().is_empty())
                .and_then(|s| serde_json::from_str(s).ok())
                .unwrap_or_default();
            if !rule.matches(event) {
                continue;
            }

            let tz_offset = default_tz_override.or_else(|| resolve_tz_offset_secs(job.timezone.as_deref()));
            if let Err(block) = job.next_run_count(now_utc, tz_offset) {
                let reason = match block {
                    RunBlock::QuietHours => "quiet_hours",
                    RunBlock::DailyCap => "daily_cap_reached",
                    RunBlock::Cooldown => "cooldown",
                };
                report.skipped_guards.push(format!("{}:{}", job.id, reason));
                continue;
            }

            // Per-job + event key deduplication window
            let dedup_cache_key = format!("{}:{}", job.id, ev_dedup);
            let dedup_window_secs = (job.cooldown_secs.max(60)) as i64;
            {
                let mut map = self.dedup_seen.lock().unwrap();
                if map.len() >= 512 {
                    map.retain(|_, ts| (now_utc - *ts).num_seconds() < 3600);
                    if map.len() >= 512 {
                        map.clear();
                    }
                }
                if let Some(prev_ts) = map.get(&dedup_cache_key) {
                    if (now_utc - *prev_ts).num_seconds() < dedup_window_secs {
                        report.skipped_guards.push(format!("{}:dedup", job.id));
                        continue;
                    }
                }
                map.insert(dedup_cache_key, now_utc);
            }

            report.matched.push(SentinelMatch {
                job: job.clone(),
                context_summary: desc.clone(),
            });
        }

        report
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cron::MissedPolicy;
    use chrono::TimeZone;

    #[test]
    fn m1_notification_dedup_keeps_complete_utf8_prefix() {
        let key_for = |text: &str, key: Option<&str>| {
            let mut value = serde_json::json!({
                "kind": "notification", "package": "Com.Test", "title": " 标题 ", "text": text
            });
            if let Some(key) = key {
                value["key"] = key.into();
            }
            serde_json::from_value::<SentinelEvent>(value).unwrap().dedup_key()
        };
        for (prefix, suffix) in [
            (String::new(), ""),
            ("短🚀".to_string(), ""),
            ("中".repeat(16), "extra"),
            ("a".repeat(48), "b"),
            ("a".repeat(47), "中英"),
            ("中".repeat(15), "🚀消息"),
        ] {
            let text = format!("  {prefix}{suffix}  ");
            let expected = format!("notif:com.test:标题:{prefix}");
            for key in [None, Some(""), Some("  ")] {
                assert_eq!(key_for(&text, key), expected);
            }
            assert_eq!(key_for(&text, Some(" id ")), "notif:com.test:id");
        }
    }

    fn sample_job(id: &str, trigger_type: TriggerType, rule: EventRule) -> ScheduledJob {
        ScheduledJob {
            id: id.to_string(),
            name: id.to_string(),
            enabled: true,
            trigger_type,
            cron_expr: None,
            timezone: Some("UTC".to_string()),
            missed_policy: MissedPolicy::Skip,
            event_rule_json: Some(serde_json::to_string(&rule).unwrap()),
            prompt: "Handle event".to_string(),
            profile: "assistant".to_string(),
            display_target: "virtual".to_string(),
            policy_mode: "safe_gui".to_string(),
            cooldown_secs: 120,
            quiet_hours: None,
            max_runs_per_day: 5,
            max_prompt_tokens: 40_000,
            approval_timeout_secs: 90,
            next_run_at: None,
            last_run_at: None,
            last_status: None,
            runs_today: 0,
            runs_today_date: None,
            created_at: Utc::now(),
            updated_at: Utc::now(),
        }
    }

    #[test]
    fn anti_loop_and_privacy_blocked_notifications_drop_at_zero_tokens() {
        let eval = SentinelEvaluator::new();
        let mut any_notif = sample_job(
            "j1",
            TriggerType::Notification,
            EventRule {
                keywords: vec!["验证码".into(), "余额".into()],
                ..Default::default()
            },
        );
        any_notif.cooldown_secs = 60;

        let privacy = vec!["com.icbc".to_string(), "com.mybank.*".to_string()];
        let now = Utc.with_ymd_and_hms(2026, 12, 7, 10, 0, 0).unwrap();

        // Self notification must always be dropped
        let self_ev = SentinelEvent::Notification {
            package: "com.minharness.app".into(),
            title: "MinHarness".into(),
            text: "您的验证码已完成".into(),
            key: Some("1".into()),
            posted_at_ms: 0,
        };
        let r_self = eval.evaluate_with_tz(&[any_notif.clone()], &self_ev, &privacy, now, Some(0));
        assert!(r_self.matched.is_empty());
        assert!(r_self
            .dropped_reason
            .as_deref()
            .unwrap()
            .contains("anti_loop"));

        // Privacy-blocked banking app notification must never match
        let bank_ev = SentinelEvent::Notification {
            package: "com.mybank.mobile".into(),
            title: "银行通知".into(),
            text: "账户余额变动 验证码 123456".into(),
            key: Some("2".into()),
            posted_at_ms: 0,
        };
        let r_bank = eval.evaluate_with_tz(&[any_notif.clone()], &bank_ev, &privacy, now, Some(0));
        assert!(r_bank.matched.is_empty());
        assert!(r_bank
            .dropped_reason
            .as_deref()
            .unwrap()
            .contains("privacy_blocked"));
    }

    #[test]
    fn enforces_cooldown_dedup_quiet_hours_daily_cap_and_battery_usb_wifi() {
        let eval = SentinelEvaluator::new();
        let now = Utc.with_ymd_and_hms(2026, 12, 7, 14, 0, 0).unwrap();

        let mut notif_job = sample_job(
            "pkg_arrived",
            TriggerType::Notification,
            EventRule {
                packages: vec!["com.sankuai.meituan".into()],
                keywords: vec!["快递".into(), "取件码".into()],
                exclude_keywords: vec!["广告".into()],
                ..Default::default()
            },
        );
        let ev_ad = SentinelEvent::Notification {
            package: "com.sankuai.meituan".into(),
            title: "广告优惠".into(),
            text: "快递补贴广告".into(),
            key: Some("k0".into()),
            posted_at_ms: 0,
        };
        assert!(eval
            .evaluate_with_tz(&[notif_job.clone()], &ev_ad, &[], now, Some(0))
            .matched
            .is_empty());

        let ev_ok = SentinelEvent::Notification {
            package: "com.sankuai.meituan".into(),
            title: "驿站提醒".into(),
            text: "快递已到柜，取件码 88-1234".into(),
            key: Some("k1".into()),
            posted_at_ms: 0,
        };
        assert_eq!(
            eval.evaluate_with_tz(&[notif_job.clone()], &ev_ok, &[], now, Some(0))
                .matched
                .len(),
            1
        );
        // Immediate duplicate within cooldown/dedup is suppressed
        let r_dup = eval.evaluate_with_tz(&[notif_job.clone()], &ev_ok, &[], now, Some(0));
        assert!(r_dup.matched.is_empty());
        assert!(r_dup.skipped_guards.iter().any(|g| g.contains("dedup")));

        // Quiet hours blocks firing
        notif_job.quiet_hours = Some("13:00-15:00".into());
        let ev_ok2 = SentinelEvent::Notification {
            package: "com.sankuai.meituan".into(),
            title: "驿站提醒".into(),
            text: "快递已到柜，取件码 88-1234".into(),
            key: Some("k2".into()),
            posted_at_ms: 0,
        };
        let r_quiet = eval.evaluate_with_tz(&[notif_job.clone()], &ev_ok2, &[], now, Some(0));
        assert!(r_quiet.matched.is_empty());
        assert!(r_quiet.skipped_guards.iter().any(|g| g.contains("quiet_hours")));

        // Daily cap blocks firing even outside quiet hours
        notif_job.quiet_hours = None;
        notif_job.runs_today = 5;
        notif_job.runs_today_date = Some("2026-12-07".into());
        let ev_ok3 = SentinelEvent::Notification {
            package: "com.sankuai.meituan".into(),
            title: "驿站提醒".into(),
            text: "快递已到柜，取件码 88-1234".into(),
            key: Some("k3".into()),
            posted_at_ms: 0,
        };
        let r_cap = eval.evaluate_with_tz(&[notif_job], &ev_ok3, &[], now, Some(0));
        assert!(r_cap.matched.is_empty());
        assert!(r_cap.skipped_guards.iter().any(|g| g.contains("daily_cap")));

        // Battery, USB, Wi-Fi predicates
        let bat_job = sample_job(
            "low_bat",
            TriggerType::Battery,
            EventRule {
                battery_below: Some(15),
                charging: Some(false),
                ..Default::default()
            },
        );
        let usb_job = sample_job(
            "usb_add",
            TriggerType::Usb,
            EventRule {
                usb_action: Some("add".into()),
                usb_product_contains: Some("YubiKey".into()),
                ..Default::default()
            },
        );
        let wifi_job = sample_job(
            "home_wifi",
            TriggerType::Wifi,
            EventRule {
                wifi_state: Some("connected".into()),
                wifi_ssid: Some("Home5G".into()),
                ..Default::default()
            },
        );
        let jobs = vec![bat_job, usb_job, wifi_job];
        assert_eq!(
            eval.evaluate_with_tz(
                &jobs,
                &SentinelEvent::Battery {
                    level: 12,
                    charging: false,
                    status: "Discharging".into(),
                    temp_c: Some(33.5),
                },
                &[],
                now,
                Some(0),
            )
            .matched
            .len(),
            1
        );
        assert_eq!(
            eval.evaluate_with_tz(
                &jobs,
                &SentinelEvent::Usb {
                    action: "add".into(),
                    vendor_id: Some("1050".into()),
                    product_id: Some("0407".into()),
                    product: Some("YubiKey OTP+FIDO".into()),
                    devpath: Some("/devices/usb1".into()),
                },
                &[],
                now,
                Some(0),
            )
            .matched
            .len(),
            1
        );
        assert_eq!(
            eval.evaluate_with_tz(
                &jobs,
                &SentinelEvent::Wifi {
                    connected: true,
                    ssid: Some("\"Home5G\"".into()),
                    bssid: None,
                },
                &[],
                now,
                Some(0),
            )
            .matched
            .len(),
            1
        );
    }

    #[test]
    fn m6_notification_wildcard_package_and_case_insensitive_keywords() {
        let eval = SentinelEvaluator::new();
        let now = Utc.with_ymd_and_hms(2026, 12, 7, 11, 0, 0).unwrap();
        let mut job = sample_job(
            "shop_watch",
            TriggerType::Notification,
            EventRule {
                packages: vec!["com.shop.*".into(), "org.mail*".into()],
                keywords: vec!["Invoice".into(), "SHIPPED".into()],
                exclude_keywords: vec!["spam".into()],
                ..Default::default()
            },
        );
        job.cooldown_secs = 60;

        let ev_subpkg = SentinelEvent::Notification {
            package: "com.shop.orders".into(),
            title: "Order Update".into(),
            text: "Your package has been shipped today".into(),
            key: Some("o1".into()),
            posted_at_ms: 0,
        };
        assert_eq!(
            eval.evaluate_with_tz(&[job.clone()], &ev_subpkg, &[], now, Some(0))
                .matched
                .len(),
            1
        );

        let ev_prefix = SentinelEvent::Notification {
            package: "org.mailbox.client".into(),
            title: "Monthly invoice ready".into(),
            text: "Please check".into(),
            key: Some("o2".into()),
            posted_at_ms: 0,
        };
        assert_eq!(
            eval.evaluate_with_tz(&[job], &ev_prefix, &[], now, Some(0))
                .matched
                .len(),
            1
        );
    }

    #[test]
    fn m6_battery_thermal_trigger_and_empty_rule_rejects_noise() {
        let eval = SentinelEvaluator::new();
        let now = Utc.with_ymd_and_hms(2026, 12, 7, 12, 0, 0).unwrap();
        let thermal_job = sample_job(
            "thermal_watch",
            TriggerType::Battery,
            EventRule {
                temp_above_c: Some(42.0),
                ..Default::default()
            },
        );
        let empty_bat_job = sample_job("empty_bat", TriggerType::Battery, EventRule::default());

        let ev_hot = SentinelEvent::Battery {
            level: 65,
            charging: true,
            status: "Charging".into(),
            temp_c: Some(43.2),
        };
        let r_hot = eval.evaluate_with_tz(
            &[thermal_job.clone(), empty_bat_job.clone()],
            &ev_hot,
            &[],
            now,
            Some(0),
        );
        assert_eq!(r_hot.matched.len(), 1);
        assert_eq!(r_hot.matched[0].job.id, "thermal_watch");

        // Missing temperature must not trigger temp_above_c rule
        let ev_no_temp = SentinelEvent::Battery {
            level: 65,
            charging: true,
            status: "Charging".into(),
            temp_c: None,
        };
        assert!(eval
            .evaluate_with_tz(&[thermal_job, empty_bat_job], &ev_no_temp, &[], now, Some(0))
            .matched
            .is_empty());
    }

    #[test]
    fn m6_usb_vendor_product_id_matching_and_cooldown_guard() {
        let eval = SentinelEvaluator::new();
        let now = Utc.with_ymd_and_hms(2026, 12, 7, 13, 0, 0).unwrap();
        let mut usb_job = sample_job(
            "usb_vid_pid",
            TriggerType::Usb,
            EventRule {
                usb_action: Some("ADD".into()),
                usb_vendor_id: Some("1050".into()),
                usb_product_id: Some("0407".into()),
                ..Default::default()
            },
        );
        usb_job.cooldown_secs = 300;
        usb_job.last_run_at = Some(now - chrono::Duration::seconds(100));

        let ev = SentinelEvent::Usb {
            action: "add".into(),
            vendor_id: Some("1050".into()),
            product_id: Some("0407".into()),
            product: None,
            devpath: Some("/devices/usb2".into()),
        };
        // Blocked while inside 300s cooldown window
        let r_cd = eval.evaluate_with_tz(&[usb_job.clone()], &ev, &[], now, Some(0));
        assert!(r_cd.matched.is_empty());
        assert!(r_cd.skipped_guards.iter().any(|g| g == "usb_vid_pid:cooldown"));

        // Matches once cooldown has elapsed
        usb_job.last_run_at = Some(now - chrono::Duration::seconds(301));
        let r_ok = eval.evaluate_with_tz(&[usb_job], &ev, &[], now, Some(0));
        assert_eq!(r_ok.matched.len(), 1);
    }

    #[test]
    fn m6_wifi_disconnect_matching_and_disabled_job_ignored() {
        let eval = SentinelEvaluator::new();
        let now = Utc.with_ymd_and_hms(2026, 12, 7, 15, 0, 0).unwrap();
        let leave_job = sample_job(
            "leave_office",
            TriggerType::Wifi,
            EventRule {
                wifi_state: Some("disconnected".into()),
                wifi_ssid: Some("OfficeCorp".into()),
                ..Default::default()
            },
        );
        let mut disabled_job = sample_job(
            "disabled_wifi",
            TriggerType::Wifi,
            EventRule {
                wifi_state: Some("disconnected".into()),
                ..Default::default()
            },
        );
        disabled_job.enabled = false;

        let ev_conn = SentinelEvent::Wifi {
            connected: true,
            ssid: Some("OfficeCorp".into()),
            bssid: None,
        };
        assert!(eval
            .evaluate_with_tz(&[leave_job.clone(), disabled_job.clone()], &ev_conn, &[], now, Some(0))
            .matched
            .is_empty());

        let ev_disc = SentinelEvent::Wifi {
            connected: false,
            ssid: Some("OfficeCorp".into()),
            bssid: None,
        };
        let res = eval.evaluate_with_tz(&[leave_job, disabled_job], &ev_disc, &[], now, Some(0));
        assert_eq!(res.matched.len(), 1);
        assert_eq!(res.matched[0].job.id, "leave_office");
    }
}
