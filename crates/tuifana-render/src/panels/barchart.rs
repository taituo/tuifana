//! BarChart panel renderer: grouped, stacked, and percent modes; vertical and
//! horizontal orientations; eighth-block sub-cell precision.

use crate::axis::build_numeric_axis;
use crate::chart::axes::{
    category_labels_fit_single_row, paint_category_x_axis_rows, paint_left_y_axis,
};
use crate::chart::legend::{LegendItem, compute_legend_height, paint_legend};
use crate::chart::{PlotFrame, norm_to_cell_y, norm_to_eighth_y};
use crate::chrome::{ChromeLayout, paint_empty_state, paint_error_body, paint_panel_chrome};
use crate::output::{HitKind, HitRegion, PanelRenderInput, PanelRenderOutput, SizeClass};
use crate::text::{set_cell, text_width, write_text, write_text_right};
use crate::theme::Theme;
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier, Style};
use tuifana_frame::{FieldKind, SeriesSummary, summarize_values};
use tuifana_model::{
    FieldConfig, Rgb, StackingMode, UtcDateTime, format_axis_ticks_consistent, format_value,
    parse_color_spec, resolve_field_config, sanitize_terminal_text,
};

struct BarSeries {
    index: usize,
    name: String,
    values: Vec<Option<f64>>,
    summary: SeriesSummary,
    config: FieldConfig,
    color: Color,
    hidden: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Orientation {
    Vertical,
    Horizontal,
}

/// Render a Grafana `barchart` panel purely into a `PanelRenderOutput`.
#[must_use]
pub fn render_barchart(input: &PanelRenderInput<'_>) -> PanelRenderOutput {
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

    let (categories, series) = extract_bar_data(input);
    let has_data =
        !categories.is_empty() && series.iter().any(|s| !s.hidden && s.summary.count > 0);

    if size_class == SizeClass::Tiny || chrome.body.height <= 2 {
        render_tiny_bar(input, &mut buffer, chrome, &categories, &series);
        return PanelRenderOutput {
            buffer,
            hit_regions,
            size_class,
            plot_area: Some(chrome.body),
            x_domain: None,
            y_domain: None,
            y_right_domain: None,
            notices: Vec::new(),
        };
    }

    let body = chrome.body;
    if !has_data {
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
            x_domain: None,
            y_domain: None,
            y_right_domain: None,
            notices: Vec::new(),
        };
    }

    let stacking = parse_stacking(input);
    let orientation = parse_orientation(&input.panel.options);

    match orientation {
        Orientation::Vertical => render_vertical(
            input,
            &mut buffer,
            body,
            size_class,
            &categories,
            &series,
            stacking,
            &mut hit_regions,
        ),
        Orientation::Horizontal => render_horizontal(
            input,
            &mut buffer,
            body,
            size_class,
            &categories,
            &series,
            stacking,
            &mut hit_regions,
        ),
    }
}

#[allow(clippy::too_many_arguments)]
fn render_vertical(
    input: &PanelRenderInput<'_>,
    buf: &mut Buffer,
    body: Rect,
    size_class: SizeClass,
    categories: &[String],
    series: &[BarSeries],
    stacking: StackingMode,
    hit_regions: &mut Vec<HitRegion>,
) -> PanelRenderOutput {
    let theme = input.theme;
    let legend_opts = input.panel.legend_options();
    let legend_h = compute_legend_height(&legend_opts, series.len(), body.height, size_class);
    let approx_plot_h = body
        .height
        .saturating_sub(legend_h)
        .saturating_sub(if size_class == SizeClass::Full { 2 } else { 1 })
        .max(1);

    let (data_min, data_max) = compute_bar_range(categories.len(), series, stacking);
    let defaults = &input.panel.field_config.defaults;
    let unit = if stacking == StackingMode::Percent {
        Some("percent")
    } else {
        defaults.unit.as_deref()
    };
    let max_ticks = if approx_plot_h >= 5 {
        (usize::from(approx_plot_h) / 3).clamp(3, 6)
    } else {
        2
    };
    let (fmin, fmax) = if stacking == StackingMode::Percent {
        (Some(0.0), Some(100.0))
    } else {
        (
            defaults
                .min
                .or(if data_min >= 0.0 { Some(0.0) } else { None }),
            defaults.max,
        )
    };
    let y_axis = build_numeric_axis(data_min, data_max, fmin, fmax, max_ticks, unit, None);

    // Check if category names fit on a single row; if narrow and vertical space allows,
    // reserve one extra staggered label row so no category name is silently hidden.
    let mut probe_hits = Vec::new();
    let Some(probe_frame) = PlotFrame::compute(
        body,
        Some(&y_axis),
        None,
        legend_h,
        size_class,
        &mut probe_hits,
    ) else {
        paint_empty_state(buf, body, "Too narrow", theme);
        return PanelRenderOutput {
            buffer: buf.clone(),
            hit_regions: hit_regions.clone(),
            size_class,
            plot_area: None,
            x_domain: None,
            y_domain: None,
            y_right_domain: None,
            notices: Vec::new(),
        };
    };
    let probe_w = probe_frame.plot_area.width;
    let probe_shown = categories.len().min((usize::from(probe_w) / 3).max(1));
    let probe_group_w = (probe_w / (probe_shown.max(1) as u16)).max(2);
    let probe_labels: Vec<(u16, String)> = (0..probe_shown)
        .filter_map(|ci| {
            let gx = (ci as u16).saturating_mul(probe_group_w);
            let gw = probe_group_w.min(probe_w.saturating_sub(gx));
            categories
                .get(ci)
                .map(|c| (gx.saturating_add(gw / 2), c.clone()))
        })
        .collect();
    let stagger_rows: u16 = if probe_frame.x_axis_h > 0
        && probe_labels.len() >= 2
        && !category_labels_fit_single_row(probe_w, &probe_labels)
        && body.height >= legend_h.saturating_add(7)
    {
        2
    } else {
        1
    };
    let extra_x_row = stagger_rows.saturating_sub(1);

    let Some(frame) = PlotFrame::compute(
        body,
        Some(&y_axis),
        None,
        legend_h.saturating_add(extra_x_row),
        size_class,
        hit_regions,
    ) else {
        paint_empty_state(buf, body, "Too narrow", theme);
        return PanelRenderOutput {
            buffer: buf.clone(),
            hit_regions: hit_regions.clone(),
            size_class,
            plot_area: None,
            x_domain: None,
            y_domain: None,
            y_right_domain: None,
            notices: Vec::new(),
        };
    };

    let plot = frame.plot_area;

    // Quiet sparse horizontal gridlines
    for tick in &y_axis.ticks {
        let cy = norm_to_cell_y(tick.norm, usize::from(plot.height));
        let y = plot.y.saturating_add(cy as u16);
        let mut cx = plot.x;
        while cx < plot.right() {
            set_cell(buf, cx, y, "·", theme.ridge_style());
            cx = cx.saturating_add(2);
        }
    }

    // Explicit zero baseline when axis spans negative and positive values
    if y_axis.min < 0.0
        && y_axis.max > 0.0
        && let Some(zn) = y_axis.normalize(0.0)
    {
        let zy = plot
            .y
            .saturating_add(norm_to_cell_y(zn, usize::from(plot.height)) as u16);
        for cx in plot.left()..plot.right() {
            set_cell(buf, cx, zy, "─", theme.ridge_style());
        }
    }

    let visible: Vec<&BarSeries> = series.iter().filter(|s| !s.hidden).collect();
    let cat_count = categories.len();
    let max_cats = (usize::from(plot.width) / 3).max(1);
    let shown_cats = cat_count.min(max_cats);
    let group_w = (plot.width / (shown_cats as u16)).max(2);

    let mut x_labels: Vec<(u16, String)> = Vec::with_capacity(shown_cats);
    let mut series_has_too_small: Vec<bool> = vec![false; series.len()];

    for ci in 0..shown_cats {
        let gx = plot.x.saturating_add((ci as u16).saturating_mul(group_w));
        let gw = group_w.min(plot.right().saturating_sub(gx));
        let center_col = gx.saturating_sub(plot.x).saturating_add(gw / 2);
        if let Some(cat_name) = categories.get(ci) {
            x_labels.push((center_col, cat_name.clone()));
        }

        let inner_w = gw.saturating_sub(1).max(1);
        match stacking {
            StackingMode::None => {
                let s_cnt = visible.len().max(1);
                let bar_w = (usize::from(inner_w) / s_cnt).max(1) as u16;
                let total_bars_w = bar_w.saturating_mul(s_cnt as u16);
                let start_x = gx.saturating_add(gw.saturating_sub(total_bars_w) / 2);

                for (si, s) in visible.iter().enumerate() {
                    let Some(v) = s
                        .values
                        .get(ci)
                        .copied()
                        .flatten()
                        .filter(|x| x.is_finite())
                    else {
                        continue;
                    };
                    let bx = start_x.saturating_add((si as u16).saturating_mul(bar_w));
                    if bx >= plot.right() {
                        break;
                    }
                    let bw = bar_w.min(plot.right().saturating_sub(bx));
                    let zero_norm = y_axis.normalize(0.0).unwrap_or(0.0).clamp(0.0, 1.0);
                    let val_norm = y_axis.normalize(v).unwrap_or(0.0).clamp(0.0, 1.0);
                    paint_vert_bar_segment(buf, plot, bx, bw, zero_norm, val_norm, s.color, theme);
                }
            }
            StackingMode::Normal | StackingMode::Percent => {
                let bar_w = inner_w.clamp(1, 6);
                let bx = gx.saturating_add(gw.saturating_sub(bar_w) / 2);
                let total_pos: f64 = visible
                    .iter()
                    .filter_map(|s| {
                        s.values
                            .get(ci)
                            .copied()
                            .flatten()
                            .filter(|x| x.is_finite() && *x > 0.0)
                    })
                    .sum();
                let mut pos_acc = 0.0_f64;
                let mut neg_acc = 0.0_f64;
                let mut slices: Vec<(usize, usize, usize, Color)> = Vec::new();
                let plot_h = usize::from(plot.height);

                for s in &visible {
                    let Some(raw_v) = s
                        .values
                        .get(ci)
                        .copied()
                        .flatten()
                        .filter(|x| x.is_finite())
                    else {
                        continue;
                    };
                    let v = if stacking == StackingMode::Percent {
                        if total_pos > 1e-12 && raw_v > 0.0 {
                            (raw_v / total_pos) * 100.0
                        } else {
                            0.0
                        }
                    } else {
                        raw_v
                    };
                    if v.abs() <= 1e-12 {
                        continue;
                    }
                    let (lo_n, hi_n) = if v > 0.0 {
                        let lo = y_axis.normalize(pos_acc).unwrap_or(0.0).clamp(0.0, 1.0);
                        pos_acc += v;
                        let hi = y_axis.normalize(pos_acc).unwrap_or(0.0).clamp(0.0, 1.0);
                        (lo, hi)
                    } else {
                        let hi = y_axis.normalize(neg_acc).unwrap_or(0.0).clamp(0.0, 1.0);
                        neg_acc += v;
                        let lo = y_axis.normalize(neg_acc).unwrap_or(0.0).clamp(0.0, 1.0);
                        (lo, hi)
                    };
                    let lo_e = norm_to_eighth_y(lo_n.min(hi_n), plot_h);
                    let hi_e = norm_to_eighth_y(lo_n.max(hi_n), plot_h);
                    if hi_e <= lo_e {
                        if let Some(flag) = series_has_too_small.get_mut(s.index) {
                            *flag = true;
                        }
                    } else {
                        slices.push((s.index, lo_e, hi_e, s.color));
                    }
                }

                let undrawn = paint_stacked_vert_bar(buf, plot, bx, bar_w, &slices, theme);
                for s_idx in undrawn {
                    if let Some(flag) = series_has_too_small.get_mut(s_idx) {
                        *flag = true;
                    }
                }
            }
        }
    }

    if cat_count > shown_cats {
        let omitted = cat_count - shown_cats;
        write_text_right(
            buf,
            plot.right(),
            plot.y,
            plot.width,
            &format!("+{omitted}"),
            theme.fog_style(),
        );
    }

    if frame.left_axis_w > 0 {
        paint_left_y_axis(
            buf,
            body.x,
            plot.y,
            frame.left_axis_w,
            plot.height,
            &y_axis,
            theme,
        );
    }

    if frame.x_axis_h > 0 {
        paint_category_x_axis_rows(
            buf,
            plot,
            plot.bottom(),
            frame.show_x_rule,
            frame.left_axis_w > 0,
            &x_labels,
            stagger_rows,
            theme,
        );
    }

    if let Some(raw_legend_area) = frame.legend_area
        && legend_h > 0
    {
        let legend_area = Rect::new(
            raw_legend_area.x,
            raw_legend_area.y.saturating_add(extra_x_row),
            raw_legend_area.width,
            raw_legend_area.height.saturating_sub(extra_x_row),
        );
        let legend_names: Vec<String> = series
            .iter()
            .map(|s| {
                if series_has_too_small.get(s.index).copied().unwrap_or(false) {
                    format!("{} (<1px)", s.name)
                } else {
                    s.name.clone()
                }
            })
            .collect();
        let items: Vec<LegendItem<'_>> = series
            .iter()
            .zip(legend_names.iter())
            .map(|(s, display_name)| LegendItem {
                index: s.index,
                name: display_name.as_str(),
                color: s.color,
                hidden: s.hidden,
                summary: &s.summary,
                unit: s.config.unit.as_deref(),
                decimals: s.config.decimals,
            })
            .collect();
        paint_legend(buf, legend_area, &legend_opts, &items, theme, hit_regions);
    }

    PanelRenderOutput {
        buffer: buf.clone(),
        hit_regions: hit_regions.clone(),
        size_class,
        plot_area: Some(plot),
        x_domain: None,
        y_domain: Some((y_axis.min, y_axis.max)),
        y_right_domain: None,
        notices: Vec::new(),
    }
}

#[allow(clippy::too_many_arguments)]
fn render_horizontal(
    input: &PanelRenderInput<'_>,
    buf: &mut Buffer,
    body: Rect,
    size_class: SizeClass,
    categories: &[String],
    series: &[BarSeries],
    stacking: StackingMode,
    hit_regions: &mut Vec<HitRegion>,
) -> PanelRenderOutput {
    let theme = input.theme;
    let legend_opts = input.panel.legend_options();
    let legend_h = compute_legend_height(&legend_opts, series.len(), body.height, size_class);
    let x_axis_h: u16 = if body.height >= legend_h + 4 { 1 } else { 0 };
    let rows_h = body
        .height
        .saturating_sub(legend_h)
        .saturating_sub(x_axis_h)
        .max(1);

    let label_w = categories
        .iter()
        .map(|c| text_width(c))
        .max()
        .unwrap_or(6)
        .clamp(6, 16)
        .min(usize::from(body.width / 3)) as u16;
    let bar_x = body.x.saturating_add(label_w).saturating_add(2);
    let bar_w = body.width.saturating_sub(label_w).saturating_sub(2);
    if bar_w < 6 {
        paint_empty_state(buf, body, "Too narrow", theme);
        return PanelRenderOutput {
            buffer: buf.clone(),
            hit_regions: hit_regions.clone(),
            size_class,
            plot_area: None,
            x_domain: None,
            y_domain: None,
            y_right_domain: None,
            notices: Vec::new(),
        };
    }

    let visible: Vec<&BarSeries> = series.iter().filter(|s| !s.hidden).collect();
    let (data_min, data_max) = compute_bar_range(categories.len(), series, stacking);
    let max_val = if stacking == StackingMode::Percent {
        100.0
    } else {
        data_max.max(1e-9)
    };
    let min_val = if stacking == StackingMode::Percent {
        0.0
    } else {
        data_min.min(0.0)
    };
    let span = (max_val - min_val).max(1e-12);

    let stride: u16 = if usize::from(rows_h) >= categories.len() * 2 {
        2
    } else {
        1
    };
    let max_cats = (usize::from(rows_h) / usize::from(stride)).max(1);
    let overflowed = categories.len() > max_cats;
    let shown = if overflowed && max_cats >= 2 {
        max_cats - 1
    } else {
        categories.len().min(max_cats)
    };

    let used_h = (shown as u16)
        .saturating_mul(stride)
        .saturating_sub(stride.saturating_sub(1))
        .saturating_add(u16::from(overflowed))
        .min(rows_h);
    let plot_area = Rect::new(bar_x, body.y, bar_w, used_h);
    hit_regions.push(HitRegion {
        rect: plot_area,
        kind: HitKind::PlotArea,
    });

    for (ci, cat) in categories.iter().take(shown).enumerate() {
        let y = body.y.saturating_add((ci as u16).saturating_mul(stride));
        if y >= plot_area.bottom() {
            break;
        }
        write_text(buf, body.x, y, label_w, cat, theme.panel_surface_style());

        match stacking {
            StackingMode::None => {
                // Draw primary (or first visible) bar cleanly, or thin stacked slices if single row
                if let Some(s) = visible.first()
                    && let Some(v) = s
                        .values
                        .get(ci)
                        .copied()
                        .flatten()
                        .filter(|x| x.is_finite())
                {
                    let f0 = ((0.0 - min_val) / span).clamp(0.0, 1.0);
                    let f1 = ((v - min_val) / span).clamp(0.0, 1.0);
                    paint_horiz_bar_segment(
                        buf,
                        bar_x,
                        y,
                        bar_w,
                        f0.min(f1),
                        f0.max(f1),
                        s.color,
                        theme,
                    );
                }
            }
            StackingMode::Normal | StackingMode::Percent => {
                let total_pos: f64 = visible
                    .iter()
                    .filter_map(|s| {
                        s.values
                            .get(ci)
                            .copied()
                            .flatten()
                            .filter(|x| x.is_finite() && *x > 0.0)
                    })
                    .sum();
                let mut acc = 0.0_f64;
                for s in &visible {
                    let Some(raw_v) = s
                        .values
                        .get(ci)
                        .copied()
                        .flatten()
                        .filter(|x| x.is_finite() && *x > 0.0)
                    else {
                        continue;
                    };
                    let v = if stacking == StackingMode::Percent {
                        if total_pos > 1e-12 {
                            (raw_v / total_pos) * 100.0
                        } else {
                            0.0
                        }
                    } else {
                        raw_v
                    };
                    let f0 = ((acc - min_val) / span).clamp(0.0, 1.0);
                    acc += v;
                    let f1 = ((acc - min_val) / span).clamp(0.0, 1.0);
                    paint_horiz_bar_segment(buf, bar_x, y, bar_w, f0, f1, s.color, theme);
                }
            }
        }
    }

    if overflowed {
        let omitted = categories.len().saturating_sub(shown);
        write_text(
            buf,
            body.x,
            plot_area.bottom().saturating_sub(1),
            body.width,
            &format!("+{omitted} more"),
            theme.fog_style(),
        );
    }

    if x_axis_h > 0 {
        let ax_y = plot_area.bottom();
        let unit = if stacking == StackingMode::Percent {
            Some("percent")
        } else {
            input.panel.field_config.defaults.unit.as_deref()
        };
        let ticks = format_axis_ticks_consistent(
            &[min_val, (min_val + max_val) * 0.5, max_val],
            unit,
            (max_val - min_val) * 0.5,
        );
        if let Some(t0) = ticks.first() {
            write_text(buf, bar_x, ax_y, bar_w / 3, t0, theme.fog_style());
        }
        if let Some(t1) = ticks.get(1) {
            let tw = text_width(t1) as u16;
            let mid_x = bar_x.saturating_add(bar_w.saturating_sub(tw) / 2);
            write_text(buf, mid_x, ax_y, tw, t1, theme.fog_style());
        }
        if let Some(t2) = ticks.get(2) {
            write_text_right(
                buf,
                bar_x.saturating_add(bar_w),
                ax_y,
                bar_w / 3,
                t2,
                theme.fog_style(),
            );
        }
    }

    if legend_h > 0 {
        let ly = plot_area.bottom().saturating_add(x_axis_h);
        if ly < body.bottom() {
            let leg_area = Rect::new(
                body.x,
                ly,
                body.width,
                body.bottom().saturating_sub(ly).min(legend_h),
            );
            let items: Vec<LegendItem<'_>> = series
                .iter()
                .map(|s| LegendItem {
                    index: s.index,
                    name: &s.name,
                    color: s.color,
                    hidden: s.hidden,
                    summary: &s.summary,
                    unit: s.config.unit.as_deref(),
                    decimals: s.config.decimals,
                })
                .collect();
            paint_legend(buf, leg_area, &legend_opts, &items, theme, hit_regions);
        }
    }

    PanelRenderOutput {
        buffer: buf.clone(),
        hit_regions: hit_regions.clone(),
        size_class,
        plot_area: Some(plot_area),
        x_domain: Some((min_val, max_val)),
        y_domain: None,
        y_right_domain: None,
        notices: Vec::new(),
    }
}

/// Composite a stacked vertical bar strictly in eighth-row space so every slice gets
/// its exact share of eighths and a small slice never overwrites or steals height from
/// a neighbour. Returns the series indices of any slices that could not be rendered
/// in any cell (too small to draw without distorting a neighbour).
fn paint_stacked_vert_bar(
    buf: &mut Buffer,
    plot: Rect,
    x: u16,
    w: u16,
    slices: &[(usize, usize, usize, Color)],
    theme: &Theme,
) -> Vec<usize> {
    const VERT_EIGHTHS: [&str; 8] = ["▁", "▂", "▃", "▄", "▅", "▆", "▇", "█"];
    let plot_h = usize::from(plot.height);
    let total_e = plot_h * 8;
    if total_e == 0 || w == 0 || slices.is_empty() {
        return Vec::new();
    }

    let mut eighths: Vec<Option<(usize, Color)>> = vec![None; total_e];
    for &(s_idx, lo_e, hi_e, color) in slices {
        let lo = lo_e.min(total_e);
        let hi = hi_e.min(total_e);
        for slot in eighths.iter_mut().take(hi).skip(lo) {
            *slot = Some((s_idx, color));
        }
    }

    let mut drawn_series: Vec<usize> = Vec::new();

    for row in 0..plot_h {
        let from_bot = plot_h - 1 - row;
        let cell_bot = from_bot * 8;
        let cell_slice = eighths.get(cell_bot..cell_bot + 8).unwrap_or(&[]);

        // Extract contiguous runs of `(Option<(series_idx, color)>, count)` from bottom to top.
        let mut runs: Vec<(Option<(usize, Color)>, usize)> = Vec::new();
        for &entry in cell_slice {
            if let Some(last) = runs.last_mut()
                && last.0 == entry
            {
                last.1 += 1;
            } else {
                runs.push((entry, 1));
            }
        }

        let filled_runs: Vec<(usize, Color, usize, usize)> = {
            let mut out = Vec::new();
            let mut off = 0usize;
            for &(opt, len) in &runs {
                if let Some((s_idx, color)) = opt {
                    out.push((s_idx, color, off, off + len));
                }
                off += len;
            }
            out
        };
        if filled_runs.is_empty() {
            continue;
        }

        let y = plot.y.saturating_add(row as u16);

        // Single-color run inside this cell
        if filled_runs.len() == 1
            && let Some(&(s_idx, color, lo, hi)) = filled_runs.first()
        {
            let filled = hi - lo;
            drawn_series.push(s_idx);
            let style = if theme.is_no_color() {
                Style::default().add_modifier(Modifier::BOLD)
            } else {
                Style::default().fg(color).bg(theme.ice())
            };
            let (sym, cell_style) = if lo == 0 && hi == 8 {
                ("█", style)
            } else if lo == 0 {
                (VERT_EIGHTHS.get(filled - 1).copied().unwrap_or("█"), style)
            } else if hi == 8 {
                if theme.is_no_color() {
                    (if filled >= 3 { "▀" } else { "▔" }, style)
                } else if filled == 4 {
                    ("▀", Style::default().fg(color).bg(theme.ice()))
                } else {
                    let lower_empty = (8 - filled).clamp(1, 7);
                    (
                        VERT_EIGHTHS.get(lower_empty - 1).copied().unwrap_or("▄"),
                        Style::default().fg(theme.ice()).bg(color),
                    )
                }
            } else if lo >= 4 {
                (if filled >= 2 { "▀" } else { "▔" }, style)
            } else {
                (VERT_EIGHTHS.get(filled - 1).copied().unwrap_or("▄"), style)
            };
            for dx in 0..w {
                set_cell(buf, x.saturating_add(dx), y, sym, cell_style);
            }
            continue;
        }

        // Multi-color cell: a terminal cell can paint 2 exact bands when full (`lo=0, hi=8`),
        // or the bottom anchored run cleanly without stretching a tiny top slice over it.
        let first = filled_runs.first().copied();
        let last = filled_runs.last().copied();
        if let (Some((s0, c0, lo0, hi0)), Some((s1, c1, _lo1, hi1))) = (first, last) {
            if lo0 == 0 && hi1 == 8 && !theme.is_no_color() {
                // Exact 2-color boundary inside a full cell!
                // If 3+ runs sit in one cell, keep the bottom run (`s0`) and top run (`s1`)
                // at the boundary where `s0` ends (`hi0`), leaving any middle 1-eighth sliver
                // out of `drawn_series` so it is reported in the legend instead of stealing height.
                drawn_series.push(s0);
                drawn_series.push(s1);
                let split = hi0.clamp(1, 7);
                let sym = VERT_EIGHTHS.get(split - 1).copied().unwrap_or("▄");
                let style = Style::default().fg(c0).bg(c1);
                for dx in 0..w {
                    set_cell(buf, x.saturating_add(dx), y, sym, style);
                }
            } else if lo0 == 0 {
                // Partial top cell containing `c0` (0..hi0) + small upper slice(s) + empty above.
                // Never inflate a tiny upper slice to steal `c0`'s lower eighths; draw `c0` at its
                // true height `hi0` (and leave any undrawn tiny upper slice to be marked in legend).
                drawn_series.push(s0);
                let sym = VERT_EIGHTHS
                    .get(hi0.saturating_sub(1).min(7))
                    .copied()
                    .unwrap_or("▄");
                let style = if theme.is_no_color() {
                    Style::default().add_modifier(Modifier::BOLD)
                } else {
                    Style::default().fg(c0).bg(theme.ice())
                };
                for dx in 0..w {
                    set_cell(buf, x.saturating_add(dx), y, sym, style);
                }
            } else if hi1 == 8 {
                // Top-anchored cell (e.g. baseline 4..8 split between two small slices):
                // give the larger slice its true top band without merging colors.
                let (win_s, win_c, win_len) = filled_runs
                    .iter()
                    .copied()
                    .max_by_key(|&(_, _, a, b)| b - a)
                    .map(|(s, c, a, b)| (s, c, b - a))
                    .unwrap_or((s1, c1, 1));
                drawn_series.push(win_s);
                let lower_empty = (8 - win_len).clamp(1, 7);
                let style = if theme.is_no_color() {
                    Style::default().add_modifier(Modifier::BOLD)
                } else {
                    Style::default().fg(theme.ice()).bg(win_c)
                };
                let sym = if theme.is_no_color() {
                    "▀"
                } else {
                    VERT_EIGHTHS.get(lower_empty - 1).copied().unwrap_or("▄")
                };
                for dx in 0..w {
                    set_cell(buf, x.saturating_add(dx), y, sym, style);
                }
            }
        }
    }

    let mut undrawn = Vec::new();
    for &(s_idx, _, _, _) in slices {
        if !drawn_series.contains(&s_idx) && !undrawn.contains(&s_idx) {
            undrawn.push(s_idx);
        }
    }
    undrawn
}

#[allow(clippy::too_many_arguments)]
fn paint_vert_bar_segment(
    buf: &mut Buffer,
    plot: Rect,
    x: u16,
    w: u16,
    norm_a: f64,
    norm_b: f64,
    color: Color,
    theme: &Theme,
) {
    const VERT_EIGHTHS: [&str; 8] = ["▁", "▂", "▃", "▄", "▅", "▆", "▇", "█"];
    let lo = norm_a.min(norm_b).clamp(0.0, 1.0);
    let hi = norm_a.max(norm_b).clamp(0.0, 1.0);
    // Use the exact same vertical coordinate mapping as `norm_to_cell_y` so zero-line,
    // ticks, bar bases, and bar ends (both positive and negative) align identically.
    let lo_e = norm_to_eighth_y(lo, usize::from(plot.height));
    let hi_e = norm_to_eighth_y(hi, usize::from(plot.height));
    if hi_e <= lo_e {
        return;
    }

    let style = if theme.is_no_color() {
        Style::default().add_modifier(Modifier::BOLD)
    } else {
        Style::default().fg(color).bg(theme.ice())
    };

    for row in 0..usize::from(plot.height) {
        let from_bot = usize::from(plot.height) - 1 - row;
        let cell_bot = from_bot * 8;
        let cell_top = cell_bot + 8;
        if hi_e <= cell_bot || lo_e >= cell_top {
            continue;
        }
        let seg_lo = lo_e.max(cell_bot);
        let seg_hi = hi_e.min(cell_top);
        let filled = seg_hi.saturating_sub(seg_lo);
        if filled == 0 {
            continue;
        }
        let y = plot.y.saturating_add(row as u16);

        for dx in 0..w {
            let cx = x.saturating_add(dx);
            let prev_fg = existing_bar_color(buf, cx, y, theme);

            if seg_lo == cell_bot && seg_hi == cell_top {
                // Full cell filled
                set_cell(buf, cx, y, "█", style);
            } else if seg_lo == cell_bot {
                // Bottom-anchored segment (top of a positive bar or upper portion of negative zero cell)
                let sym = VERT_EIGHTHS
                    .get(filled.saturating_sub(1).min(7))
                    .copied()
                    .unwrap_or("█");
                set_cell(buf, cx, y, sym, style);
            } else if seg_hi == cell_top {
                // Top-anchored segment (base of a positive bar at the 0 midline, bottom end of a
                // negative bar, or upper half of a stacked transition).
                if theme.is_no_color() {
                    let sym = if filled >= 3 { "▀" } else { "▔" };
                    set_cell(buf, cx, y, sym, style);
                } else {
                    let under_bg = prev_fg.unwrap_or_else(|| theme.ice());
                    if filled == 4 {
                        set_cell(buf, cx, y, "▀", Style::default().fg(color).bg(under_bg));
                    } else {
                        // Invert fg/bg with lower `(8 - filled)` eighths block for exact 1/8th top fill!
                        let lower_empty = (8 - filled).clamp(1, 7);
                        let sym = VERT_EIGHTHS.get(lower_empty - 1).copied().unwrap_or("▄");
                        set_cell(buf, cx, y, sym, Style::default().fg(under_bg).bg(color));
                    }
                }
            } else if prev_fg.is_some() {
                // Stacked segment ending strictly below `cell_top`: end accurately at `seg_hi`
                // with empty background above so the bar never reads taller than its true value.
                let height_from_bot = seg_hi.saturating_sub(cell_bot);
                let sym = VERT_EIGHTHS
                    .get(height_from_bot.saturating_sub(1).min(7))
                    .copied()
                    .unwrap_or("▄");
                set_cell(buf, cx, y, sym, style);
            } else if seg_lo >= cell_bot + 4 {
                // Tiny positive bar strictly inside upper half of the zero row
                let sym = if filled >= 2 { "▀" } else { "▔" };
                set_cell(buf, cx, y, sym, style);
            } else if seg_hi <= cell_bot + 4 {
                // Tiny negative bar strictly inside lower half of the zero row: anchor to midline
                set_cell(buf, cx, y, "▄", style);
            } else {
                let sym = VERT_EIGHTHS
                    .get(filled.saturating_sub(1).min(7))
                    .copied()
                    .unwrap_or("▄");
                set_cell(buf, cx, y, sym, style);
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn paint_horiz_bar_segment(
    buf: &mut Buffer,
    x: u16,
    y: u16,
    w: u16,
    f0: f64,
    f1: f64,
    color: Color,
    theme: &Theme,
) {
    const EIGHTHS: [&str; 8] = ["▏", "▎", "▍", "▌", "▋", "▊", "▉", "█"];
    let total_e = (usize::from(w) * 8) as f64;
    let lo_e = (f0.clamp(0.0, 1.0) * total_e).round() as usize;
    let hi_e = (f1.clamp(0.0, 1.0) * total_e).round() as usize;
    if hi_e <= lo_e {
        return;
    }
    let style = if theme.is_no_color() {
        Style::default().add_modifier(Modifier::BOLD)
    } else {
        Style::default().fg(color).bg(theme.ice())
    };
    for col in 0..usize::from(w) {
        let cell_l = col * 8;
        let cell_r = cell_l + 8;
        if hi_e <= cell_l || lo_e >= cell_r {
            continue;
        }
        let filled = hi_e.min(cell_r).saturating_sub(lo_e.max(cell_l));
        if filled > 0 {
            let cx = x.saturating_add(col as u16);
            let prev_fg = existing_bar_color(buf, cx, y, theme);
            let is_right_split = lo_e > cell_l && hi_e >= cell_r;
            if is_right_split
                && !theme.is_no_color()
                && let Some(pfg) = prev_fg
            {
                set_cell(buf, cx, y, "▐", Style::default().fg(color).bg(pfg));
            } else {
                let sym = EIGHTHS
                    .get(filled.saturating_sub(1).min(7))
                    .copied()
                    .unwrap_or("█");
                set_cell(buf, cx, y, sym, style);
            }
        }
    }
}

fn existing_bar_color(buf: &Buffer, x: u16, y: u16, theme: &Theme) -> Option<Color> {
    let cell = buf.cell((x, y))?;
    let is_bar_glyph = matches!(
        cell.symbol(),
        "▁" | "▂"
            | "▃"
            | "▄"
            | "▅"
            | "▆"
            | "▇"
            | "█"
            | "▀"
            | "▔"
            | "▏"
            | "▎"
            | "▍"
            | "▌"
            | "▋"
            | "▊"
            | "▉"
            | "▐"
    );
    if !is_bar_glyph {
        return None;
    }
    let fg = cell.fg;
    if fg == Color::Reset || fg == theme.ridge() || fg == theme.ice() || fg == theme.snow() {
        None
    } else {
        Some(fg)
    }
}

fn extract_bar_data(input: &PanelRenderInput<'_>) -> (Vec<String>, Vec<BarSeries>) {
    let Some(frame) = input.frames.first() else {
        return (Vec::new(), Vec::new());
    };
    let rows = frame.row_count();
    if rows == 0 {
        return (Vec::new(), Vec::new());
    }

    // Categories come from first string field, else time field, else row indices ("#1", "#2", ...).
    let categories: Vec<String> =
        if let Some(sf) = frame.fields.iter().find(|f| f.kind() == FieldKind::String) {
            (0..rows)
                .map(|r| sanitize_terminal_text(sf.as_str(r).unwrap_or("—")))
                .collect()
        } else if let Some(tf) = frame.first_time_field() {
            (0..rows)
                .map(|r| {
                    tf.as_time(r).map_or_else(
                        || format!("#{r}"),
                        |t| UtcDateTime::from_epoch_ms(t).format_axis_tick(3_600_000),
                    )
                })
                .collect()
        } else {
            (0..rows).map(|r| format!("#{}", r + 1)).collect()
        };

    let mut series = Vec::new();
    for (idx, field) in frame.numeric_fields().enumerate() {
        let raw_name = field.display_name(frame.name.as_deref());
        let cfg = resolve_field_config(
            &input.panel.field_config,
            &raw_name,
            "number",
            frame.ref_id.as_deref(),
            field.config.as_ref(),
        );
        let name = sanitize_terminal_text(
            cfg.display_name
                .as_deref()
                .filter(|s| !s.is_empty())
                .unwrap_or(&raw_name),
        );
        let values: Vec<Option<f64>> = (0..rows).map(|r| field.as_f64(r)).collect();
        let summary = summarize_values(&values);
        let rgb = resolve_bar_rgb(&cfg, idx, input.theme);
        let hidden_set = input
            .context
            .hidden_series
            .is_some_and(|set| set.contains(&name));
        let hidden_iso = input.context.isolated_series.is_some_and(|iso| iso != name);
        series.push(BarSeries {
            index: idx,
            name,
            values,
            summary,
            config: cfg,
            color: input.theme.adapt_rgb(rgb),
            hidden: hidden_set || hidden_iso,
        });
    }

    (categories, series)
}

fn resolve_bar_rgb(cfg: &FieldConfig, idx: usize, theme: &Theme) -> Rgb {
    if let Some(ref fc) = cfg.color
        && fc.mode == "fixed"
        && let Some(ref fixed) = fc.fixed_color
        && let Some(spec) = parse_color_spec(fixed)
        && let Some(rgb) = theme.resolve_color_spec(spec)
    {
        return rgb;
    }
    theme.series_rgb(idx)
}

fn compute_bar_range(cat_len: usize, series: &[BarSeries], stacking: StackingMode) -> (f64, f64) {
    if stacking == StackingMode::Percent {
        return (0.0, 100.0);
    }
    let mut lo = f64::INFINITY;
    let mut hi = f64::NEG_INFINITY;
    match stacking {
        StackingMode::None => {
            for s in series.iter().filter(|s| !s.hidden) {
                for &opt in &s.values {
                    if let Some(v) = opt.filter(|x| x.is_finite()) {
                        lo = lo.min(v);
                        hi = hi.max(v);
                    }
                }
            }
        }
        StackingMode::Normal | StackingMode::Percent => {
            for ci in 0..cat_len {
                let mut pos = 0.0_f64;
                let mut neg = 0.0_f64;
                for s in series.iter().filter(|s| !s.hidden) {
                    if let Some(v) = s
                        .values
                        .get(ci)
                        .copied()
                        .flatten()
                        .filter(|x| x.is_finite())
                    {
                        if v >= 0.0 {
                            pos += v;
                        } else {
                            neg += v;
                        }
                    }
                }
                lo = lo.min(neg);
                hi = hi.max(pos);
            }
        }
    }
    if !lo.is_finite() || !hi.is_finite() {
        (0.0, 1.0)
    } else {
        (lo, hi)
    }
}

fn parse_stacking(input: &PanelRenderInput<'_>) -> StackingMode {
    if let Some(s) = input
        .panel
        .options
        .get("stacking")
        .and_then(serde_json::Value::as_str)
    {
        return match s {
            "normal" => StackingMode::Normal,
            "percent" => StackingMode::Percent,
            _ => StackingMode::None,
        };
    }
    input.panel.field_config.defaults.custom.stacking.mode
}

fn parse_orientation(options: &serde_json::Value) -> Orientation {
    match options
        .get("orientation")
        .and_then(serde_json::Value::as_str)
        .unwrap_or("vertical")
    {
        "horizontal" => Orientation::Horizontal,
        _ => Orientation::Vertical,
    }
}

fn render_tiny_bar(
    input: &PanelRenderInput<'_>,
    buf: &mut Buffer,
    chrome: ChromeLayout,
    categories: &[String],
    series: &[BarSeries],
) {
    let body = chrome.body;
    if body.width == 0 || body.height == 0 {
        return;
    }
    let right = if let Some(s) = series.iter().find(|s| !s.hidden && s.summary.count > 0)
        && let Some(max_v) = s.summary.max
    {
        let fmt = format_value(max_v, s.config.unit.as_deref(), s.config.decimals).text;
        format!("max {fmt} ({} cats)", categories.len())
    } else {
        "No data".to_owned()
    };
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
            "barchart"
        } else {
            input.panel.title.as_str()
        };
        write_text(buf, body.x, body.y, rem, title, input.theme.title_style());
    }
}
