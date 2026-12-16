//! Timeseries (and legacy `graph`) panel renderer.
//!
//! Supports braille lines, steps, bars (eighth-block), points, gradient area fill,
//! normal/percent stacking, left & right Y axes, linear & log scales, threshold
//! lines & bands, honest min-max downsampling with gap preservation, annotations,
//! shared crosshair, hover tooltip, list/table legends, and Full/Compact/Tiny sizing.

use crate::axis::{NumericAxis, build_numeric_axis, build_time_ticks};
use crate::canvas::BrailleCanvas;
use crate::chrome::{ChromeLayout, paint_empty_state, paint_error_body, paint_panel_chrome};
use crate::output::{HitKind, HitRegion, PanelRenderInput, PanelRenderOutput, SizeClass};
use crate::text::{
    fill_rect, set_cell, sparkline_cells, text_width, truncate_to_width, write_text,
    write_text_right,
};
use crate::theme::Theme;
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier, Style};
use tuifana_frame::{
    CalcKind, ColumnBucket, ExtractedSeries, SeriesSummary, downsample_min_max,
    extract_time_series, should_connect, summarize_values,
};
use tuifana_model::{
    AxisPlacement, DrawStyle, FieldConfig, GradientMode, LegendDisplayMode, LegendOptions,
    LineInterpolation, Rgb, ScaleType, ShowPoints, StackingMode, ThresholdSeverity,
    ThresholdsStyleMode, TimeRange, UtcDateTime, format_value, parse_color_spec,
    resolve_field_config, sanitize_terminal_text,
};

struct ResolvedSeries<'a> {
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
    _marker: std::marker::PhantomData<&'a ()>,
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
            render_tiny_error(input, &mut buffer, chrome, err);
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

    // Handle Tiny (1-line or 2-line) sizes cleanly with zero overflow.
    if size_class == SizeClass::Tiny {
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
    if body.width < 10 || body.height < 3 {
        render_tiny(input, &mut buffer, chrome, &series);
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
    }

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
    let show_legend = legend_opts.show_legend
        && legend_opts.display_mode != LegendDisplayMode::Hidden
        && !series.is_empty()
        && match size_class {
            SizeClass::Full => body.height >= 6,
            SizeClass::Compact => body.height >= 7,
            SizeClass::Tiny => false,
        };

    // Determine vertical budget for legend and X axis.
    let legend_h = if show_legend {
        compute_legend_height(&legend_opts, &series, body.height, size_class)
    } else {
        0
    };
    let show_x_rule = size_class == SizeClass::Full && body.height >= legend_h + 7;
    let x_axis_h: u16 = if body.height >= legend_h + 4 {
        1 + u16::from(show_x_rule)
    } else {
        0
    };
    let plot_h = body
        .height
        .saturating_sub(legend_h)
        .saturating_sub(x_axis_h)
        .max(1);

    // Compute Y domains (accounting for stacking / percent / log / overrides).
    let stacking = input.panel.field_config.defaults.custom.stacking.mode;
    let (left_axis, right_axis) = build_y_axes(input, &series, x_range, plot_h, stacking);

    let left_unit_w = left_axis
        .as_ref()
        .map(|ax| {
            ax.ticks
                .iter()
                .map(|t| text_width(&t.label))
                .max()
                .unwrap_or(0)
        })
        .unwrap_or(0);
    let left_axis_w: u16 = if left_unit_w > 0 {
        ((left_unit_w as u16).saturating_add(2)).min(body.width / 3)
    } else {
        0
    };

    let right_unit_w = right_axis
        .as_ref()
        .map(|ax| {
            ax.ticks
                .iter()
                .map(|t| text_width(&t.label))
                .max()
                .unwrap_or(0)
        })
        .unwrap_or(0);
    let right_axis_w: u16 = if right_unit_w > 0 && body.width > left_axis_w + 18 {
        ((right_unit_w as u16).saturating_add(2)).min(body.width / 4)
    } else {
        0
    };

    let plot_x = body.x.saturating_add(left_axis_w);
    let plot_w = body
        .width
        .saturating_sub(left_axis_w)
        .saturating_sub(right_axis_w);
    if plot_w < 4 {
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
    }

    let plot_area = Rect::new(plot_x, body.y, plot_w, plot_h);
    hit_regions.push(HitRegion {
        rect: plot_area,
        kind: HitKind::PlotArea,
    });
    if left_axis_w > 0 {
        hit_regions.push(HitRegion {
            rect: Rect::new(body.x, body.y, left_axis_w, plot_h),
            kind: HitKind::YAxisLeft,
        });
    }
    if right_axis_w > 0 {
        hit_regions.push(HitRegion {
            rect: Rect::new(plot_area.right(), body.y, right_axis_w, plot_h),
            kind: HitKind::YAxisRight,
        });
    }

    // Create braille canvas and draw layers in back-to-front visual order:
    // 1. Threshold bands (soft surface tint)
    // 2. Subtle horizontal gridlines at left-axis ticks
    // 3. Threshold lines (dashed or solid)
    // 4. Vertical annotation hairlines
    // 5. Area fills (gradient / opacity)
    // 6. Data series (braille lines / steps / bars / points)
    // 7. Crosshair hairline
    let mut canvas = BrailleCanvas::new(plot_w, plot_h);
    let theme = input.theme;

    if let Some(ref ax) = left_axis {
        draw_threshold_bands(&mut canvas, ax, &input.panel.field_config.defaults, theme);
        draw_horizontal_grid(&mut canvas, ax, theme);
        draw_threshold_lines(&mut canvas, ax, &input.panel.field_config.defaults, theme);
    }

    draw_annotations(&mut canvas, input.context.annotations, x_range, theme);

    // Draw series data
    match stacking {
        StackingMode::None => {
            draw_unstacked_series(
                &mut canvas,
                &series,
                x_range,
                left_axis.as_ref(),
                right_axis.as_ref(),
                theme,
            );
        }
        StackingMode::Normal | StackingMode::Percent => {
            if let Some(ref ax) = left_axis {
                draw_stacked_series(&mut canvas, &series, x_range, ax, stacking, theme);
            }
        }
    }

    // Draw shared crosshair if inside visible time range
    if let Some(ch_ms) = input.context.crosshair_time_ms
        && ch_ms >= x_range.from_ms
        && ch_ms <= x_range.to_ms
        && x_range.duration_ms() > 0
    {
        let frac =
            ((ch_ms - x_range.from_ms) as f64 / (x_range.duration_ms() as f64)).clamp(0.0, 1.0);
        let cx = ((frac * (plot_w.saturating_sub(1)) as f64).round() as usize)
            .min(usize::from(plot_w.saturating_sub(1)));
        canvas.draw_vertical_underlay(cx, "│", theme.ember());
    }

    // Blit canvas into buffer
    canvas.paint(&mut buffer, plot_area, theme.ice(), theme.is_no_color());

    // Paint annotation markers on top row of plot so they're unmistakable
    for ann in input.context.annotations {
        if ann.time_ms >= x_range.from_ms
            && ann.time_ms <= x_range.to_ms
            && x_range.duration_ms() > 0
        {
            let frac = ((ann.time_ms - x_range.from_ms) as f64 / (x_range.duration_ms() as f64))
                .clamp(0.0, 1.0);
            let col = plot_area.x.saturating_add(
                (frac * f64::from(plot_area.width.saturating_sub(1))).round() as u16,
            );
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
            set_cell(&mut buffer, col, plot_area.y, "▼", style);
        }
    }

    // Draw Y axes (labels + ridge hairline)
    if let Some(ref ax) = left_axis
        && left_axis_w > 0
    {
        paint_left_y_axis(
            &mut buffer,
            body.x,
            plot_area.y,
            left_axis_w,
            plot_h,
            ax,
            theme,
        );
    }
    if let Some(ref ax) = right_axis
        && right_axis_w > 0
    {
        paint_right_y_axis(
            &mut buffer,
            plot_area.right(),
            plot_area.y,
            right_axis_w,
            plot_h,
            ax,
            theme,
        );
    }

    // Draw X axis (optional ridge rule + UTC time labels)
    if x_axis_h > 0 {
        let x_top = plot_area.bottom();
        hit_regions.push(HitRegion {
            rect: Rect::new(plot_area.x, x_top, plot_area.width, x_axis_h),
            kind: HitKind::XAxis,
        });
        paint_x_axis(
            &mut buffer,
            plot_area,
            x_top,
            show_x_rule,
            left_axis_w > 0,
            right_axis_w > 0,
            x_range,
            theme,
        );
    }

    // Draw Legend
    if show_legend && legend_h > 0 {
        let legend_y = plot_area.bottom().saturating_add(x_axis_h);
        let legend_area = Rect::new(body.x, legend_y, body.width, legend_h);
        paint_legend(
            &mut buffer,
            legend_area,
            &legend_opts,
            &series,
            theme,
            &mut hit_regions,
        );
    }

    // Draw hover tooltip if cursor is over plot area
    if let Some((hx, hy)) = input.context.hover_pos
        && hx >= plot_area.left()
        && hx < plot_area.right()
        && hy >= plot_area.top()
        && hy < plot_area.bottom()
    {
        paint_hover_tooltip(&mut buffer, plot_area, hx, hy, x_range, &series, theme);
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

fn resolve_all_series<'a>(
    input: &'a PanelRenderInput<'a>,
    extracted: &'a [ExtractedSeries<'a>],
    notices: &mut Vec<String>,
) -> Vec<ResolvedSeries<'a>> {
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
            _marker: std::marker::PhantomData,
        });
    }
    out
}

fn resolve_series_rgb(cfg: &FieldConfig, index: usize, theme: &Theme) -> Rgb {
    // Dashboard JSON fixed color always wins over theme series palette (DESIGN.md).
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

fn compute_x_domain(
    series: &[ResolvedSeries<'_>],
    explicit: Option<TimeRange>,
) -> Option<TimeRange> {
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
        // Single point: pad symmetrically by ±30s so point centers cleanly.
        return Some(TimeRange::new(
            lo.saturating_sub(30_000),
            hi.saturating_add(30_000),
        ));
    }
    Some(TimeRange::new(lo, hi))
}

fn build_y_axes(
    input: &PanelRenderInput<'_>,
    series: &[ResolvedSeries<'_>],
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
    series: &[ResolvedSeries<'_>],
    right_side: bool,
    max_ticks: usize,
) -> Option<NumericAxis> {
    let side_series: Vec<&ResolvedSeries<'_>> = series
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

fn draw_horizontal_grid(canvas: &mut BrailleCanvas, axis: &NumericAxis, theme: &Theme) {
    let ch = canvas.cell_height();
    if ch == 0 {
        return;
    }
    let ridge = theme.ridge();
    for tick in &axis.ticks {
        let cy = norm_to_cell_y(tick.norm, ch);
        canvas.draw_horizontal_underlay(cy, "┄", ridge);
    }
}

fn draw_threshold_bands(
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
        {
            // Only tint elevated thresholds (warn / crit) so the polar night stays calm!
            if matches!(
                m.severity,
                ThresholdSeverity::Warn | ThresholdSeverity::Crit
            ) && let Some(spec) = parse_color_spec(&m.color)
                && let Some(rgb) = theme.resolve_color_spec(spec)
            {
                let bg = theme.surface_tint(rgb, 0.14);
                for cx in 0..cw {
                    canvas.set_bg(cx, cy, bg);
                }
            }
        }
    }
}

fn draw_threshold_lines(
    canvas: &mut BrailleCanvas,
    axis: &NumericAxis,
    defaults: &FieldConfig,
    theme: &Theme,
) {
    let glyph = match defaults.custom.thresholds_style.mode {
        ThresholdsStyleMode::Line | ThresholdsStyleMode::LineAndArea => "─",
        ThresholdsStyleMode::Dashed | ThresholdsStyleMode::DashedAndArea => "┈",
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
        let color = parse_color_spec(&step.color)
            .and_then(|s| theme.resolve_color_spec(s))
            .map_or_else(|| theme.warn(), |rgb| theme.adapt_rgb(rgb));
        canvas.draw_horizontal_underlay(cy, glyph, color);
    }
}

fn draw_annotations(
    canvas: &mut BrailleCanvas,
    annotations: &[tuifana_model::Annotation],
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

fn draw_unstacked_series(
    canvas: &mut BrailleCanvas,
    series: &[ResolvedSeries<'_>],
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

    // Draw series in reverse order so series 0 sits visually on top!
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
            &s.times,
            &s.values,
            x_range.from_ms,
            x_range.to_ms,
            pw,
            s.config.custom.span_nulls,
        );

        // Optional soft gradient fill beneath the curve (half-block / surface tint)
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
                let (y_start, y_end) = if top_cy <= zero_cy {
                    (top_cy, zero_cy)
                } else {
                    (zero_cy, top_cy)
                };
                let span_rows = (y_end.saturating_sub(y_start)).max(1) as f32;
                for cy in y_start..=y_end {
                    let t = if use_grad {
                        1.0 - ((cy.saturating_sub(y_start)) as f32 / span_rows)
                    } else {
                        0.65
                    };
                    let alpha = max_alpha * (0.25 + 0.75 * t.clamp(0.0, 1.0));
                    let tint = theme.surface_tint(s.rgb, alpha);
                    canvas.set_bg(cx, cy, tint);
                }
            }
        }

        // Single-point check: draw a crisp 2x2 marker so it's unmistakable!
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

        // Draw min-max honest lines across braille columns!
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
                    // Connect intra-bucket extrema (first -> min -> max -> last) vertically/honestly.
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

fn draw_stacked_series(
    canvas: &mut BrailleCanvas,
    series: &[ResolvedSeries<'_>],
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

    let visible: Vec<&ResolvedSeries<'_>> = series.iter().filter(|s| !s.hidden).collect();
    if visible.is_empty() {
        return;
    }

    let all_buckets: Vec<Vec<ColumnBucket>> = visible
        .iter()
        .map(|s| {
            downsample_min_max(
                &s.times,
                &s.values,
                x_range.from_ms,
                x_range.to_ms,
                pw,
                s.config.custom.span_nulls,
            )
        })
        .collect();

    // Compute per-column totals for percent normalization
    let mut totals = vec![0.0_f64; pw];
    if stacking == StackingMode::Percent {
        for col in 0..pw {
            let mut sum = 0.0_f64;
            for bvec in &all_buckets {
                if let Some(v) = bvec.get(col).and_then(|b| b.last.map(|(_, v)| v.max(0.0))) {
                    sum += v;
                }
            }
            if let Some(slot) = totals.get_mut(col) {
                *slot = sum;
            }
        }
    }

    let mut cumulative = vec![0.0_f64; pw];
    for (s_idx, s) in visible.iter().enumerate() {
        let Some(bvec) = all_buckets.get(s_idx) else {
            continue;
        };
        let mut prev_pt: Option<(usize, usize)> = None;
        for col in 0..pw {
            let Some(v) = bvec.get(col).and_then(|b| b.last.map(|(_, val)| val)) else {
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
                let py = norm_to_pixel_y(norm_hi.clamp(0.0, 1.0), ph);
                if let Some((px0, py0)) = prev_pt {
                    canvas.draw_line(px0 as i32, py0 as i32, col as i32, py as i32, s.color);
                } else {
                    canvas.set_dot(col, py, s.color);
                }
                prev_pt = Some((col, py));

                if !theme.is_no_color() && col % 2 == 0 {
                    let cx = (col / 2).min(cw.saturating_sub(1));
                    let norm_lo = axis.normalize(prev_cum).unwrap_or(0.0).clamp(0.0, 1.0);
                    let cy_top = norm_to_cell_y(norm_hi.clamp(0.0, 1.0), ch);
                    let cy_bot = norm_to_cell_y(norm_lo, ch);
                    let (y0, y1) = if cy_top <= cy_bot {
                        (cy_top, cy_bot)
                    } else {
                        (cy_bot, cy_top)
                    };
                    let tint = theme.surface_tint(s.rgb, 0.22);
                    for cy in y0..=y1 {
                        canvas.set_bg(cx, cy, tint);
                    }
                }
            }
        }
    }
}

fn draw_bar_series(
    canvas: &mut BrailleCanvas,
    series: &ResolvedSeries<'_>,
    x_range: TimeRange,
    axis: &NumericAxis,
) {
    const EIGHTHS: [&str; 8] = ["▁", "▂", "▃", "▄", "▅", "▆", "▇", "█"];
    let cw = canvas.cell_width();
    let ch = canvas.cell_height();
    if cw == 0 || ch == 0 {
        return;
    }

    let buckets = downsample_min_max(
        &series.times,
        &series.values,
        x_range.from_ms,
        x_range.to_ms,
        cw,
        series.config.custom.span_nulls,
    );
    let zero_norm = axis.normalize(0.0).unwrap_or(0.0).clamp(0.0, 1.0);
    let total_eighths = (ch * 8) as f64;
    let base_eighths = (zero_norm * total_eighths).round() as usize;

    for (cx, bucket) in buckets.iter().enumerate() {
        let Some((_, val)) = bucket.max else {
            continue;
        };
        let Some(norm) = axis.normalize(val) else {
            continue;
        };
        let top_eighths = (norm.clamp(0.0, 1.0) * total_eighths).round() as usize;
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
            if hi_e <= cell_bot || lo_e >= cell_top {
                continue;
            }
            let filled = hi_e.min(cell_top).saturating_sub(lo_e.max(cell_bot));
            if filled > 0 {
                let glyph = EIGHTHS
                    .get(filled.saturating_sub(1).min(7))
                    .copied()
                    .unwrap_or("█");
                canvas.set_overlay(cx, cy, glyph, series.color);
            }
        }
    }
}

fn draw_point_series(
    canvas: &mut BrailleCanvas,
    series: &ResolvedSeries<'_>,
    x_range: TimeRange,
    axis: &NumericAxis,
) {
    let pw = canvas.pixel_width();
    let ph = canvas.pixel_height();
    let buckets = downsample_min_max(
        &series.times,
        &series.values,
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

fn connect_segment(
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

fn paint_left_y_axis(
    buf: &mut Buffer,
    x: u16,
    y: u16,
    width: u16,
    height: u16,
    axis: &NumericAxis,
    theme: &Theme,
) {
    let line_x = x.saturating_add(width.saturating_sub(1));
    let label_right = line_x.saturating_sub(1);
    let label_budget = width.saturating_sub(2);
    let ridge = theme.ridge_style();
    let fog = theme.fog_style();

    for dy in 0..height {
        set_cell(buf, line_x, y.saturating_add(dy), "│", ridge);
    }

    let mut used_rows = Vec::with_capacity(axis.ticks.len());
    for tick in &axis.ticks {
        let cy = norm_to_cell_y(tick.norm, usize::from(height)) as u16;
        if used_rows.contains(&cy) {
            continue;
        }
        used_rows.push(cy);
        let row_y = y.saturating_add(cy);
        set_cell(buf, line_x, row_y, "┤", ridge);
        write_text_right(buf, label_right, row_y, label_budget, &tick.label, fog);
    }
}

fn paint_right_y_axis(
    buf: &mut Buffer,
    x: u16,
    y: u16,
    width: u16,
    height: u16,
    axis: &NumericAxis,
    theme: &Theme,
) {
    let line_x = x;
    let label_x = x.saturating_add(2);
    let label_budget = width.saturating_sub(2);
    let ridge = theme.ridge_style();
    let fog = theme.fog_style();

    for dy in 0..height {
        set_cell(buf, line_x, y.saturating_add(dy), "│", ridge);
    }

    let mut used_rows = Vec::with_capacity(axis.ticks.len());
    for tick in &axis.ticks {
        let cy = norm_to_cell_y(tick.norm, usize::from(height)) as u16;
        if used_rows.contains(&cy) {
            continue;
        }
        used_rows.push(cy);
        let row_y = y.saturating_add(cy);
        set_cell(buf, line_x, row_y, "├", ridge);
        write_text(buf, label_x, row_y, label_budget, &tick.label, fog);
    }
}

#[allow(clippy::too_many_arguments)]
fn paint_x_axis(
    buf: &mut Buffer,
    plot_area: Rect,
    x_top: u16,
    show_rule: bool,
    has_left_axis: bool,
    has_right_axis: bool,
    x_range: TimeRange,
    theme: &Theme,
) {
    let ticks = build_time_ticks(x_range.from_ms, x_range.to_ms, plot_area.width);
    let ridge = theme.ridge_style();
    let fog = theme.fog_style();

    let label_y = if show_rule {
        if has_left_axis && plot_area.x > 0 {
            set_cell(buf, plot_area.x.saturating_sub(1), x_top, "└", ridge);
        }
        for dx in 0..plot_area.width {
            set_cell(buf, plot_area.x.saturating_add(dx), x_top, "─", ridge);
        }
        if has_right_axis {
            set_cell(buf, plot_area.right(), x_top, "┘", ridge);
        }
        for tick in &ticks {
            if tick.col == 0 && has_left_axis {
                continue;
            }
            let tx = plot_area.x.saturating_add(tick.col);
            if tx < plot_area.right() {
                set_cell(buf, tx, x_top, "┬", ridge);
            }
        }
        x_top.saturating_add(1)
    } else {
        x_top
    };

    // Paint non-overlapping centered time tick labels clipped strictly inside [plot_area.left(), plot_area.right()).
    let mut last_right_edge: u16 = 0;
    for (idx, tick) in ticks.iter().enumerate() {
        let lw = text_width(&tick.label) as u16;
        let center_x = plot_area.x.saturating_add(tick.col);
        let mut start_x = if idx == 0 && tick.col <= 1 {
            plot_area.x
        } else if idx + 1 == ticks.len() && tick.col.saturating_add(lw / 2) >= plot_area.width {
            plot_area.right().saturating_sub(lw)
        } else {
            center_x.saturating_sub(lw / 2)
        };
        if start_x < plot_area.x {
            start_x = plot_area.x;
        }
        if start_x.saturating_add(lw) > plot_area.right() {
            start_x = plot_area.right().saturating_sub(lw);
        }
        if idx > 0 && start_x < last_right_edge.saturating_add(2) {
            continue;
        }
        let avail = plot_area.right().saturating_sub(start_x);
        let written = write_text(buf, start_x, label_y, avail, &tick.label, fog);
        last_right_edge = start_x.saturating_add(written);
    }
}

fn compute_legend_height(
    opts: &LegendOptions,
    series: &[ResolvedSeries<'_>],
    body_h: u16,
    size_class: SizeClass,
) -> u16 {
    if size_class == SizeClass::Compact {
        return 1;
    }
    match opts.display_mode {
        LegendDisplayMode::Hidden => 0,
        LegendDisplayMode::List => {
            if series.len() > 4 && body_h >= 14 {
                2
            } else {
                1
            }
        }
        LegendDisplayMode::Table => {
            let desired = (series.len() as u16).saturating_add(1);
            let max_h = (body_h / 3).max(2);
            desired.min(max_h)
        }
    }
}

fn paint_legend(
    buf: &mut Buffer,
    area: Rect,
    opts: &LegendOptions,
    series: &[ResolvedSeries<'_>],
    theme: &Theme,
    hit_regions: &mut Vec<HitRegion>,
) {
    if area.width == 0 || area.height == 0 {
        return;
    }

    if opts.display_mode == LegendDisplayMode::Table && area.height >= 2 {
        paint_table_legend(buf, area, opts, series, theme, hit_regions);
        return;
    }

    // List legend: flowing horizontally across 1..=area.height lines.
    let mut x = area.x;
    let mut y = area.y;
    let fog = theme.fog_style();
    let primary = theme.panel_surface_style();
    let calc_kind = opts
        .calcs
        .first()
        .and_then(|c| CalcKind::from_grafana_name(c))
        .unwrap_or(CalcKind::LastNotNull);

    for (idx, s) in series.iter().enumerate() {
        let val_str = s
            .summary
            .calc(calc_kind)
            .map(|v| format_value(v, s.config.unit.as_deref(), s.config.decimals).text);
        let label_part = match &val_str {
            Some(v) => format!(" {} {v}", s.name),
            None => format!(" {}", s.name),
        };
        let item_w = (2 + text_width(&label_part)) as u16;
        let remaining_after = series.len().saturating_sub(idx);

        if x > area.x && x.saturating_add(item_w) > area.right() {
            if y.saturating_add(1) < area.bottom() {
                y = y.saturating_add(1);
                x = area.x;
            } else {
                // On the last row, show compact `+N` badge so hidden series are never silent.
                let badge = format!("+{remaining_after}");
                let avail = area.right().saturating_sub(x);
                if avail >= text_width(&badge) as u16 {
                    write_text(buf, x, y, avail, &badge, fog);
                }
                break;
            }
        }

        let avail = area.right().saturating_sub(x);
        if avail < 4 {
            break;
        }

        let swatch = if s.hidden { "╌" } else { "━" };
        let swatch_style = if theme.is_no_color() {
            if s.hidden {
                Style::default().add_modifier(Modifier::DIM)
            } else {
                Style::default().add_modifier(Modifier::BOLD)
            }
        } else {
            let c = if s.hidden { theme.fog() } else { s.color };
            Style::default().fg(c).bg(theme.ice())
        };

        let start_x = x;
        set_cell(buf, x, y, swatch, swatch_style);
        x = x.saturating_add(1);

        // If on the final row and more series remain, leave room for a `+N` suffix if needed.
        let reserve = if y.saturating_add(1) >= area.bottom() && remaining_after > 1 {
            5
        } else {
            0
        };
        let name_budget = area
            .right()
            .saturating_sub(x)
            .saturating_sub(reserve)
            .max(4);
        let name_style = if s.hidden { fog } else { primary };
        let w_name = write_text(buf, x, y, name_budget, &format!(" {}", s.name), name_style);
        x = x.saturating_add(w_name);

        if let Some(ref v) = val_str {
            let v_budget = area.right().saturating_sub(x);
            if v_budget >= (text_width(v) as u16).saturating_add(1) {
                let w_val = write_text(buf, x, y, v_budget, &format!(" {v}"), fog);
                x = x.saturating_add(w_val);
            }
        }

        hit_regions.push(HitRegion {
            rect: Rect::new(start_x, y, x.saturating_sub(start_x).max(1), 1),
            kind: HitKind::LegendSeries {
                series_name: s.name.clone(),
                series_index: s.index,
            },
        });

        // 2-cell gap between legend entries
        x = x.saturating_add(2);
    }
}

fn paint_table_legend(
    buf: &mut Buffer,
    area: Rect,
    opts: &LegendOptions,
    series: &[ResolvedSeries<'_>],
    theme: &Theme,
    hit_regions: &mut Vec<HitRegion>,
) {
    let calcs: Vec<CalcKind> = if opts.calcs.is_empty() {
        vec![
            CalcKind::LastNotNull,
            CalcKind::Min,
            CalcKind::Max,
            CalcKind::Mean,
        ]
    } else {
        opts.calcs
            .iter()
            .filter_map(|c| CalcKind::from_grafana_name(c))
            .take(4)
            .collect()
    };

    let col_w: u16 = 10;
    let calc_total_w = (calcs.len() as u16).saturating_mul(col_w);
    let name_w = area.width.saturating_sub(calc_total_w).max(8);
    let fog = theme.fog_style();
    let primary = theme.panel_surface_style();

    // Header row
    write_text(buf, area.x, area.y, name_w, "Series", fog);
    for (ci, ck) in calcs.iter().enumerate() {
        let right_x = area
            .x
            .saturating_add(name_w)
            .saturating_add(((ci as u16) + 1).saturating_mul(col_w));
        if right_x <= area.right() {
            write_text_right(
                buf,
                right_x,
                area.y,
                col_w.saturating_sub(1),
                ck.short_label(),
                fog,
            );
        }
    }

    // Series rows
    let max_rows = usize::from(area.height.saturating_sub(1));
    for (ri, s) in series.iter().take(max_rows).enumerate() {
        let y = area.y.saturating_add(1 + ri as u16);
        let swatch = if s.hidden { "╌" } else { "━" };
        let swatch_style = if theme.is_no_color() {
            Style::default()
        } else {
            Style::default()
                .fg(if s.hidden { theme.fog() } else { s.color })
                .bg(theme.ice())
        };
        set_cell(buf, area.x, y, swatch, swatch_style);
        let row_style = if s.hidden { fog } else { primary };
        write_text(
            buf,
            area.x.saturating_add(2),
            y,
            name_w.saturating_sub(2),
            &s.name,
            row_style,
        );

        for (ci, ck) in calcs.iter().enumerate() {
            let right_x = area
                .x
                .saturating_add(name_w)
                .saturating_add(((ci as u16) + 1).saturating_mul(col_w));
            if right_x <= area.right() {
                let text = s.summary.calc(*ck).map_or_else(
                    || "—".to_owned(),
                    |v| format_value(v, s.config.unit.as_deref(), s.config.decimals).text,
                );
                write_text_right(buf, right_x, y, col_w.saturating_sub(1), &text, row_style);
            }
        }

        hit_regions.push(HitRegion {
            rect: Rect::new(area.x, y, area.width, 1),
            kind: HitKind::LegendSeries {
                series_name: s.name.clone(),
                series_index: s.index,
            },
        });
    }
}

fn paint_hover_tooltip(
    buf: &mut Buffer,
    plot_area: Rect,
    hx: u16,
    hy: u16,
    x_range: TimeRange,
    series: &[ResolvedSeries<'_>],
    theme: &Theme,
) {
    if plot_area.width < 18 || plot_area.height < 4 || x_range.duration_ms() <= 0 {
        return;
    }
    let rel_x = hx.saturating_sub(plot_area.left());
    let frac = f64::from(rel_x) / f64::from(plot_area.width.saturating_sub(1).max(1));
    let target_ms = x_range.from_ms + (frac * (x_range.duration_ms() as f64)).round() as i64;
    let time_str = UtcDateTime::from_epoch_ms(target_ms).format_axis_tick(60_000);

    let mut lines: Vec<(Option<Color>, String)> = vec![(None, time_str)];
    for s in series.iter().filter(|s| !s.hidden).take(4) {
        let nearest = find_nearest_value(&s.times, &s.values, target_ms);
        let val_text = nearest.map_or_else(
            || "null".to_owned(),
            |v| format_value(v, s.config.unit.as_deref(), s.config.decimals).text,
        );
        lines.push((
            Some(s.color),
            format!("{} {val_text}", truncate_to_width(&s.name, 14)),
        ));
    }

    let box_w = lines
        .iter()
        .map(|(_, l)| text_width(l))
        .max()
        .unwrap_or(10)
        .saturating_add(4)
        .min(usize::from(plot_area.width.saturating_sub(2))) as u16;
    let box_h = (lines.len() as u16).min(plot_area.height);
    let box_x = if hx.saturating_add(2).saturating_add(box_w) <= plot_area.right() {
        hx.saturating_add(2)
    } else {
        hx.saturating_sub(box_w.saturating_add(1))
            .max(plot_area.left())
    };
    let box_y = hy
        .min(plot_area.bottom().saturating_sub(box_h))
        .max(plot_area.top());

    let tip_rect = Rect::new(box_x, box_y, box_w, box_h);
    let bg_style = if theme.is_no_color() {
        Style::default().add_modifier(Modifier::REVERSED)
    } else {
        Style::default().fg(theme.snow()).bg(theme.night())
    };
    fill_rect(buf, tip_rect, " ", bg_style);

    for (idx, (color_opt, text)) in lines.iter().take(usize::from(box_h)).enumerate() {
        let y = box_y.saturating_add(idx as u16);
        if let Some(c) = color_opt {
            let sw = if theme.is_no_color() {
                bg_style
            } else {
                Style::default().fg(*c).bg(theme.night())
            };
            set_cell(buf, box_x.saturating_add(1), y, "●", sw);
            write_text(
                buf,
                box_x.saturating_add(3),
                y,
                box_w.saturating_sub(4),
                text,
                bg_style,
            );
        } else {
            let hdr = if theme.is_no_color() {
                bg_style.add_modifier(Modifier::BOLD)
            } else {
                Style::default()
                    .fg(theme.ember())
                    .bg(theme.night())
                    .add_modifier(Modifier::BOLD)
            };
            write_text(
                buf,
                box_x.saturating_add(1),
                y,
                box_w.saturating_sub(2),
                text,
                hdr,
            );
        }
    }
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
    series: &[ResolvedSeries<'_>],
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
        // Single-line Wall / Tiny mode: [Title]  [sparkline]  [value]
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
        // 2-line Tiny mode: row 0 already has title rail; row 1 has sparkline + right value.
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

fn render_tiny_error(
    input: &PanelRenderInput<'_>,
    buf: &mut Buffer,
    chrome: ChromeLayout,
    err: &str,
) {
    let body = chrome.body;
    let msg = format!("✖ {}: {}", input.panel.title, err);
    write_text(
        buf,
        body.x,
        body.y,
        body.width,
        &msg,
        input.theme.crit_style(),
    );
}

fn norm_to_pixel_y(norm: f64, pixel_h: usize) -> usize {
    if pixel_h <= 1 {
        return 0;
    }
    let clamped = norm.clamp(0.0, 1.0);
    let y = ((1.0 - clamped) * ((pixel_h - 1) as f64)).round() as usize;
    y.min(pixel_h - 1)
}

fn norm_to_cell_y(norm: f64, cell_h: usize) -> usize {
    if cell_h <= 1 {
        return 0;
    }
    let clamped = norm.clamp(0.0, 1.0);
    let y = ((1.0 - clamped) * ((cell_h - 1) as f64)).round() as usize;
    y.min(cell_h - 1)
}
