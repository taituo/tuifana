//! `tuifana-render` — pure panel rendering engine.
//!
//! Rule: pure, no IO, no clock reads.
//! Contract: `(panel, frames, theme, size, context) -> (ratatui::Buffer, Vec<HitRegion>, metadata)`.

pub mod axis;
pub mod big_digits;
pub mod canvas;
pub mod chart;
pub mod chrome;
pub mod dashboard;
pub mod geodata;
pub mod output;
pub mod panels;
pub mod svg;
pub mod text;
pub mod theme;
pub mod work_board;

pub use dashboard::{
    DashboardRenderInput, DashboardRenderOutput, DashboardViewOptions, DashboardZoom, PanelSlot,
    layout_dashboard_grid, render_dashboard, render_dashboard_view,
};
pub use output::{
    GeoViewport, HitKind, HitRegion, PanelRenderInput, PanelRenderOutput, RenderContext, SizeClass,
    StreamMode, TableViewState, blit_buffer, buffer_to_ansi, buffer_to_plain_text,
};
pub use svg::buffer_to_svg;
pub use theme::{ColorMode, Theme, ThemeName};

/// Primary pure entry point: render one Grafana panel into a `ratatui::Buffer`
/// and its panel-local `HitRegion`s.
#[must_use]
pub fn render_panel(input: &PanelRenderInput<'_>) -> PanelRenderOutput {
    panels::dispatch_panel(input)
}
