//! Shared Y-axis and X-axis (time and categorical) painters.

use crate::axis::{NumericAxis, build_time_ticks};
use crate::chart::norm_to_cell_y;
use crate::text::{set_cell, text_width, write_text, write_text_right};
use crate::theme::Theme;
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use tuifana_model::TimeRange;

/// Paint a right-aligned left Y axis with `ridge` hairline and `┤` ticks.
pub fn paint_left_y_axis(
    buf: &mut Buffer,
    x: u16,
    y: u16,
    width: u16,
    height: u16,
    axis: &NumericAxis,
    theme: &Theme,
) {
    if width == 0 || height == 0 {
        return;
    }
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

/// Paint a left-aligned right Y axis with `ridge` hairline and `├` ticks.
pub fn paint_right_y_axis(
    buf: &mut Buffer,
    x: u16,
    y: u16,
    width: u16,
    height: u16,
    axis: &NumericAxis,
    theme: &Theme,
) {
    if width == 0 || height == 0 {
        return;
    }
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

/// Paint a UTC time X axis with optional `ridge` rule and non-overlapping centered tick labels.
#[allow(clippy::too_many_arguments)]
pub fn paint_time_x_axis(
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

/// Paint evenly distributed category labels along a bottom X axis (for barchart/histogram).
pub fn paint_category_x_axis(
    buf: &mut Buffer,
    plot_area: Rect,
    x_top: u16,
    show_rule: bool,
    has_left_axis: bool,
    labels: &[(u16, String)],
    theme: &Theme,
) {
    let ridge = theme.ridge_style();
    let fog = theme.fog_style();

    let label_y = if show_rule {
        if has_left_axis && plot_area.x > 0 {
            set_cell(buf, plot_area.x.saturating_sub(1), x_top, "└", ridge);
        }
        for dx in 0..plot_area.width {
            set_cell(buf, plot_area.x.saturating_add(dx), x_top, "─", ridge);
        }
        for (col, _) in labels {
            let tx = plot_area.x.saturating_add(*col);
            if tx < plot_area.right() {
                set_cell(buf, tx, x_top, "┬", ridge);
            }
        }
        x_top.saturating_add(1)
    } else {
        x_top
    };

    let mut last_right: u16 = 0;
    for (idx, (col, text)) in labels.iter().enumerate() {
        let lw = (text_width(text) as u16).min(plot_area.width / 2).max(1);
        let center_x = plot_area.x.saturating_add(*col);
        let mut start_x = center_x.saturating_sub(lw / 2);
        if start_x < plot_area.x {
            start_x = plot_area.x;
        }
        if start_x.saturating_add(lw) > plot_area.right() {
            start_x = plot_area.right().saturating_sub(lw);
        }
        if idx > 0 && start_x < last_right.saturating_add(1) {
            continue;
        }
        let avail = plot_area.right().saturating_sub(start_x);
        let written = write_text(buf, start_x, label_y, avail.min(lw), text, fog);
        last_right = start_x.saturating_add(written);
    }
}
