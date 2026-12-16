//! Statistical reductions, trend detection, and threshold crossing analysis.

use serde::{Deserialize, Serialize};
use tuifana_model::{ThresholdSeverity, ThresholdsConfig};

/// Standard Grafana reducer calculation identifiers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum CalcKind {
    Last,
    LastNotNull,
    First,
    FirstNotNull,
    Min,
    Max,
    Mean,
    Sum,
    Count,
    Delta,
    Range,
    StdDev,
    PercentChange,
}

impl CalcKind {
    #[must_use]
    pub fn from_grafana_name(name: &str) -> Option<Self> {
        match name.trim() {
            "last" => Some(Self::Last),
            "lastNotNull" => Some(Self::LastNotNull),
            "first" => Some(Self::First),
            "firstNotNull" => Some(Self::FirstNotNull),
            "min" => Some(Self::Min),
            "max" => Some(Self::Max),
            "mean" | "avg" => Some(Self::Mean),
            "sum" | "total" => Some(Self::Sum),
            "count" => Some(Self::Count),
            "delta" | "diff" => Some(Self::Delta),
            "range" => Some(Self::Range),
            "stdDev" | "stddev" => Some(Self::StdDev),
            "diffperc" | "percentChange" => Some(Self::PercentChange),
            _ => None,
        }
    }

    #[must_use]
    pub const fn short_label(self) -> &'static str {
        match self {
            Self::Last | Self::LastNotNull => "last",
            Self::First | Self::FirstNotNull => "first",
            Self::Min => "min",
            Self::Max => "max",
            Self::Mean => "mean",
            Self::Sum => "sum",
            Self::Count => "cnt",
            Self::Delta => "Δ",
            Self::Range => "rng",
            Self::StdDev => "σ",
            Self::PercentChange => "Δ%",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Trend {
    Up,
    Down,
    Flat,
}

impl Trend {
    #[must_use]
    pub const fn glyph(self) -> &'static str {
        match self {
            Self::Up => "↗",
            Self::Down => "↘",
            Self::Flat => "→",
        }
    }
}

/// Complete summary of a numeric series, shared by legends, stat panels, and `panel.read summary`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SeriesSummary {
    pub last: Option<f64>,
    pub last_not_null: Option<f64>,
    pub first: Option<f64>,
    pub first_not_null: Option<f64>,
    pub min: Option<f64>,
    pub max: Option<f64>,
    pub mean: Option<f64>,
    pub sum: Option<f64>,
    pub count: usize,
    pub total_samples: usize,
    pub null_count: usize,
    pub nan_count: usize,
    pub gap_count: usize,
    pub std_dev: Option<f64>,
    pub percent_change: Option<f64>,
    pub trend: Trend,
}

impl SeriesSummary {
    #[must_use]
    pub fn calc(&self, kind: CalcKind) -> Option<f64> {
        match kind {
            CalcKind::Last => self.last,
            CalcKind::LastNotNull => self.last_not_null,
            CalcKind::First => self.first,
            CalcKind::FirstNotNull => self.first_not_null,
            CalcKind::Min => self.min,
            CalcKind::Max => self.max,
            CalcKind::Mean => self.mean,
            CalcKind::Sum => self.sum,
            CalcKind::Count => Some(self.count as f64),
            CalcKind::Delta => match (self.first_not_null, self.last_not_null) {
                (Some(a), Some(b)) => Some(b - a),
                _ => None,
            },
            CalcKind::Range => match (self.min, self.max) {
                (Some(a), Some(b)) => Some(b - a),
                _ => None,
            },
            CalcKind::StdDev => self.std_dev,
            CalcKind::PercentChange => self.percent_change,
        }
    }
}

/// Summarize a slice of optional floating-point values honestly (never turning NaN into 0).
#[must_use]
pub fn summarize_values(values: &[Option<f64>]) -> SeriesSummary {
    let first = values.first().copied().flatten().filter(|v| v.is_finite());
    let last = values.last().copied().flatten().filter(|v| v.is_finite());

    let mut first_not_null = None;
    let mut last_not_null = None;
    let mut min: Option<f64> = None;
    let mut max: Option<f64> = None;
    let mut sum = 0.0_f64;
    let mut count = 0usize;
    let mut null_count = 0usize;
    let mut nan_count = 0usize;
    let mut gap_count = 0usize;
    let mut in_gap = false;

    for &opt in values {
        match opt {
            None => {
                null_count += 1;
                if !in_gap && count > 0 {
                    gap_count += 1;
                    in_gap = true;
                }
            }
            Some(v) if !v.is_finite() => {
                nan_count += 1;
                if !in_gap && count > 0 {
                    gap_count += 1;
                    in_gap = true;
                }
            }
            Some(v) => {
                in_gap = false;
                if first_not_null.is_none() {
                    first_not_null = Some(v);
                }
                last_not_null = Some(v);
                min = Some(min.map_or(v, |m| m.min(v)));
                max = Some(max.map_or(v, |m| m.max(v)));
                sum += v;
                count += 1;
            }
        }
    }

    let mean = if count > 0 {
        Some(sum / (count as f64))
    } else {
        None
    };

    let std_dev = if count >= 2
        && let Some(m) = mean
    {
        let mut sq = 0.0_f64;
        for &opt in values {
            if let Some(v) = opt.filter(|v| v.is_finite()) {
                let d = v - m;
                sq += d * d;
            }
        }
        Some((sq / (count as f64)).sqrt())
    } else {
        None
    };

    let percent_change = match (first_not_null, last_not_null) {
        (Some(a), Some(b)) if a.abs() > 1e-12 => Some(((b - a) / a.abs()) * 100.0),
        _ => None,
    };

    // Determine trend comparing first-half average vs second-half average for noise resilience.
    let trend = compute_trend(values, min, max);

    SeriesSummary {
        last,
        last_not_null,
        first,
        first_not_null,
        min,
        max,
        mean,
        sum: if count > 0 { Some(sum) } else { None },
        count,
        total_samples: values.len(),
        null_count,
        nan_count,
        gap_count,
        std_dev,
        percent_change,
        trend,
    }
}

fn compute_trend(values: &[Option<f64>], min: Option<f64>, max: Option<f64>) -> Trend {
    let finite: Vec<f64> = values
        .iter()
        .filter_map(|v| (*v).filter(|x| x.is_finite()))
        .collect();
    if finite.len() < 2 {
        return Trend::Flat;
    }
    let mid = finite.len() / 2;
    let first_half = finite.get(..mid).unwrap_or(&[]);
    let second_half = finite.get(mid..).unwrap_or(&[]);
    if first_half.is_empty() || second_half.is_empty() {
        return Trend::Flat;
    }
    let avg1 = first_half.iter().sum::<f64>() / (first_half.len() as f64);
    let avg2 = second_half.iter().sum::<f64>() / (second_half.len() as f64);
    let span = match (min, max) {
        (Some(lo), Some(hi)) => (hi - lo).abs().max(1e-9),
        _ => 1.0,
    };
    let delta = avg2 - avg1;
    if delta > span * 0.05 {
        Trend::Up
    } else if delta < -span * 0.05 {
        Trend::Down
    } else {
        Trend::Flat
    }
}

/// Threshold evaluation summary including when the active state was last entered.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ThresholdStatus {
    pub severity: ThresholdSeverity,
    pub threshold_value: Option<f64>,
    pub last_crossed_ms: Option<i64>,
}

/// Evaluate current threshold severity and find the last timestamp where the
/// series transitioned into its current severity state.
#[must_use]
pub fn evaluate_threshold_history(
    times: &[i64],
    values: &[Option<f64>],
    thresholds: &ThresholdsConfig,
    range: Option<(f64, f64)>,
) -> ThresholdStatus {
    let n = times.len().min(values.len());
    let mut last_sev: Option<ThresholdSeverity> = None;
    let mut last_val: Option<f64> = None;
    let mut last_crossed_ms: Option<i64> = None;

    for i in 0..n {
        let Some(v) = values.get(i).copied().flatten().filter(|x| x.is_finite()) else {
            continue;
        };
        let Some(t) = times.get(i).copied() else {
            continue;
        };
        if let Some(m) = thresholds.evaluate(v, range) {
            if last_sev != Some(m.severity) {
                if last_sev.is_some() {
                    last_crossed_ms = Some(t);
                }
                last_sev = Some(m.severity);
            }
            last_val = m.threshold_value;
        }
    }

    ThresholdStatus {
        severity: last_sev.unwrap_or(ThresholdSeverity::Unknown),
        threshold_value: last_val,
        last_crossed_ms,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn summarizes_values_with_gaps_and_nan() {
        let vals = [
            Some(10.0),
            Some(20.0),
            None,
            Some(f64::NAN),
            Some(30.0),
            Some(40.0),
        ];
        let s = summarize_values(&vals);
        assert_eq!(s.count, 4);
        assert_eq!(s.null_count, 1);
        assert_eq!(s.nan_count, 1);
        assert_eq!(s.gap_count, 1);
        assert_eq!(s.min, Some(10.0));
        assert_eq!(s.max, Some(40.0));
        assert_eq!(s.mean, Some(25.0));
        assert_eq!(s.last_not_null, Some(40.0));
        assert_eq!(s.trend, Trend::Up);
    }
}
