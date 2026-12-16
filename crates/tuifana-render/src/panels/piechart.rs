//! PieChart panel renderer: braille pie and donut charts with crisp slice seams,
//! centered donut total, value+percent legend, and `+N` overflow handling.

use crate::canvas::BrailleCanvas;
use crate::chrome::{ChromeLayout, paint_empty_state, paint_error_body, paint_panel_chrome};
use crate::output::{HitKind, HitRegion, PanelRenderInput, PanelRenderOutput, SizeClass};
use crate::text::{set_cell, text_width, write_text, write_text_right};
use crate::theme::Theme;
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier, Style};
use std::f64::consts::{FRAC_PI_2, TAU};
use tuifana_frame::{CalcKind, FieldKind, summarize_values};
use tuifana_model::{
    FieldConfig, Rgb, format_value, format_values_auto, parse_color_spec, resolve_field_config,
    sanitize_terminal_text,
};

struct PieSlice {
    index: usize,
    name: String,
    value: f64,
    percent: f64,
    formatted: String,
    color: Color,
    hidden: bool,
}

/// Render a Grafana `piechart` panel (pie or donut) purely into a `PanelRenderOutput`.
#[must_use]
pub fn render_piechart(input: &PanelRenderInput<'_>) -> PanelRenderOutput {
    let area = Rect::new(0, 0, input.size.width, input.size.height);
    let mut buffer = Buffer::empty(area);
    let mut hit_regions = Vec::new();
    let mut notices = Vec::new();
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
            notices,
        };
    }

    let (slices, total, unit_opt, decimals_opt) = collect_slices(input, &mut notices);
    let is_donut = input
        .panel
        .options
        .get("pieType")
        .and_then(serde_json::Value::as_str)
        .unwrap_or("donut")
        == "donut";

    if size_class == SizeClass::Tiny || chrome.body.height <= 2 {
        render_tiny_pie(input, &mut buffer, chrome, &slices);
        return PanelRenderOutput {
            buffer,
            hit_regions,
            size_class,
            plot_area: Some(chrome.body),
            x_domain: None,
            y_domain: None,
            y_right_domain: None,
            notices,
        };
    }

    let body = chrome.body;
    let visible: Vec<&PieSlice> = slices.iter().filter(|s| !s.hidden).collect();
    if visible.is_empty() || total <= 0.0 {
        let msg = if !notices.is_empty() {
            "No positive values"
        } else {
            input
                .panel
                .field_config
                .defaults
                .no_value
                .as_deref()
                .unwrap_or("No data")
        };
        paint_empty_state(&mut buffer, body, msg, input.theme);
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

    // Split body into pie canvas (left) and legend (right) when wide, else pie top / legend bottom.
    let legend_right = body.width >= 38 && body.height >= 5;
    let (pie_rect, legend_rect) = if legend_right {
        let pie_w = ((body.height as usize) * 2 + 2).clamp(12, usize::from(body.width) / 2) as u16;
        let gap = if body.width.saturating_sub(pie_w) >= 38 {
            2
        } else {
            1
        };
        let leg_x = body.x.saturating_add(pie_w).saturating_add(gap);
        let leg_w = body.right().saturating_sub(leg_x);
        (
            Rect::new(body.x, body.y, pie_w, body.height),
            Rect::new(leg_x, body.y, leg_w, body.height),
        )
    } else {
        let leg_h = (slices.len() as u16).min(body.height / 2).max(1);
        let pie_h = body.height.saturating_sub(leg_h).max(2);
        (
            Rect::new(body.x, body.y, body.width, pie_h),
            Rect::new(body.x, body.y.saturating_add(pie_h), body.width, leg_h),
        )
    };

    hit_regions.push(HitRegion {
        rect: pie_rect,
        kind: HitKind::PlotArea,
    });

    paint_braille_pie(
        &mut buffer,
        pie_rect,
        &visible,
        is_donut,
        &format_value(total, unit_opt.as_deref(), decimals_opt).text,
        input.theme,
    );
    paint_pie_legend(
        &mut buffer,
        legend_rect,
        &slices,
        input.theme,
        &mut hit_regions,
    );

    PanelRenderOutput {
        buffer,
        hit_regions,
        size_class,
        plot_area: Some(pie_rect),
        x_domain: None,
        y_domain: None,
        y_right_domain: None,
        notices,
    }
}

fn collect_slices(
    input: &PanelRenderInput<'_>,
    notices: &mut Vec<String>,
) -> (Vec<PieSlice>, f64, Option<String>, Option<u8>) {
    let calc_kind = input
        .panel
        .options
        .get("reduceOptions")
        .and_then(|r| r.get("calcs"))
        .and_then(serde_json::Value::as_array)
        .and_then(|arr| arr.first())
        .and_then(serde_json::Value::as_str)
        .and_then(CalcKind::from_grafana_name)
        .unwrap_or(CalcKind::LastNotNull);

    let reduce_values = input
        .panel
        .options
        .get("reduceOptions")
        .and_then(|r| r.get("values"))
        .and_then(serde_json::Value::as_bool)
        .unwrap_or(false);

    let mut raw_slices: Vec<(String, f64, FieldConfig)> = Vec::new();
    let mut skipped_non_positive = 0usize;

    // Case 1: Categorical row-per-slice mode (honored ONLY when `reduceOptions.values == true`,
    // matching Grafana's default of `values: false` which reduces each numeric field to one slice).
    if reduce_values
        && let Some(frame) = input.frames.first()
        && input.frames.len() == 1
        && let Some(str_field) = frame.fields.iter().find(|f| f.kind() == FieldKind::String)
        && let Some(num_field) = frame.fields.iter().find(|f| f.kind() == FieldKind::Number)
        && frame.numeric_fields().count() == 1
    {
        let n = str_field.len().min(num_field.len());
        for r in 0..n {
            let name = sanitize_terminal_text(str_field.as_str(r).unwrap_or("other"));
            let cfg = resolve_field_config(
                &input.panel.field_config,
                &name,
                "number",
                frame.ref_id.as_deref(),
                num_field.config.as_ref(),
            );
            match num_field.as_f64(r).filter(|v| v.is_finite()) {
                Some(v) if v > 0.0 => raw_slices.push((name, v, cfg)),
                Some(_) => skipped_non_positive += 1,
                None => {}
            }
        }
    } else {
        // Case 2: Multiple numeric series reduced by calc
        for frame in input.frames {
            for field in frame.numeric_fields() {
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
                let vals: Vec<Option<f64>> = (0..field.len()).map(|i| field.as_f64(i)).collect();
                let summary = summarize_values(&vals);
                match summary.calc(calc_kind) {
                    Some(v) if v.is_finite() && v > 0.0 => raw_slices.push((name, v, cfg)),
                    Some(v) if v.is_finite() => skipped_non_positive += 1,
                    _ => {}
                }
            }
        }
    }

    if skipped_non_positive > 0 {
        notices.push(format!(
            "skipped {skipped_non_positive} non-positive slice(s)"
        ));
    }

    let default_unit = input.panel.field_config.defaults.unit.as_deref();
    let default_decimals = input.panel.field_config.defaults.decimals;
    let uniform_unit = raw_slices
        .iter()
        .all(|(_, _, c)| c.unit.as_deref() == default_unit && c.decimals == default_decimals);
    let batch_formatted: Vec<String> = if uniform_unit {
        let vals: Vec<f64> = raw_slices.iter().map(|(_, v, _)| *v).collect();
        format_values_auto(&vals, default_unit, default_decimals)
            .into_iter()
            .map(|f| f.text)
            .collect()
    } else {
        raw_slices
            .iter()
            .map(|(_, v, cfg)| format_value(*v, cfg.unit.as_deref(), cfg.decimals).text)
            .collect()
    };

    let mut visible_total = 0.0_f64;
    let mut slices = Vec::with_capacity(raw_slices.len());
    for (idx, (name, value, cfg)) in raw_slices.iter().enumerate() {
        let hidden_by_set = input
            .context
            .hidden_series
            .is_some_and(|set| set.contains(name));
        let hidden_by_iso = input.context.isolated_series.is_some_and(|iso| iso != name);
        let hidden = hidden_by_set || hidden_by_iso;
        if !hidden {
            visible_total += *value;
        }
        let rgb = resolve_slice_rgb(cfg, idx, input.theme);
        let formatted = batch_formatted
            .get(idx)
            .cloned()
            .unwrap_or_else(|| format_value(*value, cfg.unit.as_deref(), cfg.decimals).text);
        slices.push(PieSlice {
            index: idx,
            name: name.clone(),
            value: *value,
            percent: 0.0,
            formatted,
            color: input.theme.adapt_rgb(rgb),
            hidden,
        });
    }

    if visible_total > 0.0 {
        for s in &mut slices {
            s.percent = if s.hidden {
                0.0
            } else {
                (s.value / visible_total) * 100.0
            };
        }
    }

    let unit_opt = input.panel.field_config.defaults.unit.clone();
    let decimals_opt = input.panel.field_config.defaults.decimals;
    (slices, visible_total, unit_opt, decimals_opt)
}

fn resolve_slice_rgb(cfg: &FieldConfig, idx: usize, theme: &Theme) -> Rgb {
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

fn paint_braille_pie(
    buf: &mut Buffer,
    area: Rect,
    slices: &[&PieSlice],
    is_donut: bool,
    total_text: &str,
    theme: &Theme,
) {
    if area.width < 4 || area.height < 2 {
        return;
    }
    let mut canvas = BrailleCanvas::new(area.width, area.height);
    let pw = canvas.pixel_width();
    let ph = canvas.pixel_height();
    let cx = (pw as f64 - 1.0) / 2.0;
    let cy = (ph as f64 - 1.0) / 2.0;
    let r_outer = ((pw as f64).min(ph as f64) * 0.47).max(2.0);
    let r_inner = if is_donut && r_outer >= 7.0 {
        r_outer * 0.56
    } else {
        0.0
    };

    // Cumulative angle boundaries in [0, TAU) starting clockwise from 12 o'clock.
    let mut bounds: Vec<(f64, f64, &PieSlice)> = Vec::with_capacity(slices.len());
    let mut acc = 0.0_f64;
    for s in slices {
        let sweep = (s.percent / 100.0) * TAU;
        bounds.push((acc, acc + sweep, s));
        acc += sweep;
    }

    let multi = slices.len() > 1;
    let seam_eps = if r_outer >= 10.0 { 0.035 } else { 0.0 };

    for py in 0..ph {
        for px in 0..pw {
            let dx = px as f64 - cx;
            let dy = py as f64 - cy;
            let dist = (dx * dx + dy * dy).sqrt();
            if dist > r_outer || dist < r_inner {
                continue;
            }
            // Clockwise angle from 12 o'clock (0..TAU)
            let mut angle = dy.atan2(dx) + FRAC_PI_2;
            if angle < 0.0 {
                angle += TAU;
            }
            if let Some(&(a0, a1, slice)) = bounds
                .iter()
                .find(|&&(a0, a1, _)| angle >= a0 && angle <= a1)
            {
                // Leave a subtle radial seam between slices so boundaries are clear in Mono too.
                if multi
                    && dist > r_inner + 1.5
                    && ((angle - a0).abs() < seam_eps || (a1 - angle).abs() < seam_eps)
                {
                    continue;
                }
                // In Mono mode, subtly vary fill density per slice index for tonal distinction!
                if theme.is_no_color() && multi {
                    let keep = match slice.index % 4 {
                        0 => true,
                        1 => (px + py) % 2 == 0,
                        2 => (px % 2 == 0) || (py % 2 == 0),
                        _ => (px + py * 2) % 3 != 0,
                    };
                    if !keep {
                        continue;
                    }
                }
                canvas.set_dot(px, py, slice.color);
            }
        }
    }

    canvas.paint(buf, area, theme.ice(), theme.is_no_color());

    // Centered total label inside donut hole if it fits comfortably without touching dots
    if is_donut && r_inner >= 6.0 {
        let hole_w = ((r_inner * 1.45) / 2.0).floor() as u16;
        let tw = text_width(total_text) as u16;
        if tw <= hole_w {
            let tx = area.x.saturating_add(area.width.saturating_sub(tw) / 2);
            let ty = area.y.saturating_add(area.height / 2);
            write_text(buf, tx, ty, tw, total_text, theme.title_style());
        }
    }
}

fn paint_pie_legend(
    buf: &mut Buffer,
    area: Rect,
    slices: &[PieSlice],
    theme: &Theme,
    hit_regions: &mut Vec<HitRegion>,
) {
    if area.width < 6 || area.height == 0 {
        return;
    }

    let max_rows = usize::from(area.height);
    let overflowed = slices.len() > max_rows;
    let shown = if overflowed && max_rows >= 2 {
        max_rows - 1
    } else {
        slices.len().min(max_rows)
    };

    // Vertically center legend rows cleanly against the pie
    let used_h = (shown as u16).saturating_add(u16::from(overflowed));
    let top_y = area
        .y
        .saturating_add(area.height.saturating_sub(used_h) / 2);

    let fog = theme.fog_style();
    let primary = theme.panel_surface_style();

    for (i, s) in slices.iter().take(shown).enumerate() {
        let y = top_y.saturating_add(i as u16);
        let swatch = if s.hidden { "○" } else { "●" };
        let sw_style = if theme.is_no_color() {
            Style::default().add_modifier(Modifier::BOLD)
        } else {
            Style::default()
                .fg(if s.hidden { theme.fog() } else { s.color })
                .bg(theme.ice())
        };
        set_cell(buf, area.x, y, swatch, sw_style);

        let right_txt = if area.width >= 28 {
            format!("{}  {:>4.1}%", s.formatted, s.percent)
        } else {
            format!("{:>4.1}%", s.percent)
        };
        let rw = (text_width(&right_txt) as u16).min(area.width.saturating_sub(6));
        write_text_right(buf, area.right(), y, rw, &right_txt, fog);

        let name_budget = area.width.saturating_sub(rw).saturating_sub(3).max(1);
        write_text(
            buf,
            area.x.saturating_add(2),
            y,
            name_budget,
            &s.name,
            if s.hidden { fog } else { primary },
        );

        hit_regions.push(HitRegion {
            rect: Rect::new(area.x, y, area.width, 1),
            kind: HitKind::LegendSeries {
                series_name: s.name.clone(),
                series_index: s.index,
            },
        });
    }

    if overflowed {
        let omitted = slices.len().saturating_sub(shown);
        let y = top_y
            .saturating_add(shown as u16)
            .min(area.bottom().saturating_sub(1));
        write_text(buf, area.x, y, area.width, &format!("+{omitted} more"), fog);
    }
}

fn render_tiny_pie(
    input: &PanelRenderInput<'_>,
    buf: &mut Buffer,
    chrome: ChromeLayout,
    slices: &[PieSlice],
) {
    let body = chrome.body;
    if body.width == 0 || body.height == 0 {
        return;
    }
    let top = slices
        .iter()
        .filter(|s| !s.hidden)
        .max_by(|a, b| a.value.total_cmp(&b.value));
    let right = top.map_or_else(
        || "No data".to_owned(),
        |s| {
            let more = if slices.len() > 1 {
                format!(" +{}", slices.len() - 1)
            } else {
                String::new()
            };
            format!("{} {:.0}%{more}", s.name, s.percent)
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
            "piechart"
        } else {
            input.panel.title.as_str()
        };
        write_text(buf, body.x, body.y, rem, title, input.theme.title_style());
    }
}
