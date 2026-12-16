//! Histogram panel renderer: automatic bucket calculation and pre-bucketed frames,
//! eighth-block vertical bars, consistent X-axis units, and multi-series stacking.

use crate::axis::build_numeric_axis;
use crate::chart::axes::{paint_category_x_axis, paint_left_y_axis};
use crate::chart::legend::{LegendItem, compute_legend_height, paint_legend};
use crate::chart::{PlotFrame, norm_to_cell_y, norm_to_eighth_y};
use crate::chrome::{ChromeLayout, paint_empty_state, paint_error_body, paint_panel_chrome};
use crate::output::{PanelRenderInput, PanelRenderOutput, SizeClass};
use crate::text::{set_cell, text_width, write_text, write_text_right};
use crate::theme::Theme;
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier, Style};
use tuifana_frame::{FieldKind, SeriesSummary, summarize_values};
use tuifana_model::{format_axis_ticks_consistent, sanitize_terminal_text};

struct HistSeries {
    index: usize,
    name: String,
    counts: Vec<f64>,
    summary: SeriesSummary,
    color: Color,
    hidden: bool,
}

struct ComputedHistogram {
    bucket_labels: Vec<String>,
    series: Vec<HistSeries>,
    total_samples: usize,
    max_bucket_total: f64,
    x_min: f64,
    x_max: f64,
}

/// Render a Grafana `histogram` panel purely into a `PanelRenderOutput`.
#[must_use]
pub fn render_histogram(input: &PanelRenderInput<'_>) -> PanelRenderOutput {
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

    let hist_opt = compute_histogram(input, size_class);

    if size_class == SizeClass::Tiny || chrome.body.height <= 2 {
        render_tiny_hist(input, &mut buffer, chrome, hist_opt.as_ref());
        return PanelRenderOutput {
            buffer,
            hit_regions,
            size_class,
            plot_area: Some(chrome.body),
            x_domain: hist_opt.as_ref().map(|h| (h.x_min, h.x_max)),
            y_domain: None,
            y_right_domain: None,
            notices: Vec::new(),
        };
    }

    let body = chrome.body;
    let Some(hist) = hist_opt else {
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
    };

    let theme = input.theme;
    let legend_opts = input.panel.legend_options();
    let show_legend = hist.series.len() > 1;
    let legend_h = if show_legend {
        compute_legend_height(&legend_opts, hist.series.len(), body.height, size_class)
    } else {
        0
    };
    let approx_h = body
        .height
        .saturating_sub(legend_h)
        .saturating_sub(if size_class == SizeClass::Full { 2 } else { 1 })
        .max(1);
    let max_ticks = if approx_h >= 5 {
        (usize::from(approx_h) / 3).clamp(3, 6)
    } else {
        2
    };
    let y_axis = build_numeric_axis(
        0.0,
        hist.max_bucket_total.max(1.0),
        Some(0.0),
        None,
        max_ticks,
        Some("short"),
        None,
    );

    let Some(frame) = PlotFrame::compute(
        body,
        Some(&y_axis),
        None,
        legend_h,
        size_class,
        &mut hit_regions,
    ) else {
        paint_empty_state(&mut buffer, body, "Too narrow", theme);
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

    // Quiet sparse dotted gridlines
    for tick in &y_axis.ticks {
        let cy = norm_to_cell_y(tick.norm, usize::from(plot.height));
        let y = plot.y.saturating_add(cy as u16);
        let mut cx = plot.x;
        while cx < plot.right() {
            set_cell(&mut buffer, cx, y, "·", theme.ridge_style());
            cx = cx.saturating_add(2);
        }
    }

    let bucket_count = hist.bucket_labels.len().max(1);
    let visible: Vec<&HistSeries> = hist.series.iter().filter(|s| !s.hidden).collect();
    let mut x_labels: Vec<(u16, String)> = Vec::new();
    let max_lbl_w = hist
        .bucket_labels
        .iter()
        .map(|s| text_width(s))
        .max()
        .unwrap_or(6);
    let max_ticks_x = (usize::from(plot.width) / (max_lbl_w + 3)).clamp(2, 6);
    let label_stride = bucket_count.div_ceil(max_ticks_x).max(1);
    let min_center_gap = (max_lbl_w + 2) as u16;
    let mut last_tick_center: Option<u16> = None;

    for bi in 0..bucket_count {
        let x0 = (bi * usize::from(plot.width)) / bucket_count;
        let x1 = (((bi + 1) * usize::from(plot.width)) / bucket_count)
            .max(x0 + 1)
            .min(usize::from(plot.width));
        let gap = if x1 - x0 >= 3 { 1 } else { 0 };
        let bx = plot.x.saturating_add(x0 as u16);
        let bw = (x1 - x0).saturating_sub(gap).max(1) as u16;

        let is_step = bi % label_stride == 0;
        let is_last = bi + 1 == bucket_count;
        if is_step || is_last {
            let center = ((x0 + (x1 - x0) / 2) as u16).min(plot.width.saturating_sub(1));
            let far_enough =
                last_tick_center.is_none_or(|prev| center.saturating_sub(prev) >= min_center_gap);
            if far_enough && let Some(lbl) = hist.bucket_labels.get(bi) {
                x_labels.push((center, lbl.clone()));
                last_tick_center = Some(center);
            }
        }

        let mut acc = 0.0_f64;
        for s in &visible {
            let c = s.counts.get(bi).copied().unwrap_or(0.0);
            if c <= 0.0 {
                continue;
            }
            let lo_n = y_axis.normalize(acc).unwrap_or(0.0).clamp(0.0, 1.0);
            acc += c;
            let hi_n = y_axis.normalize(acc).unwrap_or(0.0).clamp(0.0, 1.0);
            paint_hist_bar(&mut buffer, plot, bx, bw, lo_n, hi_n, s.color, theme);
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
            theme,
        );
    }

    if frame.x_axis_h > 0 {
        paint_category_x_axis(
            &mut buffer,
            plot,
            plot.bottom(),
            frame.show_x_rule,
            frame.left_axis_w > 0,
            &x_labels,
            theme,
        );
    }

    if let Some(leg_area) = frame.legend_area {
        let items: Vec<LegendItem<'_>> = hist
            .series
            .iter()
            .map(|s| LegendItem {
                index: s.index,
                name: &s.name,
                color: s.color,
                hidden: s.hidden,
                summary: &s.summary,
                unit: Some("short"),
                decimals: Some(0),
            })
            .collect();
        paint_legend(
            &mut buffer,
            leg_area,
            &legend_opts,
            &items,
            theme,
            &mut hit_regions,
        );
    }

    PanelRenderOutput {
        buffer,
        hit_regions,
        size_class,
        plot_area: Some(plot),
        x_domain: Some((hist.x_min, hist.x_max)),
        y_domain: Some((y_axis.min, y_axis.max)),
        y_right_domain: None,
        notices: Vec::new(),
    }
}

fn compute_histogram(
    input: &PanelRenderInput<'_>,
    size_class: SizeClass,
) -> Option<ComputedHistogram> {
    let frame = input.frames.first()?;

    // Pre-bucketed detection: string bucket column + 1+ numeric count columns (no time column).
    if frame.first_time_field().is_none()
        && let Some(bucket_col) = frame.fields.iter().find(|f| f.kind() == FieldKind::String)
        && frame.numeric_fields().count() >= 1
    {
        let n = bucket_col.len();
        if n == 0 {
            return None;
        }
        let bucket_labels: Vec<String> = (0..n)
            .map(|i| sanitize_terminal_text(bucket_col.as_str(i).unwrap_or("—")))
            .collect();
        let mut series = Vec::new();
        let mut totals = vec![0.0_f64; n];
        let mut total_samples = 0usize;

        for (idx, field) in frame.numeric_fields().enumerate() {
            let name = sanitize_terminal_text(&field.display_name(frame.name.as_deref()));
            let mut counts = Vec::with_capacity(n);
            let mut opt_vals = Vec::with_capacity(n);
            for i in 0..n {
                let c = field
                    .as_f64(i)
                    .filter(|v| v.is_finite() && *v > 0.0)
                    .unwrap_or(0.0);
                counts.push(c);
                opt_vals.push(Some(c));
                total_samples = total_samples.saturating_add(c.round() as usize);
                if let Some(t) = totals.get_mut(i) {
                    *t += c;
                }
            }
            series.push(HistSeries {
                index: idx,
                name,
                counts,
                summary: summarize_values(&opt_vals),
                color: input.theme.series_color(idx),
                hidden: false,
            });
        }
        let max_bucket_total = totals.into_iter().fold(0.0_f64, f64::max);
        if max_bucket_total <= 0.0 {
            return None;
        }
        return Some(ComputedHistogram {
            bucket_labels,
            series,
            total_samples,
            max_bucket_total,
            x_min: 0.0,
            x_max: n as f64,
        });
    }

    // Raw numeric series: compute equal-width histogram buckets cleanly.
    let mut raw_series: Vec<(String, Vec<f64>)> = Vec::new();
    let mut min_v = f64::INFINITY;
    let mut max_v = f64::NEG_INFINITY;
    let mut total_samples = 0usize;

    for f in input.frames {
        for field in f.numeric_fields() {
            let name = sanitize_terminal_text(&field.display_name(f.name.as_deref()));
            let mut vals = Vec::new();
            for i in 0..field.len() {
                if let Some(v) = field.as_f64(i).filter(|x| x.is_finite()) {
                    min_v = min_v.min(v);
                    max_v = max_v.max(v);
                    vals.push(v);
                }
            }
            if !vals.is_empty() {
                total_samples += vals.len();
                raw_series.push((name, vals));
            }
        }
    }

    if raw_series.is_empty() || !min_v.is_finite() || !max_v.is_finite() {
        return None;
    }

    let opt_bucket_size = input
        .panel
        .options
        .get("bucketSize")
        .and_then(serde_json::Value::as_f64)
        .filter(|&s| s.is_finite() && s > 0.0);
    let opt_bucket_count = input
        .panel
        .options
        .get("bucketCount")
        .and_then(serde_json::Value::as_u64)
        .and_then(|n| usize::try_from(n).ok())
        .filter(|&n| n >= 1);
    let bucket_offset = input
        .panel
        .options
        .get("bucketOffset")
        .and_then(serde_json::Value::as_f64)
        .filter(|v| v.is_finite())
        .unwrap_or(0.0);

    let default_target = match size_class {
        SizeClass::Full => 30usize,
        SizeClass::Compact => 12usize,
        SizeClass::Tiny => 6usize,
    };

    if (max_v - min_v).abs() < 1e-12 {
        let pad = if min_v.abs() > 1e-6 {
            min_v.abs() * 0.1
        } else {
            1.0
        };
        min_v -= pad;
        max_v += pad;
    }

    let (hist_min, bucket_size, bucket_count) = compute_grafana_histogram_buckets(
        min_v,
        max_v,
        opt_bucket_size,
        opt_bucket_count,
        bucket_offset,
        default_target,
    );
    let span = bucket_size * (bucket_count as f64);

    let edges: Vec<f64> = (0..bucket_count)
        .map(|i| hist_min + (i as f64) * bucket_size)
        .collect();
    let unit = input.panel.field_config.defaults.unit.as_deref();
    let bucket_labels = format_axis_ticks_consistent(&edges, unit, bucket_size);

    let mut totals = vec![0.0_f64; bucket_count];
    let mut series = Vec::with_capacity(raw_series.len());

    for (idx, (name, vals)) in raw_series.into_iter().enumerate() {
        let mut counts = vec![0.0_f64; bucket_count];
        for v in vals {
            let bi = ((v - hist_min) / bucket_size).floor() as isize;
            let bi = bi.clamp(0, (bucket_count - 1) as isize) as usize;
            if let Some(c) = counts.get_mut(bi) {
                *c += 1.0;
            }
            if let Some(t) = totals.get_mut(bi) {
                *t += 1.0;
            }
        }
        let opt_counts: Vec<Option<f64>> = counts.iter().copied().map(Some).collect();
        let hidden = input
            .context
            .hidden_series
            .is_some_and(|set| set.contains(&name))
            || input.context.isolated_series.is_some_and(|iso| iso != name);
        series.push(HistSeries {
            index: idx,
            name,
            counts,
            summary: summarize_values(&opt_counts),
            color: input.theme.series_color(idx),
            hidden,
        });
    }

    let max_bucket_total = totals.into_iter().fold(0.0_f64, f64::max);
    Some(ComputedHistogram {
        bucket_labels,
        series,
        total_samples,
        max_bucket_total,
        x_min: hist_min,
        x_max: hist_min + span,
    })
}

/// Compute aligned histogram buckets matching Grafana's documented `bucketSize`,
/// `bucketCount`, and `bucketOffset` behaviour:
/// - Explicit `bucketSize` takes precedence over `bucketCount`.
/// - Otherwise picks the smallest nice step from `1, 2, 2.5, 4, 5, 10 * 10^k`
///   whose aligned bucket span covers `[min_v, max_v]` in `<= target_count` buckets.
/// - Aligns the lower bound downward to `floor((min_v - offset) / size) * size + offset`.
fn compute_grafana_histogram_buckets(
    min_v: f64,
    max_v: f64,
    opt_bucket_size: Option<f64>,
    opt_bucket_count: Option<usize>,
    bucket_offset: f64,
    default_target: usize,
) -> (f64, f64, usize) {
    let span = (max_v - min_v).abs().max(1e-12);
    let target = opt_bucket_count.unwrap_or(default_target).clamp(2, 100);

    let bucket_size = if let Some(sz) = opt_bucket_size {
        sz
    } else {
        let raw = (span / (target as f64)).max(1e-12);
        let base_exp = raw.log10().floor() as i32;
        const NICE_MANTISSAS: [f64; 6] = [1.0, 2.0, 2.5, 4.0, 5.0, 10.0];
        let mut chosen = 10.0_f64.powi(base_exp + 1);
        'search: for exp_off in 0..=4 {
            let pow10 = 10.0_f64.powi(base_exp + exp_off);
            for &m in &NICE_MANTISSAS {
                let cand = m * pow10;
                if cand < raw * 0.5 {
                    continue;
                }
                let lo_idx = ((min_v - bucket_offset) / cand).floor();
                let hi_idx = ((max_v - bucket_offset) / cand).ceil().max(lo_idx + 1.0);
                let count = (hi_idx - lo_idx).round() as usize;
                if count <= target {
                    chosen = cand;
                    break 'search;
                }
            }
        }
        chosen
    };

    let lo_idx = ((min_v - bucket_offset) / bucket_size).floor();
    let mut hi_idx = ((max_v - bucket_offset) / bucket_size).ceil();
    if hi_idx <= lo_idx {
        hi_idx = lo_idx + 1.0;
    }
    let hist_min = lo_idx * bucket_size + bucket_offset;
    let bucket_count = ((hi_idx - lo_idx).round() as usize).clamp(1, 200);
    (hist_min, bucket_size, bucket_count)
}

#[allow(clippy::too_many_arguments)]
fn paint_hist_bar(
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
    let lo_e = norm_to_eighth_y(norm_a.min(norm_b), usize::from(plot.height));
    let hi_e = norm_to_eighth_y(norm_a.max(norm_b), usize::from(plot.height));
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
                set_cell(buf, cx, y, "█", style);
            } else if seg_lo == cell_bot {
                let sym = VERT_EIGHTHS
                    .get(filled.saturating_sub(1).min(7))
                    .copied()
                    .unwrap_or("█");
                set_cell(buf, cx, y, sym, style);
            } else if seg_hi == cell_top {
                if theme.is_no_color() {
                    let sym = if filled >= 3 { "▀" } else { "▔" };
                    set_cell(buf, cx, y, sym, style);
                } else {
                    let under_bg = prev_fg.unwrap_or_else(|| theme.ice());
                    if filled == 4 {
                        set_cell(buf, cx, y, "▀", Style::default().fg(color).bg(under_bg));
                    } else {
                        let lower_empty = (8 - filled).clamp(1, 7);
                        let sym = VERT_EIGHTHS.get(lower_empty - 1).copied().unwrap_or("▄");
                        set_cell(buf, cx, y, sym, Style::default().fg(under_bg).bg(color));
                    }
                }
            } else if prev_fg.is_some() {
                let height_from_bot = seg_hi.saturating_sub(cell_bot);
                let sym = VERT_EIGHTHS
                    .get(height_from_bot.saturating_sub(1).min(7))
                    .copied()
                    .unwrap_or("▄");
                set_cell(buf, cx, y, sym, style);
            } else {
                let sym = if filled >= 2 { "▀" } else { "▔" };
                set_cell(buf, cx, y, sym, style);
            }
        }
    }
}

fn existing_bar_color(buf: &Buffer, x: u16, y: u16, theme: &Theme) -> Option<Color> {
    let cell = buf.cell((x, y))?;
    let is_bar_glyph = matches!(
        cell.symbol(),
        "▁" | "▂" | "▃" | "▄" | "▅" | "▆" | "▇" | "█" | "▀" | "▔"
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

fn render_tiny_hist(
    input: &PanelRenderInput<'_>,
    buf: &mut Buffer,
    chrome: ChromeLayout,
    hist: Option<&ComputedHistogram>,
) {
    let body = chrome.body;
    if body.width == 0 || body.height == 0 {
        return;
    }
    let right = hist.map_or_else(
        || "No data".to_owned(),
        |h| {
            format!(
                "{} samples · peak {:.0}",
                h.total_samples, h.max_bucket_total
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
            "histogram"
        } else {
            input.panel.title.as_str()
        };
        write_text(buf, body.x, body.y, rem, title, input.theme.title_style());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn grafana_bucket_calculation_matches_recorded_payload_histogram() {
        let raw = include_str!("../../tests/fixtures/grafana_11_4/panel-atlas.recorded.json");
        let rec = tuifana_frame::parse_recorded_frames_json(raw).ok();
        assert!(rec.is_some());
        let frames = rec.map(|r| r.frames_for_panel(13)).unwrap_or_default();
        assert!(!frames.is_empty());

        let mut panel = tuifana_model::Panel::new(
            13,
            "Checkout Payload Histogram",
            tuifana_model::PanelType::Histogram,
        );
        panel.field_config.defaults.unit = Some("bytes".to_owned());
        panel.options = serde_json::json!({ "bucketCount": 10 });

        let theme = crate::Theme::kaamos();
        let input = PanelRenderInput {
            panel: &panel,
            frames: &frames,
            theme: &theme,
            size: ratatui::layout::Size::new(100, 24),
            context: crate::RenderContext::default(),
        };
        let computed = compute_histogram(&input, SizeClass::Full);
        assert!(computed.is_some());
        if let Some(h) = computed {
            assert_eq!(h.bucket_labels.len(), 8);
            assert_eq!(h.total_samples, 280);
            assert!((h.x_min - 0.0).abs() < 1e-6);
            assert!((h.x_max - 32_000.0).abs() < 1e-6);
            assert!((h.max_bucket_total - 81.0).abs() < 1e-6);
            let sum_counts: f64 = h.series.iter().flat_map(|s| s.counts.iter()).copied().sum();
            assert!((sum_counts - h.total_samples as f64).abs() < 1e-6);
        }
    }
}
