//! Shared list and table legend renderer with clickable hit regions and
//! honest `+N` overflow indicators whenever entries cannot fit.

use crate::output::{HitKind, HitRegion, SizeClass};
use crate::text::{set_cell, text_width, write_text, write_text_right};
use crate::theme::Theme;
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier, Style};
use tuifana_frame::{CalcKind, SeriesSummary};
use tuifana_model::{LegendDisplayMode, LegendOptions, format_value};

/// One item displayed in a chart legend.
pub struct LegendItem<'a> {
    pub index: usize,
    pub name: &'a str,
    pub color: Color,
    pub hidden: bool,
    pub summary: &'a SeriesSummary,
    pub unit: Option<&'a str>,
    pub decimals: Option<u8>,
}

/// Compute vertical height budget for a bottom legend.
#[must_use]
pub fn compute_legend_height(
    opts: &LegendOptions,
    item_count: usize,
    body_h: u16,
    size_class: SizeClass,
) -> u16 {
    if !opts.show_legend || opts.display_mode == LegendDisplayMode::Hidden || item_count == 0 {
        return 0;
    }
    if size_class == SizeClass::Compact {
        return if body_h >= 7 { 1 } else { 0 };
    }
    if size_class == SizeClass::Tiny || body_h < 6 {
        return 0;
    }
    match opts.display_mode {
        LegendDisplayMode::Hidden => 0,
        LegendDisplayMode::List => {
            if item_count > 4 && body_h >= 14 {
                2
            } else {
                1
            }
        }
        LegendDisplayMode::Table => {
            let desired = (item_count as u16).saturating_add(1);
            let max_h = (body_h / 3).max(2);
            desired.min(max_h)
        }
    }
}

/// Paint either a flowing list legend or an aligned calc table legend into `area`.
/// Always renders a `+N` badge whenever entries are omitted for space.
pub fn paint_legend(
    buf: &mut Buffer,
    area: Rect,
    opts: &LegendOptions,
    items: &[LegendItem<'_>],
    theme: &Theme,
    hit_regions: &mut Vec<HitRegion>,
) {
    if area.width == 0 || area.height == 0 || items.is_empty() {
        return;
    }

    if opts.display_mode == LegendDisplayMode::Table && area.height >= 2 {
        paint_table_legend(buf, area, opts, items, theme, hit_regions);
        return;
    }

    let mut x = area.x;
    let mut y = area.y;
    let fog = theme.fog_style();
    let primary = theme.panel_surface_style();
    let calc_kind = opts
        .calcs
        .first()
        .and_then(|c| CalcKind::from_grafana_name(c))
        .unwrap_or(CalcKind::LastNotNull);

    for (idx, item) in items.iter().enumerate() {
        let val_str = item
            .summary
            .calc(calc_kind)
            .map(|v| format_value(v, item.unit, item.decimals).text);
        let label_part = match &val_str {
            Some(v) => format!(" {} {v}", item.name),
            None => format!(" {}", item.name),
        };
        let item_w = (2 + text_width(&label_part)) as u16;
        let remaining_from_here = items.len().saturating_sub(idx);

        if x > area.x && x.saturating_add(item_w) > area.right() {
            if y.saturating_add(1) < area.bottom() {
                y = y.saturating_add(1);
                x = area.x;
            } else {
                let badge = format!("+{remaining_from_here}");
                let avail = area.right().saturating_sub(x);
                if avail >= text_width(&badge) as u16 {
                    write_text(buf, x, y, avail, &badge, fog);
                }
                break;
            }
        }

        let avail = area.right().saturating_sub(x);
        if avail < 4 {
            let badge = format!("+{remaining_from_here}");
            if avail >= text_width(&badge) as u16 {
                write_text(buf, x, y, avail, &badge, fog);
            }
            break;
        }

        let swatch = if item.hidden { "╌" } else { "━" };
        let swatch_style = if theme.is_no_color() {
            if item.hidden {
                Style::default().add_modifier(Modifier::DIM)
            } else {
                Style::default().add_modifier(Modifier::BOLD)
            }
        } else {
            let c = if item.hidden { theme.fog() } else { item.color };
            Style::default().fg(c).bg(theme.ice())
        };

        let start_x = x;
        set_cell(buf, x, y, swatch, swatch_style);
        x = x.saturating_add(1);

        let reserve = if y.saturating_add(1) >= area.bottom() && remaining_from_here > 1 {
            5
        } else {
            0
        };
        let name_budget = area
            .right()
            .saturating_sub(x)
            .saturating_sub(reserve)
            .max(4);
        let name_style = if item.hidden { fog } else { primary };
        let w_name = write_text(
            buf,
            x,
            y,
            name_budget,
            &format!(" {}", item.name),
            name_style,
        );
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
                series_name: item.name.to_owned(),
                series_index: item.index,
            },
        });

        x = x.saturating_add(2);
    }
}

fn paint_table_legend(
    buf: &mut Buffer,
    area: Rect,
    opts: &LegendOptions,
    items: &[LegendItem<'_>],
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

    let available_rows = usize::from(area.height.saturating_sub(1));
    let overflowed = items.len() > available_rows && available_rows >= 2;
    let display_rows = if overflowed {
        available_rows.saturating_sub(1)
    } else {
        available_rows.min(items.len())
    };

    for (ri, item) in items.iter().take(display_rows).enumerate() {
        let y = area.y.saturating_add(1 + ri as u16);
        let swatch = if item.hidden { "╌" } else { "━" };
        let swatch_style = if theme.is_no_color() {
            Style::default()
        } else {
            Style::default()
                .fg(if item.hidden { theme.fog() } else { item.color })
                .bg(theme.ice())
        };
        set_cell(buf, area.x, y, swatch, swatch_style);
        let row_style = if item.hidden { fog } else { primary };
        write_text(
            buf,
            area.x.saturating_add(2),
            y,
            name_w.saturating_sub(2),
            item.name,
            row_style,
        );

        for (ci, ck) in calcs.iter().enumerate() {
            let right_x = area
                .x
                .saturating_add(name_w)
                .saturating_add(((ci as u16) + 1).saturating_mul(col_w));
            if right_x <= area.right() {
                let text = item.summary.calc(*ck).map_or_else(
                    || "—".to_owned(),
                    |v| format_value(v, item.unit, item.decimals).text,
                );
                write_text_right(buf, right_x, y, col_w.saturating_sub(1), &text, row_style);
            }
        }

        hit_regions.push(HitRegion {
            rect: Rect::new(area.x, y, area.width, 1),
            kind: HitKind::LegendSeries {
                series_name: item.name.to_owned(),
                series_index: item.index,
            },
        });
    }

    if overflowed {
        let omitted = items.len().saturating_sub(display_rows);
        let y = area.y.saturating_add(1 + display_rows as u16);
        write_text(
            buf,
            area.x,
            y,
            area.width,
            &format!("+{omitted} more series"),
            fog,
        );
    }
}
