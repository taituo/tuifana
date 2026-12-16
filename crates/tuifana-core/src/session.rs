//! Interactive session state machine, command dispatcher, mouse-to-command and
//! key-to-command translators, and pure render integration.
//!
//! Rule: zero terminal library dependencies (no crossterm, no raw stdin/stdout).

use crate::command::{
    Command, CommandOutcome, FocusDir, InputKey, InputKeyCode, InputMouse, InputMouseKind,
};
use crate::{DashboardId, ZoomLevel};
use ratatui::buffer::Buffer;
use ratatui::layout::{Rect, Size};
use std::collections::{BTreeMap, BTreeSet};
use tuifana_frame::{DataFrame, FieldKind};
use tuifana_model::{Dashboard, Panel, PanelType, TimeRange};
use tuifana_render::{
    DashboardRenderInput, DashboardRenderOutput, DashboardViewOptions, DashboardZoom, GeoViewport,
    HitKind, HitRegion, StreamMode, TableViewState, Theme, render_dashboard_view,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DragState {
    TimeSelect {
        panel_id: u32,
        start_x: u16,
        current_x: u16,
    },
    TableColResize {
        panel_id: u32,
        column_index: usize,
        start_x: u16,
        initial_width: u16,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct LastClick {
    col: u16,
    row: u16,
    time_ms: u64,
    panel_id: Option<u32>,
}

/// Cached geometry from the most recent pure render pass, used to translate mouse
/// coordinates cleanly into named commands.
#[derive(Debug, Clone, Default)]
pub struct RenderMeta {
    pub viewport: Size,
    pub panel_rects: BTreeMap<u32, Rect>,
    pub panel_plot_areas: BTreeMap<u32, Rect>,
    pub panel_x_domains: BTreeMap<u32, (f64, f64)>,
    pub panel_y_domains: BTreeMap<u32, (f64, f64)>,
    pub panel_hits: Vec<(u32, HitRegion)>,
    pub chrome_hits: Vec<HitRegion>,
    pub total_content_height: u16,
}

/// Complete interactive TUIFANA session state.
#[derive(Debug, Clone)]
pub struct SessionState {
    pub dashboard_id: DashboardId,
    pub dashboard: Dashboard,
    pub time_range: TimeRange,
    pub base_time_range: TimeRange,
    pub time_history: Vec<TimeRange>,
    pub time_history_idx: usize,
    pub now_ms: i64,
    pub data_updated_ms: Option<i64>,
    pub stream_mode: StreamMode,
    pub zoom_level: ZoomLevel,
    pub focused_panel: Option<u32>,
    pub marked_panels: BTreeSet<u32>,
    pub collapsed_rows: BTreeSet<u32>,
    pub panel_frames: BTreeMap<u32, Vec<DataFrame>>,
    pub panel_errors: BTreeMap<u32, String>,
    pub hidden_series_by_panel: BTreeMap<u32, BTreeSet<String>>,
    pub isolated_series_by_panel: BTreeMap<u32, String>,
    pub table_states_by_panel: BTreeMap<u32, TableViewState>,
    pub y_scales_by_panel: BTreeMap<u32, (f64, f64)>,
    pub geo_viewports_by_panel: BTreeMap<u32, GeoViewport>,
    pub crosshair_time_ms: Option<i64>,
    pub hover_pos: Option<(u16, u16)>,
    pub scroll_y: u16,
    pub buffer_health: String,
    pub tz_offset_secs: i32,
    pub tz_label: Option<String>,
    drag_state: Option<DragState>,
    last_click: Option<LastClick>,
    pub last_render: RenderMeta,
    pub command_log: Vec<String>,
}

impl SessionState {
    #[must_use]
    pub fn new(dashboard: Dashboard, time_range: TimeRange) -> Self {
        let focused_panel = dashboard
            .panels
            .iter()
            .find(|p| p.panel_type != PanelType::Row)
            .or_else(|| dashboard.panels.first())
            .map(|p| p.id);
        Self {
            dashboard_id: DashboardId(1),
            dashboard,
            time_range,
            base_time_range: time_range,
            time_history: vec![time_range],
            time_history_idx: 0,
            now_ms: time_range.to_ms,
            data_updated_ms: Some(time_range.to_ms),
            stream_mode: StreamMode::Static,
            zoom_level: ZoomLevel::Grid,
            focused_panel,
            marked_panels: BTreeSet::new(),
            collapsed_rows: BTreeSet::new(),
            panel_frames: BTreeMap::new(),
            panel_errors: BTreeMap::new(),
            hidden_series_by_panel: BTreeMap::new(),
            isolated_series_by_panel: BTreeMap::new(),
            table_states_by_panel: BTreeMap::new(),
            y_scales_by_panel: BTreeMap::new(),
            geo_viewports_by_panel: BTreeMap::new(),
            crosshair_time_ms: None,
            hover_pos: None,
            scroll_y: 0,
            buffer_health: "mem".to_owned(),
            drag_state: None,
            last_click: None,
            last_render: RenderMeta::default(),
            command_log: Vec::new(),
            tz_offset_secs: 0,
            tz_label: None,
        }
    }

    #[must_use]
    pub fn find_panel(&self, selector: &str) -> Option<&Panel> {
        if let Ok(id) = selector.parse::<u32>() {
            return self.dashboard.panels.iter().find(|p| p.id == id);
        }
        if let Some(id_str) = selector.rsplit_once(":p").map(|(_, p)| p)
            && let Ok(id) = id_str.parse::<u32>()
        {
            return self.dashboard.panels.iter().find(|p| p.id == id);
        }
        let lower = selector.to_ascii_lowercase();
        self.dashboard
            .panels
            .iter()
            .find(|p| p.title.to_ascii_lowercase().contains(&lower))
    }

    /// Bottom-bar hint string listing ONLY keys that work right now (DESIGN.md).
    #[must_use]
    pub fn active_key_hints(&self) -> String {
        let focused_type = self
            .focused_panel
            .and_then(|id| self.dashboard.panels.iter().find(|p| p.id == id))
            .map(|p| &p.panel_type);
        let mut parts = vec![
            "hjkl/click focus",
            "+/- zoom",
            "wheel/z time",
            "[/] hist",
            "space mark",
        ];
        if matches!(focused_type, Some(PanelType::Table)) {
            parts.push("s sort");
            parts.push("</> col");
        } else if matches!(focused_type, Some(PanelType::Row)) {
            parts.push("Enter fold");
        } else {
            parts.push("1-9 iso");
            parts.push("0 y-rst");
        }
        parts.push("T theme");
        parts.push("q quit");
        parts.join("  ")
    }

    /// Returns `true` when an interactive mouse drag gesture is currently active.
    #[must_use]
    pub fn is_dragging(&self) -> bool {
        self.drag_state.is_some()
    }

    /// Render the current session purely into a `ratatui::Buffer` and update cached hit geometry.
    pub fn render(&mut self, size: Size, theme: &Theme) -> Buffer {
        let zoom = match self.zoom_level {
            ZoomLevel::Wall => DashboardZoom::Wall,
            ZoomLevel::Grid => DashboardZoom::Grid,
            ZoomLevel::Panel => DashboardZoom::Panel,
            ZoomLevel::Point => DashboardZoom::Point,
        };
        let drag_selection = match self.drag_state {
            Some(DragState::TimeSelect {
                panel_id,
                start_x,
                current_x,
            }) => Some((panel_id, start_x, current_x)),
            _ => None,
        };
        let hints = self.active_key_hints();
        let input = DashboardRenderInput {
            dashboard: &self.dashboard,
            frames_by_panel: &self.panel_frames,
            errors_by_panel: &self.panel_errors,
            theme,
            size,
            time_range: self.time_range,
            now_ms: self.now_ms,
            data_updated_ms: self.data_updated_ms,
            stream_mode: self.stream_mode,
            focused_panel: self.focused_panel,
            marked_panels: &self.marked_panels,
            collapsed_rows: &self.collapsed_rows,
            scroll_y: self.scroll_y,
            crosshair_time_ms: self.crosshair_time_ms,
            hover_pos: self.hover_pos,
            hidden_series_by_panel: &self.hidden_series_by_panel,
            isolated_series_by_panel: &self.isolated_series_by_panel,
            key_hints: &hints,
            buffer_health: &self.buffer_health,
        };
        let opts = DashboardViewOptions {
            zoom,
            table_states: Some(&self.table_states_by_panel),
            y_scales: Some(&self.y_scales_by_panel),
            geo_viewports: Some(&self.geo_viewports_by_panel),
            drag_selection,
            tz_offset_secs: self.tz_offset_secs,
            tz_label: self.tz_label.as_deref(),
        };
        let out: DashboardRenderOutput = render_dashboard_view(&input, &opts);
        self.last_render = RenderMeta {
            viewport: size,
            panel_rects: out.panel_rects,
            panel_plot_areas: out.panel_plot_areas,
            panel_x_domains: out.panel_x_domains,
            panel_y_domains: out.panel_y_domains,
            panel_hits: out.panel_hits,
            chrome_hits: out.chrome_hits,
            total_content_height: out.total_content_height,
        };
        out.buffer
    }

    /// Execute one named `Command` against the session state.
    pub fn dispatch(&mut self, cmd: Command) -> CommandOutcome {
        self.command_log.push(cmd.method_name().to_owned());
        if self.command_log.len() > 256 {
            self.command_log.remove(0);
        }

        match cmd {
            Command::PanelFocus { panel_id } => {
                if self.dashboard.panels.iter().any(|p| p.id == panel_id) {
                    let changed = self.focused_panel != Some(panel_id);
                    self.focused_panel = Some(panel_id);
                    CommandOutcome::ok(changed)
                } else {
                    CommandOutcome::ok(false)
                }
            }
            Command::PanelFocusDir { dir } => {
                let changed = self.move_focus(dir);
                CommandOutcome::ok(changed)
            }
            Command::RowToggle { panel_id } => {
                if self.collapsed_rows.contains(&panel_id) {
                    self.collapsed_rows.remove(&panel_id);
                } else {
                    self.collapsed_rows.insert(panel_id);
                }
                CommandOutcome::ok(true)
            }
            Command::PanelZoom { level } => {
                let changed = self.zoom_level != level;
                self.zoom_level = level;
                if matches!(level, ZoomLevel::Panel | ZoomLevel::Point) {
                    self.scroll_y = 0;
                }
                CommandOutcome::ok(changed)
            }
            Command::PanelZoomIn => {
                let next = self.zoom_level.zoom_in();
                let changed = next != self.zoom_level;
                self.zoom_level = next;
                if matches!(next, ZoomLevel::Panel | ZoomLevel::Point) {
                    self.scroll_y = 0;
                }
                CommandOutcome::ok(changed)
            }
            Command::PanelZoomOut => {
                let next = self.zoom_level.zoom_out();
                let changed = next != self.zoom_level;
                self.zoom_level = next;
                CommandOutcome::ok(changed)
            }
            Command::PanelFullscreenToggle { panel_id } => {
                self.focused_panel = Some(panel_id);
                self.zoom_level = match self.zoom_level {
                    ZoomLevel::Panel | ZoomLevel::Point => ZoomLevel::Grid,
                    ZoomLevel::Wall | ZoomLevel::Grid => ZoomLevel::Panel,
                };
                self.scroll_y = 0;
                CommandOutcome::ok(true)
            }
            Command::PanelMarkToggle { panel_id } => {
                if self.marked_panels.contains(&panel_id) {
                    self.marked_panels.remove(&panel_id);
                } else {
                    self.marked_panels.insert(panel_id);
                }
                CommandOutcome::ok(true)
            }
            Command::SeriesIsolate { panel_id, series } => {
                let already = self
                    .isolated_series_by_panel
                    .get(&panel_id)
                    .is_some_and(|s| s == &series);
                if already {
                    self.isolated_series_by_panel.remove(&panel_id);
                } else {
                    self.isolated_series_by_panel.insert(panel_id, series);
                }
                CommandOutcome::ok(true)
            }
            Command::SeriesToggle { panel_id, series } => {
                // Clear isolation when explicitly toggling visibility of individual series.
                self.isolated_series_by_panel.remove(&panel_id);
                let set = self.hidden_series_by_panel.entry(panel_id).or_default();
                if set.contains(&series) {
                    set.remove(&series);
                } else {
                    set.insert(series);
                }
                CommandOutcome::ok(true)
            }
            Command::CrosshairMove { time_ms, hover_pos } => {
                let changed = self.crosshair_time_ms != time_ms || self.hover_pos != hover_pos;
                self.crosshair_time_ms = time_ms;
                self.hover_pos = hover_pos;
                CommandOutcome::ok(changed)
            }
            Command::TimeSet { from_ms, to_ms } => {
                let lo = from_ms.min(to_ms);
                let hi = from_ms.max(to_ms).max(lo.saturating_add(1_000));
                let next = TimeRange::new(lo, hi);
                self.push_time_range(next);
                CommandOutcome::ok(true)
            }
            Command::TimeZoom { factor, anchor_ms } => {
                let f = factor.clamp(0.1, 10.0);
                let cur = self.time_range;
                let dur = (cur.duration_ms().max(1_000)) as f64;
                let new_dur = (dur * f).clamp(10_000.0, 365.0 * 86_400_000.0);
                let anchor = anchor_ms
                    .unwrap_or_else(|| cur.from_ms + cur.duration_ms() / 2)
                    .clamp(cur.from_ms, cur.to_ms);
                let frac = ((anchor - cur.from_ms) as f64 / dur).clamp(0.0, 1.0);
                let new_from = anchor - (frac * new_dur).round() as i64;
                let new_to = new_from + new_dur.round() as i64;
                self.push_time_range(TimeRange::new(new_from, new_to));
                CommandOutcome::ok(true)
            }
            Command::TimePan { delta_fraction } => {
                let cur = self.time_range;
                let shift = ((cur.duration_ms().max(1_000) as f64) * delta_fraction).round() as i64;
                if shift == 0 {
                    return CommandOutcome::ok(false);
                }
                let next = TimeRange::new(
                    cur.from_ms.saturating_add(shift),
                    cur.to_ms.saturating_add(shift),
                );
                self.push_time_range(next);
                CommandOutcome::ok(true)
            }
            Command::TimeHistoryBack => {
                if self.time_history_idx > 0 {
                    self.time_history_idx -= 1;
                    if let Some(&tr) = self.time_history.get(self.time_history_idx) {
                        self.time_range = tr;
                        return CommandOutcome::ok(true);
                    }
                }
                CommandOutcome::ok(false)
            }
            Command::TimeHistoryForward => {
                if self.time_history_idx + 1 < self.time_history.len() {
                    self.time_history_idx += 1;
                    if let Some(&tr) = self.time_history.get(self.time_history_idx) {
                        self.time_range = tr;
                        return CommandOutcome::ok(true);
                    }
                }
                CommandOutcome::ok(false)
            }
            Command::YScaleZoom { panel_id, factor } => {
                let cur = self
                    .y_scales_by_panel
                    .get(&panel_id)
                    .copied()
                    .or_else(|| self.last_render.panel_y_domains.get(&panel_id).copied())
                    .unwrap_or((0.0, 100.0));
                let mid = (cur.0 + cur.1) * 0.5;
                let half = ((cur.1 - cur.0).abs() * 0.5 * factor.clamp(0.2, 5.0)).max(1e-3);
                let lo = if cur.0 >= 0.0 && mid - half < 0.0 {
                    0.0
                } else {
                    mid - half
                };
                self.y_scales_by_panel.insert(panel_id, (lo, mid + half));
                CommandOutcome::ok(true)
            }
            Command::YScaleReset { panel_id } => {
                let changed = self.y_scales_by_panel.remove(&panel_id).is_some();
                CommandOutcome::ok(changed)
            }
            Command::TableSort {
                panel_id,
                column_index,
            } => {
                let st = self.table_states_by_panel.entry(panel_id).or_default();
                if st.sort_col == Some(column_index) {
                    st.sort_desc = !st.sort_desc;
                } else {
                    st.sort_col = Some(column_index);
                    st.sort_desc = true;
                }
                CommandOutcome::ok(true)
            }
            Command::TableResize {
                panel_id,
                column_index,
                width,
            } => {
                let st = self.table_states_by_panel.entry(panel_id).or_default();
                st.col_widths.insert(column_index, width.clamp(4, 48));
                CommandOutcome::ok(true)
            }
            Command::TableScroll {
                panel_id,
                delta_row,
                delta_col,
            } => {
                let st = self.table_states_by_panel.entry(panel_id).or_default();
                st.scroll_row = (st.scroll_row as isize + delta_row as isize).max(0) as usize;
                st.scroll_col = (st.scroll_col as isize + delta_col as isize).max(0) as usize;
                CommandOutcome::ok(true)
            }
            Command::ViewScroll { delta_y } => {
                let grid_h = self.last_render.viewport.height.saturating_sub(3);
                let max_scroll = self.last_render.total_content_height.saturating_sub(grid_h);
                let next =
                    (i32::from(self.scroll_y) + delta_y).clamp(0, i32::from(max_scroll)) as u16;
                let changed = next != self.scroll_y;
                self.scroll_y = next;
                CommandOutcome::ok(changed)
            }
            Command::GeoViewportAdjust {
                panel_id,
                dlat,
                dlon,
                zoom_factor,
            } => {
                let vp = self.geo_viewports_by_panel.entry(panel_id).or_default();
                vp.center_lat = (vp.center_lat + dlat).clamp(-80.0, 80.0);
                vp.center_lon = (vp.center_lon + dlon).clamp(-180.0, 180.0);
                vp.zoom = (vp.zoom * zoom_factor).clamp(0.8, 32.0);
                CommandOutcome::ok(true)
            }
            Command::ThemeCycle => CommandOutcome {
                should_quit: false,
                changed: true,
                cycle_theme: true,
                status_note: None,
            },
            Command::Quit => CommandOutcome {
                should_quit: true,
                changed: false,
                cycle_theme: false,
                status_note: None,
            },
        }
    }

    fn push_time_range(&mut self, next: TimeRange) {
        if next == self.time_range {
            return;
        }
        self.time_history.truncate(self.time_history_idx + 1);
        self.time_history.push(next);
        if self.time_history.len() > 64 {
            self.time_history.remove(0);
        }
        self.time_history_idx = self.time_history.len().saturating_sub(1);
        self.time_range = next;
    }

    /// Translate a mouse event into named `Command`s and execute them immediately.
    pub fn handle_mouse(&mut self, ev: InputMouse, now_ms: u64) -> Vec<Command> {
        let mut emitted = Vec::new();

        match ev.kind {
            InputMouseKind::Moved => {
                if let Some((pid, t_ms)) = self.time_at_screen_pos(ev.col, ev.row) {
                    let _ = pid;
                    emitted.push(Command::CrosshairMove {
                        time_ms: Some(t_ms),
                        hover_pos: Some((ev.col, ev.row)),
                    });
                } else if self.crosshair_time_ms.is_some() || self.hover_pos.is_some() {
                    emitted.push(Command::CrosshairMove {
                        time_ms: None,
                        hover_pos: None,
                    });
                }
            }
            InputMouseKind::DownLeft => {
                let hit = self.hit_test_panel(ev.col, ev.row);
                let clicked_panel = hit.as_ref().map(|(pid, _)| *pid);

                // Detect double-click within 450 ms on the same cell neighborhood
                let is_double = self.last_click.is_some_and(|prev| {
                    now_ms.saturating_sub(prev.time_ms) <= 450
                        && prev.col.abs_diff(ev.col) <= 1
                        && prev.row.abs_diff(ev.row) <= 1
                        && prev.panel_id == clicked_panel
                });
                self.last_click = if is_double {
                    None
                } else {
                    Some(LastClick {
                        col: ev.col,
                        row: ev.row,
                        time_ms: now_ms,
                        panel_id: clicked_panel,
                    })
                };

                if let Some((pid, hr)) = hit {
                    emitted.push(Command::PanelFocus { panel_id: pid });

                    match hr.kind {
                        HitKind::RowToggle { panel_id } => {
                            emitted.push(Command::RowToggle { panel_id });
                        }
                        HitKind::TitleRail if is_double => {
                            emitted.push(Command::PanelFullscreenToggle { panel_id: pid });
                        }
                        HitKind::LegendSeries { series_name, .. } => {
                            if ev.modifiers.ctrl {
                                emitted.push(Command::SeriesToggle {
                                    panel_id: pid,
                                    series: series_name,
                                });
                            } else {
                                emitted.push(Command::SeriesIsolate {
                                    panel_id: pid,
                                    series: series_name,
                                });
                            }
                        }
                        HitKind::TableColEdge { column_index } => {
                            let initial_width =
                                self.table_header_width(pid, column_index).unwrap_or(10);
                            self.drag_state = Some(DragState::TableColResize {
                                panel_id: pid,
                                column_index,
                                start_x: ev.col,
                                initial_width,
                            });
                        }
                        HitKind::TableHeader { column_index, .. } => {
                            emitted.push(Command::TableSort {
                                panel_id: pid,
                                column_index,
                            });
                        }
                        HitKind::PlotArea if self.is_time_panel(pid) => {
                            if is_double {
                                let anchor =
                                    self.time_at_screen_pos(ev.col, ev.row).map(|(_, t)| t);
                                emitted.push(Command::TimeZoom {
                                    factor: 2.0,
                                    anchor_ms: anchor,
                                });
                            } else {
                                self.drag_state = Some(DragState::TimeSelect {
                                    panel_id: pid,
                                    start_x: ev.col,
                                    current_x: ev.col,
                                });
                            }
                        }
                        _ => {}
                    }
                }
            }
            InputMouseKind::DragLeft => match self.drag_state {
                Some(DragState::TimeSelect {
                    panel_id, start_x, ..
                }) => {
                    self.drag_state = Some(DragState::TimeSelect {
                        panel_id,
                        start_x,
                        current_x: ev.col,
                    });
                    if let Some((_, t_ms)) = self.time_at_screen_pos(ev.col, ev.row) {
                        emitted.push(Command::CrosshairMove {
                            time_ms: Some(t_ms),
                            hover_pos: Some((ev.col, ev.row)),
                        });
                    }
                }
                Some(DragState::TableColResize {
                    panel_id,
                    column_index,
                    start_x,
                    initial_width,
                }) => {
                    let delta = i32::from(ev.col) - i32::from(start_x);
                    let new_w = (i32::from(initial_width) + delta).clamp(4, 48) as u16;
                    emitted.push(Command::TableResize {
                        panel_id,
                        column_index,
                        width: new_w,
                    });
                }
                None => {}
            },
            InputMouseKind::UpLeft => {
                if let Some(drag) = self.drag_state.take() {
                    match drag {
                        DragState::TimeSelect {
                            panel_id,
                            start_x,
                            current_x,
                        } => {
                            let end_x = ev.col;
                            let final_x = if end_x != start_x { end_x } else { current_x };
                            if final_x.abs_diff(start_x) >= 2
                                && let (Some(t0), Some(t1)) = (
                                    self.map_col_to_time(panel_id, start_x),
                                    self.map_col_to_time(panel_id, final_x),
                                )
                            {
                                emitted.push(Command::TimeSet {
                                    from_ms: t0.min(t1),
                                    to_ms: t0.max(t1),
                                });
                            }
                        }
                        DragState::TableColResize {
                            panel_id,
                            column_index,
                            start_x,
                            initial_width,
                        } => {
                            let delta = i32::from(ev.col) - i32::from(start_x);
                            let new_w = (i32::from(initial_width) + delta).clamp(4, 48) as u16;
                            emitted.push(Command::TableResize {
                                panel_id,
                                column_index,
                                width: new_w,
                            });
                        }
                    }
                }
            }
            InputMouseKind::ScrollUp
            | InputMouseKind::ScrollDown
            | InputMouseKind::ScrollLeft
            | InputMouseKind::ScrollRight => {
                let is_up = matches!(ev.kind, InputMouseKind::ScrollUp);
                let is_horiz = matches!(
                    ev.kind,
                    InputMouseKind::ScrollLeft | InputMouseKind::ScrollRight
                );
                let hit = self.hit_test_panel(ev.col, ev.row);

                if ev.modifiers.shift || is_horiz {
                    let delta = if matches!(
                        ev.kind,
                        InputMouseKind::ScrollUp | InputMouseKind::ScrollLeft
                    ) {
                        -0.20
                    } else {
                        0.20
                    };
                    emitted.push(Command::TimePan {
                        delta_fraction: delta,
                    });
                } else if ev.modifiers.ctrl
                    && let Some((pid, _)) = hit
                {
                    emitted.push(Command::YScaleZoom {
                        panel_id: pid,
                        factor: if is_up { 0.75 } else { 1.33 },
                    });
                } else if let Some((_, t_ms)) = self.time_at_screen_pos(ev.col, ev.row) {
                    emitted.push(Command::TimeZoom {
                        factor: if is_up { 0.5 } else { 2.0 },
                        anchor_ms: Some(t_ms),
                    });
                } else if let Some((pid, _)) = hit
                    && self
                        .dashboard
                        .panels
                        .iter()
                        .any(|p| p.id == pid && p.panel_type == PanelType::Geomap)
                {
                    emitted.push(Command::GeoViewportAdjust {
                        panel_id: pid,
                        dlat: 0.0,
                        dlon: 0.0,
                        zoom_factor: if is_up { 1.5 } else { 0.67 },
                    });
                } else {
                    emitted.push(Command::ViewScroll {
                        delta_y: if is_up { -3 } else { 3 },
                    });
                }
            }
        }

        for cmd in &emitted {
            let _ = self.dispatch(cmd.clone());
        }
        emitted
    }

    /// Translate a keyboard event into the exact same named `Command`s and execute them.
    pub fn handle_key(&mut self, key: InputKey) -> Vec<Command> {
        let mut emitted = Vec::new();
        let focused = self.focused_panel;

        if key.modifiers.ctrl && matches!(key.code, InputKeyCode::Char('c' | 'C')) {
            emitted.push(Command::Quit);
        } else {
            match key.code {
                InputKeyCode::Char('q') => emitted.push(Command::Quit),
                InputKeyCode::Char('h') | InputKeyCode::Left => {
                    emitted.push(Command::PanelFocusDir {
                        dir: FocusDir::Left,
                    });
                }
                InputKeyCode::Char('l') | InputKeyCode::Right | InputKeyCode::Tab => {
                    emitted.push(Command::PanelFocusDir {
                        dir: FocusDir::Right,
                    });
                }
                InputKeyCode::Char('k') | InputKeyCode::Up | InputKeyCode::BackTab => {
                    emitted.push(Command::PanelFocusDir { dir: FocusDir::Up });
                }
                InputKeyCode::Char('j') | InputKeyCode::Down => {
                    emitted.push(Command::PanelFocusDir {
                        dir: FocusDir::Down,
                    });
                }
                InputKeyCode::Enter => {
                    if let Some(pid) = focused {
                        let is_row = self
                            .dashboard
                            .panels
                            .iter()
                            .any(|p| p.id == pid && p.panel_type == PanelType::Row);
                        if is_row {
                            emitted.push(Command::RowToggle { panel_id: pid });
                        } else {
                            emitted.push(Command::PanelFullscreenToggle { panel_id: pid });
                        }
                    }
                }
                InputKeyCode::Char('f') => {
                    if let Some(pid) = focused {
                        emitted.push(Command::PanelFullscreenToggle { panel_id: pid });
                    }
                }
                InputKeyCode::Char('+' | '=') => emitted.push(Command::PanelZoomIn),
                InputKeyCode::Char('-' | '_') => emitted.push(Command::PanelZoomOut),
                InputKeyCode::Esc => {
                    if matches!(self.zoom_level, ZoomLevel::Panel | ZoomLevel::Point) {
                        emitted.push(Command::PanelZoom {
                            level: ZoomLevel::Grid,
                        });
                    } else if self.crosshair_time_ms.is_some() {
                        emitted.push(Command::CrosshairMove {
                            time_ms: None,
                            hover_pos: None,
                        });
                    } else if let Some(pid) = focused
                        && self.isolated_series_by_panel.contains_key(&pid)
                    {
                        if let Some(s) = self.isolated_series_by_panel.get(&pid).cloned() {
                            emitted.push(Command::SeriesIsolate {
                                panel_id: pid,
                                series: s,
                            });
                        }
                    }
                }
                InputKeyCode::Char(' ') => {
                    if let Some(pid) = focused {
                        emitted.push(Command::PanelMarkToggle { panel_id: pid });
                    }
                }
                InputKeyCode::Char('z') => emitted.push(Command::TimeZoom {
                    factor: 0.5,
                    anchor_ms: self.crosshair_time_ms,
                }),
                InputKeyCode::Char('Z') | InputKeyCode::Backspace => {
                    emitted.push(Command::TimeZoom {
                        factor: 2.0,
                        anchor_ms: self.crosshair_time_ms,
                    });
                }
                InputKeyCode::Char('H') => emitted.push(Command::TimePan {
                    delta_fraction: -0.25,
                }),
                InputKeyCode::Char('L') => emitted.push(Command::TimePan {
                    delta_fraction: 0.25,
                }),
                InputKeyCode::Char('[') => emitted.push(Command::TimeHistoryBack),
                InputKeyCode::Char(']') => emitted.push(Command::TimeHistoryForward),
                InputKeyCode::Char('t') => {
                    // Keyboard paired action for time.set: reset to base range or zoom middle half.
                    if self.time_range != self.base_time_range {
                        emitted.push(Command::TimeSet {
                            from_ms: self.base_time_range.from_ms,
                            to_ms: self.base_time_range.to_ms,
                        });
                    } else {
                        let q = self.time_range.duration_ms() / 4;
                        emitted.push(Command::TimeSet {
                            from_ms: self.time_range.from_ms + q,
                            to_ms: self.time_range.to_ms - q,
                        });
                    }
                }
                InputKeyCode::Char('.') => {
                    let step = (self.time_range.duration_ms() / 20).max(1_000);
                    let cur = self.crosshair_time_ms.unwrap_or(self.time_range.from_ms);
                    let next = (cur + step).min(self.time_range.to_ms);
                    emitted.push(Command::CrosshairMove {
                        time_ms: Some(next),
                        hover_pos: None,
                    });
                }
                InputKeyCode::Char(',') => {
                    let step = (self.time_range.duration_ms() / 20).max(1_000);
                    let cur = self.crosshair_time_ms.unwrap_or(self.time_range.to_ms);
                    let next = (cur - step).max(self.time_range.from_ms);
                    emitted.push(Command::CrosshairMove {
                        time_ms: Some(next),
                        hover_pos: None,
                    });
                }
                InputKeyCode::Char('y') => {
                    if let Some(pid) = focused {
                        emitted.push(Command::YScaleZoom {
                            panel_id: pid,
                            factor: 0.75,
                        });
                    }
                }
                InputKeyCode::Char('Y') => {
                    if let Some(pid) = focused {
                        emitted.push(Command::YScaleZoom {
                            panel_id: pid,
                            factor: 1.33,
                        });
                    }
                }
                InputKeyCode::Char('0') => {
                    if let Some(pid) = focused {
                        emitted.push(Command::YScaleReset { panel_id: pid });
                    }
                }
                InputKeyCode::Char('s') => {
                    if let Some(pid) = focused {
                        let col_cnt = self.panel_field_count(pid).max(1);
                        let cur = self
                            .table_states_by_panel
                            .get(&pid)
                            .and_then(|t| t.sort_col)
                            .unwrap_or(0);
                        let next_col = (cur + 1) % col_cnt;
                        emitted.push(Command::TableSort {
                            panel_id: pid,
                            column_index: next_col,
                        });
                    }
                }
                InputKeyCode::Char('>' | '<') => {
                    if let Some(pid) = focused {
                        let col = self
                            .table_states_by_panel
                            .get(&pid)
                            .and_then(|t| t.sort_col)
                            .unwrap_or(0);
                        let cur_w = self
                            .table_states_by_panel
                            .get(&pid)
                            .and_then(|t| t.col_widths.get(&col).copied())
                            .or_else(|| self.table_header_width(pid, col))
                            .unwrap_or(12);
                        let next_w = if key.code == InputKeyCode::Char('>') {
                            cur_w.saturating_add(2).min(48)
                        } else {
                            cur_w.saturating_sub(2).max(4)
                        };
                        emitted.push(Command::TableResize {
                            panel_id: pid,
                            column_index: col,
                            width: next_w,
                        });
                    }
                }
                InputKeyCode::PageDown => emitted.push(Command::ViewScroll { delta_y: 8 }),
                InputKeyCode::PageUp => emitted.push(Command::ViewScroll { delta_y: -8 }),
                InputKeyCode::Char('T') => emitted.push(Command::ThemeCycle),
                InputKeyCode::Char(ch @ '1'..='9') => {
                    let idx = (ch as u8 - b'1') as usize;
                    if let Some(pid) = focused
                        && let Some(name) = self.nth_series_name(pid, idx)
                    {
                        emitted.push(Command::SeriesIsolate {
                            panel_id: pid,
                            series: name,
                        });
                    }
                }
                InputKeyCode::Char(ch) if "!@#$%^&*(".contains(ch) => {
                    if let Some(idx) = "!@#$%^&*(".find(ch)
                        && let Some(pid) = focused
                        && let Some(name) = self.nth_series_name(pid, idx)
                    {
                        emitted.push(Command::SeriesToggle {
                            panel_id: pid,
                            series: name,
                        });
                    }
                }
                _ => {}
            }
        }

        for cmd in &emitted {
            let _ = self.dispatch(cmd.clone());
        }
        emitted
    }

    fn hit_test_panel(&self, col: u16, row: u16) -> Option<(u32, HitRegion)> {
        self.last_render
            .panel_hits
            .iter()
            .rev()
            .find(|(_, hr)| {
                col >= hr.rect.left()
                    && col < hr.rect.right()
                    && row >= hr.rect.top()
                    && row < hr.rect.bottom()
            })
            .cloned()
    }

    fn is_time_panel(&self, panel_id: u32) -> bool {
        self.dashboard.panels.iter().any(|p| {
            p.id == panel_id
                && matches!(
                    p.panel_type,
                    PanelType::Timeseries
                        | PanelType::StateTimeline
                        | PanelType::StatusHistory
                        | PanelType::Heatmap
                )
        })
    }

    fn time_at_screen_pos(&self, col: u16, row: u16) -> Option<(u32, i64)> {
        for (&pid, &pa) in &self.last_render.panel_plot_areas {
            if !self.is_time_panel(pid) {
                continue;
            }
            if col >= pa.left() && col < pa.right() && row >= pa.top() && row < pa.bottom() {
                if let Some(t) = self.map_col_to_time(pid, col) {
                    return Some((pid, t));
                }
            }
        }
        None
    }

    fn map_col_to_time(&self, panel_id: u32, col: u16) -> Option<i64> {
        let pa = self.last_render.panel_plot_areas.get(&panel_id)?;
        let (x_min, x_max) = self
            .last_render
            .panel_x_domains
            .get(&panel_id)
            .copied()
            .unwrap_or((self.time_range.from_ms as f64, self.time_range.to_ms as f64));
        if pa.width == 0 || x_max <= x_min {
            return None;
        }
        let clamped_x = col.clamp(pa.left(), pa.right().saturating_sub(1));
        let frac = f64::from(clamped_x.saturating_sub(pa.left()))
            / f64::from(pa.width.saturating_sub(1).max(1));
        Some((x_min + frac * (x_max - x_min)).round() as i64)
    }

    fn table_header_width(&self, panel_id: u32, column_index: usize) -> Option<u16> {
        self.last_render.panel_hits.iter().find_map(|(pid, hr)| {
            if *pid == panel_id
                && matches!(
                    hr.kind,
                    HitKind::TableHeader {
                        column_index: ci,
                        ..
                    } if ci == column_index
                )
            {
                Some(hr.rect.width)
            } else {
                None
            }
        })
    }

    fn panel_field_count(&self, panel_id: u32) -> usize {
        self.panel_frames
            .get(&panel_id)
            .and_then(|v| v.first())
            .map_or(0, |f| f.fields.len())
    }

    fn nth_series_name(&self, panel_id: u32, index: usize) -> Option<String> {
        let frames = self.panel_frames.get(&panel_id)?;
        let mut seen = 0usize;
        for f in frames {
            for field in &f.fields {
                if field.kind() == FieldKind::Time {
                    continue;
                }
                if seen == index {
                    return Some(field.display_name(f.name.as_deref()));
                }
                seen += 1;
            }
        }
        None
    }

    fn move_focus(&mut self, dir: FocusDir) -> bool {
        let panels = &self.dashboard.panels;
        if panels.is_empty() {
            return false;
        }
        let cur_idx = self
            .focused_panel
            .and_then(|id| panels.iter().position(|p| p.id == id))
            .unwrap_or(0);
        let next_idx = match dir {
            FocusDir::Right | FocusDir::Down => (cur_idx + 1) % panels.len(),
            FocusDir::Left | FocusDir::Up => {
                if cur_idx == 0 {
                    panels.len() - 1
                } else {
                    cur_idx - 1
                }
            }
        };
        if let Some(p) = panels.get(next_idx) {
            self.focused_panel = Some(p.id);
            return true;
        }
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::command::InputModifiers;
    use tuifana_source::demo::{demo_dashboard, demo_time_range, query_demo_panel};

    fn make_demo_session() -> SessionState {
        let dash = demo_dashboard();
        let range = demo_time_range();
        let mut session = SessionState::new(dash.clone(), range);
        for p in &dash.panels {
            session
                .panel_frames
                .insert(p.id, query_demo_panel(p, range));
        }
        session
    }

    #[test]
    fn mouse_gestures_and_paired_keys_execute_named_commands() {
        let mut s = make_demo_session();
        let theme = Theme::kaamos();
        let _ = s.render(Size::new(120, 60), &theme);

        // 1. Click row header -> row.toggle
        let row_hit = s
            .last_render
            .panel_hits
            .iter()
            .find(|(_, h)| matches!(h.kind, HitKind::RowToggle { .. }))
            .cloned()
            .expect("row toggle hit region");
        let cmds = s.handle_mouse(
            InputMouse {
                kind: InputMouseKind::DownLeft,
                col: row_hit.1.rect.x + 1,
                row: row_hit.1.rect.y,
                modifiers: InputModifiers::default(),
            },
            100,
        );
        assert!(cmds.iter().any(|c| matches!(c, Command::RowToggle { .. })));
        assert!(s.collapsed_rows.contains(&row_hit.0));
        // Unfold again so panels underneath stay visible
        let _ = s.handle_mouse(
            InputMouse {
                kind: InputMouseKind::DownLeft,
                col: row_hit.1.rect.x + 1,
                row: row_hit.1.rect.y,
                modifiers: InputModifiers::default(),
            },
            700,
        );
        assert!(!s.collapsed_rows.contains(&row_hit.0));
        let _ = s.render(Size::new(120, 60), &theme);

        // 2. Click legend entry -> isolate; Ctrl-click -> toggle
        let leg_hit = s
            .last_render
            .panel_hits
            .iter()
            .find(|(_, h)| matches!(h.kind, HitKind::LegendSeries { .. }))
            .cloned()
            .expect("legend series hit region");
        let cmds = s.handle_mouse(
            InputMouse {
                kind: InputMouseKind::DownLeft,
                col: leg_hit.1.rect.x,
                row: leg_hit.1.rect.y,
                modifiers: InputModifiers::default(),
            },
            1200,
        );
        assert!(
            cmds.iter()
                .any(|c| matches!(c, Command::SeriesIsolate { .. }))
        );
        assert!(s.isolated_series_by_panel.contains_key(&leg_hit.0));

        let cmds = s.handle_mouse(
            InputMouse {
                kind: InputMouseKind::DownLeft,
                col: leg_hit.1.rect.x,
                row: leg_hit.1.rect.y,
                modifiers: InputModifiers {
                    ctrl: true,
                    ..InputModifiers::default()
                },
            },
            1800,
        );
        assert!(
            cmds.iter()
                .any(|c| matches!(c, Command::SeriesToggle { .. }))
        );
        assert!(!s.hidden_series_by_panel.get(&leg_hit.0).unwrap().is_empty());

        // 3. Hover over timeseries plot -> shared crosshair_time_ms
        let ts_plot = *s
            .last_render
            .panel_plot_areas
            .get(&1)
            .expect("timeseries plot area");
        let _ = s.handle_mouse(
            InputMouse {
                kind: InputMouseKind::Moved,
                col: ts_plot.x + ts_plot.width / 2,
                row: ts_plot.y + 2,
                modifiers: InputModifiers::default(),
            },
            2000,
        );
        assert!(s.crosshair_time_ms.is_some());

        // 4. Drag across plot -> time.set (narrower time range) & '[' undoes it
        let orig_dur = s.time_range.duration_ms();
        let _ = s.handle_mouse(
            InputMouse {
                kind: InputMouseKind::DownLeft,
                col: ts_plot.x + 4,
                row: ts_plot.y + 2,
                modifiers: InputModifiers::default(),
            },
            2500,
        );
        let _ = s.handle_mouse(
            InputMouse {
                kind: InputMouseKind::DragLeft,
                col: ts_plot.x + 24,
                row: ts_plot.y + 2,
                modifiers: InputModifiers::default(),
            },
            2600,
        );
        let _ = s.handle_mouse(
            InputMouse {
                kind: InputMouseKind::UpLeft,
                col: ts_plot.x + 24,
                row: ts_plot.y + 2,
                modifiers: InputModifiers::default(),
            },
            2700,
        );
        assert!(s.time_range.duration_ms() < orig_dur);
        let _ = s.handle_key(InputKey {
            code: InputKeyCode::Char('['),
            modifiers: InputModifiers::default(),
        });
        assert_eq!(s.time_range.duration_ms(), orig_dur);

        // 5. Wheel zoom & shift-wheel pan & double-click plot zoom out
        let _ = s.handle_mouse(
            InputMouse {
                kind: InputMouseKind::ScrollUp,
                col: ts_plot.x + ts_plot.width / 2,
                row: ts_plot.y + 2,
                modifiers: InputModifiers::default(),
            },
            3000,
        );
        assert!(s.time_range.duration_ms() < orig_dur);
        let before_pan = s.time_range.from_ms;
        let _ = s.handle_mouse(
            InputMouse {
                kind: InputMouseKind::ScrollDown,
                col: ts_plot.x + ts_plot.width / 2,
                row: ts_plot.y + 2,
                modifiers: InputModifiers {
                    shift: true,
                    ..InputModifiers::default()
                },
            },
            3100,
        );
        assert!(s.time_range.from_ms > before_pan);
        let before_dbl = s.time_range.duration_ms();
        let _ = s.handle_mouse(
            InputMouse {
                kind: InputMouseKind::DownLeft,
                col: ts_plot.x + 10,
                row: ts_plot.y + 2,
                modifiers: InputModifiers::default(),
            },
            4000,
        );
        let _ = s.handle_mouse(
            InputMouse {
                kind: InputMouseKind::DownLeft,
                col: ts_plot.x + 10,
                row: ts_plot.y + 2,
                modifiers: InputModifiers::default(),
            },
            4150,
        );
        assert!(s.time_range.duration_ms() > before_dbl);

        // 6. Double-click title -> fullscreen Panel zoom
        let title_hit = s
            .last_render
            .panel_hits
            .iter()
            .find(|(pid, h)| *pid == 1 && matches!(h.kind, HitKind::TitleRail))
            .cloned()
            .expect("title rail hit region");
        let _ = s.handle_mouse(
            InputMouse {
                kind: InputMouseKind::DownLeft,
                col: title_hit.1.rect.x + 2,
                row: title_hit.1.rect.y,
                modifiers: InputModifiers::default(),
            },
            5000,
        );
        let _ = s.handle_mouse(
            InputMouse {
                kind: InputMouseKind::DownLeft,
                col: title_hit.1.rect.x + 2,
                row: title_hit.1.rect.y,
                modifiers: InputModifiers::default(),
            },
            5120,
        );
        assert_eq!(s.zoom_level, ZoomLevel::Panel);
        let _ = s.render(Size::new(120, 40), &theme);

        // Return to Grid and scroll down to test Table header click sort & edge drag resize
        let _ = s.dispatch(Command::PanelZoom {
            level: ZoomLevel::Grid,
        });
        let _ = s.render(Size::new(120, 80), &theme);
        let hdr_hit = s
            .last_render
            .panel_hits
            .iter()
            .find(|(_, h)| matches!(h.kind, HitKind::TableHeader { .. }))
            .cloned()
            .expect("table header hit region");
        let _ = s.handle_mouse(
            InputMouse {
                kind: InputMouseKind::DownLeft,
                col: hdr_hit.1.rect.x + 1,
                row: hdr_hit.1.rect.y,
                modifiers: InputModifiers::default(),
            },
            6000,
        );
        assert!(
            s.table_states_by_panel
                .get(&hdr_hit.0)
                .unwrap()
                .sort_col
                .is_some()
        );

        let edge_hit = s
            .last_render
            .panel_hits
            .iter()
            .find(|(_, h)| matches!(h.kind, HitKind::TableColEdge { .. }))
            .cloned()
            .expect("table col edge hit region");
        let _ = s.handle_mouse(
            InputMouse {
                kind: InputMouseKind::DownLeft,
                col: edge_hit.1.rect.x,
                row: edge_hit.1.rect.y,
                modifiers: InputModifiers::default(),
            },
            6500,
        );
        let _ = s.handle_mouse(
            InputMouse {
                kind: InputMouseKind::DragLeft,
                col: edge_hit.1.rect.x + 5,
                row: edge_hit.1.rect.y,
                modifiers: InputModifiers::default(),
            },
            6600,
        );
        let _ = s.handle_mouse(
            InputMouse {
                kind: InputMouseKind::UpLeft,
                col: edge_hit.1.rect.x + 5,
                row: edge_hit.1.rect.y,
                modifiers: InputModifiers::default(),
            },
            6700,
        );
        assert!(
            !s.table_states_by_panel
                .get(&edge_hit.0)
                .unwrap()
                .col_widths
                .is_empty()
        );
    }
}
