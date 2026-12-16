//! Heatmap panel renderer: half-block (2x vertical resolution) cells, Kaamos
//! sequential aurora ramp, native & pre-bucketed modes, linear & log Y axis,
//! and mono density-shade fallback.

use crate::axis::{NumericAxis, NumericTick, build_numeric_axis};
use crate::chart::axes::{paint_left_y_axis, paint_time_x_axis};
use crate::chart::{PlotFrame, norm_to_cell_y};
use crate::chrome::{ChromeLayout, paint_empty_state, paint_error_body, paint_panel_chrome};
use crate::output::{PanelRenderInput, PanelRenderOutput, SizeClass};
use crate::text::{set_cell, text_width, write_text, write_text_right};
use crate::theme::Theme;
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::Style;
use tuifana_model::{Rgb, ScaleType, TimeRange, format_axis_ticks_consistent, format_value};

struct HeatmapGrid {
    cols: usize,
    rows: usize, // vertical sub-buckets (2 per terminal cell row)
    cells: Vec<f64>,
    max_count: f64,
    y_min: f64,
    y_max: f64,
    x_range: TimeRange,
    log_base: Option<u8>,
    /// When pre-bucketed, stores the ordered `(raw_name, parsed_numeric_bound)` per row
    /// so the Y axis labels each equal-height bucket row with its true bound.
    ordinal_buckets: Option<Vec<(String, Option<f64>)>>,
}

impl HeatmapGrid {
    fn get(&self, col: usize, row_from_bottom: usize) -> f64 {
        if col >= self.cols || row_from_bottom >= self.rows {
            return 0.0;
        }
        self.cells
            .get(row_from_bottom * self.cols + col)
            .copied()
            .unwrap_or(0.0)
    }
}

/// Render a Grafana `heatmap` panel purely into a `PanelRenderOutput`.
#[must_use]
pub fn render_heatmap(input: &PanelRenderInput<'_>) -> PanelRenderOutput {
    let area = Rect::new(0, 0, input.size.width, input.size.height);
    let mut buffer = Buffer::empty(area);
    let mut hit_regions = Vec::new();
    let size_class = SizeClass::from_size(input.size);
    let chrome = paint_panel_chrome(input, &mut buffer, &mut hit_regions, size_class);

    if let Some(err) = input.context.error {
        if area.height == 1 {
            let msg = format!("✖ {}: {err}", input.panel.title);
            write_text(
                &mut buffer,
                chrome.body.x,
                chrome.body.y,
                chrome.body.width,
                &msg,
                input.theme.crit_style(),
            );
        } else {
            paint_error_body(&mut buffer, chrome.body, err, input.theme);
        }
        return PanelRenderOutput {
            buffer,
            hit_regions,
            size_class,
            plot_area: None,
            x_domain: None,
            y_domain: None,
            y_right_domain: None,
            notices: Vec::new(),
        };
    }

    let body = chrome.body;
    // Show the colour scale legend with lowest and highest density whenever there is room.
    let legend_h: u16 = if body.width >= 20 && body.height >= 6 {
        1
    } else {
        0
    };
    let approx_h = body
        .height
        .saturating_sub(legend_h)
        .saturating_sub(2)
        .max(1);
    let approx_w = body.width.saturating_sub(10).max(4);

    let grid_opt = build_heatmap_grid(input, usize::from(approx_w), usize::from(approx_h) * 2);

    if size_class == SizeClass::Tiny || body.height <= 2 {
        render_tiny_heatmap(input, &mut buffer, chrome, grid_opt.as_ref());
        return PanelRenderOutput {
            buffer,
            hit_regions,
            size_class,
            plot_area: Some(body),
            x_domain: grid_opt
                .as_ref()
                .map(|g| (g.x_range.from_ms as f64, g.x_range.to_ms as f64)),
            y_domain: grid_opt.as_ref().map(|g| (g.y_min, g.y_max)),
            y_right_domain: None,
            notices: Vec::new(),
        };
    }

    let Some(preview_grid) = grid_opt else {
        let no_val = input
            .panel
            .field_config
            .defaults
            .no_value
            .as_deref()
            .unwrap_or("No data");
        paint_empty_state(&mut buffer, body, no_val, input.theme);
        return PanelRenderOutput {
            buffer,
            hit_regions,
            size_class,
            plot_area: Some(body),
            x_domain: input
                .context
                .time_range
                .map(|r| (r.from_ms as f64, r.to_ms as f64)),
            y_domain: None,
            y_right_domain: None,
            notices: Vec::new(),
        };
    };

    let unit = input.panel.field_config.defaults.unit.as_deref();
    let max_ticks = if approx_h >= 5 {
        (usize::from(approx_h) / 3).clamp(3, 6)
    } else {
        2
    };
    let y_axis = if let Some(ref buckets) = preview_grid.ordinal_buckets {
        build_ordinal_bucket_axis(buckets, unit, usize::from(approx_h))
    } else {
        build_numeric_axis(
            preview_grid.y_min,
            preview_grid.y_max,
            input.panel.field_config.defaults.min,
            input.panel.field_config.defaults.max,
            max_ticks,
            unit,
            preview_grid.log_base,
        )
    };

    let Some(frame) = PlotFrame::compute(
        body,
        Some(&y_axis),
        None,
        legend_h,
        size_class,
        &mut hit_regions,
    ) else {
        paint_empty_state(&mut buffer, body, "Too narrow", input.theme);
        return PanelRenderOutput {
            buffer,
            hit_regions,
            size_class,
            plot_area: None,
            x_domain: None,
            y_domain: None,
            y_right_domain: None,
            notices: Vec::new(),
        };
    };

    let plot = frame.plot_area;
    let y_axis = if let Some(ref buckets) = preview_grid.ordinal_buckets {
        build_ordinal_bucket_axis(buckets, unit, usize::from(plot.height))
    } else {
        y_axis
    };
    let Some(grid) =
        build_heatmap_grid(input, usize::from(plot.width), usize::from(plot.height) * 2)
    else {
        paint_empty_state(&mut buffer, body, "No data", input.theme);
        return PanelRenderOutput {
            buffer,
            hit_regions,
            size_class,
            plot_area: Some(plot),
            x_domain: None,
            y_domain: None,
            y_right_domain: None,
            notices: Vec::new(),
        };
    };

    paint_half_block_heatmap(&mut buffer, plot, &grid, input.theme);

    // Crosshair highlight
    if let Some(ch_ms) = input.context.crosshair_time_ms
        && ch_ms >= grid.x_range.from_ms
        && ch_ms <= grid.x_range.to_ms
        && grid.x_range.duration_ms() > 0
    {
        let frac = ((ch_ms - grid.x_range.from_ms) as f64 / (grid.x_range.duration_ms() as f64))
            .clamp(0.0, 1.0);
        let cx = plot
            .x
            .saturating_add((frac * f64::from(plot.width.saturating_sub(1))).round() as u16);
        for ry in plot.top()..plot.bottom() {
            set_cell(&mut buffer, cx, ry, "│", input.theme.ember_style());
        }
    }

    if frame.left_axis_w > 0 {
        paint_left_y_axis(
            &mut buffer,
            body.x,
            plot.y,
            frame.left_axis_w,
            plot.height,
            &y_axis,
            input.theme,
        );
    }

    if frame.x_axis_h > 0 {
        paint_time_x_axis(
            &mut buffer,
            plot,
            plot.bottom(),
            frame.show_x_rule,
            frame.left_axis_w > 0,
            false,
            grid.x_range,
            input.theme,
        );
    }

    if let Some(leg_area) = frame.legend_area {
        let aligned = Rect::new(
            plot.x,
            leg_area.y,
            plot.width.max(leg_area.width.min(20)),
            leg_area.height,
        );
        paint_heatmap_ramp_legend(&mut buffer, aligned, grid.max_count, input.theme);
    }

    PanelRenderOutput {
        buffer,
        hit_regions,
        size_class,
        plot_area: Some(plot),
        x_domain: Some((grid.x_range.from_ms as f64, grid.x_range.to_ms as f64)),
        y_domain: Some((y_axis.min, y_axis.max)),
        y_right_domain: None,
        notices: Vec::new(),
    }
}

fn build_heatmap_grid(
    input: &PanelRenderInput<'_>,
    cols: usize,
    rows: usize,
) -> Option<HeatmapGrid> {
    if cols == 0 || rows == 0 {
        return None;
    }
    let frame = input.frames.first()?;
    let time_field = frame.first_time_field()?;
    let num_fields: Vec<&tuifana_frame::Field> = frame.numeric_fields().collect();
    if num_fields.is_empty() || time_field.is_empty() {
        return None;
    }

    let mut t_min = i64::MAX;
    let mut t_max = i64::MIN;
    for r in 0..time_field.len() {
        if let Some(t) = time_field.as_time(r) {
            t_min = t_min.min(t);
            t_max = t_max.max(t);
        }
    }
    if t_min == i64::MAX || t_max == i64::MIN {
        return None;
    }
    let x_range = input
        .context
        .time_range
        .filter(|r| r.duration_ms() > 0)
        .unwrap_or_else(|| {
            if t_min == t_max {
                TimeRange::new(t_min.saturating_sub(30_000), t_max.saturating_add(30_000))
            } else {
                TimeRange::new(t_min, t_max)
            }
        });

    let log_base = parse_log_base(input);

    // Detect pre-bucketed frames: >= 3 numeric columns with parseable numeric upper bounds (e.g. "10", "25", "50", "+Inf").
    let parsed_bounds: Vec<Option<f64>> = num_fields
        .iter()
        .map(|f| parse_bucket_bound(&f.name))
        .collect();
    let numeric_bound_count = parsed_bounds.iter().filter(|b| b.is_some()).count();
    let force_native = input
        .panel
        .options
        .get("calculate")
        .and_then(serde_json::Value::as_bool)
        .unwrap_or(false);

    if !force_native && num_fields.len() >= 3 && numeric_bound_count >= num_fields.len() - 1 {
        build_prebucketed(
            time_field,
            &num_fields,
            &parsed_bounds,
            cols,
            rows,
            x_range,
            log_base,
        )
    } else {
        build_native(time_field, &num_fields, cols, rows, x_range, log_base)
    }
}

fn build_prebucketed(
    time_field: &tuifana_frame::Field,
    num_fields: &[&tuifana_frame::Field],
    bounds: &[Option<f64>],
    cols: usize,
    rows: usize,
    x_range: TimeRange,
    log_base: Option<u8>,
) -> Option<HeatmapGrid> {
    let bucket_count = num_fields.len();
    let finite_bounds: Vec<f64> = bounds
        .iter()
        .filter_map(|&b| b.filter(|v| v.is_finite()))
        .collect();
    let y_min = finite_bounds
        .iter()
        .copied()
        .fold(f64::INFINITY, f64::min)
        .min(if log_base.is_some() { 1.0 } else { 0.0 });
    let y_max = finite_bounds
        .iter()
        .copied()
        .fold(f64::NEG_INFINITY, f64::max)
        .max(y_min + 1.0);

    let span = x_range.duration_ms().max(1) as f64;
    let mut cells = vec![0.0_f64; cols * rows];
    let mut max_count = 0.0_f64;

    // Collect valid timestamps to determine natural bucket step (never filling across real gaps).
    let valid_times: Vec<(usize, i64)> = (0..time_field.len())
        .filter_map(|i| time_field.as_time(i).map(|t| (i, t)))
        .collect();
    let mut diffs: Vec<i64> = valid_times
        .windows(2)
        .filter_map(|w| {
            let d = w.get(1)?.1.saturating_sub(w.first()?.1);
            if d > 0 { Some(d) } else { None }
        })
        .collect();
    diffs.sort_unstable();
    let median_step_ms = diffs
        .get(diffs.len() / 2)
        .copied()
        .unwrap_or_else(|| (x_range.duration_ms() / (cols.max(1) as i64)).max(1_000));
    let bucket_span_cols = (((median_step_ms as f64 / span) * (cols as f64)).ceil() as usize)
        .clamp(1, (cols / 4).max(1));

    for (pos, &(t_idx, t)) in valid_times.iter().enumerate() {
        if t < x_range.from_ms || t > x_range.to_ms {
            continue;
        }
        let col0 = (((t - x_range.from_ms) as f64 / span) * (cols.saturating_sub(1) as f64))
            .round()
            .clamp(0.0, (cols - 1) as f64) as usize;
        let next_col = valid_times
            .get(pos + 1)
            .filter(|&&(_, nt)| nt.saturating_sub(t) <= median_step_ms.saturating_mul(2))
            .map(|&(_, nt)| {
                (((nt - x_range.from_ms) as f64 / span) * (cols.saturating_sub(1) as f64))
                    .round()
                    .clamp(0.0, cols as f64) as usize
            })
            .unwrap_or_else(|| (col0 + bucket_span_cols).min(cols));
        let col1 = next_col.max(col0 + 1).min(cols);

        for (b_idx, field) in num_fields.iter().enumerate() {
            let Some(val) = field.as_f64(t_idx).filter(|v| v.is_finite() && *v > 0.0) else {
                continue;
            };
            let r0 = (b_idx * rows) / bucket_count;
            let r1 = (((b_idx + 1) * rows) / bucket_count).max(r0 + 1).min(rows);
            for r in r0..r1 {
                for col in col0..col1 {
                    if let Some(slot) = cells.get_mut(r * cols + col) {
                        *slot = slot.max(val);
                        max_count = max_count.max(*slot);
                    }
                }
            }
        }
    }

    if max_count <= 0.0 {
        return None;
    }

    let ordinal_buckets: Vec<(String, Option<f64>)> = num_fields
        .iter()
        .zip(bounds.iter())
        .map(|(f, &b)| (f.name.clone(), b.filter(|v| v.is_finite())))
        .collect();

    Some(HeatmapGrid {
        cols,
        rows,
        cells,
        max_count,
        y_min,
        y_max,
        x_range,
        log_base,
        ordinal_buckets: Some(ordinal_buckets),
    })
}

/// Build an ordinal Y axis whose ticks sit at the true vertical center of each
/// equal-height pre-bucketed heatmap row, labelled with its real bucket bound.
fn build_ordinal_bucket_axis(
    buckets: &[(String, Option<f64>)],
    unit: Option<&str>,
    plot_height: usize,
) -> NumericAxis {
    let b_len = buckets.len().max(1);
    let finite_vals: Vec<f64> = buckets.iter().filter_map(|(_, b)| *b).collect();
    let min_v = finite_vals.iter().copied().fold(f64::INFINITY, f64::min);
    let max_v = finite_vals
        .iter()
        .copied()
        .fold(f64::NEG_INFINITY, f64::max);
    let min_gap = finite_vals
        .windows(2)
        .filter_map(|w| {
            let d = (w.get(1)? - w.first()?).abs();
            if d > 1e-12 { Some(d) } else { None }
        })
        .fold(f64::INFINITY, f64::min);
    let step_hint = if min_gap.is_finite() { min_gap } else { 1.0 };
    let formatted_finite = format_axis_ticks_consistent(&finite_vals, unit, step_hint);

    let mut fin_iter = formatted_finite.into_iter();
    let all_labels: Vec<(f64, String, f64)> = buckets
        .iter()
        .enumerate()
        .map(|(i, (raw, num))| {
            let label = if num.is_some() {
                fin_iter.next().unwrap_or_else(|| raw.clone())
            } else {
                raw.clone()
            };
            let norm = (i as f64 + 0.5) / (b_len as f64);
            (num.unwrap_or(i as f64), label, norm)
        })
        .collect();

    let h = plot_height.max(1);
    let mut ticks: Vec<NumericTick> = Vec::with_capacity(all_labels.len());
    let mut used_rows: Vec<usize> = Vec::with_capacity(all_labels.len());

    // Prefer keeping bottom and top buckets, then fill non-colliding middle rows cleanly.
    for (idx, (value, label, norm)) in all_labels.iter().enumerate() {
        let cy = norm_to_cell_y(*norm, h);
        let is_edge = idx == 0 || idx + 1 == all_labels.len();
        if used_rows.contains(&cy) {
            if is_edge && let Some(last) = ticks.last_mut() {
                *last = NumericTick {
                    value: *value,
                    label: label.clone(),
                    norm: *norm,
                };
            }
            continue;
        }
        used_rows.push(cy);
        ticks.push(NumericTick {
            value: *value,
            label: label.clone(),
            norm: *norm,
        });
    }

    NumericAxis {
        min: if min_v.is_finite() { min_v } else { 0.0 },
        max: if max_v.is_finite() {
            max_v
        } else {
            b_len as f64
        },
        step: step_hint,
        log_base: None,
        ticks,
    }
}

fn build_native(
    time_field: &tuifana_frame::Field,
    num_fields: &[&tuifana_frame::Field],
    cols: usize,
    rows: usize,
    x_range: TimeRange,
    log_base: Option<u8>,
) -> Option<HeatmapGrid> {
    let mut pts: Vec<(i64, f64)> = Vec::new();
    let mut y_min = f64::INFINITY;
    let mut y_max = f64::NEG_INFINITY;

    for field in num_fields {
        let n = time_field.len().min(field.len());
        for i in 0..n {
            if let (Some(t), Some(v)) = (
                time_field.as_time(i),
                field.as_f64(i).filter(|x| x.is_finite()),
            ) {
                if log_base.is_some() && v <= 0.0 {
                    continue;
                }
                y_min = y_min.min(v);
                y_max = y_max.max(v);
                pts.push((t, v));
            }
        }
    }
    if pts.is_empty() || !y_min.is_finite() || !y_max.is_finite() {
        return None;
    }
    if (y_max - y_min).abs() < 1e-12 {
        let pad = if y_min.abs() > 1e-6 {
            y_min.abs() * 0.1
        } else {
            1.0
        };
        y_min -= pad;
        y_max += pad;
    }

    let span_x = x_range.duration_ms().max(1) as f64;
    let mut cells = vec![0.0_f64; cols * rows];
    let mut max_count = 0.0_f64;

    for &(t, v) in &pts {
        if t < x_range.from_ms || t > x_range.to_ms {
            continue;
        }
        let cx = (((t - x_range.from_ms) as f64 / span_x) * (cols.saturating_sub(1) as f64))
            .round()
            .clamp(0.0, (cols - 1) as f64) as usize;
        let norm_y = if let Some(b) = log_base {
            let bf = f64::from(b.max(2));
            let lo = y_min.max(1e-6).log(bf);
            let hi = y_max.max(y_min * bf).log(bf);
            ((v.log(bf) - lo) / (hi - lo).max(1e-12)).clamp(0.0, 1.0)
        } else {
            ((v - y_min) / (y_max - y_min).max(1e-12)).clamp(0.0, 1.0)
        };
        let ry = (norm_y * (rows.saturating_sub(1) as f64))
            .round()
            .clamp(0.0, (rows - 1) as f64) as usize;
        if let Some(slot) = cells.get_mut(ry * cols + cx) {
            *slot += 1.0;
            max_count = max_count.max(*slot);
        }
    }

    if max_count <= 0.0 {
        return None;
    }

    Some(HeatmapGrid {
        cols,
        rows,
        cells,
        max_count,
        y_min,
        y_max,
        x_range,
        log_base,
        ordinal_buckets: None,
    })
}

fn paint_half_block_heatmap(buf: &mut Buffer, plot: Rect, grid: &HeatmapGrid, theme: &Theme) {
    const MONO_SHADES: [&str; 5] = [" ", "░", "▒", "▓", "█"];
    let max_c = grid.max_count.max(1e-12);

    for cy in 0..usize::from(plot.height) {
        let y = plot.y.saturating_add(cy as u16);
        let row_top = grid.rows.saturating_sub(1).saturating_sub(cy * 2);
        let row_bot = row_top.saturating_sub(1);
        for cx in 0..usize::from(plot.width) {
            let x = plot.x.saturating_add(cx as u16);
            let top_t = (grid.get(cx, row_top) / max_c).clamp(0.0, 1.0);
            let bot_t = (grid.get(cx, row_bot) / max_c).clamp(0.0, 1.0);

            if theme.is_no_color() {
                let avg = top_t.max(bot_t);
                let level = if avg <= 0.0 {
                    0
                } else {
                    ((avg * 3.0).round() as usize + 1).min(4)
                };
                let sym = MONO_SHADES.get(level).copied().unwrap_or(" ");
                set_cell(buf, x, y, sym, Style::default());
            } else {
                if top_t <= 0.0 && bot_t <= 0.0 {
                    continue;
                }
                let top_rgb = sequential_aurora_rgb(top_t, theme);
                let bot_rgb = sequential_aurora_rgb(bot_t, theme);
                set_cell(
                    buf,
                    x,
                    y,
                    "▀",
                    Style::default()
                        .fg(theme.adapt_rgb(top_rgb))
                        .bg(theme.adapt_rgb(bot_rgb)),
                );
            }
        }
    }
}

/// Sequential Kaamos aurora ramp: polar night -> fjord -> teal -> gold -> ember -> snow.
fn sequential_aurora_rgb(t: f64, theme: &Theme) -> Rgb {
    if t <= 0.0 {
        return theme.ice_rgb;
    }
    let stops: [(f64, Rgb); 5] = [
        (0.0, Rgb::new(0x16, 0x32, 0x58)),
        (0.30, Rgb::new(0x28, 0x9E, 0xA2)),
        (0.60, Rgb::new(0x4D, 0xE1, 0xC1)),
        (0.82, Rgb::new(0xFF, 0xC8, 0x57)),
        (1.0, Rgb::new(0xFF, 0x6F, 0x61)),
    ];
    let x = t.clamp(0.0, 1.0);
    for w in stops.windows(2) {
        if let (Some(&(t0, c0)), Some(&(t1, c1))) = (w.first(), w.get(1))
            && x <= t1
        {
            let local = ((x - t0) / (t1 - t0).max(1e-9)) as f32;
            return c0.lerp(c1, local);
        }
    }
    Rgb::new(0xFF, 0x6F, 0x61)
}

fn paint_heatmap_ramp_legend(buf: &mut Buffer, area: Rect, max_count: f64, theme: &Theme) {
    if area.width < 12 || area.height == 0 {
        return;
    }
    let min_s = "0 ";
    let max_s = format!(" {}", format_value(max_count, Some("short"), None).text);
    let label_w = (text_width(min_s) + text_width(&max_s)) as u16;
    if area.width <= label_w.saturating_add(4) {
        return;
    }
    let mut x = area.x;
    let w0 = write_text(buf, x, area.y, area.width, min_s, theme.fog_style());
    x = x.saturating_add(w0);

    let ramp_w = area.width.saturating_sub(label_w).clamp(4, 12);
    for i in 0..ramp_w {
        let t = f64::from(i + 1) / f64::from(ramp_w.max(1));
        if theme.is_no_color() {
            let sym = match (t * 4.0) as usize {
                0 => "░",
                1 => "▒",
                2 => "▓",
                _ => "█",
            };
            set_cell(buf, x.saturating_add(i), area.y, sym, Style::default());
        } else {
            let rgb = sequential_aurora_rgb(t, theme);
            set_cell(
                buf,
                x.saturating_add(i),
                area.y,
                "█",
                Style::default().fg(theme.adapt_rgb(rgb)).bg(theme.ice()),
            );
        }
    }
    x = x.saturating_add(ramp_w);
    write_text(
        buf,
        x,
        area.y,
        area.right().saturating_sub(x),
        &max_s,
        theme.fog_style(),
    );
}

fn parse_bucket_bound(name: &str) -> Option<f64> {
    let trimmed = name
        .trim()
        .trim_end_matches("ms")
        .trim_end_matches('s')
        .trim();
    if trimmed.eq_ignore_ascii_case("+inf") || trimmed.eq_ignore_ascii_case("inf") {
        return Some(f64::INFINITY);
    }
    trimmed.parse::<f64>().ok()
}

fn parse_log_base(input: &PanelRenderInput<'_>) -> Option<u8> {
    if input
        .panel
        .field_config
        .defaults
        .custom
        .scale_distribution
        .kind
        == ScaleType::Log
    {
        return Some(
            input
                .panel
                .field_config
                .defaults
                .custom
                .scale_distribution
                .log
                .unwrap_or(10),
        );
    }
    let y_scale = input
        .panel
        .options
        .get("yAxis")
        .and_then(|y| y.get("scaleDistribution"));
    if y_scale
        .and_then(|s| s.get("type"))
        .and_then(serde_json::Value::as_str)
        == Some("log")
    {
        return Some(
            y_scale
                .and_then(|s| s.get("log"))
                .and_then(serde_json::Value::as_u64)
                .and_then(|n| u8::try_from(n).ok())
                .unwrap_or(2),
        );
    }
    None
}

fn render_tiny_heatmap(
    input: &PanelRenderInput<'_>,
    buf: &mut Buffer,
    chrome: ChromeLayout,
    grid: Option<&HeatmapGrid>,
) {
    let body = chrome.body;
    if body.width == 0 || body.height == 0 {
        return;
    }
    let right = grid.map_or_else(
        || "No data".to_owned(),
        |g| {
            format!(
                "peak {}",
                format_value(g.max_count, Some("short"), Some(0)).text
            )
        },
    );
    let rw = (text_width(&right) as u16).min(body.width);
    write_text_right(
        buf,
        body.x.saturating_add(body.width),
        body.y,
        rw,
        &right,
        input.theme.fog_style(),
    );
    let rem = body.width.saturating_sub(rw).saturating_sub(1);
    if rem > 0 {
        let title = if input.panel.title.is_empty() {
            "heatmap"
        } else {
            input.panel.title.as_str()
        };
        write_text(buf, body.x, body.y, rem, title, input.theme.title_style());
    }
}
