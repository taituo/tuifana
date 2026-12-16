//! BarGauge panel renderer: basic, gradient, and LCD display modes;
//! horizontal and vertical orientations; eighth-block sub-cell precision.

use crate::chrome::{ChromeLayout, paint_empty_state, paint_error_body, paint_panel_chrome};
use crate::output::{PanelRenderInput, PanelRenderOutput, SizeClass};
use crate::text::{set_cell, text_width, write_text, write_text_right};
use crate::theme::Theme;
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use tuifana_frame::{CalcKind, FieldKind, summarize_values};
use tuifana_model::{
    FieldConfig, Rgb, ThresholdSeverity, apply_value_mappings, format_value, parse_color_spec,
    resolve_field_config, sanitize_terminal_text,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DisplayMode {
    Basic,
    Gradient,
    Lcd,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Orientation {
    Horizontal,
    Vertical,
}

struct BarGaugeItem {
    label: String,
    value: Option<f64>,
    display_value: String,
    min: f64,
    max: f64,
    severity: Option<ThresholdSeverity>,
    accent_rgb: Rgb,
    config: FieldConfig,
}

/// Render a Grafana `bargauge` panel purely into a `PanelRenderOutput`.
#[must_use]
pub fn render_bargauge(input: &PanelRenderInput<'_>) -> PanelRenderOutput {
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

    let items = collect_items(input);
    let mode = parse_display_mode(&input.panel.options);
    let orientation = parse_orientation(&input.panel.options, chrome.body);

    if size_class == SizeClass::Tiny || chrome.body.height <= 1 {
        render_tiny(input, &mut buffer, chrome, &items, mode);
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

    match orientation {
        Orientation::Horizontal => paint_horizontal(&mut buffer, body, &items, mode, input.theme),
        Orientation::Vertical => paint_vertical(&mut buffer, body, &items, mode, input.theme),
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

fn collect_items(input: &PanelRenderInput<'_>) -> Vec<BarGaugeItem> {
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
                } else {
                    let top_t = cfg
                        .thresholds
                        .steps
                        .iter()
                        .filter_map(|s| s.value)
                        .fold(f64::NEG_INFINITY, f64::max);
                    summary.max.unwrap_or(100.0).max(top_t).max(min + 1.0)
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

            out.push(BarGaugeItem {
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

fn paint_horizontal(
    buf: &mut Buffer,
    body: Rect,
    items: &[BarGaugeItem],
    mode: DisplayMode,
    theme: &Theme,
) {
    let max_rows = usize::from(body.height).max(1);
    let overflowed = items.len() > max_rows;
    let shown = if overflowed && max_rows >= 2 {
        max_rows - 1
    } else {
        items.len().min(max_rows)
    };
    if shown == 0 {
        return;
    }

    let usable_h = if overflowed {
        body.height.saturating_sub(1)
    } else {
        body.height
    };
    let bar_h: u16 = if usize::from(usable_h) >= shown * 3 {
        2
    } else {
        1
    };
    let gap_h: u16 =
        if shown > 1 && usize::from(usable_h) >= shown * usize::from(bar_h) + (shown - 1) {
            ((usable_h.saturating_sub((shown as u16).saturating_mul(bar_h))) / ((shown - 1) as u16))
                .clamp(1, 2)
        } else {
            0
        };
    let used_h = (shown as u16)
        .saturating_mul(bar_h)
        .saturating_add(((shown.saturating_sub(1)) as u16).saturating_mul(gap_h));
    let top_pad = usable_h.saturating_sub(used_h) / 2;

    let max_label_w = items
        .iter()
        .take(shown)
        .map(|it| text_width(&it.label))
        .max()
        .unwrap_or(6)
        .min(usize::from(body.width / 3)) as u16;
    let max_val_w = items
        .iter()
        .take(shown)
        .map(|it| text_width(&format_val_with_glyph(it)))
        .max()
        .unwrap_or(6)
        .min(usize::from(body.width / 3)) as u16;

    let bar_x = body.x.saturating_add(max_label_w).saturating_add(2);
    let bar_w = body
        .width
        .saturating_sub(max_label_w)
        .saturating_sub(max_val_w)
        .saturating_sub(4);

    for (idx, item) in items.iter().take(shown).enumerate() {
        let y0 = body
            .y
            .saturating_add(top_pad)
            .saturating_add((idx as u16).saturating_mul(bar_h.saturating_add(gap_h)));
        if y0 >= body.bottom() {
            break;
        }
        let text_y = y0
            .saturating_add(bar_h / 2)
            .min(body.bottom().saturating_sub(1));

        write_text(
            buf,
            body.x,
            text_y,
            max_label_w,
            &item.label,
            theme.panel_surface_style(),
        );

        let val_text = format_val_with_glyph(item);
        let val_style = if theme.is_no_color() {
            Style::default().add_modifier(Modifier::BOLD)
        } else {
            Style::default()
                .fg(theme.adapt_rgb(item.accent_rgb))
                .bg(theme.ice())
                .add_modifier(Modifier::BOLD)
        };
        write_text_right(buf, body.right(), text_y, max_val_w, &val_text, val_style);

        if bar_w >= 2 {
            let frac = item.value.map_or(0.0, |v| {
                ((v - item.min) / (item.max - item.min).max(1e-12)).clamp(0.0, 1.0)
            });
            for dy in 0..bar_h {
                let ry = y0.saturating_add(dy);
                if ry < body.bottom() {
                    paint_horizontal_bar(buf, bar_x, ry, bar_w, frac, item, mode, theme);
                }
            }
        }
    }

    if overflowed {
        let omitted = items.len().saturating_sub(shown);
        let y = body.bottom().saturating_sub(1);
        write_text(
            buf,
            body.x,
            y,
            body.width,
            &format!("+{omitted} more"),
            theme.fog_style(),
        );
    }
}

#[allow(clippy::too_many_arguments)]
fn paint_horizontal_bar(
    buf: &mut Buffer,
    x: u16,
    y: u16,
    width: u16,
    frac: f64,
    item: &BarGaugeItem,
    mode: DisplayMode,
    theme: &Theme,
) {
    const EIGHTHS: [&str; 8] = ["▏", "▎", "▍", "▌", "▋", "▊", "▉", "█"];
    let w = usize::from(width);
    let track_style = if theme.is_no_color() {
        theme.ridge_style()
    } else {
        // Solid ridge track in color mode while keeping `░` symbol for plain text / mono readability.
        Style::default().fg(theme.ridge()).bg(theme.ridge())
    };

    if mode == DisplayMode::Lcd {
        // Segmented LCD cells with crisp gaps (each segment = 2 cols: `▮ ` or `▯ `).
        let segs = (w / 2).max(1);
        let lit_segs = (frac * (segs as f64)).round() as usize;
        for s in 0..segs {
            let sx = x.saturating_add((s * 2) as u16);
            let seg_t = (s as f64 + 0.5) / (segs as f64);
            let seg_rgb = color_along_bar(seg_t, item, theme);
            if s < lit_segs {
                let st = if theme.is_no_color() {
                    Style::default().add_modifier(Modifier::BOLD)
                } else {
                    Style::default()
                        .fg(theme.adapt_rgb(seg_rgb))
                        .bg(theme.ice())
                };
                set_cell(buf, sx, y, "▮", st);
            } else {
                set_cell(buf, sx, y, "▯", theme.ridge_style());
            }
        }
        return;
    }

    let total_e = (frac * (w * 8) as f64).round() as usize;
    for col in 0..w {
        let cx = x.saturating_add(col as u16);
        let start_e = col * 8;
        let col_t = (col as f64 + 0.5) / (w as f64);
        let rgb = match mode {
            DisplayMode::Gradient => color_along_bar(col_t, item, theme),
            DisplayMode::Basic | DisplayMode::Lcd => item.accent_rgb,
        };
        // Background matches `ridge` track so partial eighth-block cells close the notch cleanly.
        let fill_style = if theme.is_no_color() {
            Style::default().add_modifier(Modifier::BOLD)
        } else {
            Style::default().fg(theme.adapt_rgb(rgb)).bg(theme.ridge())
        };

        if total_e >= start_e + 8 {
            set_cell(buf, cx, y, "█", fill_style);
        } else if total_e > start_e {
            let rem = (total_e - start_e).saturating_sub(1).min(7);
            let sym = EIGHTHS.get(rem).copied().unwrap_or("▌");
            set_cell(buf, cx, y, sym, fill_style);
        } else {
            set_cell(buf, cx, y, "░", track_style);
        }
    }
}

fn paint_vertical(
    buf: &mut Buffer,
    body: Rect,
    items: &[BarGaugeItem],
    mode: DisplayMode,
    theme: &Theme,
) {
    const VERT_EIGHTHS: [&str; 8] = ["▁", "▂", "▃", "▄", "▅", "▆", "▇", "█"];
    if body.height < 3 || body.width < 6 {
        paint_horizontal(buf, body, items, mode, theme);
        return;
    }

    let min_col_w = 8_u16;
    let max_cols = (body.width / min_col_w).max(1) as usize;
    let overflowed = items.len() > max_cols;
    let shown = items.len().min(max_cols);
    let slot_w = (body.width / (shown as u16)).max(4);
    let bar_h = body.height.saturating_sub(2);
    let bar_top = body.y.saturating_add(1);
    let label_y = body.bottom().saturating_sub(1);
    let track_style = theme.ridge_style();

    for (idx, item) in items.iter().take(shown).enumerate() {
        let sx = body.x.saturating_add((idx as u16).saturating_mul(slot_w));
        let sw = slot_w.min(body.right().saturating_sub(sx));
        let val_s = format_val_with_glyph(item);
        let vw = (text_width(&val_s) as u16).min(sw);
        let vx = sx.saturating_add(sw.saturating_sub(vw) / 2);
        let val_style = if theme.is_no_color() {
            Style::default().add_modifier(Modifier::BOLD)
        } else {
            Style::default()
                .fg(theme.adapt_rgb(item.accent_rgb))
                .bg(theme.ice())
                .add_modifier(Modifier::BOLD)
        };
        write_text(buf, vx, body.y, sw, &val_s, val_style);

        let label_budget = sw.saturating_sub(1).max(1);
        let lw = (text_width(&item.label) as u16).min(label_budget);
        let lx = sx.saturating_add(sw.saturating_sub(lw) / 2);
        write_text(
            buf,
            lx,
            label_y,
            label_budget,
            &item.label,
            theme.fog_style(),
        );

        let bar_w = (sw / 2).clamp(2, 6);
        let bx = sx.saturating_add(sw.saturating_sub(bar_w) / 2);
        let frac = item.value.map_or(0.0, |v| {
            ((v - item.min) / (item.max - item.min).max(1e-12)).clamp(0.0, 1.0)
        });
        let total_e = (frac * (usize::from(bar_h) * 8) as f64).round() as usize;

        for row in 0..usize::from(bar_h) {
            let y = bar_top.saturating_add(row as u16);
            let from_bot = usize::from(bar_h) - 1 - row;
            let cell_bot = from_bot * 8;
            let row_t = (from_bot as f64 + 0.5) / (usize::from(bar_h) as f64);
            let rgb = match mode {
                DisplayMode::Gradient | DisplayMode::Lcd => color_along_bar(row_t, item, theme),
                DisplayMode::Basic => item.accent_rgb,
            };
            let fill_style = if theme.is_no_color() {
                Style::default().add_modifier(Modifier::BOLD)
            } else {
                Style::default().fg(theme.adapt_rgb(rgb)).bg(theme.ice())
            };

            let sym = if mode == DisplayMode::Lcd {
                if total_e >= cell_bot + 4 {
                    Some(("▀", fill_style))
                } else {
                    Some(("─", track_style))
                }
            } else if total_e >= cell_bot + 8 {
                Some(("█", fill_style))
            } else if total_e > cell_bot {
                let rem = (total_e - cell_bot).saturating_sub(1).min(7);
                Some((VERT_EIGHTHS.get(rem).copied().unwrap_or("▄"), fill_style))
            } else {
                Some(("░", track_style))
            };
            if let Some((g, st)) = sym {
                for dx in 0..bar_w {
                    set_cell(buf, bx.saturating_add(dx), y, g, st);
                }
            }
        }
    }

    if overflowed {
        let omitted = items.len().saturating_sub(shown);
        write_text_right(
            buf,
            body.right(),
            body.y,
            body.width,
            &format!("+{omitted}"),
            theme.fog_style(),
        );
    }
}

fn color_along_bar(t: f64, item: &BarGaugeItem, theme: &Theme) -> Rgb {
    let val = item.min + t.clamp(0.0, 1.0) * (item.max - item.min);
    if let Some(m) = item
        .config
        .thresholds
        .evaluate(val, Some((item.min, item.max)))
        && let Some(spec) = parse_color_spec(&m.color)
        && let Some(rgb) = theme.resolve_color_spec(spec)
    {
        return rgb;
    }
    item.accent_rgb
}

fn format_val_with_glyph(item: &BarGaugeItem) -> String {
    match item.severity {
        Some(sev) => format!("{} {}", sev.glyph(), item.display_value),
        None => item.display_value.clone(),
    }
}

fn render_tiny(
    input: &PanelRenderInput<'_>,
    buf: &mut Buffer,
    chrome: ChromeLayout,
    items: &[BarGaugeItem],
    mode: DisplayMode,
) {
    let body = chrome.body;
    if body.width == 0 || body.height == 0 {
        return;
    }
    let theme = input.theme;
    let first = items.first();
    let val_str = first.map_or_else(|| "No data".to_owned(), format_val_with_glyph);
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
        "bargauge"
    } else {
        input.panel.title.as_str()
    };

    if buf.area().height == 1
        && rem >= 18
        && let Some(it) = first
        && let Some(v) = it.value
    {
        let bar_w = (rem / 3).clamp(6, 12);
        let title_w = rem.saturating_sub(bar_w).saturating_sub(2);
        write_text(buf, body.x, body.y, title_w, title, theme.title_style());
        let frac = ((v - it.min) / (it.max - it.min).max(1e-12)).clamp(0.0, 1.0);
        let bx = right_end
            .saturating_sub(val_w)
            .saturating_sub(1)
            .saturating_sub(bar_w);
        paint_horizontal_bar(buf, bx, body.y, bar_w, frac, it, mode, theme);
    } else {
        write_text(buf, body.x, body.y, rem, title, theme.title_style());
    }
}

fn parse_display_mode(options: &serde_json::Value) -> DisplayMode {
    match options
        .get("displayMode")
        .and_then(serde_json::Value::as_str)
        .unwrap_or("gradient")
    {
        "basic" => DisplayMode::Basic,
        "lcd" => DisplayMode::Lcd,
        _ => DisplayMode::Gradient,
    }
}

fn parse_orientation(options: &serde_json::Value, body: Rect) -> Orientation {
    match options
        .get("orientation")
        .and_then(serde_json::Value::as_str)
        .unwrap_or("horizontal")
    {
        "vertical" => Orientation::Vertical,
        "auto" if body.height > body.width / 2 => Orientation::Vertical,
        _ => Orientation::Horizontal,
    }
}
