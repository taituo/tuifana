//! Pure dashboard grid compositor: top bar, 24-column Grafana grid with 1-cell
//! `night` gutters, row folding, panel hit-region translation, and bottom key bar.
//!
//! Pure, no IO, no clock reads. Reused by `tuifana demo`, `tuifana render`, and the M2 TUI.

use crate::output::{
    GeoViewport, HitKind, HitRegion, PanelRenderInput, PanelRenderOutput, RenderContext,
    StreamMode, TableViewState, blit_buffer,
};
use crate::panels::dispatch_panel;
use crate::text::{fill_rect, set_cell, text_width, write_text, write_text_right};
use crate::theme::Theme;
use ratatui::buffer::Buffer;
use ratatui::layout::{Rect, Size};
use ratatui::style::{Modifier, Style};
use std::collections::{BTreeMap, BTreeSet};
use tuifana_frame::{DataFrame, FieldKind};
use tuifana_model::{Dashboard, Panel, PanelType, TimeRange, UtcDateTime, format_value};

/// Spatial zoom level rendered by the dashboard compositor.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub enum DashboardZoom {
    Wall,
    #[default]
    Grid,
    Panel,
    Point,
}

/// Optional per-panel interactive view overrides passed into `render_dashboard_view`.
#[derive(Debug, Clone, Default)]
pub struct DashboardViewOptions<'a> {
    pub zoom: DashboardZoom,
    pub table_states: Option<&'a BTreeMap<u32, TableViewState>>,
    pub y_scales: Option<&'a BTreeMap<u32, (f64, f64)>>,
    pub geo_viewports: Option<&'a BTreeMap<u32, GeoViewport>>,
    /// Active drag selection `(panel_id, start_screen_x, end_screen_x)` drawn as an ember band.
    pub drag_selection: Option<(u32, u16, u16)>,
    /// Fixed UTC offset in seconds for dashboard time range and panel X axes (default `0` = UTC).
    pub tz_offset_secs: i32,
    /// Optional timezone label shown on dashboard header and time axes (e.g. `"EET"`, `"UTC"`).
    pub tz_label: Option<&'a str>,
}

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
    pub panel_plot_areas: BTreeMap<u32, Rect>,
    pub panel_x_domains: BTreeMap<u32, (f64, f64)>,
    pub panel_y_domains: BTreeMap<u32, (f64, f64)>,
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
    render_dashboard_view(input, &DashboardViewOptions::default())
}

/// Render an entire dashboard at any of the 4 spatial zoom levels (`Wall`, `Grid`, `Panel`, `Point`)
/// with interactive table/Y-scale/geomap state and optional drag time-range highlight.
#[must_use]
pub fn render_dashboard_view(
    input: &DashboardRenderInput<'_>,
    opts: &DashboardViewOptions<'_>,
) -> DashboardRenderOutput {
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
    let mut panel_plot_areas = BTreeMap::new();
    let mut panel_x_domains = BTreeMap::new();
    let mut panel_y_domains = BTreeMap::new();
    let mut panel_hits = Vec::new();
    let mut chrome_hits = Vec::new();

    if area.width == 0 || area.height == 0 {
        return DashboardRenderOutput {
            buffer,
            panel_rects,
            panel_plot_areas,
            panel_x_domains,
            panel_y_domains,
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
        paint_top_bar(input, opts, &mut buffer, &mut chrome_hits);
    }
    if show_bottom {
        paint_bottom_bar(input, &mut buffer, area.bottom().saturating_sub(1));
    }

    if grid_h == 0 {
        return DashboardRenderOutput {
            buffer,
            panel_rects,
            panel_plot_areas,
            panel_x_domains,
            panel_y_domains,
            panel_hits,
            chrome_hits,
            total_content_height: 0,
        };
    }

    let panel_map: BTreeMap<u32, &Panel> =
        input.dashboard.panels.iter().map(|p| (p.id, p)).collect();

    // Spatial Zoom: Panel (full-screen focused panel) or Point (focused panel + raw inspector)
    if matches!(opts.zoom, DashboardZoom::Panel | DashboardZoom::Point) {
        let target_panel = input
            .focused_panel
            .and_then(|id| panel_map.get(&id).copied())
            .filter(|p| p.panel_type != PanelType::Row)
            .or_else(|| {
                input
                    .dashboard
                    .panels
                    .iter()
                    .find(|p| p.panel_type != PanelType::Row)
            });

        if let Some(panel) = target_panel {
            let (panel_h, inspector_rect) = if opts.zoom == DashboardZoom::Point && grid_h >= 10 {
                let ph = ((u32::from(grid_h) * 60) / 100).max(5) as u16;
                let iy = grid_top.saturating_add(ph).saturating_add(1);
                let ih = grid_bottom.saturating_sub(iy);
                (ph, Some(Rect::new(0, iy, area.width, ih)))
            } else {
                (grid_h, None)
            };

            let screen_rect = Rect::new(0, grid_top, area.width, panel_h);
            let out = render_single_slot(input, opts, panel, screen_rect, 0, screen_rect.height);
            blit_sliced(&out.buffer, 0, &mut buffer, screen_rect);
            record_panel_output(
                panel.id,
                screen_rect,
                0,
                &out,
                &mut panel_rects,
                &mut panel_plot_areas,
                &mut panel_x_domains,
                &mut panel_y_domains,
                &mut panel_hits,
            );
            if let Some((dpid, x0, x1)) = opts.drag_selection
                && dpid == panel.id
                && let Some(&pa) = panel_plot_areas.get(&panel.id)
            {
                paint_drag_band(&mut buffer, pa, x0, x1, theme);
            }
            if let Some(irec) = inspector_rect {
                let frames = input
                    .frames_by_panel
                    .get(&panel.id)
                    .map_or(&[][..], Vec::as_slice);
                paint_point_inspector(&mut buffer, irec, panel, frames, input, theme);
            }
        }

        return DashboardRenderOutput {
            buffer,
            panel_rects,
            panel_plot_areas,
            panel_x_domains,
            panel_y_domains,
            panel_hits,
            chrome_hits,
            total_content_height: grid_h,
        };
    }

    // Spatial Zoom: Wall (every non-row panel as a compact 1-line strip)
    if opts.zoom == DashboardZoom::Wall {
        let non_rows: Vec<&Panel> = input
            .dashboard
            .panels
            .iter()
            .filter(|p| p.panel_type != PanelType::Row)
            .collect();
        let total_content_height = (non_rows.len() as u16).saturating_mul(2);
        let view_top = input.scroll_y;
        let view_bot = input.scroll_y.saturating_add(grid_h);

        for (idx, panel) in non_rows.iter().enumerate() {
            let virt_y = (idx as u16).saturating_mul(2);
            if virt_y < view_top || virt_y >= view_bot {
                continue;
            }
            let sy = grid_top.saturating_add(virt_y.saturating_sub(view_top));
            let screen_rect = Rect::new(0, sy, area.width, 1);
            let out = render_single_slot(input, opts, panel, screen_rect, 0, 1);
            blit_sliced(&out.buffer, 0, &mut buffer, screen_rect);
            record_panel_output(
                panel.id,
                screen_rect,
                0,
                &out,
                &mut panel_rects,
                &mut panel_plot_areas,
                &mut panel_x_domains,
                &mut panel_y_domains,
                &mut panel_hits,
            );
        }
        return DashboardRenderOutput {
            buffer,
            panel_rects,
            panel_plot_areas,
            panel_x_domains,
            panel_y_domains,
            panel_hits,
            chrome_hits,
            total_content_height,
        };
    }

    // Spatial Zoom: Grid (default 24-column Grafana layout)
    let (slots, total_content_height) =
        layout_dashboard_grid(&input.dashboard.panels, area.width, input.collapsed_rows);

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
        let src_y_offset = vis_top.saturating_sub(virt_top);
        let out = render_single_slot(
            input,
            opts,
            panel,
            screen_rect,
            src_y_offset,
            slot.rect.height,
        );

        blit_sliced(&out.buffer, src_y_offset, &mut buffer, screen_rect);
        record_panel_output(
            panel.id,
            screen_rect,
            src_y_offset,
            &out,
            &mut panel_rects,
            &mut panel_plot_areas,
            &mut panel_x_domains,
            &mut panel_y_domains,
            &mut panel_hits,
        );

        if let Some((dpid, x0, x1)) = opts.drag_selection
            && dpid == panel.id
            && let Some(&pa) = panel_plot_areas.get(&panel.id)
        {
            paint_drag_band(&mut buffer, pa, x0, x1, theme);
        }
    }

    DashboardRenderOutput {
        buffer,
        panel_rects,
        panel_plot_areas,
        panel_x_domains,
        panel_y_domains,
        panel_hits,
        chrome_hits,
        total_content_height,
    }
}

fn render_single_slot(
    input: &DashboardRenderInput<'_>,
    opts: &DashboardViewOptions<'_>,
    panel: &Panel,
    screen_rect: Rect,
    src_y_offset: u16,
    full_height: u16,
) -> PanelRenderOutput {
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
                hy.saturating_sub(screen_rect.top())
                    .saturating_add(src_y_offset),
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
        y_scale_override: opts.y_scales.and_then(|m| m.get(&panel.id).copied()),
        annotations: &input.dashboard.annotations,
        table_state: opts.table_states.and_then(|m| m.get(&panel.id)),
        geo_viewport: opts.geo_viewports.and_then(|m| m.get(&panel.id).copied()),
        tz_offset_secs: opts.tz_offset_secs,
        tz_label: opts.tz_label,
        ..RenderContext::default()
    };

    dispatch_panel(&PanelRenderInput {
        panel: &panel_clone,
        frames,
        theme: input.theme,
        size: Size::new(screen_rect.width, full_height),
        context: ctx,
    })
}

#[allow(clippy::too_many_arguments)]
fn record_panel_output(
    panel_id: u32,
    screen_rect: Rect,
    src_y_offset: u16,
    out: &PanelRenderOutput,
    panel_rects: &mut BTreeMap<u32, Rect>,
    panel_plot_areas: &mut BTreeMap<u32, Rect>,
    panel_x_domains: &mut BTreeMap<u32, (f64, f64)>,
    panel_y_domains: &mut BTreeMap<u32, (f64, f64)>,
    panel_hits: &mut Vec<(u32, HitRegion)>,
) {
    let vis_h = screen_rect.height;
    panel_rects.insert(panel_id, screen_rect);
    if let Some(pa) = out.plot_area
        && pa.bottom() > src_y_offset
    {
        let local_top = pa.top().saturating_sub(src_y_offset);
        let local_bot = pa.bottom().saturating_sub(src_y_offset).min(vis_h);
        if local_bot > local_top {
            panel_plot_areas.insert(
                panel_id,
                Rect::new(
                    screen_rect.x.saturating_add(pa.x),
                    screen_rect.y.saturating_add(local_top),
                    pa.width.min(screen_rect.width.saturating_sub(pa.x)),
                    local_bot.saturating_sub(local_top),
                ),
            );
        }
    }
    if let Some(xd) = out.x_domain {
        panel_x_domains.insert(panel_id, xd);
    }
    if let Some(yd) = out.y_domain {
        panel_y_domains.insert(panel_id, yd);
    }

    for hr in &out.hit_regions {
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
            kind: hr.kind.clone(),
        };
        panel_hits.push((panel_id, clipped));
    }
}

fn paint_drag_band(buf: &mut Buffer, plot_area: Rect, x0: u16, x1: u16, theme: &Theme) {
    let lo = x0.min(x1).max(plot_area.left());
    let hi = x0.max(x1).min(plot_area.right().saturating_sub(1));
    if hi <= lo {
        return;
    }
    let band_bg = theme.adapt_rgb(theme.ice_rgb.lerp(theme.ember_rgb, 0.22));
    for y in plot_area.top()..plot_area.bottom() {
        for x in lo..=hi {
            if let Some(cell) = buf.cell_mut((x, y)) {
                if theme.is_no_color() {
                    cell.set_style(cell.style().add_modifier(Modifier::REVERSED));
                } else {
                    cell.set_bg(band_bg);
                }
            }
        }
    }
    for y in plot_area.top()..plot_area.bottom() {
        set_cell(buf, lo, y, "│", theme.ember_style());
        set_cell(buf, hi, y, "│", theme.ember_style());
    }
}

fn paint_point_inspector(
    buf: &mut Buffer,
    area: Rect,
    panel: &Panel,
    frames: &[DataFrame],
    input: &DashboardRenderInput<'_>,
    theme: &Theme,
) {
    if area.width < 12 || area.height < 2 {
        return;
    }
    fill_rect(buf, area, " ", theme.panel_surface_style());
    let mut y = area.y;
    let query = panel
        .targets
        .first()
        .and_then(|t| t.expr.as_deref())
        .unwrap_or("—");
    let ts_ms = input.crosshair_time_ms.unwrap_or(input.time_range.to_ms);
    let ts_str = UtcDateTime::from_epoch_ms(ts_ms).format_iso_seconds();
    let header = format!(
        " Point Inspector · p{} ({}) · @ {ts_str} · query: {query}",
        panel.id,
        panel.panel_type.as_str()
    );
    write_text(buf, area.x, y, area.width, &header, theme.ember_style());
    y = y.saturating_add(1);
    if y >= area.bottom() {
        return;
    }
    for x in area.left()..area.right() {
        set_cell(buf, x, y, "─", theme.ridge_style());
    }
    y = y.saturating_add(1);

    let unit = panel.field_config.defaults.unit.as_deref();
    let decimals = panel.field_config.defaults.decimals;

    for frame in frames {
        let time_field = frame.first_time_field();
        let row_idx = time_field
            .and_then(|tf| {
                let mut best: Option<(usize, i64)> = None;
                for r in 0..tf.len() {
                    if let Some(t) = tf.as_time(r) {
                        let d = (t - ts_ms).abs();
                        if best.is_none_or(|(_, bd)| d < bd) {
                            best = Some((r, d));
                        }
                    }
                }
                best.map(|(r, _)| r)
            })
            .unwrap_or_else(|| frame.row_count().saturating_sub(1));

        for field in &frame.fields {
            if y >= area.bottom() {
                return;
            }
            if field.kind() == FieldKind::Time {
                continue;
            }
            let val_s = match field.kind() {
                FieldKind::Number => field.as_f64(row_idx).map_or_else(
                    || "null".to_owned(),
                    |v| format_value(v, unit, decimals).text,
                ),
                FieldKind::String => field.as_str(row_idx).unwrap_or("null").to_owned(),
                FieldKind::Boolean => field.as_f64(row_idx).map_or_else(
                    || "null".to_owned(),
                    |v| if v != 0.0 { "true" } else { "false" }.to_owned(),
                ),
                FieldKind::Time => String::new(),
            };
            let labels_s = if field.labels.is_empty() {
                String::new()
            } else {
                let pairs: Vec<String> = field
                    .labels
                    .iter()
                    .map(|(k, v)| format!("{k}={v}"))
                    .collect();
                format!("  {{{}}}", pairs.join(", "))
            };
            let line = format!("  {:<22} {:>14}{labels_s}", field.name, val_s);
            write_text(
                buf,
                area.x,
                y,
                area.width,
                &line,
                theme.panel_surface_style(),
            );
            y = y.saturating_add(1);
        }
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
    opts: &DashboardViewOptions<'_>,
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

    // Right side: time range (with timezone label if set) + stream/refresh + buffer health
    let from_s =
        UtcDateTime::from_epoch_ms_with_offset(input.time_range.from_ms, opts.tz_offset_secs)
            .format_axis_tick(input.time_range.duration_ms());
    let to_s = UtcDateTime::from_epoch_ms_with_offset(input.time_range.to_ms, opts.tz_offset_secs)
        .format_axis_tick(input.time_range.duration_ms());
    let range_str = match opts.tz_label {
        Some(tz) if !tz.trim().is_empty() => format!("{from_s}–{to_s} {}", tz.trim()),
        _ => format!("{from_s}–{to_s}"),
    };
    let right_str = if input.buffer_health.is_empty() {
        format!(
            "{range_str}  {} {}",
            input.stream_mode.glyph(),
            input.stream_mode.label()
        )
    } else {
        format!(
            "{range_str}  {} {}  {}",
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
