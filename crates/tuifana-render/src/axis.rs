//! Clean human-readable numeric and UTC time axis tick generators.

use tuifana_model::{UtcDateTime, format_axis_ticks_consistent};

/// Computed numeric Y-axis scale and tick set.
#[derive(Debug, Clone)]
pub struct NumericAxis {
    pub min: f64,
    pub max: f64,
    pub step: f64,
    pub log_base: Option<u8>,
    pub ticks: Vec<NumericTick>,
}

#[derive(Debug, Clone)]
pub struct NumericTick {
    pub value: f64,
    pub label: String,
    /// Normalized vertical position in `0.0..=1.0` where `0.0` is bottom (`min`) and `1.0` is top (`max`).
    pub norm: f64,
}

impl NumericAxis {
    /// Map a data value to normalized `[0.0, 1.0]` along this axis (bottom = 0.0, top = 1.0).
    #[must_use]
    pub fn normalize(&self, value: f64) -> Option<f64> {
        if !value.is_finite() {
            return None;
        }
        if let Some(base) = self.log_base {
            if value <= 0.0 || self.min <= 0.0 || self.max <= 0.0 {
                return None;
            }
            let b = f64::from(base.max(2));
            let lo = self.min.log(b);
            let hi = self.max.log(b);
            let span = hi - lo;
            if span <= 1e-12 {
                return Some(0.5);
            }
            return Some((value.log(b) - lo) / span);
        }
        let span = self.max - self.min;
        if span <= 1e-12 {
            Some(0.5)
        } else {
            Some((value - self.min) / span)
        }
    }
}

/// Build a clean numeric axis with nice round ticks that fit within `max_ticks`.
#[must_use]
pub fn build_numeric_axis(
    data_min: f64,
    data_max: f64,
    forced_min: Option<f64>,
    forced_max: Option<f64>,
    max_ticks: usize,
    unit: Option<&str>,
    log_base: Option<u8>,
) -> NumericAxis {
    let target_ticks = max_ticks.clamp(2, 9);

    if let Some(base) = log_base {
        return build_log_axis(
            data_min,
            data_max,
            forced_min,
            forced_max,
            target_ticks,
            unit,
            base.max(2),
        );
    }

    let mut lo = forced_min.unwrap_or(data_min);
    let mut hi = forced_max.unwrap_or(data_max);

    if !lo.is_finite() || !hi.is_finite() {
        lo = 0.0;
        hi = 1.0;
    }

    if (hi - lo).abs() < 1e-12 {
        let pad = if lo.abs() > 1e-6 { lo.abs() * 0.1 } else { 1.0 };
        if forced_min.is_none() {
            lo -= pad;
        }
        if forced_max.is_none() {
            hi += pad;
        }
        if (hi - lo).abs() < 1e-12 {
            hi = lo + 1.0;
        }
    }

    let (step, nice_min, nice_max, raw_ticks) = choose_round_axis_ticks(
        lo,
        hi,
        forced_min.is_some(),
        forced_max.is_some(),
        target_ticks,
    );

    let raw_vals: Vec<f64> = raw_ticks.iter().map(|&(v, _)| v).collect();
    let labels = format_axis_ticks_consistent(&raw_vals, unit, step);
    let ticks: Vec<NumericTick> = raw_ticks
        .into_iter()
        .zip(labels)
        .map(|((value, norm), label)| NumericTick { value, label, norm })
        .collect();

    NumericAxis {
        min: nice_min,
        max: nice_max,
        step,
        log_base: None,
        ticks,
    }
}

/// Choose a round tick step strictly from `1, 2, 2.5, 5 * 10^k` and produce ticks at
/// exact multiples of that step inside `[nice_min, nice_max]`. Never divides forced bounds
/// into awkward fractional steps like `83.3`, `166.7`, or `333.3`.
fn choose_round_axis_ticks(
    lo: f64,
    hi: f64,
    lo_forced: bool,
    hi_forced: bool,
    target_ticks: usize,
) -> (f64, f64, f64, Vec<(f64, f64)>) {
    const MANTISSAS: [f64; 4] = [1.0, 2.0, 2.5, 5.0];
    let raw_span = (hi - lo).abs().max(1e-12);
    let raw_step = raw_span / ((target_ticks.saturating_sub(1).max(1)) as f64);
    let base_exp = raw_step.log10().floor() as i32;

    let mut chosen_step = nice_number(raw_step, true);
    let mut chosen_min = if lo_forced {
        lo
    } else {
        (lo / chosen_step).floor() * chosen_step
    };
    let mut chosen_max = if hi_forced {
        hi
    } else {
        (hi / chosen_step).ceil() * chosen_step
    };

    // Find the smallest nice step (1, 2, 2.5, 5 * 10^k) whose multiples fit within `target_ticks`.
    'search: for exp_off in -1..=4 {
        let pow10 = 10.0_f64.powi(base_exp + exp_off);
        for &m in &MANTISSAS {
            let cand = m * pow10;
            if cand <= 0.0 || !cand.is_finite() {
                continue;
            }
            let nmin = if lo_forced {
                lo
            } else {
                (lo / cand).floor() * cand
            };
            let nmax = if hi_forced {
                hi
            } else {
                (hi / cand).ceil() * cand
            };
            let eps = cand * 1e-6;
            let k_start = ((nmin - eps) / cand).ceil() as i64;
            let k_end = ((nmax + eps) / cand).floor() as i64;
            let count = if k_end >= k_start {
                (k_end - k_start + 1) as usize
            } else {
                0
            };
            if count >= 2 && count <= target_ticks {
                chosen_step = cand;
                chosen_min = nmin;
                chosen_max = nmax;
                break 'search;
            }
        }
    }

    let span = (chosen_max - chosen_min).max(1e-12);
    let eps = chosen_step * 1e-6;
    let k_start = ((chosen_min - eps) / chosen_step).ceil() as i64;
    let k_end = ((chosen_max + eps) / chosen_step).floor() as i64;

    let mut raw_ticks: Vec<(f64, f64)> = Vec::new();
    if k_end >= k_start && (k_end - k_start) < 32 {
        for k in k_start..=k_end {
            let mut v = (k as f64) * chosen_step;
            if v.abs() < chosen_step * 1e-9 {
                v = 0.0;
            }
            let norm = ((v - chosen_min) / span).clamp(0.0, 1.0);
            raw_ticks.push((v, norm));
        }
    }

    // Degenerate fallback only if forced bounds contain < 2 multiples of any round step.
    if raw_ticks.len() < 2 {
        raw_ticks.clear();
        raw_ticks.push((chosen_min, 0.0));
        raw_ticks.push((chosen_max, 1.0));
    }

    (chosen_step, chosen_min, chosen_max, raw_ticks)
}

fn build_log_axis(
    data_min: f64,
    data_max: f64,
    forced_min: Option<f64>,
    forced_max: Option<f64>,
    target_ticks: usize,
    unit: Option<&str>,
    base: u8,
) -> NumericAxis {
    let b = f64::from(base);
    let raw_lo = forced_min.unwrap_or(data_min).max(1e-6);
    let raw_hi = forced_max.unwrap_or(data_max).max(raw_lo * b);

    let min_exp = raw_lo.log(b).floor() as i32;
    let max_exp = raw_hi.log(b).ceil().max(f64::from(min_exp + 1)) as i32;

    let min_val = b.powi(min_exp);
    let max_val = b.powi(max_exp);
    let exp_span = f64::from(max_exp - min_exp).max(1.0);
    let step_exp = ((max_exp - min_exp) as f64 / (target_ticks.saturating_sub(1).max(1) as f64))
        .ceil()
        .max(1.0) as i32;

    let mut raw_ticks = Vec::new();
    let mut e = min_exp;
    while e <= max_exp {
        let v = b.powi(e);
        let norm = f64::from(e - min_exp) / exp_span;
        raw_ticks.push((v, norm));
        e += step_exp;
    }

    let raw_vals: Vec<f64> = raw_ticks.iter().map(|&(v, _)| v).collect();
    let labels = format_axis_ticks_consistent(&raw_vals, unit, min_val);
    let ticks: Vec<NumericTick> = raw_ticks
        .into_iter()
        .zip(labels)
        .map(|((value, norm), label)| NumericTick { value, label, norm })
        .collect();

    NumericAxis {
        min: min_val,
        max: max_val,
        step: b,
        log_base: Some(base),
        ticks,
    }
}

/// Heckbert's "nice number" algorithm producing `1, 2, 2.5, 5 * 10^k`.
fn nice_number(range: f64, round: bool) -> f64 {
    if !range.is_finite() || range <= 0.0 {
        return 1.0;
    }
    let exp = range.log10().floor();
    let pow10 = 10.0_f64.powf(exp);
    let frac = range / pow10;
    let nice_frac = if round {
        if frac < 1.5 {
            1.0
        } else if frac < 2.25 {
            2.0
        } else if frac < 3.5 {
            2.5
        } else if frac < 7.5 {
            5.0
        } else {
            10.0
        }
    } else if frac <= 1.0 {
        1.0
    } else if frac <= 2.0 {
        2.0
    } else if frac <= 5.0 {
        5.0
    } else {
        10.0
    };
    nice_frac * pow10
}

/// A single X-axis time tick with cell offset and formatted UTC label.
#[derive(Debug, Clone)]
pub struct TimeTick {
    pub time_ms: i64,
    pub col: u16,
    pub label: String,
}

/// Generate evenly spaced, non-overlapping UTC time ticks across `plot_width` columns.
#[must_use]
pub fn build_time_ticks(from_ms: i64, to_ms: i64, plot_width: u16) -> Vec<TimeTick> {
    build_time_ticks_tz(from_ms, to_ms, plot_width, 0)
}

/// Generate evenly spaced, non-overlapping time ticks in a fixed UTC offset (`tz_offset_secs`)
/// across `plot_width` columns, snapping ticks cleanly to round wall-clock multiples.
#[must_use]
pub fn build_time_ticks_tz(
    from_ms: i64,
    to_ms: i64,
    plot_width: u16,
    tz_offset_secs: i32,
) -> Vec<TimeTick> {
    if plot_width < 8 || to_ms <= from_ms {
        return Vec::new();
    }
    let span_ms = to_ms - from_ms;
    let sample_label =
        UtcDateTime::from_epoch_ms_with_offset(from_ms, tz_offset_secs).format_axis_tick(span_ms);
    let label_w = sample_label.chars().count().max(5);
    let min_spacing = label_w + 4;
    let max_ticks = (usize::from(plot_width) / min_spacing).clamp(2, 9);

    const NICE_MS: &[i64] = &[
        1_000,
        2_000,
        5_000,
        10_000,
        15_000,
        30_000,
        60_000,
        120_000,
        300_000,
        600_000,
        900_000,
        1_800_000,
        3_600_000,
        7_200_000,
        10_800_000,
        21_600_000,
        43_200_000,
        86_400_000,
        172_800_000,
        604_800_000,
        2_592_000_000,
    ];

    let target_step = (span_ms / ((max_ticks - 1).max(1) as i64)).max(1_000);
    let step = NICE_MS
        .iter()
        .copied()
        .find(|&s| s >= target_step)
        .unwrap_or(target_step);

    // Snap in shifted local epoch space so local wall-clock boundaries land cleanly on `step`.
    let tz_ms = i64::from(tz_offset_secs).saturating_mul(1_000);
    let local_from = from_ms.saturating_add(tz_ms);
    let local_first = if local_from.rem_euclid(step) == 0 {
        local_from
    } else {
        local_from
            .div_euclid(step)
            .saturating_add(1)
            .saturating_mul(step)
    };
    let first = local_first.saturating_sub(tz_ms);

    let mut ticks = Vec::new();
    let mut t = first;
    let max_col = plot_width.saturating_sub(1);
    while t <= to_ms {
        let frac = ((t - from_ms) as f64 / (span_ms as f64)).clamp(0.0, 1.0);
        let col = (frac * f64::from(max_col)).round() as u16;
        let label =
            UtcDateTime::from_epoch_ms_with_offset(t, tz_offset_secs).format_axis_tick(span_ms);
        ticks.push(TimeTick {
            time_ms: t,
            col,
            label,
        });
        if let Some(next) = t.checked_add(step)
            && next > t
        {
            t = next;
        } else {
            break;
        }
    }

    // If snapping produced fewer than 2 ticks, fall back to clean start/end endpoints.
    if ticks.len() < 2 {
        ticks.clear();
        ticks.push(TimeTick {
            time_ms: from_ms,
            col: 0,
            label: UtcDateTime::from_epoch_ms_with_offset(from_ms, tz_offset_secs)
                .format_axis_tick(span_ms),
        });
        ticks.push(TimeTick {
            time_ms: to_ms,
            col: max_col,
            label: UtcDateTime::from_epoch_ms_with_offset(to_ms, tz_offset_secs)
                .format_axis_tick(span_ms),
        });
    }

    ticks
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn generates_round_time_ticks_for_one_hour_window() {
        let to = 1_734_350_400_000; // 12:00:00Z
        let from = to - 3_600_000; // 11:00:00Z
        let ticks = build_time_ticks(from, to, 68);
        assert!(ticks.len() >= 3);
        assert_eq!(ticks[0].label, "11:00");
        assert_eq!(ticks.last().unwrap().label, "12:00");
    }

    #[test]
    fn generates_nice_numeric_ticks() {
        let axis = build_numeric_axis(0.0, 134.6, Some(0.0), None, 5, Some("ms"), None);
        assert!(axis.max >= 134.6);
        assert_eq!(axis.ticks[0].value, 0.0);
        // Every tick on one axis must share the exact same unit ("ms").
        for tick in &axis.ticks {
            assert!(
                tick.label.ends_with(" ms"),
                "expected consistent ms unit, got {:?}",
                tick.label
            );
        }
    }

    #[test]
    fn y_axis_never_mixes_units_across_magnitude_boundaries() {
        let axis = build_numeric_axis(0.0, 2000.0, Some(0.0), None, 5, Some("ms"), None);
        for tick in &axis.ticks {
            assert!(
                tick.label.ends_with(" s"),
                "expected all ticks in seconds when axis peaks at 2s, got {:?}",
                tick.label
            );
        }
    }
}
