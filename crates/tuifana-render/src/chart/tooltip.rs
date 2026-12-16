//! Shared floating hover tooltip card for chart panels.

use crate::text::{fill_rect, set_cell, text_width, truncate_to_width, write_text};
use crate::theme::Theme;
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier, Style};

/// One data row inside a floating tooltip.
#[derive(Debug, Clone)]
pub struct TooltipRow {
    pub color: Color,
    pub label: String,
    pub value: String,
}

/// Paint a bounded floating tooltip near `(anchor_x, anchor_y)` inside `bounds`,
/// flipping left when near the right edge and showing `+N` if extra rows are omitted.
pub fn paint_floating_tooltip(
    buf: &mut Buffer,
    bounds: Rect,
    anchor_x: u16,
    anchor_y: u16,
    header: &str,
    rows: &[TooltipRow],
    theme: &Theme,
) {
    if bounds.width < 16 || bounds.height < 3 {
        return;
    }

    let max_body_rows = usize::from(bounds.height.saturating_sub(1)).min(6);
    let overflow = rows.len() > max_body_rows && max_body_rows >= 2;
    let shown_count = if overflow {
        max_body_rows.saturating_sub(1)
    } else {
        rows.len().min(max_body_rows)
    };

    let mut lines: Vec<(Option<Color>, String)> = vec![(None, header.to_owned())];
    for r in rows.iter().take(shown_count) {
        lines.push((
            Some(r.color),
            format!("{} {}", truncate_to_width(&r.label, 14), r.value),
        ));
    }
    if overflow {
        let omitted = rows.len().saturating_sub(shown_count);
        lines.push((None, format!("+{omitted} more")));
    }

    let box_w = lines
        .iter()
        .map(|(_, l)| text_width(l))
        .max()
        .unwrap_or(10)
        .saturating_add(4)
        .min(usize::from(bounds.width.saturating_sub(2))) as u16;
    let box_h = (lines.len() as u16).min(bounds.height);
    let box_x = if anchor_x.saturating_add(2).saturating_add(box_w) <= bounds.right() {
        anchor_x.saturating_add(2)
    } else {
        anchor_x
            .saturating_sub(box_w.saturating_add(1))
            .max(bounds.left())
    };
    let box_y = anchor_y
        .min(bounds.bottom().saturating_sub(box_h))
        .max(bounds.top());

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
            let hdr_style = if idx == 0 {
                if theme.is_no_color() {
                    bg_style.add_modifier(Modifier::BOLD)
                } else {
                    Style::default()
                        .fg(theme.ember())
                        .bg(theme.night())
                        .add_modifier(Modifier::BOLD)
                }
            } else if theme.is_no_color() {
                bg_style.add_modifier(Modifier::DIM)
            } else {
                Style::default().fg(theme.fog()).bg(theme.night())
            };
            write_text(
                buf,
                box_x.saturating_add(1),
                y,
                box_w.saturating_sub(2),
                text,
                hdr_style,
            );
        }
    }
}
