//! Gauge panel renderer: braille arc with outer threshold ring, centered value in
//! big digits, multi-series grid, and Tiny 1-line adaptation.

use crate::big_digits::{DigitSize, measure_big_width, paint_big_text};
use crate::canvas::BrailleCanvas;
use crate::chrome::{ChromeLayout, paint_empty_state, paint_error_body, paint_panel_chrome};
use crate::output::{PanelRenderInput, PanelRenderOutput, SizeClass};
use crate::text::{text_width, write_text, write_text_right};
use crate::theme::Theme;
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use tuifana_frame::{CalcKind, FieldKind, summarize_values};
use tuifana_model::{
    FieldConfig, Rgb, ThresholdSeverity, apply_value_mappings, format_value, parse_color_spec,
    resolve_field_config, sanitize_terminal_text,
};

struct GaugeItem {
    label: String,
    value: Option<f64>,
    display_value: String,
    min: f64,
    max: f64,
    severity: Option<ThresholdSeverity>,
    accent_rgb: Rgb,
    config: FieldConfig,
}

/// Render a Grafana `gauge` panel purely into a `PanelRenderOutput`.
#[must_use]
pub fn render_gauge(input: &PanelRenderInput<'_>) -> PanelRenderOutput {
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

    let items = collect_gauge_items(input);
    let show_ring = input
        .panel
        .options
        .get("showThresholdMarkers")
        .and_then(serde_json::Value::as_bool)
        .unwrap_or(true);
    let show_minmax = input
        .panel
        .options
        .get("showThresholdLabels")
        .and_then(serde_json::Value::as_bool)
        .unwrap_or(true);

    if size_class == SizeClass::Tiny || chrome.body.height <= 2 {
        render_tiny_gauge(input, &mut buffer, chrome, &items);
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
    if items.is_empty() || items.iter().all(|it| it.value.is_none()) {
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

    let max_cols = (body.width / 18).clamp(1, 4) as usize;
    let max_rows = (body.height / 5).clamp(1, 3) as usize;
    let cols = items.len().min(max_cols).max(1);
    let rows = items.len().div_ceil(cols).min(max_rows).max(1);
    let max_tiles = cols * rows;
    let overflowed = items.len() > max_tiles;
    let shown = items.len().min(max_tiles);

    let tile_w = body
        .width
        .saturating_sub((cols as u16).saturating_sub(1))
        .checked_div(cols as u16)
        .unwrap_or(body.width)
        .max(1);
    let tile_h = body
        .height
        .saturating_sub((rows as u16).saturating_sub(1))
        .checked_div(rows as u16)
        .unwrap_or(body.height)
        .max(1);

    let max_label_w = items
        .iter()
        .take(shown)
        .map(|it| {
            let txt = match it.severity {
                Some(sev) => format!("{} {}", sev.glyph(), it.label),
                None => it.label.clone(),
            };
            text_width(&txt) as u16
        })
        .max()
        .unwrap_or(0);
    let show_minmax_all = show_minmax && tile_w >= max_label_w.saturating_add(14);

    for (idx, item) in items.iter().take(shown).enumerate() {
        let c = (idx % cols) as u16;
        let r = (idx / cols) as u16;
        let tx = body
            .x
            .saturating_add(c.saturating_mul(tile_w.saturating_add(1)));
        let ty = body
            .y
            .saturating_add(r.saturating_mul(tile_h.saturating_add(1)));
        let tw = tile_w.min(body.right().saturating_sub(tx));
        let th = tile_h.min(body.bottom().saturating_sub(ty));
        paint_single_gauge(
            &mut buffer,
            Rect::new(tx, ty, tw, th),
            item,
            show_ring,
            show_minmax_all,
            input.theme,
        );
    }

    if overflowed {
        let omitted = items.len().saturating_sub(shown);
        let badge = format!(" +{omitted} ");
        write_text_right(
            &mut buffer,
            body.right(),
            body.y,
            body.width,
            &badge,
            input.theme.fog_style(),
        );
    }

    PanelRenderOutput {
        buffer,
        hit_regions,
        size_class,
        plot_area: Some(body),
        x_domain: None,
        y_domain: None,
        y_right_domain: None,
        notices: Vec::new(),
    }
}

fn collect_gauge_items(input: &PanelRenderInput<'_>) -> Vec<GaugeItem> {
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

    let mut out = Vec::new();
    let mut idx = 0usize;
    for frame in input.frames {
        for field in &frame.fields {
            if field.kind() != FieldKind::Number {
                continue;
            }
            let values: Vec<Option<f64>> = (0..field.len()).map(|i| field.as_f64(i)).collect();
            let raw_name = field.display_name(frame.name.as_deref());
            let cfg = resolve_field_config(
                &input.panel.field_config,
                &raw_name,
                "number",
                frame.ref_id.as_deref(),
                field.config.as_ref(),
            );
            let label = sanitize_terminal_text(
                cfg.display_name
                    .as_deref()
                    .filter(|s| !s.is_empty())
                    .unwrap_or(&raw_name),
            );
            let summary = summarize_values(&values);
            let val_opt = summary.calc(calc_kind);

            let mut min = cfg.min.unwrap_or_else(|| {
                let dmin = summary.min.unwrap_or(0.0);
                if dmin < 0.0 { dmin } else { 0.0 }
            });
            let mut max = cfg.max.unwrap_or_else(|| {
                let unit = cfg.unit.as_deref().unwrap_or("");
                if unit == "percent" && val_opt.is_none_or(|v| v <= 100.0) {
                    100.0
                } else if unit == "percentunit" && val_opt.is_none_or(|v| v <= 1.0) {
                    1.0
                } else {
                    let top_thresh = cfg
                        .thresholds
                        .steps
                        .iter()
                        .filter_map(|s| s.value)
                        .fold(f64::NEG_INFINITY, f64::max);
                    let dmax = summary.max.unwrap_or(100.0);
                    dmax.max(top_thresh).max(min + 1.0)
                }
            });
            if !min.is_finite() || !max.is_finite() || max <= min {
                min = 0.0;
                max = 100.0;
            }

            let mapping = apply_value_mappings(&cfg.mappings, val_opt, None);
            let display_value = if let Some(ref m) = mapping
                && let Some(ref txt) = m.text
            {
                sanitize_terminal_text(txt)
            } else if let Some(v) = val_opt {
                format_value(v, cfg.unit.as_deref(), cfg.decimals).text
            } else {
                cfg.no_value.clone().unwrap_or_else(|| "—".to_owned())
            };

            let tmatch = val_opt.and_then(|v| cfg.thresholds.evaluate(v, Some((min, max))));
            let severity = tmatch.as_ref().map(|m| m.severity);
            let accent_rgb = mapping
                .as_ref()
                .and_then(|m| m.color.as_deref())
                .and_then(parse_color_spec)
                .and_then(|s| input.theme.resolve_color_spec(s))
                .or_else(|| {
                    tmatch
                        .as_ref()
                        .and_then(|m| parse_color_spec(&m.color))
                        .and_then(|s| input.theme.resolve_color_spec(s))
                })
                .unwrap_or_else(|| input.theme.series_rgb(idx));

            out.push(GaugeItem {
                label,
                value: val_opt,
                display_value,
                min,
                max,
                severity,
                accent_rgb,
                config: cfg,
            });
            idx += 1;
        }
    }
    out
}

fn paint_single_gauge(
    buf: &mut Buffer,
    tile: Rect,
    item: &GaugeItem,
    show_ring: bool,
    show_minmax: bool,
    theme: &Theme,
) {
    if tile.width < 8 || tile.height < 3 {
        return;
    }

    let label_h: u16 = if tile.height >= 4 { 1 } else { 0 };
    let arc_area = Rect::new(
        tile.x,
        tile.y,
        tile.width,
        tile.height.saturating_sub(label_h),
    );
    let mut canvas = BrailleCanvas::new(arc_area.width, arc_area.height);

    let pw = canvas.pixel_width() as f64;
    let ph = canvas.pixel_height() as f64;
    let cx = (pw - 1.0) / 2.0;
    // Place center so the symmetric 210° arch fills the tile cleanly and leaves generous
    // room inside its lower mouth for 3-row Medium (or 5-row Large) big digits.
    let cy = ph * 0.60;
    let max_r = (pw * 0.48)
        .min(cy * 0.97)
        .min((ph - cy - 1.0) / 0.28)
        .max(4.0);

    // Symmetric 210° sweep: 195° (bottom-left) clockwise over 90° (top) to -15° (bottom-right).
    // Both endpoints share the exact same y-elevation `cy + r * sin(15°)`.
    let start_deg = 195.0_f64;
    let sweep_deg = 210.0_f64;
    let frac = item.value.map_or(0.0, |v| {
        ((v - item.min) / (item.max - item.min).max(1e-12)).clamp(0.0, 1.0)
    });

    let steps = (max_r * 10.0).clamp(160.0, 600.0) as usize;
    let has_ring = show_ring && max_r >= 11.0 && !item.config.thresholds.steps.is_empty();
    let ring_r = max_r;
    // Keep a >= 3.0px gap between the outer threshold ring and value arc while maximizing
    // the open interior arch so 3-row Medium big digits fit cleanly without touching arc dots.
    let track_outer = if has_ring { max_r - 3.0 } else { max_r };
    let track_thick = (max_r * 0.125).clamp(1.6, 2.3);
    let track_inner = (track_outer - track_thick).max(2.0);
    // Clamp both arc ends to the same horizontal baseline so left and right tips are perfectly level.
    let end_y_limit = (cy + track_inner * 15.0_f64.to_radians().sin()).floor();

    let ridge_color = theme.ridge();
    let active_color = theme.adapt_rgb(item.accent_rgb);

    // 1. Outer thin threshold ring (single-dot crisp rim)
    if has_ring {
        for s in 0..=steps {
            let t = (s as f64) / (steps as f64);
            let v = item.min + t * (item.max - item.min);
            let ring_color = item
                .config
                .thresholds
                .evaluate(v, Some((item.min, item.max)))
                .and_then(|m| parse_color_spec(&m.color))
                .and_then(|sp| theme.resolve_color_spec(sp))
                .map_or(ridge_color, |rgb| theme.adapt_rgb(rgb));
            let rad = (start_deg - t * sweep_deg).to_radians();
            let px = (cx + ring_r * rad.cos()).round();
            let py = (cy - ring_r * rad.sin()).round();
            if px >= 0.0 && py >= 0.0 && py <= end_y_limit + 1.0 {
                canvas.set_dot(px as usize, py as usize, ring_color);
            }
        }
    }

    // 2. Inner value arc: even thickness on filled segment, very light sparse centerline on unfilled
    //    track so 64%, 78%, and 91% look unmistakably distinct even in mono!
    let radial_layers = (track_thick.ceil() as usize).clamp(2, 4);
    let track_mid = (track_inner + track_outer) * 0.5;
    for s in 0..=steps {
        let t = (s as f64) / (steps as f64);
        let filled = t <= frac && item.value.is_some();
        let rad = (start_deg - t * sweep_deg).to_radians();
        let cos_a = rad.cos();
        let sin_a = rad.sin();
        if filled {
            for rl in 0..radial_layers {
                let rf = (rl as f64) / ((radial_layers - 1).max(1) as f64);
                let r = track_inner + rf * (track_outer - track_inner);
                let px = (cx + r * cos_a).round();
                let py = (cy - r * sin_a).round();
                if px >= 0.0 && py >= 0.0 && py <= end_y_limit {
                    canvas.set_dot(px as usize, py as usize, active_color);
                }
            }
        } else if s % 5 == 0 {
            let px = (cx + track_mid * cos_a).round();
            let py = (cy - track_mid * sin_a).round();
            if px >= 0.0 && py >= 0.0 && py <= end_y_limit {
                canvas.set_dot(px as usize, py as usize, ridge_color);
            }
        }
    }

    canvas.paint(buf, arc_area, theme.ice(), theme.is_no_color());

    // 3. Value centered inside the arc interior: prefer Large (5-row) or Medium (3-row)
    //    big digits whenever they fit cleanly without colliding with any painted arc dot.
    let val_style = if theme.is_no_color() {
        Style::default().add_modifier(Modifier::BOLD)
    } else {
        Style::default()
            .fg(active_color)
            .bg(theme.ice())
            .add_modifier(Modifier::BOLD)
    };
    let ideal_center_row = (cy / 4.0).round() as u16;
    paint_gauge_value(
        buf,
        &canvas,
        arc_area,
        ideal_center_row,
        &item.display_value,
        val_style,
    );

    // 4. Bottom row: optional min / label + state glyph / max
    if label_h > 0 {
        let foot_y = tile.bottom().saturating_sub(1);
        let label_text = match item.severity {
            Some(sev) => format!("{} {}", sev.glyph(), item.label),
            None => item.label.clone(),
        };
        let lw = (text_width(&label_text) as u16).min(tile.width);
        let lx = tile.x.saturating_add(tile.width.saturating_sub(lw) / 2);

        if show_minmax && tile.width >= lw.saturating_add(14) {
            let min_s = format_value(item.min, item.config.unit.as_deref(), Some(0)).text;
            let max_s = format_value(item.max, item.config.unit.as_deref(), Some(0)).text;
            let side_budget = lx.saturating_sub(tile.x).saturating_sub(1);
            write_text(buf, tile.x, foot_y, side_budget, &min_s, theme.fog_style());
            write_text_right(
                buf,
                tile.right(),
                foot_y,
                side_budget,
                &max_s,
                theme.fog_style(),
            );
        }

        write_text(
            buf,
            lx,
            foot_y,
            tile.width,
            &label_text,
            theme.panel_surface_style(),
        );
    }
}

/// Find the largest big-digit representation of `text` that fits inside `arc_area`
/// without overwriting any braille dot of the rendered gauge arc.
fn paint_gauge_value(
    buf: &mut Buffer,
    canvas: &BrailleCanvas,
    arc_area: Rect,
    ideal_center_row: u16,
    text: &str,
    style: Style,
) {
    let aw = usize::from(arc_area.width);
    let ah = usize::from(arc_area.height);
    if aw == 0 || ah == 0 {
        return;
    }

    // 1. Try full text in Large (5-row) then Medium (3-row) big digits.
    for size in [DigitSize::Large, DigitSize::Medium] {
        let h = usize::from(size.height());
        if h > ah {
            continue;
        }
        if crate::big_digits::choose_digit_size(text, arc_area.width, size.height()) != size {
            continue;
        }
        let w = measure_big_width(text, size);
        if let Some((rx, ry)) = find_clear_centered_box(canvas, aw, ah, w, h, ideal_center_row) {
            let rect = Rect::new(
                arc_area.x.saturating_add(rx as u16),
                arc_area.y.saturating_add(ry as u16),
                w as u16,
                h as u16,
            );
            paint_big_text(buf, rect, text, size, style);
            return;
        }
    }

    // 2. If `text` splits cleanly into numeric body + short unit suffix (e.g. "64" + "%"),
    //    try rendering the number in Medium 3-row digits with the compact unit right beside it.
    if ah >= 3
        && let Some((num_part, unit_part)) = split_numeric_and_unit(text)
        && crate::big_digits::choose_digit_size(num_part, arc_area.width, 3) == DigitSize::Medium
    {
        let num_w = measure_big_width(num_part, DigitSize::Medium);
        let unit_w = text_width(unit_part);
        let total_w = num_w.saturating_add(unit_w);
        if let Some((rx, ry)) =
            find_clear_centered_box(canvas, aw, ah, total_w, 3, ideal_center_row)
        {
            let num_rect = Rect::new(
                arc_area.x.saturating_add(rx as u16),
                arc_area.y.saturating_add(ry as u16),
                num_w as u16,
                3,
            );
            paint_big_text(buf, num_rect, num_part, DigitSize::Medium, style);
            let ux = num_rect.right();
            let uy = num_rect.y.saturating_add(1);
            write_text(buf, ux, uy, unit_w as u16, unit_part, style);
            return;
        }
    }

    // 3. Fallback: 1-row bold text centered inside the arc.
    let tw = text_width(text).min(aw);
    let (rx, ry) =
        find_clear_centered_box(canvas, aw, ah, tw, 1, ideal_center_row).unwrap_or_else(|| {
            let fallback_y = usize::from(ideal_center_row).min(ah.saturating_sub(1));
            (aw.saturating_sub(tw) / 2, fallback_y)
        });
    let rect = Rect::new(
        arc_area.x.saturating_add(rx as u16),
        arc_area.y.saturating_add(ry as u16),
        tw as u16,
        1,
    );
    paint_big_text(buf, rect, text, DigitSize::Small, style);
}

fn find_clear_centered_box(
    canvas: &BrailleCanvas,
    aw: usize,
    ah: usize,
    w: usize,
    h: usize,
    ideal_center_row: u16,
) -> Option<(usize, usize)> {
    if w == 0 || h == 0 || w > aw || h > ah {
        return None;
    }
    let rx = (aw - w) / 2;
    let target_y = usize::from(ideal_center_row).saturating_sub(h / 2);
    let max_y = ah - h;
    // Prefer placements near the lower-center of the arch, scanning downward first (toward
    // the open mouth of the 210° arch) before slightly upward, never colliding with arc dots.
    let mut candidates: Vec<usize> = (0..=max_y).collect();
    candidates.sort_by_key(|&y| {
        let dist = y.abs_diff(target_y);
        let upward_penalty = usize::from(y < target_y);
        (dist, upward_penalty)
    });
    for y in candidates {
        // Keep the value below the top rim (y >= 1 when ah >= 4).
        if ah >= 4 && y == 0 {
            continue;
        }
        // For multi-row big digits (Medium/Large), require a 1-cell clear horizontal
        // margin on BOTH sides inside the arch so digits never crowd or run into the arc.
        if h >= 3 {
            if rx == 0 || rx + w >= aw {
                continue;
            }
            if canvas.rect_has_dots(rx - 1, y, w + 2, h) {
                continue;
            }
            // Also verify the digits sit genuinely inside the arch (dots exist above them).
            if y == 0 || !canvas.rect_has_dots(rx, 0, w, y) {
                continue;
            }
            return Some((rx, y));
        }
        if !canvas.rect_has_dots(rx, y, w, h) {
            return Some((rx, y));
        }
    }
    None
}

fn split_numeric_and_unit(text: &str) -> Option<(&str, &str)> {
    let split_idx = text
        .char_indices()
        .find(|&(_, ch)| !matches!(ch, '0'..='9' | '.' | '-' | '+' | ','))
        .map(|(i, _)| i)?;
    if split_idx == 0 {
        return None;
    }
    let num = text.get(..split_idx)?;
    let unit = text.get(split_idx..)?.trim_start();
    if unit.is_empty() || text_width(unit) > 4 {
        return None;
    }
    Some((num, unit))
}

fn render_tiny_gauge(
    input: &PanelRenderInput<'_>,
    buf: &mut Buffer,
    chrome: ChromeLayout,
    items: &[GaugeItem],
) {
    let body = chrome.body;
    if body.width == 0 || body.height == 0 {
        return;
    }
    let theme = input.theme;
    let first = items.first();
    let val_str = first.map_or_else(
        || "No data".to_owned(),
        |it| match it.severity {
            Some(sev) => format!("{} {}", sev.glyph(), it.display_value),
            None => it.display_value.clone(),
        },
    );
    let suffix = if items.len() > 1 {
        format!("{val_str} +{}", items.len() - 1)
    } else {
        val_str
    };
    let val_style = first.map_or_else(
        || theme.fog_style(),
        |it| {
            if theme.is_no_color() {
                Style::default().add_modifier(Modifier::BOLD)
            } else {
                Style::default()
                    .fg(theme.adapt_rgb(it.accent_rgb))
                    .bg(theme.ice())
                    .add_modifier(Modifier::BOLD)
            }
        },
    );
    let val_w = (text_width(&suffix) as u16).min(body.width);
    let right_end = body.x.saturating_add(body.width);
    write_text_right(buf, right_end, body.y, val_w, &suffix, val_style);

    let rem = body.width.saturating_sub(val_w).saturating_sub(1);
    if rem == 0 {
        return;
    }

    let title = if input.panel.title.is_empty() {
        "gauge"
    } else {
        input.panel.title.as_str()
    };

    if buf.area().height == 1 {
        if rem >= 16
            && let Some(it) = first
            && let Some(v) = it.value
        {
            let bar_w = (rem / 3).clamp(5, 10);
            let title_w = rem.saturating_sub(bar_w).saturating_sub(2);
            write_text(buf, body.x, body.y, title_w, title, theme.title_style());
            let frac = ((v - it.min) / (it.max - it.min).max(1e-12)).clamp(0.0, 1.0);
            let bar = mini_bar_string(frac, usize::from(bar_w));
            let bx = right_end
                .saturating_sub(val_w)
                .saturating_sub(1)
                .saturating_sub(bar_w);
            let bstyle = if theme.is_no_color() {
                Style::default()
            } else {
                Style::default()
                    .fg(theme.adapt_rgb(it.accent_rgb))
                    .bg(theme.ice())
            };
            write_text(buf, bx, body.y, bar_w, &bar, bstyle);
        } else {
            write_text(buf, body.x, body.y, rem, title, theme.title_style());
        }
    } else if let Some(it) = first
        && let Some(v) = it.value
    {
        let frac = ((v - it.min) / (it.max - it.min).max(1e-12)).clamp(0.0, 1.0);
        let bar = mini_bar_string(frac, usize::from(rem));
        write_text(buf, body.x, body.y, rem, &bar, val_style);
    }
}

fn mini_bar_string(frac: f64, width: usize) -> String {
    const EIGHTHS: [char; 8] = ['▏', '▎', '▍', '▌', '▋', '▊', '▉', '█'];
    let total_e = (frac.clamp(0.0, 1.0) * (width * 8) as f64).round() as usize;
    let mut out = String::with_capacity(width * 3);
    for i in 0..width {
        let cell_start = i * 8;
        if total_e >= cell_start + 8 {
            out.push('█');
        } else if total_e > cell_start {
            let rem = (total_e - cell_start).saturating_sub(1).min(7);
            out.push(EIGHTHS.get(rem).copied().unwrap_or('▌'));
        } else {
            out.push('░');
        }
    }
    out
}
