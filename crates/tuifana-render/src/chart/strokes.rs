//! Shared chart drawing primitives: gridlines, distinct thresholds with right-edge
//! labels, annotations, crosshair, and braille/bar/point/stacked series strokes.

use crate::axis::NumericAxis;
use crate::canvas::BrailleCanvas;
use crate::chart::{norm_to_cell_y, norm_to_pixel_y};
use crate::text::{set_cell, text_width, write_text_right};
use crate::theme::Theme;
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier, Style};
use tuifana_frame::{SeriesSummary, downsample_min_max, should_connect};
use tuifana_model::{
    Annotation, DrawStyle, FieldConfig, GradientMode, LineInterpolation, Rgb, ShowPoints,
    StackingMode, ThresholdSeverity, ThresholdsStyleMode, TimeRange, classify_threshold_color,
    format_value, parse_color_spec,
};

/// Minimal series descriptor accepted by the shared stroke painters.
pub struct StrokeSeries<'a> {
    pub times: &'a [i64],
    pub values: &'a [Option<f64>],
    pub config: &'a FieldConfig,
    pub summary: &'a SeriesSummary,
    pub rgb: Rgb,
    pub color: Color,
    pub hidden: bool,
    pub right_axis: bool,
}

/// Draw quiet sparse dotted gridlines (`·` every 2 cells) so gridlines stay
/// visually distinct from threshold lines even in the `mono` theme.
pub fn draw_horizontal_grid(canvas: &mut BrailleCanvas, axis: &NumericAxis, theme: &Theme) {
    let ch = canvas.cell_height();
    if ch == 0 {
        return;
    }
    let ridge = theme.ridge();
    for tick in &axis.ticks {
        let cy = norm_to_cell_y(tick.norm, ch);
        canvas.draw_sparse_horizontal_underlay(cy, 2, "·", ridge);
    }
}

/// Tint elevated threshold zones softly into `ice` when threshold area mode is enabled.
pub fn draw_threshold_bands(
    canvas: &mut BrailleCanvas,
    axis: &NumericAxis,
    defaults: &FieldConfig,
    theme: &Theme,
) {
    if theme.is_no_color() {
        return;
    }
    let show_area = matches!(
        defaults.custom.thresholds_style.mode,
        ThresholdsStyleMode::Area
            | ThresholdsStyleMode::LineAndArea
            | ThresholdsStyleMode::DashedAndArea
    );
    if !show_area || defaults.thresholds.steps.is_empty() {
        return;
    }
    let ch = canvas.cell_height();
    let cw = canvas.cell_width();
    for cy in 0..ch {
        let norm = if ch <= 1 {
            0.5
        } else {
            1.0 - (cy as f64) / ((ch - 1) as f64)
        };
        let val = axis.min + (axis.max - axis.min) * norm;
        if let Some(m) = defaults
            .thresholds
            .evaluate(val, Some((axis.min, axis.max)))
            && matches!(
                m.severity,
                ThresholdSeverity::Warn | ThresholdSeverity::Crit
            )
            && let Some(spec) = parse_color_spec(&m.color)
            && let Some(rgb) = theme.resolve_color_spec(spec)
        {
            let bg = theme.surface_tint(rgb, 0.14);
            for cx in 0..cw {
                canvas.set_bg(cx, cy, bg);
            }
        }
    }
}

/// Draw threshold horizontal lines using glyphs clearly distinct from dotted gridlines:
/// `═` (double line) for `crit`, `━` (heavy) or `─` for `warn`/`ok` solid,
/// and `╍`/`╌` for dashed — immediately recognizable even without color.
pub fn draw_threshold_lines(
    canvas: &mut BrailleCanvas,
    axis: &NumericAxis,
    defaults: &FieldConfig,
    theme: &Theme,
) {
    let is_dashed = match defaults.custom.thresholds_style.mode {
        ThresholdsStyleMode::Line | ThresholdsStyleMode::LineAndArea => false,
        ThresholdsStyleMode::Dashed | ThresholdsStyleMode::DashedAndArea => true,
        ThresholdsStyleMode::Off | ThresholdsStyleMode::Area => return,
    };
    let ch = canvas.cell_height();
    if ch == 0 {
        return;
    }
    for step in &defaults.thresholds.steps {
        let Some(v) = step.value else {
            continue;
        };
        let Some(norm) = axis.normalize(v) else {
            continue;
        };
        if !(0.0..=1.0).contains(&norm) {
            continue;
        }
        let cy = norm_to_cell_y(norm, ch);
        let sev = classify_threshold_color(&step.color);
        let glyph = threshold_line_glyph(sev, is_dashed);
        let color = parse_color_spec(&step.color)
            .and_then(|s| theme.resolve_color_spec(s))
            .map_or_else(|| theme.warn(), |rgb| theme.adapt_rgb(rgb));
        canvas.draw_horizontal_underlay(cy, glyph, color);
    }
}

const fn threshold_line_glyph(sev: ThresholdSeverity, is_dashed: bool) -> &'static str {
    match (sev, is_dashed) {
        (ThresholdSeverity::Crit, _) => "═",
        (ThresholdSeverity::Warn, true) => "╍",
        (ThresholdSeverity::Warn, false) => "━",
        (_, true) => "╌",
        (_, false) => "─",
    }
}

/// Paint compact threshold labels (e.g. `✖ 120 ms`, `▲ 80 ms`) onto `buf` after
/// canvas blitting, strictly NEVER overwriting series ink.
///
/// Placement cascade per threshold:
/// 1. Same row at right edge
/// 2. Row above at right edge
/// 3. Row below at right edge
/// 4. Same row at left edge
/// 5. Row above / below at left edge
/// 6. Drop label and preserve every data pixel.
pub fn paint_threshold_labels(
    buf: &mut Buffer,
    plot_area: Rect,
    axis: &NumericAxis,
    defaults: &FieldConfig,
    theme: &Theme,
) {
    if matches!(
        defaults.custom.thresholds_style.mode,
        ThresholdsStyleMode::Off
    ) || plot_area.width < 20
        || plot_area.height < 4
    {
        return;
    }
    let ch = usize::from(plot_area.height);
    let mut occupied: Vec<Rect> = Vec::new();

    for step in &defaults.thresholds.steps {
        let Some(v) = step.value else {
            continue;
        };
        let Some(norm) = axis.normalize(v) else {
            continue;
        };
        if !(0.0..=1.0).contains(&norm) {
            continue;
        }
        let cy = norm_to_cell_y(norm, ch);
        let sev = classify_threshold_color(&step.color);
        let val_str = format_value(v, defaults.unit.as_deref(), None).text;
        let label_right = format!(" {} {val_str}", sev.glyph());
        let label_left = format!("{} {val_str} ", sev.glyph());
        let lw = text_width(&label_right) as u16;
        if lw.saturating_add(8) > plot_area.width {
            continue;
        }

        let mut candidate_rows = Vec::with_capacity(3);
        candidate_rows.push(cy);
        if cy > 0 {
            candidate_rows.push(cy - 1);
        }
        if cy + 1 < ch {
            candidate_rows.push(cy + 1);
        }

        // Try right edge first across (same, above, below), then left edge across (same, above, below).
        let mut chosen: Option<(u16, u16, bool)> = None;
        'search: for is_right in [true, false] {
            for &row_idx in &candidate_rows {
                let y = plot_area.y.saturating_add(row_idx as u16);
                let start_x = if is_right {
                    plot_area.right().saturating_sub(lw)
                } else {
                    plot_area.left()
                };
                let rect = Rect::new(start_x, y, lw, 1);
                if occupied.iter().any(|r| rects_overlap(*r, rect)) {
                    continue;
                }
                if range_has_series_ink(buf, start_x, lw, y) {
                    continue;
                }
                chosen = Some((start_x, y, is_right));
                break 'search;
            }
        }

        let Some((start_x, y, is_right)) = chosen else {
            continue;
        };
        occupied.push(Rect::new(start_x, y, lw, 1));

        let style = if theme.is_no_color() {
            Style::default().add_modifier(Modifier::BOLD)
        } else {
            let color = parse_color_spec(&step.color)
                .and_then(|s| theme.resolve_color_spec(s))
                .map_or_else(|| theme.severity_color(sev), |rgb| theme.adapt_rgb(rgb));
            Style::default()
                .fg(color)
                .bg(theme.ice())
                .add_modifier(Modifier::BOLD)
        };

        if is_right {
            write_text_right(buf, plot_area.right(), y, lw, &label_right, style);
        } else {
            crate::text::write_text(buf, start_x, y, lw, &label_left, style);
        }
    }
}

/// Returns true if any cell in `[start_x .. start_x + width)` at `y` holds plotted
/// series ink (braille glyphs, bar eighth-blocks) or an annotation marker.
#[must_use]
pub fn range_has_series_ink(buf: &Buffer, start_x: u16, width: u16, y: u16) -> bool {
    for x in start_x..start_x.saturating_add(width) {
        if let Some(cell) = buf.cell((x, y))
            && is_series_ink_symbol(cell.symbol())
        {
            return true;
        }
    }
    false
}

/// Returns true if a terminal cell symbol represents plotted series data ink.
#[must_use]
pub fn is_series_ink_symbol(sym: &str) -> bool {
    sym.chars().next().is_some_and(|ch| {
        ('\u{2800}'..='\u{28FF}').contains(&ch)
            || matches!(ch, '▁' | '▂' | '▃' | '▄' | '▅' | '▆' | '▇' | '█' | '▼')
    })
}

fn rects_overlap(a: Rect, b: Rect) -> bool {
    a.left() < b.right() && a.right() > b.left() && a.top() < b.bottom() && a.bottom() > b.top()
}

/// Draw vertical annotation hairlines onto the braille canvas.
pub fn draw_annotations(
    canvas: &mut BrailleCanvas,
    annotations: &[Annotation],
    x_range: TimeRange,
    theme: &Theme,
) {
    let cw = canvas.cell_width();
    let span = x_range.duration_ms();
    if cw == 0 || span <= 0 {
        return;
    }
    for ann in annotations {
        if ann.time_ms < x_range.from_ms || ann.time_ms > x_range.to_ms {
            continue;
        }
        let frac = ((ann.time_ms - x_range.from_ms) as f64 / (span as f64)).clamp(0.0, 1.0);
        let cx =
            ((frac * (cw.saturating_sub(1)) as f64).round() as usize).min(cw.saturating_sub(1));
        let color = ann
            .color
            .as_deref()
            .and_then(parse_color_spec)
            .and_then(|s| theme.resolve_color_spec(s))
            .map_or_else(|| theme.ember(), |rgb| theme.adapt_rgb(rgb));
        canvas.draw_vertical_underlay(cx, "┆", color);
    }
}

/// Paint top-row `▼` annotation markers directly into `buf` after blitting.
pub fn paint_annotation_markers(
    buf: &mut Buffer,
    plot_area: Rect,
    annotations: &[Annotation],
    x_range: TimeRange,
    theme: &Theme,
) {
    let span = x_range.duration_ms();
    if span <= 0 || plot_area.width == 0 || plot_area.height == 0 {
        return;
    }
    for ann in annotations {
        if ann.time_ms < x_range.from_ms || ann.time_ms > x_range.to_ms {
            continue;
        }
        let frac = ((ann.time_ms - x_range.from_ms) as f64 / (span as f64)).clamp(0.0, 1.0);
        let col = plot_area
            .x
            .saturating_add((frac * f64::from(plot_area.width.saturating_sub(1))).round() as u16);
        let color = ann
            .color
            .as_deref()
            .and_then(parse_color_spec)
            .and_then(|s| theme.resolve_color_spec(s))
            .map_or_else(|| theme.ember(), |rgb| theme.adapt_rgb(rgb));
        let style = if theme.is_no_color() {
            Style::default()
        } else {
            Style::default().fg(color).bg(theme.ice())
        };
        set_cell(buf, col, plot_area.y, "▼", style);
    }
}

/// Draw a shared vertical crosshair hairline across the canvas at `crosshair_time_ms`.
pub fn draw_crosshair(
    canvas: &mut BrailleCanvas,
    crosshair_time_ms: Option<i64>,
    x_range: TimeRange,
    theme: &Theme,
) {
    let Some(ch_ms) = crosshair_time_ms else {
        return;
    };
    let span = x_range.duration_ms();
    let cw = canvas.cell_width();
    if span <= 0 || cw == 0 || ch_ms < x_range.from_ms || ch_ms > x_range.to_ms {
        return;
    }
    let frac = ((ch_ms - x_range.from_ms) as f64 / (span as f64)).clamp(0.0, 1.0);
    let cx = ((frac * (cw.saturating_sub(1)) as f64).round() as usize).min(cw.saturating_sub(1));
    canvas.draw_vertical_underlay(cx, "│", theme.ember());
}

/// Draw all visible unstacked series (lines, steps, bars, points, area fills).
pub fn draw_unstacked_series(
    canvas: &mut BrailleCanvas,
    series: &[StrokeSeries<'_>],
    x_range: TimeRange,
    left_axis: Option<&NumericAxis>,
    right_axis: Option<&NumericAxis>,
    theme: &Theme,
) {
    let pw = canvas.pixel_width();
    let ph = canvas.pixel_height();
    let cw = canvas.cell_width();
    let ch = canvas.cell_height();
    if pw == 0 || ph == 0 {
        return;
    }

    for s in series.iter().rev() {
        if s.hidden || s.summary.count == 0 {
            continue;
        }
        let Some(axis) = (if s.right_axis { right_axis } else { left_axis }) else {
            continue;
        };

        match s.config.custom.draw_style {
            DrawStyle::Bars => {
                draw_bar_series(canvas, s, x_range, axis);
                continue;
            }
            DrawStyle::Points => {
                draw_point_series(canvas, s, x_range, axis);
                continue;
            }
            DrawStyle::Line => {}
        }

        let buckets = downsample_min_max(
            s.times,
            s.values,
            x_range.from_ms,
            x_range.to_ms,
            pw,
            s.config.custom.span_nulls,
        );

        let fill_opacity = s.config.custom.fill_opacity.unwrap_or(0);
        if fill_opacity > 0 && !theme.is_no_color() {
            let max_alpha = (f32::from(fill_opacity.min(100)) / 100.0) * 0.28;
            let use_grad = s.config.custom.gradient_mode != GradientMode::None;
            let zero_cy = axis.normalize(0.0).map_or(ch.saturating_sub(1), |n| {
                norm_to_cell_y(n.clamp(0.0, 1.0), ch)
            });

            for cx in 0..cw {
                let b0 = buckets.get(cx * 2);
                let b1 = buckets.get(cx * 2 + 1);
                let peak_v = match (
                    b0.and_then(|b| b.max.map(|(_, v)| v)),
                    b1.and_then(|b| b.max.map(|(_, v)| v)),
                ) {
                    (Some(a), Some(b)) => Some(a.max(b)),
                    (Some(a), None) | (None, Some(a)) => Some(a),
                    (None, None) => None,
                };
                let Some(val) = peak_v else {
                    continue;
                };
                let Some(norm) = axis.normalize(val) else {
                    continue;
                };
                let top_cy = norm_to_cell_y(norm.clamp(0.0, 1.0), ch);
                // Start area fill strictly below the curve's own cell row so the
                // background wash glows under the line and never rises above it.
                let (y_start, y_end) = if top_cy < zero_cy {
                    (top_cy.saturating_add(1), zero_cy)
                } else if top_cy > zero_cy {
                    (zero_cy, top_cy.saturating_sub(1))
                } else {
                    continue;
                };
                if y_start > y_end {
                    continue;
                }
                let span_rows = (y_end.saturating_sub(y_start)).max(1) as f32;
                for cy in y_start..=y_end {
                    let t = if use_grad {
                        1.0 - ((cy.saturating_sub(y_start)) as f32 / span_rows)
                    } else {
                        0.65
                    };
                    let alpha = max_alpha * (0.18 + 0.82 * t.clamp(0.0, 1.0));
                    canvas.set_bg(cx, cy, theme.surface_tint(s.rgb, alpha));
                }
            }
        }

        if s.summary.count == 1 {
            for (px, b) in buckets.iter().enumerate() {
                if let Some((_, v)) = b.first
                    && let Some(norm) = axis.normalize(v)
                {
                    let py = norm_to_pixel_y(norm.clamp(0.0, 1.0), ph);
                    canvas.set_dot(px, py, s.color);
                    if px + 1 < pw {
                        canvas.set_dot(px + 1, py, s.color);
                    }
                    if py + 1 < ph {
                        canvas.set_dot(px, py + 1, s.color);
                    }
                    if px + 1 < pw && py + 1 < ph {
                        canvas.set_dot(px + 1, py + 1, s.color);
                    }
                }
            }
            continue;
        }

        let interp = s.config.custom.line_interpolation;
        let show_points = s.config.custom.show_points == ShowPoints::Always;
        let mut prev_exit: Option<(usize, usize, i64)> = None;
        let mut saw_gap_since_prev = false;

        for (px, bucket) in buckets.iter().enumerate() {
            if bucket.is_empty() {
                if bucket.saw_gap {
                    saw_gap_since_prev = true;
                }
                continue;
            }
            if bucket.gap_before_first {
                saw_gap_since_prev = true;
            }

            let pts = bucket.ordered_points();
            let mut local_prev: Option<(usize, usize)> = None;

            for &(t, v) in &pts {
                let Some(norm) = axis.normalize(v) else {
                    saw_gap_since_prev = true;
                    continue;
                };
                if !(-0.05..=1.05).contains(&norm) {
                    continue;
                }
                let py = norm_to_pixel_y(norm.clamp(0.0, 1.0), ph);

                if let Some((lx, ly)) = local_prev {
                    canvas.draw_line(lx as i32, ly as i32, px as i32, py as i32, s.color);
                } else if let Some((px0, py0, t0)) = prev_exit {
                    if should_connect(t0, t, saw_gap_since_prev, s.config.custom.span_nulls) {
                        connect_segment(canvas, px0, py0, px, py, interp, s.color);
                    } else {
                        canvas.set_dot(px, py, s.color);
                    }
                } else {
                    canvas.set_dot(px, py, s.color);
                }

                if show_points {
                    canvas.set_dot(px, py, s.color);
                    if py > 0 {
                        canvas.set_dot(px, py - 1, s.color);
                    }
                }
                local_prev = Some((px, py));
                prev_exit = Some((px, py, t));
                saw_gap_since_prev = false;
            }

            if bucket.gap_after_last {
                saw_gap_since_prev = true;
            }
        }
    }
}

/// Draw stacked or percent-stacked series onto the canvas.
pub fn draw_stacked_series(
    canvas: &mut BrailleCanvas,
    series: &[StrokeSeries<'_>],
    x_range: TimeRange,
    axis: &NumericAxis,
    stacking: StackingMode,
    theme: &Theme,
) {
    let pw = canvas.pixel_width();
    let ph = canvas.pixel_height();
    let cw = canvas.cell_width();
    let ch = canvas.cell_height();
    if pw == 0 || ph == 0 {
        return;
    }

    let visible: Vec<&StrokeSeries<'_>> = series.iter().filter(|s| !s.hidden).collect();
    if visible.is_empty() {
        return;
    }

    let span = x_range.duration_ms();
    if span <= 0 {
        return;
    }

    // Resample each visible series densely onto every braille pixel column `0..pw`
    // by linearly interpolating between connected samples while leaving real null gaps empty.
    let all_cols: Vec<Vec<Option<f64>>> = visible
        .iter()
        .map(|s| resample_series_dense(s.times, s.values, x_range, pw, s.config.custom.span_nulls))
        .collect();

    let mut totals = vec![0.0_f64; pw];
    if stacking == StackingMode::Percent {
        for col in 0..pw {
            let mut sum = 0.0_f64;
            for cvec in &all_cols {
                if let Some(v) = cvec.get(col).copied().flatten() {
                    sum += v.max(0.0);
                }
            }
            if let Some(slot) = totals.get_mut(col) {
                *slot = sum;
            }
        }
    }

    let mut cumulative = vec![0.0_f64; pw];
    for (s_idx, s) in visible.iter().enumerate() {
        let Some(cvec) = all_cols.get(s_idx) else {
            continue;
        };
        let mut prev_pt: Option<(usize, usize)> = None;
        let mut cell_lo = vec![None::<f64>; cw];
        let mut cell_hi = vec![None::<f64>; cw];

        for col in 0..pw {
            let Some(v) = cvec.get(col).copied().flatten() else {
                prev_pt = None;
                continue;
            };
            let prev_cum = cumulative.get(col).copied().unwrap_or(0.0);
            let contrib = if stacking == StackingMode::Percent {
                let tot = totals.get(col).copied().unwrap_or(0.0);
                if tot > 1e-12 {
                    (v.max(0.0) / tot) * 100.0
                } else {
                    0.0
                }
            } else {
                v
            };
            let next_cum = prev_cum + contrib;
            if let Some(slot) = cumulative.get_mut(col) {
                *slot = next_cum;
            }

            if let Some(norm_hi) = axis.normalize(next_cum) {
                let clamped_hi = norm_hi.clamp(0.0, 1.0);
                let py = norm_to_pixel_y(clamped_hi, ph);
                if let Some((px0, py0)) = prev_pt {
                    canvas.draw_line(px0 as i32, py0 as i32, col as i32, py as i32, s.color);
                } else {
                    canvas.set_dot(col, py, s.color);
                }
                prev_pt = Some((col, py));

                let cx = (col / 2).min(cw.saturating_sub(1));
                let norm_lo = axis.normalize(prev_cum).unwrap_or(0.0).clamp(0.0, 1.0);
                if let Some(slot) = cell_lo.get_mut(cx) {
                    *slot = Some(norm_lo);
                }
                if let Some(slot) = cell_hi.get_mut(cx) {
                    *slot = Some(clamped_hi);
                }
            }
        }

        if !theme.is_no_color() {
            let tint = theme.surface_tint(s.rgb, 0.22);
            for cx in 0..cw {
                if let (Some(norm_lo), Some(norm_hi)) = (
                    cell_lo.get(cx).copied().flatten(),
                    cell_hi.get(cx).copied().flatten(),
                ) {
                    let lo = norm_lo.min(norm_hi);
                    let hi = norm_lo.max(norm_hi);
                    if (hi - lo) <= 1e-9 {
                        continue;
                    }
                    // Align fill edges directly to the braille line coordinates by assigning
                    // each cell `cy` whose vertical midpoint falls within `[lo, hi]`, so fill
                    // boundaries never sit one row away from their plotted braille lines.
                    let py_top = norm_to_pixel_y(hi, ph) as f64;
                    let py_bot = norm_to_pixel_y(lo, ph) as f64;
                    for cy in 0..ch {
                        let cell_mid_py = (cy as f64) * 4.0 + 1.5;
                        if cell_mid_py >= py_top - 1e-6 && cell_mid_py <= py_bot + 1e-6 {
                            canvas.set_bg(cx, cy, tint);
                        }
                    }
                }
            }
        }
    }
}

/// Resample a time series densely across `0..pw` pixel columns, linearly interpolating
/// between connected points while preserving explicit null gaps.
fn resample_series_dense(
    times: &[i64],
    values: &[Option<f64>],
    x_range: TimeRange,
    pw: usize,
    span_nulls: tuifana_model::SpanNulls,
) -> Vec<Option<f64>> {
    let mut out = vec![None; pw];
    let n = times.len().min(values.len());
    let span = x_range.duration_ms();
    if n == 0 || pw == 0 || span <= 0 {
        return out;
    }

    let time_to_px = |t: i64| -> f64 {
        ((t - x_range.from_ms) as f64 / (span as f64)) * ((pw.saturating_sub(1)) as f64)
    };

    let mut prev: Option<(i64, f64, bool)> = None;
    for i in 0..n {
        let Some(&t) = times.get(i) else {
            continue;
        };
        let val_opt = values.get(i).copied().flatten().filter(|v| v.is_finite());
        let Some(v) = val_opt else {
            if let Some((_, _, ref mut saw_null)) = prev {
                *saw_null = true;
            }
            continue;
        };

        let px_f = time_to_px(t);
        if px_f >= -0.5 && px_f <= (pw as f64) - 0.5 {
            let col = px_f.round().clamp(0.0, (pw - 1) as f64) as usize;
            if let Some(slot) = out.get_mut(col) {
                *slot = Some(v);
            }
        }

        if let Some((t0, v0, saw_null)) = prev {
            let connect = should_connect(t0, t, saw_null, span_nulls);
            if connect {
                let p0 = time_to_px(t0);
                let p1 = px_f;
                let lo_col = p0.min(p1).ceil().max(0.0) as usize;
                let hi_col = p0.max(p1).floor().min((pw - 1) as f64) as isize;
                if hi_col >= lo_col as isize {
                    let dp = p1 - p0;
                    for col in lo_col..=(hi_col as usize) {
                        let frac = if dp.abs() > 1e-9 {
                            ((col as f64 - p0) / dp).clamp(0.0, 1.0)
                        } else {
                            1.0
                        };
                        if let Some(slot) = out.get_mut(col) {
                            *slot = Some(v0 + (v - v0) * frac);
                        }
                    }
                }
            }
        }
        prev = Some((t, v, false));
    }
    out
}

/// Draw a single series as vertical eighth-block bars (`▁▂▃▄▅▆▇█`).
pub fn draw_bar_series(
    canvas: &mut BrailleCanvas,
    series: &StrokeSeries<'_>,
    x_range: TimeRange,
    axis: &NumericAxis,
) {
    const BOTTOM_EIGHTHS: [&str; 8] = ["▁", "▂", "▃", "▄", "▅", "▆", "▇", "█"];
    let cw = canvas.cell_width();
    let ch = canvas.cell_height();
    if cw == 0 || ch == 0 {
        return;
    }

    let buckets = downsample_min_max(
        series.times,
        series.values,
        x_range.from_ms,
        x_range.to_ms,
        cw,
        series.config.custom.span_nulls,
    );
    // Align zero and bar tips to the exact same tick midpoint mapping as `barchart.rs`:
    // `norm = 0.0` sits at row `ch - 1` midpoint (4 eighths from bottom), and `norm = 1.0`
    // sits at row `0` midpoint (`ch * 8 - 4` eighths from bottom), so a positive bar NEVER
    // extends below the `0` tick center line.
    let norm_to_tick_eighth = |norm: f64| -> usize {
        let clamped = norm.clamp(0.0, 1.0);
        if ch <= 1 {
            return (clamped * 8.0).round() as usize;
        }
        let usable = ((ch - 1) * 8) as f64;
        (4.0 + clamped * usable).round() as usize
    };
    let zero_norm = axis.normalize(0.0).unwrap_or(0.0).clamp(0.0, 1.0);
    let base_eighths = norm_to_tick_eighth(zero_norm);

    for (cx, bucket) in buckets.iter().enumerate() {
        let Some((_, val)) = bucket.max else {
            continue;
        };
        let Some(norm) = axis.normalize(val) else {
            continue;
        };
        let top_eighths = norm_to_tick_eighth(norm);
        let (lo_e, hi_e) = if top_eighths >= base_eighths {
            (base_eighths, top_eighths)
        } else {
            (top_eighths, base_eighths)
        };
        if hi_e == lo_e {
            continue;
        }
        for cy in 0..ch {
            let cell_bot = (ch - 1 - cy) * 8;
            let cell_top = cell_bot + 8;
            let seg_lo = lo_e.max(cell_bot);
            let seg_hi = hi_e.min(cell_top);
            if seg_hi <= seg_lo {
                continue;
            }
            let filled = seg_hi - seg_lo;
            let glyph = if filled >= 8 {
                "█"
            } else if seg_lo > cell_bot && seg_hi == cell_top {
                // Bar starts at the zero midpoint inside the bottom cell and rises upward:
                // render upper half block `▀` so NOTHING is drawn below the zero line!
                "▀"
            } else {
                BOTTOM_EIGHTHS
                    .get(filled.saturating_sub(1).min(7))
                    .copied()
                    .unwrap_or("█")
            };
            canvas.set_overlay(cx, cy, glyph, series.color);
        }
    }
}

/// Draw a single series as individual braille points.
pub fn draw_point_series(
    canvas: &mut BrailleCanvas,
    series: &StrokeSeries<'_>,
    x_range: TimeRange,
    axis: &NumericAxis,
) {
    let pw = canvas.pixel_width();
    let ph = canvas.pixel_height();
    let buckets = downsample_min_max(
        series.times,
        series.values,
        x_range.from_ms,
        x_range.to_ms,
        pw,
        series.config.custom.span_nulls,
    );
    for (px, bucket) in buckets.iter().enumerate() {
        for (_, v) in bucket.ordered_points() {
            if let Some(norm) = axis.normalize(v)
                && (0.0..=1.0).contains(&norm)
            {
                let py = norm_to_pixel_y(norm, ph);
                canvas.set_dot(px, py, series.color);
            }
        }
    }
}

/// Connect two braille pixels according to the configured interpolation style.
pub fn connect_segment(
    canvas: &mut BrailleCanvas,
    x0: usize,
    y0: usize,
    x1: usize,
    y1: usize,
    interp: LineInterpolation,
    color: Color,
) {
    match interp {
        LineInterpolation::Linear | LineInterpolation::Smooth => {
            canvas.draw_line(x0 as i32, y0 as i32, x1 as i32, y1 as i32, color);
        }
        LineInterpolation::StepAfter => {
            canvas.draw_line(x0 as i32, y0 as i32, x1 as i32, y0 as i32, color);
            canvas.draw_line(x1 as i32, y0 as i32, x1 as i32, y1 as i32, color);
        }
        LineInterpolation::StepBefore => {
            canvas.draw_line(x0 as i32, y0 as i32, x0 as i32, y1 as i32, color);
            canvas.draw_line(x0 as i32, y1 as i32, x1 as i32, y1 as i32, color);
        }
    }
}
