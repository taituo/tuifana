//! Row panel renderer: architectural hairline rule with title and fold toggle glyph.

use crate::output::{HitKind, HitRegion, PanelRenderInput, PanelRenderOutput, SizeClass};
use crate::text::{fill_rect, set_cell, write_text};
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::Style;

/// Render a Grafana `row` panel (a rule with a title; clickable/key-foldable).
#[must_use]
pub fn render_row(input: &PanelRenderInput<'_>) -> PanelRenderOutput {
    let area = Rect::new(0, 0, input.size.width, input.size.height);
    let mut buffer = Buffer::empty(area);
    let mut hit_regions = Vec::new();
    let size_class = SizeClass::from_size(input.size);
    let theme = input.theme;

    let bg = if theme.is_no_color() {
        Style::default()
    } else {
        Style::default().fg(theme.snow()).bg(theme.night())
    };
    fill_rect(&mut buffer, area, " ", bg);

    hit_regions.push(HitRegion {
        rect: area,
        kind: HitKind::RowToggle {
            panel_id: input.panel.id,
        },
    });

    if area.width == 0 || area.height == 0 {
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

    let y = area.y.saturating_add(area.height / 2);

    if input.context.focused {
        let focus_style = if theme.is_no_color() {
            theme.ember_style()
        } else {
            Style::default().fg(theme.ember()).bg(theme.night())
        };
        for ry in area.top()..area.bottom() {
            set_cell(&mut buffer, 0, ry, "▌", focus_style);
        }
    }

    if let Some(err) = input.context.error {
        let msg = format!("✖ {}: {err}", input.panel.title);
        let x: u16 = if area.width >= 10 { 2 } else { 0 };
        let style = if theme.is_no_color() {
            theme.crit_style()
        } else {
            Style::default().fg(theme.crit()).bg(theme.night())
        };
        write_text(&mut buffer, x, y, area.width.saturating_sub(x), &msg, style);
        return PanelRenderOutput {
            buffer,
            hit_regions,
            size_class,
            plot_area: Some(area),
            x_domain: None,
            y_domain: None,
            y_right_domain: None,
            notices: Vec::new(),
        };
    }

    let start_x: u16 = if area.width >= 10 { 2 } else { 0 };
    let chevron = if input.panel.collapsed { "▸" } else { "▾" };
    let title = if input.panel.title.is_empty() {
        "Section"
    } else {
        input.panel.title.as_str()
    };

    let chevron_style = if theme.is_no_color() {
        Style::default()
    } else {
        Style::default().fg(theme.ember()).bg(theme.night())
    };
    let title_style = if theme.is_no_color() {
        theme.title_style()
    } else {
        theme.title_style().bg(theme.night())
    };
    let rule_style = if theme.is_no_color() {
        theme.ridge_style()
    } else {
        Style::default().fg(theme.ridge()).bg(theme.night())
    };

    let mut x = start_x;
    let cw = write_text(
        &mut buffer,
        x,
        y,
        area.right().saturating_sub(x),
        &format!("{chevron} "),
        chevron_style,
    );
    x = x.saturating_add(cw);

    let max_title = area
        .right()
        .saturating_sub(x)
        .saturating_sub(if area.width >= 20 { 4 } else { 0 })
        .max(1);
    let tw = write_text(&mut buffer, x, y, max_title, title, title_style);
    x = x.saturating_add(tw).saturating_add(1);

    let rule_end = area
        .right()
        .saturating_sub(if area.width >= 12 { 1 } else { 0 });
    while x < rule_end {
        set_cell(&mut buffer, x, y, "─", rule_style);
        x = x.saturating_add(1);
    }

    PanelRenderOutput {
        buffer,
        hit_regions,
        size_class,
        plot_area: Some(area),
        x_domain: None,
        y_domain: None,
        y_right_domain: None,
        notices: Vec::new(),
    }
}
