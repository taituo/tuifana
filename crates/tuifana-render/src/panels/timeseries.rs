//! Timeseries (and legacy `graph`) panel renderer.
//!
//! Coordinates series resolution, Y/X domain computation, and Tiny adaptation while
//! delegating plot framing, axes, strokes, thresholds, annotations, crosshair,
//! legends, and tooltips to `crate::chart`.

use crate::axis::{NumericAxis, build_numeric_axis};
use crate::canvas::BrailleCanvas;
use crate::chart::PlotFrame;
use crate::chart::axes::{paint_left_y_axis, paint_right_y_axis};
use crate::chart::legend::{LegendItem, compute_legend_height, paint_legend};
use crate::chart::strokes::{
    StrokeSeries, draw_annotations, draw_crosshair, draw_horizontal_grid, draw_stacked_series,
    draw_threshold_bands, draw_threshold_lines, draw_unstacked_series, paint_annotation_markers,
    paint_threshold_labels,
};
use crate::chart::tooltip::{TooltipRow, paint_floating_tooltip};
use crate::chrome::{ChromeLayout, paint_empty_state, paint_error_body, paint_panel_chrome};
use crate::output::{PanelRenderInput, PanelRenderOutput, SizeClass};
use crate::text::{sparkline_cells, text_width, write_text, write_text_right};
use crate::theme::Theme;
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier, Style};
use tuifana_frame::{
    ColumnBucket, ExtractedSeries, SeriesSummary, downsample_min_max, extract_time_series,
    summarize_values,
};
use tuifana_model::{
    AxisPlacement, FieldConfig, Rgb, ScaleType, StackingMode, TimeRange, UtcDateTime, format_value,
    parse_color_spec, resolve_field_config, sanitize_terminal_text,
};

struct ResolvedSeries {
    index: usize,
    name: String,
    times: Vec<i64>,
    values: Vec<Option<f64>>,
    config: FieldConfig,
    summary: SeriesSummary,
    rgb: Rgb,
    color: Color,
    hidden: bool,
    right_axis: bool,
}

/// Render a timeseries (or legacy graph) panel purely into a `PanelRenderOutput`.
#[must_use]
pub fn render_timeseries(input: &PanelRenderInput<'_>) -> PanelRenderOutput {
    let area = Rect::new(0, 0, input.size.width, input.size.height);
    let mut buffer = Buffer::empty(area);
    let mut hit_regions = Vec::new();
    let mut notices = Vec::new();
    let size_class = SizeClass::from_size(input.size);

    for u in &input.panel.unsupported {
        notices.push(format!("{}: {}", u.category, u.name));
    }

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
            notices,
        };
    }

    let extracted = extract_time_series(input.frames);
    let series = resolve_all_series(input, &extracted, &mut notices);

    if size_class == SizeClass::Tiny || chrome.body.width < 10 || chrome.body.height < 3 {
        render_tiny(input, &mut buffer, chrome, &series);
        return PanelRenderOutput {
            buffer,
            hit_regions,
            size_class,
            plot_area: Some(chrome.body),
            x_domain: compute_x_domain(&series, input.context.time_range)
                .map(|r| (r.from_ms as f64, r.to_ms as f64)),
            y_domain: None,
            y_right_domain: None,
            notices,
        };
    }

    let body = chrome.body;
    let has_any_finite = series.iter().any(|s| !s.hidden && s.summary.count > 0);
    if !has_any_finite {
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
            notices,
        };
    }

    let Some(x_range) = compute_x_domain(&series, input.context.time_range) else {
        paint_empty_state(&mut buffer, body, "No data", input.theme);
        return PanelRenderOutput {
            buffer,
            hit_regions,
            size_class,
            plot_area: Some(body),
            x_domain: None,
            y_domain: None,
            y_right_domain: None,
            notices,
        };
    };

    let legend_opts = input.panel.legend_options();
    let legend_h = compute_legend_height(&legend_opts, series.len(), body.height, size_class);
    let approx_plot_h = body
        .height
        .saturating_sub(legend_h)
        .saturating_sub(if size_class == SizeClass::Full { 2 } else { 1 })
        .max(1);

    let stacking = input.panel.field_config.defaults.custom.stacking.mode;
    let (left_axis, right_axis) = build_y_axes(input, &series, x_range, approx_plot_h, stacking);

    let Some(frame) = PlotFrame::compute(
        body,
        left_axis.as_ref(),
        right_axis.as_ref(),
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
            notices,
        };
    };

    let plot_area = frame.plot_area;
    let theme = input.theme;
    let mut canvas = BrailleCanvas::new(plot_area.width, plot_area.height);

    if let Some(ref ax) = left_axis {
        draw_threshold_bands(&mut canvas, ax, &input.panel.field_config.defaults, theme);
        draw_horizontal_grid(&mut canvas, ax, theme);
        draw_threshold_lines(&mut canvas, ax, &input.panel.field_config.defaults, theme);
    }

    draw_annotations(&mut canvas, input.context.annotations, x_range, theme);

    let stroke_series: Vec<StrokeSeries<'_>> = series
        .iter()
        .map(|s| StrokeSeries {
            times: &s.times,
            values: &s.values,
            config: &s.config,
            summary: &s.summary,
            rgb: s.rgb,
            color: s.color,
            hidden: s.hidden,
            right_axis: s.right_axis,
        })
        .collect();

    match stacking {
        StackingMode::None => draw_unstacked_series(
            &mut canvas,
            &stroke_series,
            x_range,
            left_axis.as_ref(),
            right_axis.as_ref(),
            theme,
        ),
        StackingMode::Normal | StackingMode::Percent => {
            if let Some(ref ax) = left_axis {
                draw_stacked_series(&mut canvas, &stroke_series, x_range, ax, stacking, theme);
            }
        }
    }

    draw_crosshair(&mut canvas, input.context.crosshair_time_ms, x_range, theme);
    canvas.paint(&mut buffer, plot_area, theme.ice(), theme.is_no_color());

    if let Some(ref ax) = left_axis {
        paint_threshold_labels(
            &mut buffer,
            plot_area,
            ax,
            &input.panel.field_config.defaults,
            theme,
        );
    }
    paint_annotation_markers(
        &mut buffer,
        plot_area,
        input.context.annotations,
        x_range,
        theme,
    );

    if let Some(ref ax) = left_axis
        && frame.left_axis_w > 0
    {
        paint_left_y_axis(
            &mut buffer,
            body.x,
            plot_area.y,
            frame.left_axis_w,
            plot_area.height,
            ax,
            theme,
        );
    }
    if let Some(ref ax) = right_axis
        && frame.right_axis_w > 0
    {
        paint_right_y_axis(
            &mut buffer,
            plot_area.right(),
            plot_area.y,
            frame.right_axis_w,
            plot_area.height,
            ax,
            theme,
        );
    }

    if frame.x_axis_h > 0 {
        crate::chart::axes::paint_time_x_axis_tz(
            &mut buffer,
            plot_area,
            plot_area.bottom(),
            frame.show_x_rule,
            frame.left_axis_w > 0,
            frame.right_axis_w > 0,
            x_range,
            theme,
            input.context.tz_offset_secs,
            input.context.tz_label,
        );
    }

    if let Some(legend_area) = frame.legend_area {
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
        paint_legend(
            &mut buffer,
            legend_area,
            &legend_opts,
            &items,
            theme,
            &mut hit_regions,
        );
    }

    if let Some((hx, hy)) = input.context.hover_pos
        && hx >= plot_area.left()
        && hx < plot_area.right()
        && hy >= plot_area.top()
        && hy < plot_area.bottom()
        && x_range.duration_ms() > 0
    {
        let rel_x = hx.saturating_sub(plot_area.left());
        let frac = f64::from(rel_x) / f64::from(plot_area.width.saturating_sub(1).max(1));
        let target_ms = x_range.from_ms + (frac * (x_range.duration_ms() as f64)).round() as i64;
        let header =
            UtcDateTime::from_epoch_ms_with_offset(target_ms, input.context.tz_offset_secs)
                .format_axis_tick(60_000);
        let rows: Vec<TooltipRow> = series
            .iter()
            .filter(|s| !s.hidden)
            .map(|s| {
                let val = find_nearest_value(&s.times, &s.values, target_ms).map_or_else(
                    || "null".to_owned(),
                    |v| format_value(v, s.config.unit.as_deref(), s.config.decimals).text,
                );
                TooltipRow {
                    color: s.color,
                    label: s.name.clone(),
                    value: val,
                }
            })
            .collect();
        paint_floating_tooltip(&mut buffer, plot_area, hx, hy, &header, &rows, theme);
    }

    PanelRenderOutput {
        buffer,
        hit_regions,
        size_class,
        plot_area: Some(plot_area),
        x_domain: Some((x_range.from_ms as f64, x_range.to_ms as f64)),
        y_domain: left_axis.map(|a| (a.min, a.max)),
        y_right_domain: right_axis.map(|a| (a.min, a.max)),
        notices,
    }
}

fn resolve_all_series(
    input: &PanelRenderInput<'_>,
    extracted: &[ExtractedSeries<'_>],
    notices: &mut Vec<String>,
) -> Vec<ResolvedSeries> {
    let mut out = Vec::with_capacity(extracted.len());
    for (idx, s) in extracted.iter().enumerate() {
        let cfg = resolve_field_config(
            &input.panel.field_config,
            &s.name,
            "number",
            s.ref_id,
            s.field_config,
        );
        if cfg.custom.hide_from.viz {
            continue;
        }
        if let Some(ref u) = cfg.unit
            && !tuifana_model::is_known_unit(u)
        {
            let msg = format!("unit: {u}");
            if !notices.contains(&msg) {
                notices.push(msg);
            }
        }
        let name = sanitize_terminal_text(
            cfg.display_name
                .as_deref()
                .filter(|d| !d.is_empty())
                .unwrap_or(&s.name),
        );
        let summary = summarize_values(&s.values);
        let rgb = resolve_series_rgb(&cfg, idx, input.theme);
        let color = input.theme.adapt_rgb(rgb);

        let hidden_by_set = input
            .context
            .hidden_series
            .is_some_and(|set| set.contains(&name));
        let hidden_by_isolation = input.context.isolated_series.is_some_and(|iso| iso != name);
        let hidden = hidden_by_set || hidden_by_isolation;
        let right_axis = cfg.custom.axis_placement == AxisPlacement::Right;

        out.push(ResolvedSeries {
            index: idx,
            name,
            times: s.times.clone(),
            values: s.values.clone(),
            config: cfg,
            summary,
            rgb,
            color,
            hidden,
            right_axis,
        });
    }
    out
}

fn resolve_series_rgb(cfg: &FieldConfig, index: usize, theme: &Theme) -> Rgb {
    if let Some(ref fc) = cfg.color
        && fc.mode == "fixed"
        && let Some(ref fixed) = fc.fixed_color
        && let Some(spec) = parse_color_spec(fixed)
        && let Some(rgb) = theme.resolve_color_spec(spec)
    {
        return rgb;
    }
    theme.series_rgb(index)
}

fn compute_x_domain(series: &[ResolvedSeries], explicit: Option<TimeRange>) -> Option<TimeRange> {
    if let Some(r) = explicit
        && r.duration_ms() > 0
    {
        return Some(r);
    }
    let mut lo = i64::MAX;
    let mut hi = i64::MIN;
    for s in series {
        if s.hidden {
            continue;
        }
        for &t in &s.times {
            lo = lo.min(t);
            hi = hi.max(t);
        }
    }
    if lo == i64::MAX || hi == i64::MIN {
        return explicit;
    }
    if lo == hi {
        return Some(TimeRange::new(
            lo.saturating_sub(30_000),
            hi.saturating_add(30_000),
        ));
    }
    Some(TimeRange::new(lo, hi))
}

fn build_y_axes(
    input: &PanelRenderInput<'_>,
    series: &[ResolvedSeries],
    x_range: TimeRange,
    plot_h: u16,
    stacking: StackingMode,
) -> (Option<NumericAxis>, Option<NumericAxis>) {
    let max_ticks = if plot_h >= 5 {
        (usize::from(plot_h) / 3).clamp(3, 6)
    } else {
        2
    };

    if stacking == StackingMode::Percent {
        let ax = build_numeric_axis(
            0.0,
            100.0,
            Some(0.0),
            Some(100.0),
            max_ticks,
            Some("percent"),
            None,
        );
        return (Some(ax), None);
    }

    if stacking == StackingMode::Normal {
        let mut max_sum = 0.0_f64;
        let mut min_sum = 0.0_f64;
        let buckets_per_series: Vec<Vec<ColumnBucket>> = series
            .iter()
            .filter(|s| !s.hidden)
            .map(|s| {
                downsample_min_max(
                    &s.times,
                    &s.values,
                    x_range.from_ms,
                    x_range.to_ms,
                    64,
                    s.config.custom.span_nulls,
                )
            })
            .collect();
        for col in 0..64 {
            let mut pos_sum = 0.0_f64;
            let mut neg_sum = 0.0_f64;
            for bvec in &buckets_per_series {
                if let Some(v) = bvec.get(col).and_then(|b| b.max.map(|(_, v)| v)) {
                    if v >= 0.0 {
                        pos_sum += v;
                    } else {
                        neg_sum += v;
                    }
                }
            }
            max_sum = max_sum.max(pos_sum);
            min_sum = min_sum.min(neg_sum);
        }
        let defaults = &input.panel.field_config.defaults;
        let (fmin, fmax) = input
            .context
            .y_scale_override
            .map_or((defaults.min, defaults.max), |(lo, hi)| {
                (Some(lo), Some(hi))
            });
        let ax = build_numeric_axis(
            min_sum,
            max_sum,
            fmin,
            fmax,
            max_ticks,
            defaults.unit.as_deref(),
            None,
        );
        return (Some(ax), None);
    }

    let left_ax = build_single_side_axis(input, series, false, max_ticks);
    let right_ax = build_single_side_axis(input, series, true, max_ticks);
    (left_ax, right_ax)
}

fn build_single_side_axis(
    input: &PanelRenderInput<'_>,
    series: &[ResolvedSeries],
    right_side: bool,
    max_ticks: usize,
) -> Option<NumericAxis> {
    let side_series: Vec<&ResolvedSeries> = series
        .iter()
        .filter(|s| !s.hidden && s.right_axis == right_side)
        .collect();
    if side_series.is_empty() {
        return None;
    }

    let first_cfg = &side_series.first()?.config;
    let log_base = match first_cfg.custom.scale_distribution.kind {
        ScaleType::Log => Some(first_cfg.custom.scale_distribution.log.unwrap_or(10)),
        ScaleType::Linear | ScaleType::Symlog => None,
    };

    let mut lo = f64::INFINITY;
    let mut hi = f64::NEG_INFINITY;
    for s in &side_series {
        for &opt in &s.values {
            if let Some(v) = opt.filter(|x| x.is_finite()) {
                if log_base.is_some() && v <= 0.0 {
                    continue;
                }
                lo = lo.min(v);
                hi = hi.max(v);
            }
        }
    }

    if !lo.is_finite() || !hi.is_finite() {
        lo = if log_base.is_some() { 1.0 } else { 0.0 };
        hi = if log_base.is_some() { 10.0 } else { 1.0 };
    }

    let (forced_min, forced_max) = if !right_side {
        input
            .context
            .y_scale_override
            .map_or((first_cfg.min, first_cfg.max), |(a, b)| (Some(a), Some(b)))
    } else {
        (first_cfg.min, first_cfg.max)
    };

    Some(build_numeric_axis(
        lo,
        hi,
        forced_min,
        forced_max,
        max_ticks,
        first_cfg.unit.as_deref(),
        log_base,
    ))
}

fn find_nearest_value(times: &[i64], values: &[Option<f64>], target_ms: i64) -> Option<f64> {
    let n = times.len().min(values.len());
    if n == 0 {
        return None;
    }
    let idx = times.partition_point(|&t| t < target_ms);
    let best = if idx == 0 {
        0
    } else if idx >= n {
        n - 1
    } else {
        let t_lo = times.get(idx - 1).copied().unwrap_or(0);
        let t_hi = times.get(idx).copied().unwrap_or(0);
        if (target_ms - t_lo).abs() <= (t_hi - target_ms).abs() {
            idx - 1
        } else {
            idx
        }
    };
    values
        .get(best)
        .copied()
        .flatten()
        .filter(|v| v.is_finite())
}

fn render_tiny(
    input: &PanelRenderInput<'_>,
    buf: &mut Buffer,
    chrome: ChromeLayout,
    series: &[ResolvedSeries],
) {
    let body = chrome.body;
    if body.width == 0 || body.height == 0 {
        return;
    }
    let theme = input.theme;
    let primary = series.iter().find(|s| !s.hidden && s.summary.count > 0);
    let val_str = primary
        .and_then(|s| {
            s.summary
                .last_not_null
                .map(|v| format_value(v, s.config.unit.as_deref(), s.config.decimals).text)
        })
        .unwrap_or_else(|| "—".to_owned());

    let val_style = if let Some(s) = primary {
        if let Some(v) = s.summary.last_not_null
            && let Some(m) = s.config.thresholds.evaluate(v, None)
            && !theme.is_no_color()
        {
            Style::default()
                .fg(theme.severity_color(m.severity))
                .bg(theme.ice())
                .add_modifier(Modifier::BOLD)
        } else if theme.is_no_color() {
            Style::default().add_modifier(Modifier::BOLD)
        } else {
            Style::default()
                .fg(s.color)
                .bg(theme.ice())
                .add_modifier(Modifier::BOLD)
        }
    } else {
        theme.fog_style()
    };

    let val_w = (text_width(&val_str) as u16).min(body.width);
    let right_end = body.x.saturating_add(body.width);

    if buf.area().height == 1 {
        write_text_right(buf, right_end, body.y, val_w, &val_str, val_style);
        let rem = body.width.saturating_sub(val_w).saturating_sub(1);
        if rem == 0 {
            return;
        }
        let title_str = if input.panel.title.is_empty() {
            "timeseries"
        } else {
            input.panel.title.as_str()
        };
        if rem >= 18
            && let Some(s) = primary
        {
            let spark_w = (rem / 3).clamp(6, 16);
            let title_w = rem.saturating_sub(spark_w).saturating_sub(2);
            write_text(buf, body.x, body.y, title_w, title_str, theme.title_style());
            let spark = sparkline_cells(&s.values, usize::from(spark_w));
            let spark_x = right_end
                .saturating_sub(val_w)
                .saturating_sub(1)
                .saturating_sub(spark_w);
            let spark_style = if theme.is_no_color() {
                Style::default()
            } else {
                Style::default().fg(s.color).bg(theme.ice())
            };
            write_text(buf, spark_x, body.y, spark_w, &spark, spark_style);
        } else {
            write_text(buf, body.x, body.y, rem, title_str, theme.title_style());
        }
    } else {
        write_text_right(buf, right_end, body.y, val_w, &val_str, val_style);
        let spark_w = body.width.saturating_sub(val_w).saturating_sub(1);
        if spark_w >= 4
            && let Some(s) = primary
        {
            let spark = sparkline_cells(&s.values, usize::from(spark_w));
            let spark_style = if theme.is_no_color() {
                Style::default()
            } else {
                Style::default().fg(s.color).bg(theme.ice())
            };
            write_text(buf, body.x, body.y, spark_w, &spark, spark_style);
        } else if primary.is_none() {
            write_text(
                buf,
                body.x,
                body.y,
                body.width,
                "No data",
                theme.fog_style(),
            );
        }
    }
}
