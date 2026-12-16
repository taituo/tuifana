//! Stat panel renderer: 3-size big digits chosen by fit, sparkline behind/below,
//! multi-series grid, value/background color modes, percent change, and threshold glyphs.

use crate::big_digits::{DigitSize, choose_digit_size, paint_big_text};
use crate::chrome::{ChromeLayout, paint_empty_state, paint_error_body, paint_panel_chrome};
use crate::output::{PanelRenderInput, PanelRenderOutput, SizeClass};
use crate::text::{fill_rect, sparkline_cells, text_width, write_text, write_text_right};
use crate::theme::Theme;
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use tuifana_frame::{CalcKind, FieldKind, SeriesSummary, summarize_values};
use tuifana_model::{
    Rgb, ThresholdSeverity, apply_value_mappings, format_value, parse_color_spec,
    resolve_field_config, sanitize_terminal_text,
};

struct StatItem {
    label: String,
    display_value: String,
    severity: Option<ThresholdSeverity>,
    accent_rgb: Rgb,
    percent_change: Option<f64>,
    values: Vec<Option<f64>>,
    summary: SeriesSummary,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum StatColorMode {
    Value,
    Background,
    None,
}

/// Render a Grafana `stat` panel purely into a `PanelRenderOutput`.
#[must_use]
pub fn render_stat(input: &PanelRenderInput<'_>) -> PanelRenderOutput {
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

    let items = collect_stat_items(input);
    let color_mode = parse_color_mode(&input.panel.options);
    let show_graph = input
        .panel
        .options
        .get("graphMode")
        .and_then(serde_json::Value::as_str)
        .unwrap_or("area")
        != "none";
    let show_pct_change = input
        .panel
        .options
        .get("showPercentChange")
        .and_then(serde_json::Value::as_bool)
        .unwrap_or(true);

    if size_class == SizeClass::Tiny || chrome.body.height <= 1 {
        render_tiny_stat(input, &mut buffer, chrome, &items, show_graph);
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
    if items.is_empty() || items.iter().all(|it| it.summary.count == 0) {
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

    // Tile items in a clean multi-series grid when there are several series.
    let (cols, rows, max_tiles) = choose_grid(items.len(), body.width, body.height);
    let overflowed = items.len() > max_tiles;
    let display_count = if overflowed {
        max_tiles.saturating_sub(1).max(1)
    } else {
        items.len()
    };

    let tile_w = body
        .width
        .saturating_sub(cols.saturating_sub(1))
        .checked_div(cols)
        .unwrap_or(body.width)
        .max(1);
    let tile_h = body
        .height
        .saturating_sub(rows.saturating_sub(1))
        .checked_div(rows)
        .unwrap_or(body.height)
        .max(1);

    for (idx, item) in items.iter().take(display_count).enumerate() {
        let c = (idx as u16) % cols;
        let r = (idx as u16) / cols;
        let tx = body
            .x
            .saturating_add(c.saturating_mul(tile_w.saturating_add(1)));
        let ty = body
            .y
            .saturating_add(r.saturating_mul(tile_h.saturating_add(1)));
        let tw = tile_w.min(body.right().saturating_sub(tx));
        let th = tile_h.min(body.bottom().saturating_sub(ty));
        let tile = Rect::new(tx, ty, tw, th);
        let show_label = items.len() > 1 || tile.height >= 4;
        paint_stat_tile(
            &mut buffer,
            tile,
            item,
            color_mode,
            show_graph,
            show_pct_change,
            show_label,
            input.theme,
        );
    }

    if overflowed {
        let omitted = items.len().saturating_sub(display_count);
        let badge = format!("+{omitted} more");
        write_text_right(
            &mut buffer,
            body.right(),
            body.bottom().saturating_sub(1),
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

fn collect_stat_items(input: &PanelRenderInput<'_>) -> Vec<StatItem> {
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

            let mapping = apply_value_mappings(&cfg.mappings, val_opt, None);
            let display_value = if let Some(ref m) = mapping
                && let Some(ref txt) = m.text
            {
                sanitize_terminal_text(txt)
            } else if let Some(v) = val_opt {
                format_value(v, cfg.unit.as_deref(), cfg.decimals).text
            } else {
                cfg.no_value.clone().unwrap_or_else(|| "No data".to_owned())
            };

            let threshold_match = val_opt.and_then(|v| cfg.thresholds.evaluate(v, None));
            let severity = threshold_match.as_ref().map(|m| m.severity);

            let accent_rgb = mapping
                .as_ref()
                .and_then(|m| m.color.as_deref())
                .and_then(parse_color_spec)
                .and_then(|s| input.theme.resolve_color_spec(s))
                .or_else(|| {
                    threshold_match
                        .as_ref()
                        .and_then(|m| parse_color_spec(&m.color))
                        .and_then(|s| input.theme.resolve_color_spec(s))
                })
                .or_else(|| {
                    cfg.color
                        .as_ref()
                        .filter(|c| c.mode == "fixed")
                        .and_then(|c| c.fixed_color.as_deref())
                        .and_then(parse_color_spec)
                        .and_then(|s| input.theme.resolve_color_spec(s))
                })
                .unwrap_or_else(|| input.theme.series_rgb(idx));

            out.push(StatItem {
                label,
                display_value,
                severity,
                accent_rgb,
                percent_change: summary.percent_change,
                values,
                summary,
            });
            idx += 1;
        }
    }
    out
}

#[allow(clippy::too_many_arguments)]
fn paint_stat_tile(
    buf: &mut Buffer,
    tile: Rect,
    item: &StatItem,
    color_mode: StatColorMode,
    show_graph: bool,
    show_pct_change: bool,
    show_label: bool,
    theme: &Theme,
) {
    if tile.width == 0 || tile.height == 0 {
        return;
    }

    let bg_color = match color_mode {
        StatColorMode::Background if !theme.is_no_color() => {
            theme.surface_tint(item.accent_rgb, 0.32)
        }
        _ => theme.ice(),
    };
    let tile_bg_style = if theme.is_no_color() {
        Style::default()
    } else {
        Style::default().fg(theme.snow()).bg(bg_color)
    };
    fill_rect(buf, tile, " ", tile_bg_style);

    let accent_color = theme.adapt_rgb(item.accent_rgb);
    let value_style = if theme.is_no_color() {
        Style::default().add_modifier(Modifier::BOLD)
    } else {
        match color_mode {
            StatColorMode::Value => Style::default().fg(accent_color).bg(bg_color),
            StatColorMode::Background => Style::default()
                .fg(theme.snow())
                .bg(bg_color)
                .add_modifier(Modifier::BOLD),
            StatColorMode::None => Style::default().fg(theme.snow()).bg(bg_color),
        }
    };
    let sub_style = if theme.is_no_color() {
        Style::default().add_modifier(Modifier::DIM)
    } else {
        Style::default().fg(theme.fog()).bg(bg_color)
    };

    let mut top_y = tile.y;
    let mut bot_y = tile.bottom();

    // Optional label + state glyph row at top of tile
    if show_label && bot_y.saturating_sub(top_y) >= 2 {
        let header = match item.severity {
            Some(sev) => format!("{} {}", sev.glyph(), item.label),
            None => item.label.clone(),
        };
        let hw = (text_width(&header) as u16).min(tile.width);
        let hx = tile.x.saturating_add(tile.width.saturating_sub(hw) / 2);
        write_text(buf, hx, top_y, tile.width, &header, sub_style);
        top_y = top_y.saturating_add(1);
    }

    // Reserve bottom sparkline row when enabled and enough data points exist
    let has_spark = show_graph && item.summary.count >= 2 && bot_y.saturating_sub(top_y) >= 2;
    if has_spark {
        let spark_y = bot_y.saturating_sub(1);
        let spark = sparkline_cells(&item.values, usize::from(tile.width));
        let spark_style = if theme.is_no_color() {
            Style::default().add_modifier(Modifier::DIM)
        } else {
            Style::default().fg(accent_color).bg(bg_color)
        };
        write_text(buf, tile.x, spark_y, tile.width, &spark, spark_style);
        bot_y = spark_y;
    }

    // Reserve optional percent-change badge above sparkline when height allows
    let has_pct =
        show_pct_change && item.percent_change.is_some() && bot_y.saturating_sub(top_y) >= 3;
    if has_pct && let Some(pct) = item.percent_change {
        let pct_y = bot_y.saturating_sub(1);
        let arrow = if pct > 1e-12 {
            "↗"
        } else if pct < -1e-12 {
            "↘"
        } else {
            "→"
        };
        let pct_str = format_percent_change(pct);
        let pct_text = format!("{arrow} {pct_str}");
        let pw = (text_width(&pct_text) as u16).min(tile.width);
        let px = tile.x.saturating_add(tile.width.saturating_sub(pw) / 2);
        let pct_style = if theme.is_no_color() {
            sub_style
        } else {
            let c = if pct > 1e-12 {
                theme.ok()
            } else if pct < -1e-12 {
                theme.warn()
            } else {
                theme.fog()
            };
            Style::default().fg(c).bg(bg_color)
        };
        write_text(buf, px, pct_y, tile.width, &pct_text, pct_style);
        bot_y = pct_y;
    }

    // Paint big digits in the remaining centered zone
    let digit_area = Rect::new(tile.x, top_y, tile.width, bot_y.saturating_sub(top_y));
    let size = choose_digit_size(&item.display_value, digit_area.width, digit_area.height);
    let shown = if size == DigitSize::Small {
        match item.severity {
            Some(sev) if !show_label => format!("{} {}", sev.glyph(), item.display_value),
            _ => item.display_value.clone(),
        }
    } else {
        item.display_value.clone()
    };
    paint_big_text(buf, digit_area, &shown, size, value_style);
}

/// Format a percent change with ~3 significant digits and no signed zero for non-zero
/// values (e.g. `-0.00369%`, `+0.012%`, `0%`, never `-0.0%` or `+0.0%`).
fn format_percent_change(pct: f64) -> String {
    if !pct.is_finite() || pct.abs() < 1e-12 {
        return "0%".to_owned();
    }
    let abs = pct.abs();
    let sign = if pct > 0.0 { "+" } else { "-" };
    let formatted = if abs >= 100.0 {
        format!("{abs:.0}")
    } else {
        let exp = abs.log10().floor() as i32;
        let decimals = (2 - exp).clamp(0, 8) as usize;
        trim_trailing_zeros(format!("{abs:.decimals$}"))
    };
    format!("{sign}{formatted}%")
}

fn trim_trailing_zeros(mut s: String) -> String {
    if s.contains('.') {
        while s.ends_with('0') {
            s.pop();
        }
        if s.ends_with('.') {
            s.pop();
        }
    }
    s
}

fn render_tiny_stat(
    input: &PanelRenderInput<'_>,
    buf: &mut Buffer,
    chrome: ChromeLayout,
    items: &[StatItem],
    show_graph: bool,
) {
    let body = chrome.body;
    if body.width == 0 || body.height == 0 {
        return;
    }
    let theme = input.theme;
    let first = items.first();
    let val_text = first.map_or_else(
        || "No data".to_owned(),
        |it| match it.severity {
            Some(sev) => format!("{} {}", sev.glyph(), it.display_value),
            None => it.display_value.clone(),
        },
    );
    let suffix = if items.len() > 1 {
        format!("{val_text} +{}", items.len() - 1)
    } else {
        val_text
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
        "stat"
    } else {
        input.panel.title.as_str()
    };

    if buf.area().height == 1 {
        if show_graph
            && rem >= 16
            && let Some(it) = first
            && it.summary.count >= 2
        {
            let spark_w = (rem / 3).clamp(5, 12);
            let title_w = rem.saturating_sub(spark_w).saturating_sub(2);
            write_text(buf, body.x, body.y, title_w, title, theme.title_style());
            let spark = sparkline_cells(&it.values, usize::from(spark_w));
            let sx = right_end
                .saturating_sub(val_w)
                .saturating_sub(1)
                .saturating_sub(spark_w);
            let sstyle = if theme.is_no_color() {
                Style::default()
            } else {
                Style::default()
                    .fg(theme.adapt_rgb(it.accent_rgb))
                    .bg(theme.ice())
            };
            write_text(buf, sx, body.y, spark_w, &spark, sstyle);
        } else {
            write_text(buf, body.x, body.y, rem, title, theme.title_style());
        }
    } else if show_graph
        && let Some(it) = first
        && it.summary.count >= 2
    {
        let spark = sparkline_cells(&it.values, usize::from(rem));
        write_text(buf, body.x, body.y, rem, &spark, theme.fog_style());
    }
}

fn parse_color_mode(options: &serde_json::Value) -> StatColorMode {
    match options
        .get("colorMode")
        .and_then(serde_json::Value::as_str)
        .unwrap_or("value")
    {
        "background" | "background_solid" => StatColorMode::Background,
        "none" => StatColorMode::None,
        _ => StatColorMode::Value,
    }
}

fn choose_grid(count: usize, width: u16, height: u16) -> (u16, u16, usize) {
    if count <= 1 {
        return (1, 1, 1);
    }
    let max_cols = (width / 14).clamp(1, 4) as usize;
    let max_rows = (height / 3).clamp(1, 4) as usize;
    let cols = count.min(max_cols).max(1);
    let rows = count.div_ceil(cols).min(max_rows).max(1);
    (cols as u16, rows as u16, cols * rows)
}
