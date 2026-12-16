//! Named command bus and terminal-independent key/mouse input types.
//!
//! Principle 3 (DESIGN.md): every key press and mouse gesture maps to a named
//! command available identically over the agent socket and MCP bridge.

use crate::ZoomLevel;
use serde::{Deserialize, Serialize};

/// Cardinal direction for keyboard focus navigation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum FocusDir {
    Left,
    Right,
    Up,
    Down,
}

/// Every user and agent action in TUIFANA expressed as a single serializable command.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "method", content = "params")]
pub enum Command {
    #[serde(rename = "panel.focus")]
    PanelFocus { panel_id: u32 },
    #[serde(rename = "panel.focus_dir")]
    PanelFocusDir { dir: FocusDir },
    #[serde(rename = "row.toggle")]
    RowToggle { panel_id: u32 },
    #[serde(rename = "panel.zoom")]
    PanelZoom { level: ZoomLevel },
    #[serde(rename = "panel.zoom_in")]
    PanelZoomIn,
    #[serde(rename = "panel.zoom_out")]
    PanelZoomOut,
    #[serde(rename = "panel.fullscreen_toggle")]
    PanelFullscreenToggle { panel_id: u32 },
    #[serde(rename = "panel.mark")]
    PanelMarkToggle { panel_id: u32 },
    #[serde(rename = "series.isolate")]
    SeriesIsolate { panel_id: u32, series: String },
    #[serde(rename = "series.toggle")]
    SeriesToggle { panel_id: u32, series: String },
    #[serde(rename = "crosshair.move")]
    CrosshairMove {
        time_ms: Option<i64>,
        hover_pos: Option<(u16, u16)>,
    },
    #[serde(rename = "time.set")]
    TimeSet { from_ms: i64, to_ms: i64 },
    #[serde(rename = "time.zoom")]
    TimeZoom {
        /// Factor < 1.0 zooms in; > 1.0 zooms out.
        factor: f64,
        anchor_ms: Option<i64>,
    },
    #[serde(rename = "time.pan")]
    TimePan {
        /// Signed fraction of current duration (-0.25 pans earlier, +0.25 pans later).
        delta_fraction: f64,
    },
    #[serde(rename = "time.history_back")]
    TimeHistoryBack,
    #[serde(rename = "time.history_forward")]
    TimeHistoryForward,
    #[serde(rename = "y.scale")]
    YScaleZoom { panel_id: u32, factor: f64 },
    #[serde(rename = "y.reset")]
    YScaleReset { panel_id: u32 },
    #[serde(rename = "table.sort")]
    TableSort { panel_id: u32, column_index: usize },
    #[serde(rename = "table.resize")]
    TableResize {
        panel_id: u32,
        column_index: usize,
        width: u16,
    },
    #[serde(rename = "table.scroll")]
    TableScroll {
        panel_id: u32,
        delta_row: i32,
        delta_col: i32,
    },
    #[serde(rename = "view.scroll")]
    ViewScroll { delta_y: i32 },
    #[serde(rename = "geo.viewport")]
    GeoViewportAdjust {
        panel_id: u32,
        dlat: f64,
        dlon: f64,
        zoom_factor: f64,
    },
    #[serde(rename = "theme.cycle")]
    ThemeCycle,
    #[serde(rename = "session.quit")]
    Quit,
}

impl Command {
    /// Canonical dot-separated method name used in logs, traces, and the agent socket.
    #[must_use]
    pub const fn method_name(&self) -> &'static str {
        match self {
            Self::PanelFocus { .. } => "panel.focus",
            Self::PanelFocusDir { .. } => "panel.focus_dir",
            Self::RowToggle { .. } => "row.toggle",
            Self::PanelZoom { .. } => "panel.zoom",
            Self::PanelZoomIn => "panel.zoom_in",
            Self::PanelZoomOut => "panel.zoom_out",
            Self::PanelFullscreenToggle { .. } => "panel.fullscreen_toggle",
            Self::PanelMarkToggle { .. } => "panel.mark",
            Self::SeriesIsolate { .. } => "series.isolate",
            Self::SeriesToggle { .. } => "series.toggle",
            Self::CrosshairMove { .. } => "crosshair.move",
            Self::TimeSet { .. } => "time.set",
            Self::TimeZoom { .. } => "time.zoom",
            Self::TimePan { .. } => "time.pan",
            Self::TimeHistoryBack => "time.history_back",
            Self::TimeHistoryForward => "time.history_forward",
            Self::YScaleZoom { .. } => "y.scale",
            Self::YScaleReset { .. } => "y.reset",
            Self::TableSort { .. } => "table.sort",
            Self::TableResize { .. } => "table.resize",
            Self::TableScroll { .. } => "table.scroll",
            Self::ViewScroll { .. } => "view.scroll",
            Self::GeoViewportAdjust { .. } => "geo.viewport",
            Self::ThemeCycle => "theme.cycle",
            Self::Quit => "session.quit",
        }
    }
}

/// Machine-readable command catalog entry (exposed by `schema`).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CommandDescriptor {
    pub method: &'static str,
    pub surface: &'static str,
    pub key: &'static str,
    pub mouse: &'static str,
    pub summary: &'static str,
}

/// Complete schema of all interactive commands (shared by UI and agent socket).
#[must_use]
pub fn command_schema() -> Vec<CommandDescriptor> {
    vec![
        CommandDescriptor {
            method: "panel.focus",
            surface: "act",
            key: "h/j/k/l or arrows",
            mouse: "click panel",
            summary: "Focus a panel",
        },
        CommandDescriptor {
            method: "row.toggle",
            surface: "act",
            key: "Enter on row",
            mouse: "click row",
            summary: "Fold or expand a dashboard row",
        },
        CommandDescriptor {
            method: "panel.fullscreen_toggle",
            surface: "act",
            key: "f or Enter",
            mouse: "double-click title",
            summary: "Toggle full-screen panel zoom",
        },
        CommandDescriptor {
            method: "panel.zoom",
            surface: "act",
            key: "+ / -",
            mouse: "double-click title",
            summary: "Move through Wall, Grid, Panel, Point zoom levels",
        },
        CommandDescriptor {
            method: "panel.mark",
            surface: "act",
            key: "Space",
            mouse: "—",
            summary: "Mark or unmark focused panel for combined lenses",
        },
        CommandDescriptor {
            method: "series.isolate",
            surface: "act",
            key: "1..9",
            mouse: "click legend entry",
            summary: "Isolate a single series cleanly",
        },
        CommandDescriptor {
            method: "series.toggle",
            surface: "act",
            key: "Shift+1..9",
            mouse: "ctrl-click legend entry",
            summary: "Toggle visibility of one series",
        },
        CommandDescriptor {
            method: "crosshair.move",
            surface: "act",
            key: ". / ,",
            mouse: "hover time plot",
            summary: "Move shared crosshair and tooltip across all time panels",
        },
        CommandDescriptor {
            method: "time.set",
            surface: "act",
            key: "t",
            mouse: "drag across time plot",
            summary: "Set an explicit time range",
        },
        CommandDescriptor {
            method: "time.zoom",
            surface: "act",
            key: "z / Z / Backspace",
            mouse: "wheel or double-click plot",
            summary: "Zoom time range around cursor or zoom out",
        },
        CommandDescriptor {
            method: "time.pan",
            surface: "act",
            key: "H / L",
            mouse: "shift-wheel",
            summary: "Pan time window earlier or later",
        },
        CommandDescriptor {
            method: "time.history_back",
            surface: "act",
            key: "[",
            mouse: "—",
            summary: "Step back in time zoom history",
        },
        CommandDescriptor {
            method: "time.history_forward",
            surface: "act",
            key: "]",
            mouse: "—",
            summary: "Step forward in time zoom history",
        },
        CommandDescriptor {
            method: "y.scale",
            surface: "act",
            key: "y / Y",
            mouse: "ctrl-wheel on Y axis",
            summary: "Scale Y axis domain around center",
        },
        CommandDescriptor {
            method: "y.reset",
            surface: "act",
            key: "0",
            mouse: "—",
            summary: "Reset Y axis scale override to automatic",
        },
        CommandDescriptor {
            method: "table.sort",
            surface: "act",
            key: "s",
            mouse: "click table header",
            summary: "Sort table by column ascending/descending",
        },
        CommandDescriptor {
            method: "table.resize",
            surface: "act",
            key: "< / >",
            mouse: "drag table column edge",
            summary: "Resize table column width",
        },
        CommandDescriptor {
            method: "view.scroll",
            surface: "act",
            key: "PageUp / PageDown",
            mouse: "wheel outside plot",
            summary: "Scroll dashboard viewport vertically",
        },
        CommandDescriptor {
            method: "theme.cycle",
            surface: "act",
            key: "T",
            mouse: "—",
            summary: "Cycle Kaamos, Paper, and Mono themes",
        },
        CommandDescriptor {
            method: "session.quit",
            surface: "act",
            key: "q / Ctrl-C",
            mouse: "—",
            summary: "Exit TUIFANA and restore terminal",
        },
    ]
}

/// Terminal-independent key modifiers.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct InputModifiers {
    pub ctrl: bool,
    pub shift: bool,
    pub alt: bool,
}

/// Terminal-independent key event translated from `crossterm` in the binary crate.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InputKeyCode {
    Char(char),
    Enter,
    Esc,
    Backspace,
    Left,
    Right,
    Up,
    Down,
    PageUp,
    PageDown,
    Tab,
    BackTab,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct InputKey {
    pub code: InputKeyCode,
    pub modifiers: InputModifiers,
}

/// Terminal-independent mouse event translated from `crossterm` in the binary crate.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InputMouseKind {
    DownLeft,
    DragLeft,
    UpLeft,
    Moved,
    ScrollUp,
    ScrollDown,
    ScrollLeft,
    ScrollRight,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct InputMouse {
    pub kind: InputMouseKind,
    pub col: u16,
    pub row: u16,
    pub modifiers: InputModifiers,
}

/// Outcome of dispatching a single `Command` into `SessionState`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommandOutcome {
    pub should_quit: bool,
    pub changed: bool,
    pub cycle_theme: bool,
    pub status_note: Option<String>,
}

impl CommandOutcome {
    #[must_use]
    pub const fn ok(changed: bool) -> Self {
        Self {
            should_quit: false,
            changed,
            cycle_theme: false,
            status_note: None,
        }
    }
}
