//! Minimal 5-field cron parser and backup planner types (v0.2 foundation).
use chrono::{DateTime, Datelike, Duration, TimeZone, Timelike, Utc};
use serde::{Deserialize, Serialize};
use thiserror::Error;

#[derive(Debug, Error)]
pub enum SchedulerError {
    #[error("invalid cron expression: {0}")]
    InvalidCron(String),
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CronExpr {
    minute: Field,
    hour: Field,
    day: Field,
    month: Field,
    weekday: Field,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct Field {
    allowed: Vec<u32>,
    wildcard: bool,
}

fn parse_field(raw: &str, min: u32, max: u32) -> Result<Field, SchedulerError> {
    let mut allowed = Vec::new();
    let wildcard = raw == "*";
    for part in raw.split(',') {
        let part = part.trim();
        if part.is_empty() {
            return Err(SchedulerError::InvalidCron("empty field part".into()));
        }
        let (base, step) = if let Some((a, b)) = part.split_once('/') {
            (
                a,
                b.parse::<u32>()
                    .map_err(|_| SchedulerError::InvalidCron(part.into()))?,
            )
        } else {
            (part, 1)
        };
        if step == 0 {
            return Err(SchedulerError::InvalidCron("step must be > 0".into()));
        }
        let (start, end) = if base == "*" {
            (min, max)
        } else if let Some((a, b)) = base.split_once('-') {
            (
                a.parse()
                    .map_err(|_| SchedulerError::InvalidCron(part.into()))?,
                b.parse()
                    .map_err(|_| SchedulerError::InvalidCron(part.into()))?,
            )
        } else {
            let v: u32 = base
                .parse()
                .map_err(|_| SchedulerError::InvalidCron(part.into()))?;
            (v, v)
        };
        if start < min || end > max || start > end {
            return Err(SchedulerError::InvalidCron(format!("out of range: {part}")));
        }
        let mut v = start;
        while v <= end {
            allowed.push(v);
            v += step;
        }
    }
    allowed.sort_unstable();
    allowed.dedup();
    Ok(Field { allowed, wildcard })
}

impl CronExpr {
    pub fn parse(expr: &str) -> Result<Self, SchedulerError> {
        let parts: Vec<&str> = expr.split_whitespace().collect();
        if parts.len() != 5 {
            return Err(SchedulerError::InvalidCron("expected 5 fields".into()));
        }
        Ok(Self {
            minute: parse_field(parts[0], 0, 59)?,
            hour: parse_field(parts[1], 0, 23)?,
            day: parse_field(parts[2], 1, 31)?,
            month: parse_field(parts[3], 1, 12)?,
            weekday: parse_field(parts[4], 0, 6)?,
        })
    }
    pub fn matches(&self, dt: &DateTime<Utc>) -> bool {
        let wd = dt.weekday().num_days_from_sunday();
        self.minute.allowed.contains(&dt.minute())
            && self.hour.allowed.contains(&dt.hour())
            && self.month.allowed.contains(&dt.month())
            && (self.day.wildcard || self.day.allowed.contains(&dt.day()))
            && (self.weekday.wildcard || self.weekday.allowed.contains(&wd))
            && (self.day.wildcard
                || self.weekday.wildcard
                || (self.day.allowed.contains(&dt.day()) || self.weekday.allowed.contains(&wd)))
    }
    pub fn next_after(&self, after_ms: i64) -> Option<i64> {
        let mut dt = Utc.timestamp_millis_opt(after_ms).single()?;
        dt = dt.with_second(0)?.with_nanosecond(0)? + Duration::minutes(1);
        for _ in 0..(366 * 24 * 60) {
            if self.matches(&dt) {
                return Some(dt.timestamp_millis());
            }
            dt += Duration::minutes(1);
        }
        None
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum BackupTargetKind {
    Site,
    Database,
    Stack,
    PanelConfig,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BackupRetention {
    pub keep_last: Option<u32>,
    pub keep_days: Option<u32>,
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn parses_and_matches() {
        let c = CronExpr::parse("*/15 2 * * 1-5").unwrap();
        assert!(c.matches(&Utc.with_ymd_and_hms(2026, 12, 30, 2, 15, 0).unwrap()));
        assert!(!c.matches(&Utc.with_ymd_and_hms(2026, 12, 30, 2, 16, 0).unwrap()));
        assert!(CronExpr::parse("* * *").is_err());
        assert!(CronExpr::parse("60 * * * *").is_err());
        let next = c
            .next_after(
                Utc.with_ymd_and_hms(2026, 12, 30, 2, 16, 0)
                    .unwrap()
                    .timestamp_millis(),
            )
            .unwrap();
        assert_eq!(
            next,
            Utc.with_ymd_and_hms(2026, 12, 30, 2, 30, 0)
                .unwrap()
                .timestamp_millis()
        );
    }
}
