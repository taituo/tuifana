//! `tuifana-core` — session state, compact ID space (`d1`, `d1:p4`, `l2`),
//! zoom levels, named command bus, scheduler, and lenses.
//!
//! Rule: no terminal dependencies.

pub mod command;
pub mod session;

pub use command::{
    Command, CommandDescriptor, CommandOutcome, FocusDir, InputKey, InputKeyCode, InputModifiers,
    InputMouse, InputMouseKind, command_schema,
};
pub use session::{RenderMeta, SessionState};

use serde::{Deserialize, Serialize};
use std::fmt;

/// Short dashboard identifier (`d1`, `d2`, ...).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct DashboardId(pub u32);

impl fmt::Display for DashboardId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "d{}", self.0)
    }
}

/// Short panel identifier (`d1:p4`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct PanelId {
    pub dashboard: DashboardId,
    pub panel: u32,
}

impl fmt::Display for PanelId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}:p{}", self.dashboard, self.panel)
    }
}

/// Short lens identifier (`l1`, `l2`, ...).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct LensId(pub u32);

impl fmt::Display for LensId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "l{}", self.0)
    }
}

/// Four spatial zoom levels defined in DESIGN.md.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ZoomLevel {
    Wall,
    #[default]
    Grid,
    Panel,
    Point,
}

impl ZoomLevel {
    #[must_use]
    pub const fn zoom_in(self) -> Self {
        match self {
            Self::Wall => Self::Grid,
            Self::Grid => Self::Panel,
            Self::Panel | Self::Point => Self::Point,
        }
    }

    #[must_use]
    pub const fn zoom_out(self) -> Self {
        match self {
            Self::Wall | Self::Grid => Self::Wall,
            Self::Panel => Self::Grid,
            Self::Point => Self::Panel,
        }
    }
}
