//! Shared Y-axis and X-axis (time and categorical) painters.

use crate::axis::{NumericAxis, build_time_ticks_tz};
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
    paint_time_x_axis_tz(
        buf,
        plot_area,
        x_top,
        show_rule,
        has_left_axis,
        has_right_axis,
        x_range,
        theme,
        0,
        None,
    );
}

/// Paint a time X axis in the specified timezone offset, optionally labeling the timezone
/// cleanly in the left gutter below the Y axis (or at the right edge when space allows).
#[allow(clippy::too_many_arguments)]
pub fn paint_time_x_axis_tz(
    buf: &mut Buffer,
    plot_area: Rect,
    x_top: u16,
    show_rule: bool,
    has_left_axis: bool,
    has_right_axis: bool,
    x_range: TimeRange,
    theme: &Theme,
    tz_offset_secs: i32,
    tz_label: Option<&str>,
) {
    let ticks = build_time_ticks_tz(
        x_range.from_ms,
        x_range.to_ms,
        plot_area.width,
        tz_offset_secs,
    );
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

    // Place timezone label cleanly in the left gutter below the Y axis when present so it
    // never collides with tick labels.
    if let Some(tz) = tz_label
        && !tz.trim().is_empty()
        && plot_area.x >= 4
    {
        let right_edge = plot_area.x.saturating_sub(2);
        let budget = right_edge.saturating_add(1);
        write_text_right(buf, right_edge, label_y, budget, tz.trim(), fog);
    }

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

/// Check whether all category labels fit on a single row without truncation or collision.
#[must_use]
pub fn category_labels_fit_single_row(plot_width: u16, labels: &[(u16, String)]) -> bool {
    let mut last_right: u16 = 0;
    for (idx, (col, text)) in labels.iter().enumerate() {
        let lw = text_width(text) as u16;
        if lw > plot_width {
            return false;
        }
        let mut start_x = col.saturating_sub(lw / 2);
        if start_x.saturating_add(lw) > plot_width {
            start_x = plot_width.saturating_sub(lw);
        }
        if idx > 0 && start_x < last_right.saturating_add(1) {
            return false;
        }
        last_right = start_x.saturating_add(lw);
    }
    true
}

/// Paint evenly distributed category labels along a bottom X axis (for barchart/histogram).
/// Shortens labels to fit their bar slots when narrow, and marks any still-omitted labels with `+N`.
pub fn paint_category_x_axis(
    buf: &mut Buffer,
    plot_area: Rect,
    x_top: u16,
    show_rule: bool,
    has_left_axis: bool,
    labels: &[(u16, String)],
    theme: &Theme,
) {
    paint_category_x_axis_rows(
        buf,
        plot_area,
        x_top,
        show_rule,
        has_left_axis,
        labels,
        1,
        theme,
    );
}

/// Paint evenly distributed category labels across `label_rows` (1 or 2 staggered rows).
/// Never silently drops a category label: first fits full text, then shortens each label
/// cleanly to its slot width, and if any label still cannot fit, prints a `+N` marker.
#[allow(clippy::too_many_arguments)]
pub fn paint_category_x_axis_rows(
    buf: &mut Buffer,
    plot_area: Rect,
    x_top: u16,
    show_rule: bool,
    has_left_axis: bool,
    labels: &[(u16, String)],
    label_rows: u16,
    theme: &Theme,
) {
    let ridge = theme.ridge_style();
    let fog = theme.fog_style();

    let label_y0 = if show_rule {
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

    if labels.is_empty() || plot_area.width == 0 {
        return;
    }

    let rows = usize::from(label_rows.clamp(1, 2));
    let mut row_last_right = [0u16; 2];
    let mut omitted = 0usize;

    for (idx, (col, text)) in labels.iter().enumerate() {
        let r = idx % rows;
        let label_y = label_y0.saturating_add(r as u16);

        // Compute horizontal slot budget from neighboring labels on the SAME row.
        let prev_center = if idx >= rows {
            labels.get(idx - rows).map(|(c, _)| *c)
        } else {
            None
        };
        let next_center = labels.get(idx + rows).map(|(c, _)| *c);
        let row_prev_right = row_last_right.get(r).copied().unwrap_or(0);
        let slot_left_rel = prev_center
            .map_or(0, |pc| pc.saturating_add(*col).div_ceil(2))
            .max(row_prev_right.saturating_sub(plot_area.x));
        let slot_right_rel = next_center.map_or(plot_area.width, |nc| {
            let mid = col.saturating_add(nc) / 2;
            mid.min(plot_area.width)
        });

        let full_w = text_width(text) as u16;
        let max_slot_w = slot_right_rel.saturating_sub(slot_left_rel);
        // Leave 1 column of breathing room before the next label on the same row.
        let budget = if next_center.is_some() {
            max_slot_w.saturating_sub(1)
        } else {
            max_slot_w
        };
        if budget < 2 {
            omitted += 1;
            continue;
        }
        let target_w = full_w.min(budget);
        let center_x = plot_area.x.saturating_add(*col);
        let min_x = plot_area.x.saturating_add(slot_left_rel);
        let max_x = plot_area
            .x
            .saturating_add(slot_left_rel.saturating_add(budget))
            .saturating_sub(target_w);
        let start_x = center_x
            .saturating_sub(target_w / 2)
            .clamp(min_x, max_x.max(min_x));
        let avail = plot_area.right().saturating_sub(start_x).min(target_w);
        if avail < 2 {
            omitted += 1;
            continue;
        }
        let written = write_text(buf, start_x, label_y, avail, text, fog);
        if let Some(slot) = row_last_right.get_mut(r) {
            *slot = start_x.saturating_add(written).saturating_add(1);
        }
    }

    if omitted > 0 {
        let badge = format!("+{omitted}");
        let bw = text_width(&badge) as u16;
        write_text_right(
            buf,
            plot_area.right(),
            label_y0,
            bw.min(plot_area.width),
            &badge,
            theme.ember_style(),
        );
    }
}
