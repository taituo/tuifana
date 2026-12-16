//! Min-max preserving downsampling for honest terminal pixels.
//!
//! Principle 1: "Never draw a value that is not in the data. Gaps stay gaps.
//! Downsampling keeps min and max per column, so a spike can never disappear."

use tuifana_model::SpanNulls;

/// A single sub-pixel column bucket preserving exact data points in chronological order.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ColumnBucket {
    pub first: Option<(i64, f64)>,
    pub min: Option<(i64, f64)>,
    pub max: Option<(i64, f64)>,
    pub last: Option<(i64, f64)>,
    /// True if an explicit null or NaN occurred inside this bucket.
    pub saw_gap: bool,
    /// True if a gap occurred strictly BEFORE the first valid value in this bucket.
    pub gap_before_first: bool,
    /// True if a gap occurred strictly AFTER the last valid value in this bucket.
    pub gap_after_last: bool,
    pub count: usize,
}

impl ColumnBucket {
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.count == 0
    }

    /// Return the exact observed values in this bucket in chronological order
    /// (up to 4 points: first, earlier extremum, later extremum, last), deduplicated.
    #[must_use]
    pub fn ordered_points(&self) -> Vec<(i64, f64)> {
        let mut pts = Vec::with_capacity(4);
        let Some(first) = self.first else {
            return pts;
        };
        pts.push(first);

        match (self.min, self.max) {
            (Some(lo), Some(hi)) => {
                if lo.0 <= hi.0 {
                    push_unique(&mut pts, lo);
                    push_unique(&mut pts, hi);
                } else {
                    push_unique(&mut pts, hi);
                    push_unique(&mut pts, lo);
                }
            }
            (Some(lo), None) => push_unique(&mut pts, lo),
            (None, Some(hi)) => push_unique(&mut pts, hi),
            (None, None) => {}
        }

        if let Some(last) = self.last {
            push_unique(&mut pts, last);
        }
        pts
    }
}

fn push_unique(pts: &mut Vec<(i64, f64)>, p: (i64, f64)) {
    if pts.last().is_some_and(|prev| *prev == p) {
        return;
    }
    pts.push(p);
}

/// Downsample `(times, values)` into `columns` buckets across `[from_ms, to_ms]`.
///
/// Every spike (min and max) within each column is preserved verbatim.
/// Explicit nulls / NaNs mark gaps unless `span_nulls` permits spanning.
#[must_use]
pub fn downsample_min_max(
    times: &[i64],
    values: &[Option<f64>],
    from_ms: i64,
    to_ms: i64,
    columns: usize,
    span_nulls: SpanNulls,
) -> Vec<ColumnBucket> {
    if columns == 0 {
        return Vec::new();
    }
    let mut buckets = vec![ColumnBucket::default(); columns];
    let span = (to_ms - from_ms) as f64;
    if span <= 0.0 {
        return buckets;
    }

    let n = times.len().min(values.len());
    for i in 0..n {
        let Some(&t) = times.get(i) else {
            continue;
        };
        if t < from_ms || t > to_ms {
            continue;
        }
        let frac = ((t - from_ms) as f64 / span).clamp(0.0, 1.0);
        let col = ((frac * (columns.saturating_sub(1)) as f64).round() as usize)
            .min(columns.saturating_sub(1));
        let Some(bucket) = buckets.get_mut(col) else {
            continue;
        };

        let val_opt = values.get(i).copied().flatten().filter(|v| v.is_finite());
        match val_opt {
            None => {
                if !matches!(span_nulls, SpanNulls::Always) {
                    bucket.saw_gap = true;
                    if bucket.first.is_none() {
                        bucket.gap_before_first = true;
                    } else {
                        bucket.gap_after_last = true;
                    }
                }
            }
            Some(v) => {
                bucket.gap_after_last = false;
                if bucket.first.is_none() {
                    bucket.first = Some((t, v));
                }
                bucket.last = Some((t, v));
                bucket.min = Some(match bucket.min {
                    Some((mt, mv)) if mv <= v => (mt, mv),
                    _ => (t, v),
                });
                bucket.max = Some(match bucket.max {
                    Some((mt, mv)) if mv >= v => (mt, mv),
                    _ => (t, v),
                });
                bucket.count += 1;
            }
        }
    }

    buckets
}

/// Decide whether two consecutive valid samples `(t_prev, t_curr)` should be
/// connected across intermediate buckets given `span_nulls` and gap markers.
#[must_use]
pub fn should_connect(
    t_prev: i64,
    t_curr: i64,
    had_explicit_gap: bool,
    span_nulls: SpanNulls,
) -> bool {
    match span_nulls {
        SpanNulls::Always => true,
        SpanNulls::Never => !had_explicit_gap,
        SpanNulls::ThresholdMs(limit) => t_curr.saturating_sub(t_prev) <= limit,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preserves_single_sample_spike_under_heavy_downsampling() {
        let mut times = Vec::with_capacity(1000);
        let mut values = Vec::with_capacity(1000);
        for i in 0..1000 {
            times.push(i * 1_000);
            if i == 503 {
                values.push(Some(999.0));
            } else {
                values.push(Some(10.0));
            }
        }
        let buckets = downsample_min_max(&times, &values, 0, 999_000, 20, SpanNulls::Never);
        let peak = buckets
            .iter()
            .filter_map(|b| b.max.map(|(_, v)| v))
            .fold(f64::NEG_INFINITY, f64::max);
        assert!((peak - 999.0).abs() < 1e-9);
    }

    #[test]
    fn records_explicit_null_gap() {
        let times = [0, 1000, 2000, 3000, 4000];
        let values = [Some(10.0), Some(15.0), None, Some(20.0), Some(25.0)];
        let buckets = downsample_min_max(&times, &values, 0, 4000, 5, SpanNulls::Never);
        assert!(buckets[2].is_empty());
        assert!(buckets[2].saw_gap);
    }
}
