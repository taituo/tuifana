//! Table (and legacy `table-old`) panel renderer.
//!
//! Supports sticky header, interactive sorting & filtering, horizontal & vertical
//! scrolling, column resizing via overrides, cell modes (`auto`, `color-text`,
//! `color-background`, `gauge`, `sparkline`), footer calculations, and `+N` overflow badges.

use crate::chrome::{ChromeLayout, paint_empty_state, paint_error_body, paint_panel_chrome};
use crate::output::{HitKind, HitRegion, PanelRenderInput, PanelRenderOutput, SizeClass};
use crate::text::{fill_rect, set_cell, sparkline_cells, text_width, write_text, write_text_right};
use crate::theme::Theme;
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use tuifana_frame::{CalcKind, Field, FieldKind, summarize_values};
use tuifana_model::{
    FieldConfig, Rgb, UtcDateTime, apply_value_mappings, format_value, parse_color_spec,
    resolve_field_config, sanitize_terminal_text,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CellMode {
    Auto,
    ColorText,
    ColorBackground,
    Gauge,
    Sparkline,
}

struct TableCol<'a> {
    index: usize,
    name: String,
    field: &'a Field,
    config: FieldConfig,
    mode: CellMode,
    width: u16,
    min_width: u16,
    min_val: f64,
    max_val: f64,
}

/// Render a Grafana `table` (or `table-old`) panel purely into a `PanelRenderOutput`.
#[must_use]
pub fn render_table(input: &PanelRenderInput<'_>) -> PanelRenderOutput {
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

    let Some(frame) = input.frames.first() else {
        if size_class == SizeClass::Tiny {
            render_tiny_empty(input, &mut buffer, chrome);
        } else {
            let no_val = input
                .panel
                .field_config
                .defaults
                .no_value
                .as_deref()
                .unwrap_or("No data");
            paint_empty_state(&mut buffer, chrome.body, no_val, input.theme);
        }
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
    };

    let total_rows = frame.row_count();
    if frame.fields.is_empty() || total_rows == 0 {
        if size_class == SizeClass::Tiny {
            render_tiny_empty(input, &mut buffer, chrome);
        } else {
            paint_empty_state(&mut buffer, chrome.body, "No data", input.theme);
        }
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

    let mut cols: Vec<TableCol<'_>> = frame
        .fields
        .iter()
        .enumerate()
        .map(|(idx, field)| {
            let cfg = resolve_field_config(
                &input.panel.field_config,
                &field.name,
                field.kind().as_grafana_type(),
                frame.ref_id.as_deref(),
                field.config.as_ref(),
            );
            let name = sanitize_terminal_text(
                cfg.display_name
                    .as_deref()
                    .filter(|s| !s.is_empty())
                    .unwrap_or(&field.name),
            );
            let mode = parse_cell_mode(&cfg);
            let (min_v, max_v) = compute_col_bounds(field, &cfg);
            let (mut width, mut min_width) = estimate_col_widths(&name, field, &cfg, mode);
            if let Some(custom_w) = input
                .context
                .table_state
                .and_then(|v| v.col_widths.get(&idx).copied())
            {
                let clamped = custom_w.clamp(4, 48);
                width = clamped;
                min_width = clamped;
            }
            TableCol {
                index: idx,
                name,
                field,
                config: cfg,
                mode,
                width,
                min_width,
                min_val: min_v,
                max_val: max_v,
            }
        })
        .collect();

    // Filter + sort row indices
    let view = input.context.table_state;
    let filter_lower = view
        .and_then(|v| v.filter.as_deref())
        .filter(|s| !s.is_empty())
        .map(str::to_ascii_lowercase);

    let mut row_indices: Vec<usize> = (0..total_rows)
        .filter(|&row| {
            let Some(ref needle) = filter_lower else {
                return true;
            };
            cols.iter().any(|c| {
                format_plain_cell(c, row)
                    .to_ascii_lowercase()
                    .contains(needle)
            })
        })
        .collect();

    let (sort_col, sort_desc) = resolve_sort(view, &input.panel.options, &cols);
    if let Some(sc) = sort_col
        && let Some(col) = cols.get(sc)
    {
        row_indices.sort_by(|&a, &b| {
            let ord = compare_rows(col.field, a, b);
            if sort_desc { ord.reverse() } else { ord }
        });
    }

    if size_class == SizeClass::Tiny || chrome.body.height <= 1 {
        render_tiny_table(input, &mut buffer, chrome, &cols, &row_indices);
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
    let theme = input.theme;

    // Horizontal column scrolling & priority-based fitting into `body.width`
    let scroll_col = view
        .map_or(0, |v| v.scroll_col)
        .min(cols.len().saturating_sub(1));
    let (visible_cols, hidden_cols, col_sep) =
        fit_columns(&mut cols, scroll_col, sort_col, body.width);

    // Determine header, footer, and data row layout
    let footer_calc = parse_footer_calc(&input.panel.options);
    let show_header_rule = body.height >= 4;
    let header_h: u16 = 1 + u16::from(show_header_rule);
    let show_footer = footer_calc.is_some() && body.height >= header_h + 3;
    let footer_h: u16 = if show_footer { 2 } else { 0 };
    let data_h = body
        .height
        .saturating_sub(header_h)
        .saturating_sub(footer_h);

    let scroll_row = view
        .map_or(usize::from(input.context.scroll_offset), |v| v.scroll_row)
        .min(row_indices.len().saturating_sub(1));

    // Reserve bottom data line for `+N more` if rows overflow vertically
    let remaining_rows = row_indices.len().saturating_sub(scroll_row);
    let rows_overflow = remaining_rows > usize::from(data_h);
    let visible_row_slots = if rows_overflow && data_h >= 2 {
        usize::from(data_h - 1)
    } else {
        usize::from(data_h).min(remaining_rows)
    };

    // 1. Sticky Header Row
    let hdr_style = if theme.is_no_color() {
        Style::default().add_modifier(Modifier::BOLD)
    } else {
        Style::default()
            .fg(theme.fog())
            .bg(theme.ice())
            .add_modifier(Modifier::BOLD)
    };
    let mut cx = body.x;
    for &ci in &visible_cols {
        let Some(col) = cols.get(ci) else {
            continue;
        };
        let label = if sort_col == Some(ci) {
            let arrow = if sort_desc { "▼" } else { "▲" };
            format!("{} {arrow}", col.name)
        } else {
            col.name.clone()
        };
        if col.field.kind() == FieldKind::Number && col.mode != CellMode::Gauge {
            write_text_right(
                buf_ref(&mut buffer),
                cx.saturating_add(col.width),
                body.y,
                col.width,
                &label,
                hdr_style,
            );
        } else {
            write_text(&mut buffer, cx, body.y, col.width, &label, hdr_style);
        }
        hit_regions.push(HitRegion {
            rect: Rect::new(cx, body.y, col.width, 1),
            kind: HitKind::TableHeader {
                column_index: ci,
                column_name: col.name.clone(),
            },
        });
        let edge_x = cx
            .saturating_add(col.width)
            .min(body.right().saturating_sub(1));
        hit_regions.push(HitRegion {
            rect: Rect::new(edge_x, body.y, 1, 1),
            kind: HitKind::TableColEdge { column_index: ci },
        });
        cx = cx.saturating_add(col.width).saturating_add(col_sep);
    }

    let used_hdr_w = cx.saturating_sub(body.x).saturating_sub(col_sep);

    if show_header_rule {
        let rule_y = body.y.saturating_add(1);
        for x in body.left()..body.right() {
            set_cell(&mut buffer, x, rule_y, "─", theme.ridge_style());
        }
    }

    if hidden_cols > 0 {
        let badge = format!("+{hidden_cols}c");
        let bw = text_width(&badge) as u16;
        let badge_y = if used_hdr_w.saturating_add(bw).saturating_add(1) <= body.width {
            body.y
        } else if show_header_rule {
            body.y.saturating_add(1)
        } else {
            body.y
        };
        if badge_y > body.y {
            let spaced = format!(" {badge}");
            write_text_right(
                &mut buffer,
                body.right(),
                badge_y,
                text_width(&spaced) as u16,
                &spaced,
                theme.ember_style(),
            );
        } else {
            write_text_right(
                &mut buffer,
                body.right(),
                badge_y,
                bw,
                &badge,
                theme.ember_style(),
            );
        }
    }

    // 2. Data Rows
    let data_y0 = body.y.saturating_add(header_h);
    for (slot, &row_idx) in row_indices
        .iter()
        .skip(scroll_row)
        .take(visible_row_slots)
        .enumerate()
    {
        let y = data_y0.saturating_add(slot as u16);
        let mut x = body.x;
        for &ci in &visible_cols {
            let Some(col) = cols.get(ci) else {
                continue;
            };
            let cell_rect = Rect::new(x, y, col.width, 1);
            paint_table_cell(&mut buffer, cell_rect, col, row_idx, theme);
            hit_regions.push(HitRegion {
                rect: cell_rect,
                kind: HitKind::TableCell {
                    row_index: row_idx,
                    column_index: ci,
                },
            });
            x = x.saturating_add(col.width).saturating_add(col_sep);
        }
    }

    if rows_overflow && data_h >= 2 {
        let omitted = remaining_rows.saturating_sub(visible_row_slots);
        let oy = data_y0.saturating_add(visible_row_slots as u16);
        write_text(
            &mut buffer,
            body.x,
            oy,
            body.width,
            &format!("+{omitted} more rows"),
            theme.fog_style(),
        );
    }

    // 3. Footer Calcs Row (placed directly below the last visible row, never floating over dead space)
    if show_footer && let Some(calc) = footer_calc {
        let content_end = data_y0
            .saturating_add(visible_row_slots as u16)
            .saturating_add(u16::from(rows_overflow && data_h >= 2));
        let rule_y = content_end.min(body.bottom().saturating_sub(2));
        let foot_y = rule_y
            .saturating_add(1)
            .min(body.bottom().saturating_sub(1));
        for x in body.left()..body.right() {
            set_cell(&mut buffer, x, rule_y, "─", theme.ridge_style());
        }
        let foot_style = if theme.is_no_color() {
            Style::default().add_modifier(Modifier::BOLD)
        } else {
            Style::default()
                .fg(theme.snow())
                .bg(theme.ice())
                .add_modifier(Modifier::BOLD)
        };
        let mut x = body.x;
        for (pos, &ci) in visible_cols.iter().enumerate() {
            let Some(col) = cols.get(ci) else {
                continue;
            };
            if pos == 0 && col.field.kind() != FieldKind::Number {
                write_text(
                    &mut buffer,
                    x,
                    foot_y,
                    col.width,
                    calc.short_label(),
                    theme.fog_style(),
                );
            } else if col.field.kind() == FieldKind::Number {
                let vals: Vec<Option<f64>> =
                    row_indices.iter().map(|&r| col.field.as_f64(r)).collect();
                let sum = summarize_values(&vals);
                if let Some(v) = sum.calc(calc) {
                    let s = format_value(v, col.config.unit.as_deref(), col.config.decimals).text;
                    write_text_right(
                        &mut buffer,
                        x.saturating_add(col.width),
                        foot_y,
                        col.width,
                        &s,
                        foot_style,
                    );
                }
            }
            x = x.saturating_add(col.width).saturating_add(col_sep);
        }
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

fn buf_ref(b: &mut Buffer) -> &mut Buffer {
    b
}

fn paint_table_cell(buf: &mut Buffer, rect: Rect, col: &TableCol<'_>, row: usize, theme: &Theme) {
    if rect.width == 0 {
        return;
    }
    let num_opt = col.field.as_f64(row).filter(|v| v.is_finite());
    let str_opt = col.field.as_str(row);
    let mapping = apply_value_mappings(&col.config.mappings, num_opt, str_opt);
    let tmatch = num_opt.and_then(|v| {
        col.config
            .thresholds
            .evaluate(v, Some((col.min_val, col.max_val)))
    });
    let plain = format_plain_cell(col, row);

    let accent_rgb: Option<Rgb> = mapping
        .as_ref()
        .and_then(|m| m.color.as_deref())
        .and_then(parse_color_spec)
        .and_then(|s| theme.resolve_color_spec(s))
        .or_else(|| {
            tmatch
                .as_ref()
                .and_then(|m| parse_color_spec(&m.color))
                .and_then(|s| theme.resolve_color_spec(s))
        });

    let glyph_prefix = tmatch.as_ref().map(|m| m.severity.glyph());

    match col.mode {
        CellMode::Sparkline => {
            if let Some(s) = str_opt {
                let pts: Vec<Option<f64>> = s
                    .split(',')
                    .map(|tok| tok.trim().parse::<f64>().ok().filter(|v| v.is_finite()))
                    .collect();
                let spark = sparkline_cells(&pts, usize::from(rect.width));
                let st = if theme.is_no_color() {
                    Style::default()
                } else {
                    Style::default()
                        .fg(theme.series_color(col.index))
                        .bg(theme.ice())
                };
                write_text(buf, rect.x, rect.y, rect.width, &spark, st);
            } else {
                write_text(
                    buf,
                    rect.x,
                    rect.y,
                    rect.width,
                    &plain,
                    theme.panel_surface_style(),
                );
            }
        }
        CellMode::Gauge => {
            if let Some(v) = num_opt {
                let frac =
                    ((v - col.min_val) / (col.max_val - col.min_val).max(1e-12)).clamp(0.0, 1.0);
                let val_w = (text_width(&plain) as u16).min(rect.width);
                let bar_w = rect.width.saturating_sub(val_w).saturating_sub(1);
                let color = accent_rgb
                    .map_or_else(|| theme.series_color(col.index), |rgb| theme.adapt_rgb(rgb));
                let bar_fill_style = if theme.is_no_color() {
                    Style::default().add_modifier(Modifier::BOLD)
                } else {
                    Style::default().fg(color).bg(theme.ridge())
                };
                let bar_track_style = if theme.is_no_color() {
                    theme.ridge_style()
                } else {
                    Style::default().fg(theme.ridge()).bg(theme.ridge())
                };
                let val_style = if theme.is_no_color() {
                    Style::default().add_modifier(Modifier::BOLD)
                } else {
                    Style::default()
                        .fg(color)
                        .bg(theme.ice())
                        .add_modifier(Modifier::BOLD)
                };
                if bar_w >= 3 {
                    paint_inline_bar(
                        buf,
                        rect.x,
                        rect.y,
                        bar_w,
                        frac,
                        bar_fill_style,
                        bar_track_style,
                    );
                }
                write_text_right(buf, rect.right(), rect.y, val_w, &plain, val_style);
            } else {
                write_text_right(
                    buf,
                    rect.right(),
                    rect.y,
                    rect.width,
                    "—",
                    theme.fog_style(),
                );
            }
        }
        CellMode::ColorBackground => {
            let text = match glyph_prefix {
                Some(g) => {
                    let spaced = format!("{g} {plain}");
                    if text_width(&spaced) <= usize::from(rect.width) {
                        spaced
                    } else {
                        format!("{g}{plain}")
                    }
                }
                None => plain,
            };
            let bg_rgb = accent_rgb.unwrap_or(theme.ridge_rgb);
            let style = if theme.is_no_color() {
                Style::default().add_modifier(Modifier::REVERSED)
            } else {
                Style::default()
                    .fg(theme.contrasting_fg(bg_rgb))
                    .bg(theme.adapt_rgb(bg_rgb))
                    .add_modifier(Modifier::BOLD)
            };
            fill_rect(buf, rect, " ", style);
            if col.field.kind() == FieldKind::Number {
                write_text_right(buf, rect.right(), rect.y, rect.width, &text, style);
            } else {
                write_text(buf, rect.x, rect.y, rect.width, &text, style);
            }
        }
        CellMode::ColorText => {
            let text = match glyph_prefix {
                Some(g) => {
                    let spaced = format!("{g} {plain}");
                    if text_width(&spaced) <= usize::from(rect.width) {
                        spaced
                    } else {
                        format!("{g}{plain}")
                    }
                }
                None => plain,
            };
            let style = if theme.is_no_color() {
                Style::default().add_modifier(Modifier::BOLD)
            } else if let Some(rgb) = accent_rgb {
                Style::default()
                    .fg(theme.adapt_rgb(rgb))
                    .bg(theme.ice())
                    .add_modifier(Modifier::BOLD)
            } else {
                theme.panel_surface_style()
            };
            if col.field.kind() == FieldKind::Number {
                write_text_right(buf, rect.right(), rect.y, rect.width, &text, style);
            } else {
                write_text(buf, rect.x, rect.y, rect.width, &text, style);
            }
        }
        CellMode::Auto => {
            let style = if plain == "—" {
                theme.fog_style()
            } else {
                theme.panel_surface_style()
            };
            if col.field.kind() == FieldKind::Number {
                write_text_right(buf, rect.right(), rect.y, rect.width, &plain, style);
            } else {
                write_text(buf, rect.x, rect.y, rect.width, &plain, style);
            }
        }
    }
}

fn paint_inline_bar(
    buf: &mut Buffer,
    x: u16,
    y: u16,
    width: u16,
    frac: f64,
    fill_style: Style,
    track_style: Style,
) {
    const EIGHTHS: [&str; 8] = ["▏", "▎", "▍", "▌", "▋", "▊", "▉", "█"];
    let w = usize::from(width);
    let total_e = (frac.clamp(0.0, 1.0) * (w * 8) as f64).round() as usize;
    for col in 0..w {
        let cx = x.saturating_add(col as u16);
        let start = col * 8;
        if total_e >= start + 8 {
            set_cell(buf, cx, y, "█", fill_style);
        } else if total_e > start {
            let rem = (total_e - start).saturating_sub(1).min(7);
            set_cell(
                buf,
                cx,
                y,
                EIGHTHS.get(rem).copied().unwrap_or("▌"),
                fill_style,
            );
        } else {
            set_cell(buf, cx, y, "░", track_style);
        }
    }
}

fn format_plain_cell(col: &TableCol<'_>, row: usize) -> String {
    match col.field.kind() {
        FieldKind::Time => col.field.as_time(row).map_or_else(
            || "—".to_owned(),
            |t| UtcDateTime::from_epoch_ms(t).format_iso_seconds(),
        ),
        FieldKind::Number => match col.field.as_f64(row) {
            Some(v) if v.is_finite() => {
                if let Some(m) = apply_value_mappings(&col.config.mappings, Some(v), None)
                    && let Some(t) = m.text
                {
                    sanitize_terminal_text(&t)
                } else {
                    format_value(v, col.config.unit.as_deref(), col.config.decimals).text
                }
            }
            Some(v) if v.is_nan() => "NaN".to_owned(),
            _ => col
                .config
                .no_value
                .clone()
                .unwrap_or_else(|| "—".to_owned()),
        },
        FieldKind::String => col.field.as_str(row).map_or_else(
            || "—".to_owned(),
            |s| {
                let clean = sanitize_terminal_text(s);
                if let Some(m) = apply_value_mappings(&col.config.mappings, None, Some(&clean))
                    && let Some(t) = m.text
                {
                    sanitize_terminal_text(&t)
                } else {
                    clean
                }
            },
        ),
        FieldKind::Boolean => match col.field.as_f64(row) {
            Some(v) if v != 0.0 => "true".to_owned(),
            Some(_) => "false".to_owned(),
            None => "—".to_owned(),
        },
    }
}

fn parse_cell_mode(cfg: &FieldConfig) -> CellMode {
    let raw = cfg
        .custom
        .cell_options
        .as_ref()
        .and_then(|v| v.get("type").and_then(serde_json::Value::as_str))
        .unwrap_or("auto");
    match raw {
        "color-text" => CellMode::ColorText,
        "color-background" => CellMode::ColorBackground,
        "gauge" | "basic" | "gradient-gauge" | "lcd-gauge" => CellMode::Gauge,
        "sparkline" => CellMode::Sparkline,
        _ => CellMode::Auto,
    }
}

fn compute_col_bounds(field: &Field, cfg: &FieldConfig) -> (f64, f64) {
    let mut lo = f64::INFINITY;
    let mut hi = f64::NEG_INFINITY;
    for r in 0..field.len() {
        if let Some(v) = field.as_f64(r).filter(|x| x.is_finite()) {
            lo = lo.min(v);
            hi = hi.max(v);
        }
    }
    let min_v = cfg
        .min
        .unwrap_or_else(|| if lo.is_finite() { lo.min(0.0) } else { 0.0 });
    let max_v = cfg.max.unwrap_or_else(|| {
        if cfg.unit.as_deref() == Some("percent") && hi <= 100.0 {
            100.0
        } else if hi.is_finite() {
            hi.max(min_v + 1.0)
        } else {
            100.0
        }
    });
    (min_v, max_v)
}

fn estimate_col_widths(name: &str, field: &Field, cfg: &FieldConfig, mode: CellMode) -> (u16, u16) {
    let hdr_w = text_width(name);
    let mut ideal = hdr_w + 2;
    let mut max_data_w = hdr_w;
    let sample_rows = field.len().min(32);
    for r in 0..sample_rows {
        let sample_w = match field.kind() {
            FieldKind::Time => 20,
            FieldKind::Number => field.as_f64(r).map_or(2, |v| {
                text_width(&format_value(v, cfg.unit.as_deref(), cfg.decimals).text)
            }),
            FieldKind::String => {
                if mode == CellMode::Sparkline {
                    10
                } else {
                    field
                        .as_str(r)
                        .map_or(2, |s| text_width(&sanitize_terminal_text(s)))
                }
            }
            FieldKind::Boolean => 5,
        };
        let extra = match field.kind() {
            FieldKind::Number => 2,
            _ => 0,
        };
        ideal = ideal.max(sample_w + extra);
        max_data_w = max_data_w.max(sample_w);
    }
    if mode == CellMode::Gauge {
        ideal = ideal.max(14);
    }
    let ideal_clamped = (ideal as u16).clamp(6, 26);

    let min_w = match mode {
        CellMode::Gauge => 9,
        CellMode::Sparkline => 6,
        CellMode::ColorText | CellMode::ColorBackground => {
            let glyph_pad = usize::from(!cfg.thresholds.steps.is_empty());
            ((max_data_w + glyph_pad) as u16).clamp(6, 10)
        }
        CellMode::Auto => match field.kind() {
            FieldKind::Time => 12,
            FieldKind::Number => (max_data_w as u16).clamp(5, 10),
            FieldKind::String => (hdr_w as u16).clamp(6, 8),
            FieldKind::Boolean => 5,
        },
    };
    (ideal_clamped, min_w.min(ideal_clamped))
}

fn col_priority(
    col: &TableCol<'_>,
    idx: usize,
    first_id_col: Option<usize>,
    sort_col: Option<usize>,
) -> (u8, usize) {
    let tier = if first_id_col == Some(idx) {
        0
    } else if sort_col == Some(idx) {
        1
    } else if matches!(col.mode, CellMode::ColorBackground | CellMode::ColorText) {
        2
    } else if col.field.kind() == FieldKind::Number && col.mode == CellMode::Auto {
        3
    } else if col.mode == CellMode::Auto {
        4
    } else {
        // Decorative visual columns (inline gauge / sparkline) yield first when narrow.
        5
    };
    (tier, idx)
}

fn fit_columns(
    cols: &mut [TableCol<'_>],
    scroll_col: usize,
    sort_col: Option<usize>,
    avail_w: u16,
) -> (Vec<usize>, usize, u16) {
    let total_cols = cols.len();
    if total_cols == 0 {
        return (Vec::new(), 0, 2);
    }

    // Fast path: if every remaining column from `scroll_col` fits at ideal width with 2-space gap, show all.
    let all_ideal: u16 = cols
        .iter()
        .skip(scroll_col)
        .enumerate()
        .map(|(pos, c)| c.width.saturating_add(if pos == 0 { 0 } else { 2 }))
        .fold(0u16, u16::saturating_add);
    if all_ideal <= avail_w {
        let visible: Vec<usize> = (scroll_col..total_cols).collect();
        return (visible, 0, 2);
    }

    // Narrow path: fit as many columns as possible using compact widths and 1-space gap.
    let first_id_col = cols.iter().position(|c| {
        matches!(c.field.kind(), FieldKind::String | FieldKind::Time)
            && c.mode != CellMode::Sparkline
    });

    let candidate_order: Vec<usize> = if scroll_col == 0 {
        let mut order: Vec<usize> = (0..total_cols).collect();
        order.sort_by_key(|&i| {
            cols.get(i)
                .map_or((9u8, i), |c| col_priority(c, i, first_id_col, sort_col))
        });
        order
    } else {
        (scroll_col..total_cols).collect()
    };

    let mut chosen: Vec<usize> = Vec::new();
    let mut used_min: u16 = 0;
    for idx in candidate_order {
        let Some(col) = cols.get(idx) else {
            continue;
        };
        let sep = if chosen.is_empty() { 0 } else { 1 };
        let needed = used_min.saturating_add(sep).saturating_add(col.min_width);
        if needed <= avail_w || chosen.is_empty() {
            chosen.push(idx);
            used_min = needed;
        }
    }

    // Preserve natural left-to-right column order.
    chosen.sort_unstable();

    let hidden_count = total_cols
        .saturating_sub(scroll_col)
        .saturating_sub(chosen.len());

    // Assign min_width first, grow columns toward ideal width BEFORE adding extra separator
    // padding so cell values (like "checkout") don't truncate while whitespace sits unused.
    let mut ideal_widths: Vec<u16> = Vec::with_capacity(chosen.len());
    for &idx in &chosen {
        if let Some(col) = cols.get_mut(idx) {
            ideal_widths.push(col.width);
            col.width = col.min_width.min(avail_w.max(4));
        } else {
            ideal_widths.push(6);
        }
    }

    let mut spare = avail_w.saturating_sub(used_min);
    while spare > 0 {
        let mut grew = false;
        for (&idx, &ideal_w) in chosen.iter().zip(ideal_widths.iter()) {
            if spare == 0 {
                break;
            }
            if let Some(col) = cols.get_mut(idx)
                && col.width < ideal_w
            {
                col.width = col.width.saturating_add(1);
                spare = spare.saturating_sub(1);
                grew = true;
            }
        }
        if !grew {
            break;
        }
    }

    let gaps = chosen.len().saturating_sub(1) as u16;
    let sep = if spare >= gaps { 2u16 } else { 1u16 };

    (chosen, hidden_count, sep)
}

fn resolve_sort(
    view: Option<&crate::output::TableViewState>,
    options: &serde_json::Value,
    cols: &[TableCol<'_>],
) -> (Option<usize>, bool) {
    if let Some(v) = view
        && v.sort_col.is_some()
    {
        return (v.sort_col, v.sort_desc);
    }
    if let Some(first) = options
        .get("sortBy")
        .and_then(serde_json::Value::as_array)
        .and_then(|arr| arr.first())
        && let Some(name) = first.get("displayName").and_then(serde_json::Value::as_str)
        && let Some(idx) = cols.iter().position(|c| c.name == name)
    {
        let desc = first
            .get("desc")
            .and_then(serde_json::Value::as_bool)
            .unwrap_or(false);
        return (Some(idx), desc);
    }
    (None, false)
}

fn compare_rows(field: &Field, a: usize, b: usize) -> std::cmp::Ordering {
    match field.kind() {
        FieldKind::Number | FieldKind::Boolean => field
            .as_f64(a)
            .unwrap_or(f64::NEG_INFINITY)
            .total_cmp(&field.as_f64(b).unwrap_or(f64::NEG_INFINITY)),
        FieldKind::Time => field
            .as_time(a)
            .unwrap_or(i64::MIN)
            .cmp(&field.as_time(b).unwrap_or(i64::MIN)),
        FieldKind::String => field
            .as_str(a)
            .unwrap_or("")
            .cmp(field.as_str(b).unwrap_or("")),
    }
}

fn parse_footer_calc(options: &serde_json::Value) -> Option<CalcKind> {
    let footer = options.get("footer")?;
    if !footer
        .get("show")
        .and_then(serde_json::Value::as_bool)
        .unwrap_or(false)
    {
        return None;
    }
    footer
        .get("reducer")
        .and_then(serde_json::Value::as_array)
        .and_then(|arr| arr.first())
        .and_then(serde_json::Value::as_str)
        .and_then(CalcKind::from_grafana_name)
        .or(Some(CalcKind::Sum))
}

fn render_tiny_empty(input: &PanelRenderInput<'_>, buf: &mut Buffer, chrome: ChromeLayout) {
    let body = chrome.body;
    let right = "0 rows";
    let rw = (text_width(right) as u16).min(body.width);
    write_text_right(
        buf,
        body.x.saturating_add(body.width),
        body.y,
        rw,
        right,
        input.theme.fog_style(),
    );
    let rem = body.width.saturating_sub(rw).saturating_sub(1);
    if rem > 0 {
        write_text(
            buf,
            body.x,
            body.y,
            rem,
            &input.panel.title,
            input.theme.title_style(),
        );
    }
}

fn render_tiny_table(
    input: &PanelRenderInput<'_>,
    buf: &mut Buffer,
    chrome: ChromeLayout,
    cols: &[TableCol<'_>],
    rows: &[usize],
) {
    let body = chrome.body;
    if body.width == 0 || body.height == 0 {
        return;
    }
    let summary = if let Some(&first_row) = rows.first()
        && let Some(first_col) = cols.first()
    {
        format!(
            "{} rows · {}",
            rows.len(),
            format_plain_cell(first_col, first_row)
        )
    } else {
        format!("{} rows", rows.len())
    };
    let sw = (text_width(&summary) as u16).min(body.width);
    write_text_right(
        buf,
        body.x.saturating_add(body.width),
        body.y,
        sw,
        &summary,
        input.theme.fog_style(),
    );
    let rem = body.width.saturating_sub(sw).saturating_sub(1);
    if rem > 0 {
        let title = if input.panel.title.is_empty() {
            "table"
        } else {
            input.panel.title.as_str()
        };
        write_text(buf, body.x, body.y, rem, title, input.theme.title_style());
    }
}
