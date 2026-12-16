//! Kaamos panel chrome: surface fill, focus ember bar, title rail, loading rail, and error display.

use crate::output::{HitKind, HitRegion, PanelRenderInput, SizeClass, StreamMode};
use crate::text::{fill_rect, set_cell, text_width, wrap_lines, write_text, write_text_right};
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use tuifana_model::{format_age_ms, unit_badge};

/// Layout rectangles carved out by panel chrome.
#[derive(Debug, Clone, Copy)]
pub struct ChromeLayout {
    /// Full inner panel body below the title rail (excludes left focus column & 1-cell right margin).
    pub body: Rect,
    /// Left content column `x` (1 when width >= 4, else 0).
    pub content_x: u16,
    /// Available content width (excluding left focus bar and optional right margin).
    pub content_w: u16,
}

/// Paint panel background (`ice`), left ember focus bar, title rail, and optional loading rail.
/// Returns the usable inner body `Rect` for the panel visualization.
pub fn paint_panel_chrome(
    input: &PanelRenderInput<'_>,
    buf: &mut Buffer,
    hit_regions: &mut Vec<HitRegion>,
    size_class: SizeClass,
) -> ChromeLayout {
    let area = *buf.area();
    let theme = input.theme;
    let ctx = &input.context;

    // 1. Fill surface with `ice` (no boxes around everything!).
    fill_rect(buf, area, " ", theme.panel_surface_style());

    hit_regions.push(HitRegion {
        rect: area,
        kind: HitKind::PanelBody,
    });

    if area.width == 0 || area.height == 0 {
        return ChromeLayout {
            body: Rect::default(),
            content_x: 0,
            content_w: 0,
        };
    }

    // 2. Left focus/mark edge bar (column 0). Reserve column 0 so content never shifts on focus!
    let has_left_gutter = area.width >= 6;
    if has_left_gutter {
        if ctx.focused {
            let focus_style = theme.ember_style();
            for y in area.top()..area.bottom() {
                set_cell(buf, 0, y, "▌", focus_style);
            }
        } else if ctx.marked {
            let mark_style = if theme.is_no_color() {
                Style::default().add_modifier(Modifier::BOLD)
            } else {
                Style::default().fg(theme.ember()).bg(theme.ice())
            };
            for y in area.top()..area.bottom() {
                set_cell(buf, 0, y, "▎", mark_style);
            }
        }
    }

    let content_x: u16 = if area.width >= 16 {
        2
    } else if has_left_gutter {
        1
    } else {
        0
    };
    let right_pad: u16 = if area.width >= 12 { 1 } else { 0 };
    let content_w = area
        .width
        .saturating_sub(content_x)
        .saturating_sub(right_pad);

    // For Tiny 1-line panels, the panel renderer itself owns line 0 (title + inline spark + value).
    if area.height == 1 {
        hit_regions.push(HitRegion {
            rect: Rect::new(0, 0, area.width, 1),
            kind: HitKind::TitleRail,
        });
        return ChromeLayout {
            body: Rect::new(content_x, 0, content_w, 1),
            content_x,
            content_w,
        };
    }

    // 3. Title rail on row 0: title left; unit, live dot, and data age right.
    let title_y = area.top();
    hit_regions.push(HitRegion {
        rect: Rect::new(0, title_y, area.width, 1),
        kind: HitKind::TitleRail,
    });

    let has_error = ctx.error.is_some();
    let right_meta = build_title_right_meta(input, size_class);
    let right_meta_w = text_width(&right_meta) as u16;

    // Reserve title space so title and right metadata never collide.
    let show_right = content_w > right_meta_w.saturating_add(6) && !right_meta.is_empty();
    let title_budget = if show_right {
        content_w.saturating_sub(right_meta_w).saturating_sub(2)
    } else {
        content_w
    };

    let mut left_x = content_x;
    let mut rem_budget = title_budget;

    if has_error && rem_budget >= 2 {
        let written = write_text(buf, left_x, title_y, rem_budget, "✖ ", theme.crit_style());
        left_x = left_x.saturating_add(written);
        rem_budget = rem_budget.saturating_sub(written);
    } else if ctx.marked && rem_budget >= 2 {
        let written = write_text(buf, left_x, title_y, rem_budget, "◆ ", theme.ember_style());
        left_x = left_x.saturating_add(written);
        rem_budget = rem_budget.saturating_sub(written);
    }

    let title_text = if input.panel.title.is_empty() {
        input.panel.panel_type.as_str()
    } else {
        input.panel.title.as_str()
    };
    let title_style = if has_error {
        theme.crit_style()
    } else {
        theme.title_style()
    };
    write_text(buf, left_x, title_y, rem_budget, title_text, title_style);

    if show_right {
        let right_end = content_x.saturating_add(content_w);
        let meta_style = if has_error {
            theme.crit_style()
        } else {
            theme.fog_style()
        };
        let written = write_text_right(
            buf,
            right_end,
            title_y,
            right_meta_w,
            &right_meta,
            meta_style,
        );

        // Colorize the live/stream dot subtly without loud chrome.
        if !has_error && !theme.is_no_color() {
            let dot = ctx.stream_mode.glyph();
            if let Some(byte_idx) = right_meta.find(dot) {
                let prefix_w = text_width(right_meta.get(..byte_idx).unwrap_or("")) as u16;
                let start_x = right_end.saturating_sub(written);
                let dot_x = start_x.saturating_add(prefix_w);
                let dot_color = match ctx.stream_mode {
                    StreamMode::Live => theme.ok(),
                    StreamMode::Tail => theme.series_color(0),
                    StreamMode::Static | StreamMode::Offline => theme.fog(),
                    StreamMode::Paused => theme.warn(),
                };
                set_cell(
                    buf,
                    dot_x,
                    title_y,
                    dot,
                    Style::default().fg(dot_color).bg(theme.ice()),
                );
            }
        }
    }

    // 4. Optional subtle rail under title: loading indicator (moving ember bar) or error crit underline.
    let mut body_y = title_y.saturating_add(1);
    if ctx.loading && area.height >= 4 {
        draw_loading_rail(buf, content_x, body_y, content_w, ctx.loading_tick, theme);
        body_y = body_y.saturating_add(1);
    } else if has_error && area.height >= 4 {
        let crit_line = if theme.is_no_color() {
            Style::default().add_modifier(Modifier::BOLD)
        } else {
            Style::default().fg(theme.crit()).bg(theme.ice())
        };
        for x in content_x..content_x.saturating_add(content_w) {
            set_cell(buf, x, body_y, "─", crit_line);
        }
        body_y = body_y.saturating_add(1);
    }

    let body_h = area.bottom().saturating_sub(body_y);
    ChromeLayout {
        body: Rect::new(content_x, body_y, content_w, body_h),
        content_x,
        content_w,
    }
}

fn draw_loading_rail(
    buf: &mut Buffer,
    x: u16,
    y: u16,
    width: u16,
    tick: u64,
    theme: &crate::theme::Theme,
) {
    if width == 0 {
        return;
    }
    let ridge = theme.ridge_style();
    let ember = theme.ember_style();
    let seg_len = (width / 5).clamp(2, 8);
    let pos = (tick % u64::from(width)) as u16;
    for i in 0..width {
        let active = (i >= pos && i < pos.saturating_add(seg_len))
            || (pos.saturating_add(seg_len) > width
                && i < pos.saturating_add(seg_len).saturating_sub(width));
        if active {
            set_cell(buf, x.saturating_add(i), y, "━", ember);
        } else {
            set_cell(buf, x.saturating_add(i), y, "─", ridge);
        }
    }
}

fn build_title_right_meta(input: &PanelRenderInput<'_>, size_class: SizeClass) -> String {
    let ctx = &input.context;
    if ctx.error.is_some() {
        return "CRIT error".to_owned();
    }

    let mut parts: Vec<String> = Vec::with_capacity(3);
    if let Some(badge) = unit_badge(input.panel.field_config.defaults.unit.as_deref()) {
        parts.push(badge);
    }

    let age = match (ctx.now_ms, ctx.data_updated_ms) {
        (Some(now), Some(updated)) => Some(format_age_ms(now.saturating_sub(updated))),
        _ => None,
    };

    match size_class {
        SizeClass::Full => {
            let mode = format!("{} {}", ctx.stream_mode.glyph(), ctx.stream_mode.label());
            parts.push(mode);
            if let Some(a) = age {
                parts.push(a);
            }
        }
        SizeClass::Compact => {
            if let Some(a) = age {
                parts.push(format!("{} {a}", ctx.stream_mode.glyph()));
            } else {
                parts.push(ctx.stream_mode.glyph().to_owned());
            }
        }
        SizeClass::Tiny => {
            parts.push(ctx.stream_mode.glyph().to_owned());
        }
    }

    parts.join("  ")
}

/// Render an error panel body cleanly wrapped within `body`, never overflowing.
pub fn paint_error_body(
    buf: &mut Buffer,
    body: Rect,
    error_msg: &str,
    theme: &crate::theme::Theme,
) {
    if body.width == 0 || body.height == 0 {
        return;
    }
    let lines = wrap_lines(error_msg, usize::from(body.width));
    let style = theme.crit_style();
    let max_lines = usize::from(body.height);
    for (idx, line) in lines.iter().take(max_lines).enumerate() {
        let y = body.y.saturating_add(idx as u16);
        write_text(buf, body.x, y, body.width, line, style);
    }
}

/// Render a centered subtle empty-state message (`No data`) in `fog` inside `body`.
pub fn paint_empty_state(buf: &mut Buffer, body: Rect, message: &str, theme: &crate::theme::Theme) {
    if body.width == 0 || body.height == 0 {
        return;
    }
    let y = body.y.saturating_add(body.height / 2);
    let msg_w = (text_width(message) as u16).min(body.width);
    let x = body.x.saturating_add(body.width.saturating_sub(msg_w) / 2);
    write_text(buf, x, y, body.width, message, theme.fog_style());
}
