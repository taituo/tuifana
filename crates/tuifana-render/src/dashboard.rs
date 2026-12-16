//! Pure dashboard grid compositor: top bar, 24-column Grafana grid with 1-cell
//! `night` gutters, row folding, panel hit-region translation, and bottom key bar.
//!
//! Pure, no IO, no clock reads. Reused by `tuifana demo`, `tuifana render`, and the M2 TUI.

use crate::output::{
    HitKind, HitRegion, PanelRenderInput, PanelRenderOutput, RenderContext, StreamMode, blit_buffer,
};
use crate::panels::dispatch_panel;
use crate::text::{fill_rect, text_width, write_text, write_text_right};
use crate::theme::Theme;
use ratatui::buffer::Buffer;
use ratatui::layout::{Rect, Size};
use ratatui::style::{Modifier, Style};
use std::collections::{BTreeMap, BTreeSet};
use tuifana_frame::DataFrame;
use tuifana_model::{Dashboard, Panel, PanelType, TimeRange, UtcDateTime};

/// One laid-out panel slot in dashboard-virtual coordinates (before scroll clipping).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PanelSlot {
    pub panel_id: u32,
    pub rect: Rect,
}

/// Complete input for rendering a full dashboard view (top bar + grid + bottom bar).
pub struct DashboardRenderInput<'a> {
    pub dashboard: &'a Dashboard,
    pub frames_by_panel: &'a BTreeMap<u32, Vec<DataFrame>>,
    pub errors_by_panel: &'a BTreeMap<u32, String>,
    pub theme: &'a Theme,
    pub size: Size,
    pub time_range: TimeRange,
    pub now_ms: i64,
    pub data_updated_ms: Option<i64>,
    pub stream_mode: StreamMode,
    pub focused_panel: Option<u32>,
    pub marked_panels: &'a BTreeSet<u32>,
    pub collapsed_rows: &'a BTreeSet<u32>,
    pub scroll_y: u16,
    pub crosshair_time_ms: Option<i64>,
    pub hover_pos: Option<(u16, u16)>,
    pub hidden_series_by_panel: &'a BTreeMap<u32, BTreeSet<String>>,
    pub isolated_series_by_panel: &'a BTreeMap<u32, String>,
    pub key_hints: &'a str,
    pub buffer_health: &'a str,
}

/// Pure output of rendering a full dashboard screen.
#[derive(Debug, Clone)]
pub struct DashboardRenderOutput {
    pub buffer: Buffer,
    pub panel_rects: BTreeMap<u32, Rect>,
    pub panel_hits: Vec<(u32, HitRegion)>,
    pub chrome_hits: Vec<HitRegion>,
    pub total_content_height: u16,
}

/// Compute screen-space panel layout rects from Grafana's 24-column `gridPos`,
/// separating panels with 1-cell `night` gutters and folding panels inside collapsed rows.
#[must_use]
pub fn layout_dashboard_grid(
    panels: &[Panel],
    grid_width: u16,
    collapsed_rows: &BTreeSet<u32>,
) -> (Vec<PanelSlot>, u16) {
    if grid_width == 0 || panels.is_empty() {
        return (Vec::new(), 0);
    }

    // Sort panels by (grid_pos.y, grid_pos.x, id) so row membership is deterministic.
    let mut ordered: Vec<&Panel> = panels.iter().collect();
    ordered.sort_by_key(|p| (p.grid_pos.y, p.grid_pos.x, p.id));

    // Determine visible panels after row folding.
    let mut visible: Vec<&Panel> = Vec::with_capacity(ordered.len());
    let mut in_collapsed_row = false;
    for p in ordered {
        if p.panel_type == PanelType::Row {
            in_collapsed_row = collapsed_rows.contains(&p.id) || p.collapsed;
            visible.push(p);
        } else if !in_collapsed_row {
            visible.push(p);
        }
    }

    // Map distinct Grafana grid_y rows compactly into terminal cell rows so folded
    // sections collapse cleanly without leaving empty vertical gaps.
    // Standard scaling: ~1.5 terminal rows per Grafana grid unit (rows are 1 line tall).
    let mut slots = Vec::with_capacity(visible.len());

    // Group panels by logical grid_y band so side-by-side panels stay aligned!
    let mut band_start_cell: BTreeMap<u16, u16> = BTreeMap::new();
    let mut next_y: u16 = 0;

    // Track bottom cell of each column (0..24) to support clean Grafana grid packing!
    let mut col_bottoms = [0_u16; 24];

    for p in visible {
        let gx = usize::from(p.grid_pos.x.min(23));
        let gw = usize::from(p.grid_pos.w.clamp(1, 24)).min(24 - gx);
        let cell_h: u16 = if p.panel_type == PanelType::Row {
            1
        } else {
            ((u32::from(p.grid_pos.h.max(2)) * 3) / 2).clamp(4, 30) as u16
        };

        // Determine top cell Y: honor band alignment for same grid_pos.y while never overlapping.
        let mut min_y: u16 = 0;
        for c in gx..gx + gw {
            if let Some(&b) = col_bottoms.get(c) {
                min_y = min_y.max(b);
            }
        }
        let y = if let Some(&band_y) = band_start_cell.get(&p.grid_pos.y) {
            band_y.max(min_y)
        } else {
            let chosen = min_y.max(if p.panel_type == PanelType::Row {
                next_y
            } else {
                min_y
            });
            band_start_cell.insert(p.grid_pos.y, chosen);
            chosen
        };

        // Convert 24-column [gx, gx + gw) to terminal columns with 1-cell night gutter between adjacent panels.
        let x0 = ((u32::from(grid_width) * (gx as u32)) / 24) as u16;
        let x1_raw = ((u32::from(grid_width) * ((gx + gw) as u32)) / 24) as u16;
        let has_right_neighbor = gx + gw < 24;
        let w = x1_raw
            .saturating_sub(x0)
            .saturating_sub(u16::from(has_right_neighbor))
            .max(1);

        let rect = Rect::new(x0, y, w, cell_h);
        slots.push(PanelSlot {
            panel_id: p.id,
            rect,
        });

        let bottom_with_gutter = y.saturating_add(cell_h).saturating_add(1);
        for c in gx..gx + gw {
            if let Some(slot) = col_bottoms.get_mut(c) {
                *slot = (*slot).max(bottom_with_gutter);
            }
        }
        next_y = next_y.max(bottom_with_gutter);
    }

    let total_h = col_bottoms
        .iter()
        .copied()
        .max()
        .unwrap_or(0)
        .saturating_sub(1);
    (slots, total_h)
}

/// Render an entire dashboard (top bar + scrollable 24-column grid + bottom bar) purely.
#[must_use]
pub fn render_dashboard(input: &DashboardRenderInput<'_>) -> DashboardRenderOutput {
    let area = Rect::new(0, 0, input.size.width, input.size.height);
    let mut buffer = Buffer::empty(area);
    let theme = input.theme;

    let night_style = if theme.is_no_color() {
        Style::default()
    } else {
        Style::default().fg(theme.snow()).bg(theme.night())
    };
    fill_rect(&mut buffer, area, " ", night_style);

    let mut panel_rects = BTreeMap::new();
    let mut panel_hits = Vec::new();
    let mut chrome_hits = Vec::new();

    if area.width == 0 || area.height == 0 {
        return DashboardRenderOutput {
            buffer,
            panel_rects,
            panel_hits,
            chrome_hits,
            total_content_height: 0,
        };
    }

    let show_top = area.height >= 3;
    let show_bottom = area.height >= 4 && !input.key_hints.is_empty();
    let grid_top: u16 = if show_top { 2 } else { 0 };
    let bottom_bar_h: u16 = u16::from(show_bottom);
    let grid_bottom = area.bottom().saturating_sub(bottom_bar_h);
    let grid_h = grid_bottom.saturating_sub(grid_top);

    if show_top {
        paint_top_bar(input, &mut buffer, &mut chrome_hits);
    }
    if show_bottom {
        paint_bottom_bar(input, &mut buffer, area.bottom().saturating_sub(1));
    }

    let (slots, total_content_height) =
        layout_dashboard_grid(&input.dashboard.panels, area.width, input.collapsed_rows);

    let panel_map: BTreeMap<u32, &Panel> =
        input.dashboard.panels.iter().map(|p| (p.id, p)).collect();

    for slot in slots {
        let Some(&panel) = panel_map.get(&slot.panel_id) else {
            continue;
        };

        // Clip against vertical viewport `[scroll_y, scroll_y + grid_h)`
        let virt_top = slot.rect.y;
        let virt_bot = slot.rect.bottom();
        let view_top = input.scroll_y;
        let view_bot = input.scroll_y.saturating_add(grid_h);
        if virt_bot <= view_top || virt_top >= view_bot {
            continue;
        }

        let vis_top = virt_top.max(view_top);
        let vis_bot = virt_bot.min(view_bot);
        let vis_h = vis_bot.saturating_sub(vis_top);
        if vis_h == 0 {
            continue;
        }

        let screen_y = grid_top.saturating_add(vis_top.saturating_sub(view_top));
        let screen_rect = Rect::new(slot.rect.x, screen_y, slot.rect.width, vis_h);
        let frames = input
            .frames_by_panel
            .get(&panel.id)
            .map_or(&[][..], Vec::as_slice);
        let err = input.errors_by_panel.get(&panel.id).map(String::as_str);

        let local_hover = input.hover_pos.and_then(|(hx, hy)| {
            if hx >= screen_rect.left()
                && hx < screen_rect.right()
                && hy >= screen_rect.top()
                && hy < screen_rect.bottom()
            {
                Some((
                    hx.saturating_sub(screen_rect.left()),
                    hy.saturating_sub(screen_rect.top()),
                ))
            } else {
                None
            }
        });

        let mut panel_clone = panel.clone();
        if panel_clone.panel_type == PanelType::Row {
            panel_clone.collapsed = input.collapsed_rows.contains(&panel.id);
        }

        let ctx = RenderContext {
            panel_id: None,
            time_range: Some(input.time_range),
            now_ms: Some(input.now_ms),
            data_updated_ms: input.data_updated_ms,
            stream_mode: input.stream_mode,
            focused: input.focused_panel == Some(panel.id),
            marked: input.marked_panels.contains(&panel.id),
            error: err,
            crosshair_time_ms: input.crosshair_time_ms,
            hover_pos: local_hover,
            hidden_series: input.hidden_series_by_panel.get(&panel.id),
            isolated_series: input
                .isolated_series_by_panel
                .get(&panel.id)
                .map(String::as_str),
            annotations: &input.dashboard.annotations,
            ..RenderContext::default()
        };

        let out: PanelRenderOutput = dispatch_panel(&PanelRenderInput {
            panel: &panel_clone,
            frames,
            theme,
            size: Size::new(slot.rect.width, slot.rect.height),
            context: ctx,
        });

        // Blit the visible vertical slice of `out.buffer` into `buffer`.
        let src_y_offset = vis_top.saturating_sub(virt_top);
        blit_sliced(&out.buffer, src_y_offset, &mut buffer, screen_rect);
        panel_rects.insert(panel.id, screen_rect);

        for hr in out.hit_regions {
            if hr.rect.bottom() <= src_y_offset {
                continue;
            }
            let local_top = hr.rect.top().saturating_sub(src_y_offset);
            let local_bot = hr.rect.bottom().saturating_sub(src_y_offset).min(vis_h);
            if local_bot <= local_top {
                continue;
            }
            let clipped = HitRegion {
                rect: Rect::new(
                    screen_rect.x.saturating_add(hr.rect.x),
                    screen_rect.y.saturating_add(local_top),
                    hr.rect
                        .width
                        .min(screen_rect.width.saturating_sub(hr.rect.x)),
                    local_bot.saturating_sub(local_top),
                ),
                kind: hr.kind,
            };
            panel_hits.push((panel.id, clipped));
        }
    }

    DashboardRenderOutput {
        buffer,
        panel_rects,
        panel_hits,
        chrome_hits,
        total_content_height,
    }
}

fn blit_sliced(src: &Buffer, src_y_offset: u16, dst: &mut Buffer, target: Rect) {
    let clipped = target.intersection(*dst.area());
    let src_area = *src.area();
    for dy in 0..clipped.height {
        let sy = src_area
            .top()
            .saturating_add(src_y_offset)
            .saturating_add(dy);
        if sy >= src_area.bottom() {
            break;
        }
        let ty = clipped.top().saturating_add(dy);
        for dx in 0..clipped.width {
            let sx = src_area.left().saturating_add(dx);
            if sx >= src_area.right() {
                break;
            }
            let tx = clipped.left().saturating_add(dx);
            if let (Some(sc), Some(tc)) = (src.cell((sx, sy)), dst.cell_mut((tx, ty))) {
                *tc = sc.clone();
            }
        }
    }
}

fn paint_top_bar(
    input: &DashboardRenderInput<'_>,
    buf: &mut Buffer,
    chrome_hits: &mut Vec<HitRegion>,
) {
    let area = *buf.area();
    let theme = input.theme;
    let bar_style = if theme.is_no_color() {
        Style::default().add_modifier(Modifier::BOLD)
    } else {
        Style::default().fg(theme.snow()).bg(theme.ice())
    };
    let fog_bar = if theme.is_no_color() {
        Style::default().add_modifier(Modifier::DIM)
    } else {
        Style::default().fg(theme.fog()).bg(theme.ice())
    };
    let accent_bar = if theme.is_no_color() {
        Style::default().add_modifier(Modifier::BOLD)
    } else {
        Style::default()
            .fg(theme.ember())
            .bg(theme.ice())
            .add_modifier(Modifier::BOLD)
    };
    fill_rect(buf, Rect::new(0, 0, area.width, 1), " ", bar_style);

    // Right side: time range + stream/refresh + buffer health
    let from_s = UtcDateTime::from_epoch_ms(input.time_range.from_ms)
        .format_axis_tick(input.time_range.duration_ms());
    let to_s = UtcDateTime::from_epoch_ms(input.time_range.to_ms)
        .format_axis_tick(input.time_range.duration_ms());
    let right_str = if input.buffer_health.is_empty() {
        format!(
            "{from_s}–{to_s}  {} {}",
            input.stream_mode.glyph(),
            input.stream_mode.label()
        )
    } else {
        format!(
            "{from_s}–{to_s}  {} {}  {}",
            input.stream_mode.glyph(),
            input.stream_mode.label(),
            input.buffer_health
        )
    };
    let right_w = (text_width(&right_str) as u16).min(area.width / 2);
    let right_end = area.width.saturating_sub(1);
    write_text_right(buf, right_end, 0, right_w, &right_str, fog_bar);

    // Left side: brand + breadcrumb + clickable variable chips
    let mut x: u16 = 1;
    let left_limit = right_end.saturating_sub(right_w).saturating_sub(2);
    let bw = write_text(
        buf,
        x,
        0,
        left_limit.saturating_sub(x),
        "TUIFANA",
        accent_bar,
    );
    x = x.saturating_add(bw);
    let sep_w = write_text(buf, x, 0, left_limit.saturating_sub(x), " / ", fog_bar);
    x = x.saturating_add(sep_w);
    let tw = write_text(
        buf,
        x,
        0,
        left_limit.saturating_sub(x),
        &input.dashboard.title,
        bar_style.add_modifier(Modifier::BOLD),
    );
    x = x.saturating_add(tw).saturating_add(2);

    // Variable chips
    let chip_style = if theme.is_no_color() {
        Style::default().add_modifier(Modifier::REVERSED)
    } else {
        Style::default().fg(theme.snow()).bg(theme.ridge())
    };
    for var in &input.dashboard.variables {
        if var.hide >= 2 {
            continue;
        }
        let chip = format!(" {}={} ", var.name, var.display_value());
        let cw = text_width(&chip) as u16;
        if x.saturating_add(cw) >= left_limit {
            break;
        }
        let w = write_text(buf, x, 0, cw, &chip, chip_style);
        chrome_hits.push(HitRegion {
            rect: Rect::new(x, 0, w, 1),
            kind: HitKind::VariableChip {
                name: var.name.clone(),
            },
        });
        x = x.saturating_add(w).saturating_add(1);
    }

    let _ = blit_buffer;
}

fn paint_bottom_bar(input: &DashboardRenderInput<'_>, buf: &mut Buffer, y: u16) {
    let area = *buf.area();
    let theme = input.theme;
    let bar_style = if theme.is_no_color() {
        Style::default().add_modifier(Modifier::DIM)
    } else {
        Style::default().fg(theme.fog()).bg(theme.ice())
    };
    fill_rect(buf, Rect::new(0, y, area.width, 1), " ", bar_style);
    write_text(
        buf,
        1,
        y,
        area.width.saturating_sub(2),
        input.key_hints,
        bar_style,
    );
}
