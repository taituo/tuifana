//! `tuifana-core` — session state, compact ID space (`d1`, `d1:p4`, `l2`),
//! zoom levels, command bus, scheduler, and lenses.
//!
//! Rule: no terminal dependencies.

use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use tuifana_frame::DataFrame;
use tuifana_model::{Dashboard, Panel, TimeRange};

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

/// Core session state holding loaded dashboard, active range, focus, and cached frames.
#[derive(Debug, Clone)]
pub struct SessionState {
    pub dashboard_id: DashboardId,
    pub dashboard: Dashboard,
    pub time_range: TimeRange,
    pub zoom_level: ZoomLevel,
    pub focused_panel: Option<u32>,
    pub marked_panels: BTreeSet<u32>,
    pub panel_frames: BTreeMap<u32, Vec<DataFrame>>,
}

impl SessionState {
    #[must_use]
    pub fn new(dashboard: Dashboard, time_range: TimeRange) -> Self {
        let focused_panel = dashboard.panels.first().map(|p| p.id);
        Self {
            dashboard_id: DashboardId(1),
            dashboard,
            time_range,
            zoom_level: ZoomLevel::Grid,
            focused_panel,
            marked_panels: BTreeSet::new(),
            panel_frames: BTreeMap::new(),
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
}
