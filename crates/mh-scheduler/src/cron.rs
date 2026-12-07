use anyhow::{anyhow, Result};
use chrono::{DateTime, Datelike, Duration, FixedOffset, Local, NaiveDate, NaiveTime, TimeZone, Timelike, Utc};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum MissedPolicy {
    #[default]
    Skip,
    CatchUpOnce,
}

impl MissedPolicy {
    pub fn parse(raw: Option<&str>) -> Self {
        match raw.unwrap_or("skip").trim().to_ascii_lowercase().as_str() {
            "catch_up_once" | "catch-up-once" | "catchup" => Self::CatchUpOnce,
            _ => Self::Skip,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Skip => "skip",
            Self::CatchUpOnce => "catch_up_once",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CronSchedule {
    minutes: Vec<u32>,
    hours: Vec<u32>,
    days_of_month: Vec<u32>,
    months: Vec<u32>,
    days_of_week: Vec<u32>,
    dom_restricted: bool,
    dow_restricted: bool,
}

impl CronSchedule {
    /// Parse a standard 5-field cron expression: `minute hour day_of_month month day_of_week`
    /// plus common shorthands (`@hourly`, `@daily`, `@weekly`).
    pub fn parse(raw: &str) -> Result<Self> {
        let trimmed = raw.trim();
        let normalized = match trimmed.to_ascii_lowercase().as_str() {
            "@hourly" => "0 * * * *",
            "@daily" | "@midnight" => "0 0 * * *",
            "@weekly" => "0 0 * * 0",
            "@monthly" => "0 0 1 * *",
            _ => trimmed,
        };
        let parts: Vec<&str> = normalized.split_whitespace().collect();
        if parts.len() != 5 {
            return Err(anyhow!(
                "invalid cron expression '{}': expected 5 fields (min hour dom month dow)",
                raw
            ));
        }
        let (minutes, _) = parse_field(parts[0], 0, 59, false)?;
        let (hours, _) = parse_field(parts[1], 0, 23, false)?;
        let (days_of_month, dom_restricted) = parse_field(parts[2], 1, 31, false)?;
        let (months, _) = parse_field(parts[3], 1, 12, false)?;
        let (days_of_week, dow_restricted) = parse_field(parts[4], 0, 7, true)?;

        Ok(Self {
            minutes,
            hours,
            days_of_month,
            months,
            days_of_week,
            dom_restricted,
            dow_restricted,
        })
    }

    fn matches_day(&self, date: NaiveDate) -> bool {
        let dom = date.day();
        let dow = date.weekday().num_days_from_sunday(); // 0=Sun..6=Sat
        let dom_hit = self.days_of_month.binary_search(&dom).is_ok();
        let dow_hit = self.days_of_week.binary_search(&dow).is_ok();
        match (self.dom_restricted, self.dow_restricted) {
            (true, true) => dom_hit || dow_hit, // Standard Vixie OR semantics
            (true, false) => dom_hit,
            (false, true) => dow_hit,
            (false, false) => true,
        }
    }

    /// Compute the earliest occurrence strictly after `after_utc`, evaluated in the
    /// specified fixed timezone offset or system local timezone when `tz_offset_secs` is `None`.
    pub fn next_after(
        &self,
        after_utc: DateTime<Utc>,
        tz_offset_secs: Option<i32>,
    ) -> Option<DateTime<Utc>> {
        // Start searching from the next whole minute
        let start_utc = after_utc + Duration::minutes(1);
        let base_local = utc_to_fixed(start_utc, tz_offset_secs);
        let mut date = base_local.date_naive();
        let start_hour = base_local.hour();
        let start_min = base_local.minute();

        // Scan up to ~4 years (handles leap-year Feb 29 cleanly)
        for day_idx in 0..(366 * 4) {
            let month = date.month();
            if self.months.binary_search(&month).is_err() {
                date = date.succ_opt()?;
                continue;
            }
            if !self.matches_day(date) {
                date = date.succ_opt()?;
                continue;
            }

            let min_hour = if day_idx == 0 { start_hour } else { 0 };
            for &hour in &self.hours {
                if hour < min_hour {
                    continue;
                }
                let min_minute = if day_idx == 0 && hour == start_hour {
                    start_min
                } else {
                    0
                };
                for &minute in &self.minutes {
                    if minute < min_minute {
                        continue;
                    }
                    if let Some(utc_dt) = resolve_local_or_fixed(date, hour, minute, tz_offset_secs)
                    {
                        if utc_dt > after_utc {
                            return Some(utc_dt);
                        }
                    }
                }
            }
            date = date.succ_opt()?;
        }
        None
    }
}

fn parse_field(field: &str, min_v: u32, max_v: u32, is_dow: bool) -> Result<(Vec<u32>, bool)> {
    let f = field.trim();
    if f.is_empty() {
        return Err(anyhow!("empty cron field"));
    }
    let restricted = f != "*";
    let mut set = BTreeSet::new();

    for part in f.split(',') {
        let p = part.trim();
        if p.is_empty() {
            return Err(anyhow!("empty item in cron field '{}'", field));
        }
        let (range_part, step) = if let Some((lhs, step_str)) = p.split_once('/') {
            let s: u32 = step_str
                .trim()
                .parse()
                .map_err(|_| anyhow!("invalid cron step '{}' in '{}'", step_str, field))?;
            if s == 0 {
                return Err(anyhow!("cron step cannot be 0 in '{}'", field));
            }
            (lhs.trim(), s)
        } else {
            (p, 1)
        };

        let (start, end) = if range_part == "*" {
            (min_v, max_v)
        } else if let Some((a, b)) = range_part.split_once('-') {
            let sa = parse_cron_atom(a.trim(), min_v, max_v, is_dow)?;
            let sb = parse_cron_atom(b.trim(), min_v, max_v, is_dow)?;
            if sa > sb {
                return Err(anyhow!("descending cron range '{}' in '{}'", range_part, field));
            }
            (sa, sb)
        } else {
            let single = parse_cron_atom(range_part, min_v, max_v, is_dow)?;
            if p.contains('/') {
                (single, max_v)
            } else {
                (single, single)
            }
        };

        let mut cur = start;
        while cur <= end {
            let normalized = if is_dow && cur == 7 { 0 } else { cur };
            set.insert(normalized);
            match cur.checked_add(step) {
                Some(n) => cur = n,
                None => break,
            }
        }
    }

    if set.is_empty() {
        return Err(anyhow!("cron field '{}' matched no values", field));
    }
    Ok((set.into_iter().collect(), restricted))
}

fn parse_cron_atom(raw: &str, min_v: u32, max_v: u32, is_dow: bool) -> Result<u32> {
    let val: u32 = if is_dow {
        match raw.to_ascii_lowercase().as_str() {
            "sun" => 0,
            "mon" => 1,
            "tue" => 2,
            "wed" => 3,
            "thu" => 4,
            "fri" => 5,
            "sat" => 6,
            _ => raw
                .parse()
                .map_err(|_| anyhow!("invalid dow token '{}'", raw))?,
        }
    } else {
        raw.parse()
            .map_err(|_| anyhow!("invalid cron number '{}'", raw))?
    };
    if val < min_v || val > max_v {
        return Err(anyhow!(
            "cron value {} out of range [{}..{}]",
            val,
            min_v,
            max_v
        ));
    }
    Ok(val)
}

/// Evaluate whether a scheduled run at `scheduled_next` should fire at `now_utc`,
/// applying missed-run policy when delayed beyond a 90s on-time grace window.
pub fn evaluate_due_schedule(
    scheduled_next: DateTime<Utc>,
    now_utc: DateTime<Utc>,
    missed_policy: MissedPolicy,
    schedule: &CronSchedule,
    tz_offset_secs: Option<i32>,
) -> (bool, Option<DateTime<Utc>>) {
    if now_utc < scheduled_next {
        return (false, Some(scheduled_next));
    }
    let delay = now_utc - scheduled_next;
    let next_future = schedule.next_after(now_utc, tz_offset_secs);
    if delay <= Duration::seconds(90) {
        (true, next_future)
    } else {
        match missed_policy {
            MissedPolicy::Skip => (false, next_future),
            MissedPolicy::CatchUpOnce => (true, next_future),
        }
    }
}

/// Parse optional timezone hint (`"UTC"`, `"+08:00"`, `"-05:00"`, `"local"` / empty -> `None`).
pub fn resolve_tz_offset_secs(tz: Option<&str>) -> Option<i32> {
    let raw = tz?.trim();
    if raw.is_empty() || raw.eq_ignore_ascii_case("local") {
        return None;
    }
    if raw.eq_ignore_ascii_case("utc") || raw.eq_ignore_ascii_case("z") {
        return Some(0);
    }
    if raw.eq_ignore_ascii_case("asia/shanghai")
        || raw.eq_ignore_ascii_case("asia/chongqing")
        || raw.eq_ignore_ascii_case("cst")
    {
        return Some(8 * 3600);
    }
    if let Ok(fo) = raw.parse::<FixedOffset>() {
        return Some(fo.local_minus_utc());
    }
    None
}

pub fn utc_to_fixed(utc: DateTime<Utc>, tz_offset_secs: Option<i32>) -> DateTime<FixedOffset> {
    match tz_offset_secs.and_then(FixedOffset::east_opt) {
        Some(fo) => utc.with_timezone(&fo),
        None => {
            let loc = utc.with_timezone(&Local);
            loc.fixed_offset()
        }
    }
}

fn resolve_local_or_fixed(
    date: NaiveDate,
    hour: u32,
    minute: u32,
    tz_offset_secs: Option<i32>,
) -> Option<DateTime<Utc>> {
    let t = NaiveTime::from_hms_opt(hour, minute, 0)?;
    let ndt = date.and_time(t);
    match tz_offset_secs.and_then(FixedOffset::east_opt) {
        Some(fo) => Some(fo.from_local_datetime(&ndt).earliest()?.with_timezone(&Utc)),
        None => Some(Local.from_local_datetime(&ndt).earliest()?.with_timezone(&Utc)),
    }
}

/// Returns true if `(local_hour, local_minute)` falls inside `spec` (`"HH:MM-HH:MM"`,
/// supporting overnight windows such as `"23:00-07:30"`).
pub fn in_quiet_hours(spec: Option<&str>, local_hour: u32, local_minute: u32) -> bool {
    let Some(raw) = spec.map(str::trim).filter(|s| !s.is_empty()) else {
        return false;
    };
    let Some((lhs, rhs)) = raw.split_once('-') else {
        return false;
    };
    let Some(start_m) = parse_hhmm(lhs) else {
        return false;
    };
    let Some(end_m) = parse_hhmm(rhs) else {
        return false;
    };
    if start_m == end_m {
        return false;
    }
    let cur = local_hour.min(23) * 60 + local_minute.min(59);
    if start_m < end_m {
        cur >= start_m && cur < end_m
    } else {
        // Wraps midnight, e.g. 23:00-07:30
        cur >= start_m || cur < end_m
    }
}

fn parse_hhmm(raw: &str) -> Option<u32> {
    let (h_str, m_str) = raw.trim().split_once(':')?;
    let h: u32 = h_str.trim().parse().ok()?;
    let m: u32 = m_str.trim().parse().ok()?;
    if h >= 24 || m >= 60 {
        return None;
    }
    Some(h * 60 + m)
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;

    #[test]
    fn parses_cron_steps_ranges_lists_and_day_boundaries() {
        let c = CronSchedule::parse("*/15 9-17 * * 1-5").unwrap();
        // Monday 2026-12-07 09:00 UTC -> next at 09:15 UTC
        let mon = Utc.with_ymd_and_hms(2026, 12, 7, 9, 0, 10).unwrap();
        let next = c.next_after(mon, Some(0)).unwrap();
        assert_eq!(next, Utc.with_ymd_and_hms(2026, 12, 7, 9, 15, 0).unwrap());

        // Friday 2026-12-11 17:45 UTC -> skips weekend to Monday 2026-12-14 09:00 UTC
        let fri_end = Utc.with_ymd_and_hms(2026, 12, 11, 17, 45, 0).unwrap();
        let next_mon = c.next_after(fri_end, Some(0)).unwrap();
        assert_eq!(
            next_mon,
            Utc.with_ymd_and_hms(2026, 12, 14, 9, 0, 0).unwrap()
        );

        // Sunday alias 7 == 0 and DOM/DOW OR semantics
        let sun = CronSchedule::parse("0 8 15 * 7").unwrap();
        let dec5_sat = Utc.with_ymd_and_hms(2026, 12, 5, 20, 0, 0).unwrap();
        let sun_hit = sun.next_after(dec5_sat, Some(0)).unwrap();
        assert_eq!(
            sun_hit,
            Utc.with_ymd_and_hms(2026, 12, 6, 8, 0, 0).unwrap()
        );

        // Cross month/year boundary
        let nye = CronSchedule::parse("5 0 1 1 *").unwrap();
        let dec31 = Utc.with_ymd_and_hms(2026, 12, 31, 23, 59, 0).unwrap();
        assert_eq!(
            nye.next_after(dec31, Some(0)).unwrap(),
            Utc.with_ymd_and_hms(2027, 1, 1, 0, 5, 0).unwrap()
        );

        // Invalid expressions fail cleanly
        assert!(CronSchedule::parse("*/0 * * * *").is_err());
        assert!(CronSchedule::parse("0 25 * * *").is_err());
        assert!(CronSchedule::parse("* * *").is_err());
    }

    #[test]
    fn evaluates_missed_policy_and_quiet_hours_correctly() {
        let sched = CronSchedule::parse("0 8 * * *").unwrap();
        let scheduled = Utc.with_ymd_and_hms(2026, 12, 7, 8, 0, 0).unwrap();

        // Within 90s grace window -> fires normally
        let on_time = Utc.with_ymd_and_hms(2026, 12, 7, 8, 0, 45).unwrap();
        let (fire_ok, next_ok) =
            evaluate_due_schedule(scheduled, on_time, MissedPolicy::Skip, &sched, Some(0));
        assert!(fire_ok);
        assert_eq!(
            next_ok.unwrap(),
            Utc.with_ymd_and_hms(2026, 12, 8, 8, 0, 0).unwrap()
        );

        // Missed by 2 hours: Skip advances without firing; CatchUpOnce fires once
        let late = Utc.with_ymd_and_hms(2026, 12, 7, 10, 0, 0).unwrap();
        let (fire_skip, next_skip) =
            evaluate_due_schedule(scheduled, late, MissedPolicy::Skip, &sched, Some(0));
        assert!(!fire_skip);
        assert_eq!(
            next_skip.unwrap(),
            Utc.with_ymd_and_hms(2026, 12, 8, 8, 0, 0).unwrap()
        );

        let (fire_catch, next_catch) =
            evaluate_due_schedule(scheduled, late, MissedPolicy::CatchUpOnce, &sched, Some(0));
        assert!(fire_catch);
        assert_eq!(
            next_catch.unwrap(),
            Utc.with_ymd_and_hms(2026, 12, 8, 8, 0, 0).unwrap()
        );

        // Quiet hours wrapping midnight vs same-day
        assert!(in_quiet_hours(Some("23:00-07:30"), 23, 30));
        assert!(in_quiet_hours(Some("23:00-07:30"), 6, 45));
        assert!(!in_quiet_hours(Some("23:00-07:30"), 7, 30));
        assert!(!in_quiet_hours(Some("23:00-07:30"), 14, 0));
        assert!(in_quiet_hours(Some("12:00-14:00"), 13, 15));
        assert!(!in_quiet_hours(Some("12:00-14:00"), 15, 0));
    }

    #[test]
    fn m6_parses_shorthands_and_named_weekdays() {
        let base = Utc.with_ymd_and_hms(2026, 12, 7, 10, 15, 0).unwrap(); // Monday
        let hourly = CronSchedule::parse("@hourly").unwrap();
        assert_eq!(
            hourly.next_after(base, Some(0)).unwrap(),
            Utc.with_ymd_and_hms(2026, 12, 7, 11, 0, 0).unwrap()
        );

        let daily = CronSchedule::parse("@daily").unwrap();
        let midnight = CronSchedule::parse("@midnight").unwrap();
        assert_eq!(daily, midnight);
        assert_eq!(
            daily.next_after(base, Some(0)).unwrap(),
            Utc.with_ymd_and_hms(2026, 12, 8, 0, 0, 0).unwrap()
        );

        let weekly = CronSchedule::parse("@weekly").unwrap();
        assert_eq!(
            weekly.next_after(base, Some(0)).unwrap(),
            Utc.with_ymd_and_hms(2026, 12, 13, 0, 0, 0).unwrap() // Next Sunday
        );

        let monthly = CronSchedule::parse("@monthly").unwrap();
        assert_eq!(
            monthly.next_after(base, Some(0)).unwrap(),
            Utc.with_ymd_and_hms(2027, 1, 1, 0, 0, 0).unwrap()
        );

        let workdays = CronSchedule::parse("30 9 * * mon-fri").unwrap();
        let fri_evening = Utc.with_ymd_and_hms(2026, 12, 11, 18, 0, 0).unwrap();
        assert_eq!(
            workdays.next_after(fri_evening, Some(0)).unwrap(),
            Utc.with_ymd_and_hms(2026, 12, 14, 9, 30, 0).unwrap()
        );

        let specific = CronSchedule::parse("0 12 * * sun,wed").unwrap();
        assert_eq!(
            specific.next_after(base, Some(0)).unwrap(),
            Utc.with_ymd_and_hms(2026, 12, 9, 12, 0, 0).unwrap()
        );

        assert!(CronSchedule::parse("0 9 * * 5-2").is_err());
        assert!(CronSchedule::parse("0 9 * 13 *").is_err());
    }

    #[test]
    fn m6_resolves_timezone_offsets_and_handles_leap_year_feb29() {
        assert_eq!(resolve_tz_offset_secs(Some("UTC")), Some(0));
        assert_eq!(resolve_tz_offset_secs(Some("z")), Some(0));
        assert_eq!(resolve_tz_offset_secs(Some("Asia/Shanghai")), Some(8 * 3600));
        assert_eq!(resolve_tz_offset_secs(Some("+08:00")), Some(8 * 3600));
        assert_eq!(resolve_tz_offset_secs(Some("-05:00")), Some(-5 * 3600));
        assert_eq!(resolve_tz_offset_secs(Some("local")), None);
        assert_eq!(resolve_tz_offset_secs(Some("   ")), None);
        assert_eq!(resolve_tz_offset_secs(None), None);

        // +08:00 timezone schedule fires 8 hours earlier in UTC
        let morning_cst = CronSchedule::parse("0 8 * * *").unwrap();
        let before = Utc.with_ymd_and_hms(2026, 12, 7, 7, 30, 0).unwrap(); // 15:30 CST
        assert_eq!(
            morning_cst.next_after(before, Some(8 * 3600)).unwrap(),
            Utc.with_ymd_and_hms(2026, 12, 8, 0, 0, 0).unwrap()
        );

        // Leap-year Feb 29 scan across multiple years
        let leap = CronSchedule::parse("0 0 29 2 *").unwrap();
        let after_2026 = Utc.with_ymd_and_hms(2026, 3, 1, 0, 0, 0).unwrap();
        assert_eq!(
            leap.next_after(after_2026, Some(0)).unwrap(),
            Utc.with_ymd_and_hms(2028, 2, 29, 0, 0, 0).unwrap()
        );
    }

    #[test]
    fn m6_evaluates_exact_90s_grace_boundary_and_future_not_due() {
        let sched = CronSchedule::parse("0 8 * * *").unwrap();
        let scheduled = Utc.with_ymd_and_hms(2026, 12, 7, 8, 0, 0).unwrap();

        // Early tick before scheduled time does not fire and keeps scheduled_next
        let early = Utc.with_ymd_and_hms(2026, 12, 7, 7, 59, 59).unwrap();
        let (fire_early, next_early) =
            evaluate_due_schedule(scheduled, early, MissedPolicy::CatchUpOnce, &sched, Some(0));
        assert!(!fire_early);
        assert_eq!(next_early, Some(scheduled));

        // Exactly +90s is within on-time grace window -> Skip still fires
        let at_90s = Utc.with_ymd_and_hms(2026, 12, 7, 8, 1, 30).unwrap();
        let (fire_90, _) =
            evaluate_due_schedule(scheduled, at_90s, MissedPolicy::Skip, &sched, Some(0));
        assert!(fire_90);

        // +91s exceeds 90s grace -> Skip drops, CatchUpOnce fires
        let at_91s = Utc.with_ymd_and_hms(2026, 12, 7, 8, 1, 31).unwrap();
        let (fire_skip, _) =
            evaluate_due_schedule(scheduled, at_91s, MissedPolicy::Skip, &sched, Some(0));
        assert!(!fire_skip);
        let (fire_catch, _) =
            evaluate_due_schedule(scheduled, at_91s, MissedPolicy::CatchUpOnce, &sched, Some(0));
        assert!(fire_catch);
    }

    #[test]
    fn m6_quiet_hours_rejects_malformed_and_equal_windows() {
        assert!(!in_quiet_hours(None, 23, 0));
        assert!(!in_quiet_hours(Some(""), 23, 0));
        assert!(!in_quiet_hours(Some("12:00-12:00"), 12, 0));
        assert!(!in_quiet_hours(Some("25:00-07:00"), 1, 0));
        assert!(!in_quiet_hours(Some("12:00"), 12, 0));
        assert!(!in_quiet_hours(Some("08:75-09:00"), 8, 30));
        assert!(in_quiet_hours(Some("00:00-23:59"), 0, 0));
        assert!(!in_quiet_hours(Some("00:00-23:59"), 23, 59));
    }
}
