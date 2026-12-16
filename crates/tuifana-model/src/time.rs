//! Pure time-range representations, relative time parsing, and UTC formatting.
//!
//! No system clock is accessed here; callers always pass explicit `now_ms`.

use serde::{Deserialize, Serialize};

/// Inclusive-to-inclusive time range in Unix epoch milliseconds.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct TimeRange {
    pub from_ms: i64,
    pub to_ms: i64,
}

impl TimeRange {
    #[must_use]
    pub const fn new(from_ms: i64, to_ms: i64) -> Self {
        if from_ms <= to_ms {
            Self { from_ms, to_ms }
        } else {
            Self {
                from_ms: to_ms,
                to_ms: from_ms,
            }
        }
    }

    #[must_use]
    pub fn duration_ms(self) -> i64 {
        self.to_ms.saturating_sub(self.from_ms).max(0)
    }

    /// Zoom around a fractional anchor `anchor` in `0.0..=1.0` by `factor`
    /// (`factor < 1.0` zooms in, `factor > 1.0` zooms out).
    #[must_use]
    pub fn zoom(self, anchor: f64, factor: f64) -> Self {
        let span = self.duration_ms() as f64;
        if span <= 0.0 || !factor.is_finite() || factor <= 0.0 {
            return self;
        }
        let a = anchor.clamp(0.0, 1.0);
        let pivot = self.from_ms as f64 + span * a;
        let new_span = (span * factor).clamp(1_000.0, 365.0 * 10.0 * 86_400_000.0);
        let new_from = (pivot - new_span * a).round() as i64;
        let new_to = (new_from as f64 + new_span).round() as i64;
        Self::new(new_from, new_to)
    }

    /// Pan by a fraction of the current duration (`delta_fraction > 0` moves forward).
    #[must_use]
    pub fn pan(self, delta_fraction: f64) -> Self {
        if !delta_fraction.is_finite() {
            return self;
        }
        let shift = (self.duration_ms() as f64 * delta_fraction).round() as i64;
        Self::new(
            self.from_ms.saturating_add(shift),
            self.to_ms.saturating_add(shift),
        )
    }
}

/// Dashboard raw time expressions such as `from: "now-1h", to: "now"`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RawTimeRange {
    pub from: String,
    pub to: String,
}

impl Default for RawTimeRange {
    fn default() -> Self {
        Self {
            from: "now-1h".to_owned(),
            to: "now".to_owned(),
        }
    }
}

impl RawTimeRange {
    /// Resolve relative or absolute time expressions against an explicit `now_ms`.
    #[must_use]
    pub fn resolve(&self, now_ms: i64) -> TimeRange {
        let from_ms = parse_time_expr(&self.from, now_ms).unwrap_or(now_ms - 3_600_000);
        let to_ms = parse_time_expr(&self.to, now_ms).unwrap_or(now_ms);
        TimeRange::new(from_ms, to_ms)
    }
}

/// Parse a Grafana time expression (`now`, `now-15m`, `now-6h/h`, epoch ms, or ISO-8601 UTC).
#[must_use]
pub fn parse_time_expr(expr: &str, now_ms: i64) -> Option<i64> {
    let trimmed = expr.trim();
    if trimmed.is_empty() {
        return None;
    }

    if trimmed == "now" {
        return Some(now_ms);
    }

    if let Some(rest) = trimmed.strip_prefix("now") {
        let mut t = now_ms;
        let (math_part, round_part) = match rest.split_once('/') {
            Some((m, r)) => (m, Some(r)),
            None => (rest, None),
        };
        if !math_part.is_empty() {
            let (sign, dur_str) = if let Some(s) = math_part.strip_prefix('-') {
                (-1_i64, s)
            } else if let Some(s) = math_part.strip_prefix('+') {
                (1_i64, s)
            } else {
                return None;
            };
            let delta = parse_duration_ms(dur_str)?;
            t = t.saturating_add(sign.saturating_mul(delta));
        }
        if let Some(unit) = round_part {
            t = round_down_ms(t, unit)?;
        }
        return Some(t);
    }

    if let Ok(ms) = trimmed.parse::<i64>() {
        // Heuristic: values under 1e11 are seconds, otherwise milliseconds.
        if ms.abs() < 100_000_000_000 {
            return Some(ms.saturating_mul(1_000));
        }
        return Some(ms);
    }

    parse_iso8601_utc(trimmed)
}

/// Parse a duration string like `500ms`, `15s`, `5m`, `2h`, `7d`, `2w`, `1M`, `1y`.
#[must_use]
pub fn parse_duration_ms(s: &str) -> Option<i64> {
    let trimmed = s.trim();
    if trimmed.is_empty() {
        return None;
    }

    let split_idx = trimmed
        .find(|c: char| !c.is_ascii_digit())
        .unwrap_or(trimmed.len());
    let (num_str, unit) = trimmed.split_at(split_idx);
    let n: i64 = num_str.parse().ok()?;
    let mult: i64 = match unit {
        "ms" => 1,
        "s" | "" => 1_000,
        "m" => 60_000,
        "h" => 3_600_000,
        "d" => 86_400_000,
        "w" => 7 * 86_400_000,
        "M" => 30 * 86_400_000,
        "y" => 365 * 86_400_000,
        _ => return None,
    };
    Some(n.saturating_mul(mult))
}

fn round_down_ms(ms: i64, unit: &str) -> Option<i64> {
    let bucket: i64 = match unit {
        "s" => 1_000,
        "m" => 60_000,
        "h" => 3_600_000,
        "d" => 86_400_000,
        "w" => 7 * 86_400_000,
        _ => return None,
    };
    Some(ms.div_euclid(bucket).saturating_mul(bucket))
}

/// Format a calm data-age badge for panel title rails (`now`, `5s`, `2m`, `3h`, `2d`).
#[must_use]
pub fn format_age_ms(ms: i64) -> String {
    let secs = ms.unsigned_abs() / 1_000;
    if secs == 0 {
        return "now".to_owned();
    }
    if secs < 60 {
        return format!("{secs}s");
    }
    let mins = secs / 60;
    if mins < 60 {
        return format!("{mins}m");
    }
    let hours = mins / 60;
    if hours < 24 {
        return format!("{hours}h");
    }
    let days = hours / 24;
    format!("{days}d")
}

/// Format a compact duration for data age or range labels (e.g., `0s`, `42s`, `5m`, `2h`, `3d`).
#[must_use]
pub fn format_compact_duration_ms(ms: i64) -> String {
    let abs = ms.unsigned_abs();
    if abs < 1_000 {
        return format!("{abs}ms");
    }
    let secs = abs / 1_000;
    if secs < 60 {
        return format!("{secs}s");
    }
    let mins = secs / 60;
    if mins < 60 {
        return format!("{mins}m");
    }
    let hours = mins / 60;
    if hours < 24 {
        return format!("{hours}h");
    }
    let days = hours / 24;
    format!("{days}d")
}

/// Calendar components in UTC, computed purely from epoch milliseconds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct UtcDateTime {
    pub year: i32,
    pub month: u8,
    pub day: u8,
    pub hour: u8,
    pub minute: u8,
    pub second: u8,
    pub millis: u16,
}

impl UtcDateTime {
    /// Convert Unix epoch milliseconds to UTC civil date/time (Howard Hinnant's algorithm).
    #[must_use]
    pub fn from_epoch_ms(epoch_ms: i64) -> Self {
        let total_secs = epoch_ms.div_euclid(1_000);
        let millis = epoch_ms.rem_euclid(1_000) as u16;
        let days = total_secs.div_euclid(86_400);
        let secs_of_day = total_secs.rem_euclid(86_400);

        let hour = (secs_of_day / 3_600) as u8;
        let minute = ((secs_of_day % 3_600) / 60) as u8;
        let second = (secs_of_day % 60) as u8;

        let z = days + 719_468;
        let era = z.div_euclid(146_097);
        let doe = z.rem_euclid(146_097);
        let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
        let y = yoe + era * 400;
        let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
        let mp = (5 * doy + 2) / 153;
        let d = doy - (153 * mp + 2) / 5 + 1;
        let m = if mp < 10 { mp + 3 } else { mp - 9 };
        let year = (y + i64::from(m <= 2)) as i32;

        Self {
            year,
            month: m as u8,
            day: d as u8,
            hour,
            minute,
            second,
            millis,
        }
    }

    #[must_use]
    pub fn format_iso_seconds(self) -> String {
        format!(
            "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}Z",
            self.year, self.month, self.day, self.hour, self.minute, self.second
        )
    }

    /// Format a crisp X-axis tick label suited to the visible time span.
    #[must_use]
    pub fn format_axis_tick(self, span_ms: i64) -> String {
        if span_ms <= 5 * 60_000 {
            format!("{:02}:{:02}:{:02}", self.hour, self.minute, self.second)
        } else if span_ms <= 36 * 3_600_000 {
            format!("{:02}:{:02}", self.hour, self.minute)
        } else if span_ms <= 14 * 86_400_000 {
            format!(
                "{:02}-{:02} {:02}:{:02}",
                self.month, self.day, self.hour, self.minute
            )
        } else {
            format!("{:04}-{:02}-{:02}", self.year, self.month, self.day)
        }
    }
}

/// Minimal ISO-8601 UTC timestamp parser (`YYYY-MM-DDTHH:MM:SSZ` or with fractional seconds).
#[must_use]
pub fn parse_iso8601_utc(input: &str) -> Option<i64> {
    let s = input.trim().strip_suffix('Z').unwrap_or(input.trim());
    let (date_part, time_part) = s.split_once('T').or_else(|| s.split_once(' '))?;
    let mut d = date_part.split('-');
    let year: i64 = d.next()?.parse().ok()?;
    let month: i64 = d.next()?.parse().ok()?;
    let day: i64 = d.next()?.parse().ok()?;
    if !(1..=12).contains(&month) || !(1..=31).contains(&day) {
        return None;
    }

    let (hms, frac) = match time_part.split_once('.') {
        Some((a, b)) => (a, Some(b)),
        None => (time_part, None),
    };
    let mut t = hms.split(':');
    let hour: i64 = t.next()?.parse().ok()?;
    let minute: i64 = t.next()?.parse().ok()?;
    let second: i64 = t.next().unwrap_or("0").parse().ok()?;
    if !(0..24).contains(&hour) || !(0..60).contains(&minute) || !(0..=60).contains(&second) {
        return None;
    }

    let millis: i64 = match frac {
        Some(f) => {
            let digits: String = f.chars().take(3).collect();
            let v: i64 = digits.parse().ok()?;
            match digits.len() {
                1 => v * 100,
                2 => v * 10,
                _ => v,
            }
        }
        None => 0,
    };

    // Inverse Howard Hinnant civil-from-days
    let y = year - i64::from(month <= 2);
    let era = y.div_euclid(400);
    let yoe = y.rem_euclid(400);
    let mp = if month > 2 { month - 3 } else { month + 9 };
    let doy = (153 * mp + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe - 719_468;

    let secs = days * 86_400 + hour * 3_600 + minute * 60 + second;
    Some(secs.saturating_mul(1_000).saturating_add(millis))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolves_relative_times() {
        let now = 1_734_350_400_000; // 2024-12-16T12:00:00Z
        assert_eq!(parse_time_expr("now", now), Some(now));
        assert_eq!(parse_time_expr("now-1h", now), Some(now - 3_600_000));
        assert_eq!(parse_time_expr("now-15m", now), Some(now - 900_000));
    }

    #[test]
    fn round_trips_utc_datetime() {
        let ms = 1_734_350_400_000;
        let dt = UtcDateTime::from_epoch_ms(ms);
        assert_eq!(dt.format_iso_seconds(), "2024-12-16T12:00:00Z");
        assert_eq!(parse_iso8601_utc("2024-12-16T12:00:00Z"), Some(ms));
    }

    #[test]
    fn formats_data_age_cleanly() {
        assert_eq!(format_age_ms(0), "now");
        assert_eq!(format_age_ms(850), "now");
        assert_eq!(format_age_ms(5_000), "5s");
        assert_eq!(format_age_ms(120_000), "2m");
        assert_eq!(format_age_ms(10_800_000), "3h");
        assert_eq!(format_age_ms(172_800_000), "2d");
    }
}
