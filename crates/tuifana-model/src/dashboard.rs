//! Unified Grafana dashboard model supporting classic schema and Grafana v2 schema.

use crate::field_config::FieldConfigSource;
use crate::sanitize::sanitize_terminal_text;
use crate::time::RawTimeRange;
use crate::units::is_known_unit;
use crate::variables::{TemplateVariable, VariableOption, VariableType};
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// A parsed Grafana dashboard ready for scheduling and rendering.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Dashboard {
    pub uid: String,
    pub title: String,
    pub tags: Vec<String>,
    pub timezone: String,
    pub refresh: Option<String>,
    pub time: RawTimeRange,
    pub variables: Vec<TemplateVariable>,
    pub panels: Vec<Panel>,
    pub annotations: Vec<Annotation>,
    pub links: Vec<DataLink>,
    pub schema_version: u32,
}

impl Default for Dashboard {
    fn default() -> Self {
        Self {
            uid: "untitled".to_owned(),
            title: "Untitled Dashboard".to_owned(),
            tags: Vec::new(),
            timezone: "utc".to_owned(),
            refresh: None,
            time: RawTimeRange::default(),
            variables: Vec::new(),
            panels: Vec::new(),
            annotations: Vec::new(),
            links: Vec::new(),
            schema_version: 39,
        }
    }
}

/// Every Grafana panel visualization type recognized by TUIFANA.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum PanelType {
    Timeseries,
    Stat,
    Gauge,
    BarGauge,
    StateTimeline,
    StatusHistory,
    Table,
    PieChart,
    BarChart,
    Text,
    Row,
    Heatmap,
    Histogram,
    Geomap,
    Logs,
    AlertList,
    DashList,
    News,
    AnnoList,
    NodeGraph,
    FlameGraph,
    Candlestick,
    Trend,
    XyChart,
    Canvas,
    Unknown(String),
}

impl PanelType {
    #[must_use]
    pub fn from_grafana_type(raw: &str) -> Self {
        match raw.trim() {
            "timeseries" | "graph" => Self::Timeseries,
            "stat" | "singlestat" => Self::Stat,
            "gauge" => Self::Gauge,
            "bargauge" => Self::BarGauge,
            "state-timeline" => Self::StateTimeline,
            "status-history" => Self::StatusHistory,
            "table" | "table-old" => Self::Table,
            "piechart" => Self::PieChart,
            "barchart" => Self::BarChart,
            "text" => Self::Text,
            "row" => Self::Row,
            "heatmap" => Self::Heatmap,
            "histogram" => Self::Histogram,
            "geomap" => Self::Geomap,
            "logs" => Self::Logs,
            "alertlist" => Self::AlertList,
            "dashlist" => Self::DashList,
            "news" => Self::News,
            "annolist" => Self::AnnoList,
            "nodeGraph" => Self::NodeGraph,
            "flamegraph" => Self::FlameGraph,
            "candlestick" => Self::Candlestick,
            "trend" => Self::Trend,
            "xychart" => Self::XyChart,
            "canvas" => Self::Canvas,
            other => Self::Unknown(other.to_owned()),
        }
    }

    #[must_use]
    pub fn as_str(&self) -> &str {
        match self {
            Self::Timeseries => "timeseries",
            Self::Stat => "stat",
            Self::Gauge => "gauge",
            Self::BarGauge => "bargauge",
            Self::StateTimeline => "state-timeline",
            Self::StatusHistory => "status-history",
            Self::Table => "table",
            Self::PieChart => "piechart",
            Self::BarChart => "barchart",
            Self::Text => "text",
            Self::Row => "row",
            Self::Heatmap => "heatmap",
            Self::Histogram => "histogram",
            Self::Geomap => "geomap",
            Self::Logs => "logs",
            Self::AlertList => "alertlist",
            Self::DashList => "dashlist",
            Self::News => "news",
            Self::AnnoList => "annolist",
            Self::NodeGraph => "nodeGraph",
            Self::FlameGraph => "flamegraph",
            Self::Candlestick => "candlestick",
            Self::Trend => "trend",
            Self::XyChart => "xychart",
            Self::Canvas => "canvas",
            Self::Unknown(s) => s.as_str(),
        }
    }
}

/// Panel placement in Grafana's 24-column logical grid.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct GridPos {
    pub x: u16,
    pub y: u16,
    pub w: u16,
    pub h: u16,
}

impl Default for GridPos {
    fn default() -> Self {
        Self {
            x: 0,
            y: 0,
            w: 12,
            h: 8,
        }
    }
}

/// Datasource reference attached to a panel or query target.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct DatasourceRef {
    #[serde(rename = "type", default)]
    pub kind: Option<String>,
    #[serde(default)]
    pub uid: Option<String>,
}

/// Query target attached to a panel.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct QueryTarget {
    pub ref_id: String,
    pub datasource: Option<DatasourceRef>,
    pub expr: Option<String>,
    pub legend_format: Option<String>,
    pub interval: Option<String>,
    pub hide: bool,
    pub raw: Value,
}

/// Grafana panel transformation specification.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TransformationSpec {
    pub id: String,
    #[serde(default)]
    pub options: Value,
    #[serde(default)]
    pub disabled: bool,
}

/// Data link or drilldown definition.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DataLink {
    pub title: String,
    pub url: String,
    #[serde(default)]
    pub target_blank: bool,
}

/// Explicit notice for unsupported options, transforms, units, or panel types (Principle 2).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UnsupportedNotice {
    pub category: String,
    pub name: String,
    pub detail: String,
}

/// Time-stamped annotation event rendered on time panels.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Annotation {
    pub time_ms: i64,
    pub time_end_ms: Option<i64>,
    pub title: String,
    pub text: String,
    pub tags: Vec<String>,
    pub color: Option<String>,
}

/// Legend options shared by timeseries, piechart, barchart, etc.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LegendOptions {
    #[serde(default = "default_show_legend")]
    pub show_legend: bool,
    #[serde(default)]
    pub display_mode: LegendDisplayMode,
    #[serde(default)]
    pub placement: LegendPlacement,
    #[serde(default)]
    pub calcs: Vec<String>,
}

const fn default_show_legend() -> bool {
    true
}

impl Default for LegendOptions {
    fn default() -> Self {
        Self {
            show_legend: true,
            display_mode: LegendDisplayMode::List,
            placement: LegendPlacement::Bottom,
            calcs: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum LegendDisplayMode {
    #[default]
    List,
    Table,
    Hidden,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum LegendPlacement {
    #[default]
    Bottom,
    Right,
}

/// A single Grafana panel in a dashboard.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Panel {
    pub id: u32,
    pub title: String,
    pub description: Option<String>,
    pub panel_type: PanelType,
    pub grid_pos: GridPos,
    pub collapsed: bool,
    pub datasource: Option<DatasourceRef>,
    pub targets: Vec<QueryTarget>,
    pub field_config: FieldConfigSource,
    pub options: Value,
    pub transformations: Vec<TransformationSpec>,
    pub repeat: Option<String>,
    pub repeat_direction: Option<String>,
    pub max_per_row: Option<u16>,
    pub links: Vec<DataLink>,
    pub transparent: bool,
    pub unsupported: Vec<UnsupportedNotice>,
}

impl Panel {
    /// Construct a panel with sensible defaults for programmatic/demo use.
    #[must_use]
    pub fn new(id: u32, title: impl Into<String>, panel_type: PanelType) -> Self {
        Self {
            id,
            title: title.into(),
            description: None,
            panel_type,
            grid_pos: GridPos::default(),
            collapsed: false,
            datasource: None,
            targets: Vec::new(),
            field_config: FieldConfigSource::default(),
            options: Value::Object(serde_json::Map::new()),
            transformations: Vec::new(),
            repeat: None,
            repeat_direction: None,
            max_per_row: None,
            links: Vec::new(),
            transparent: false,
            unsupported: Vec::new(),
        }
    }

    /// Parse legend options from `panel.options.legend` cleanly with defaults.
    #[must_use]
    pub fn legend_options(&self) -> LegendOptions {
        self.options
            .get("legend")
            .and_then(|v| serde_json::from_value::<LegendOptions>(v.clone()).ok())
            .unwrap_or_default()
    }
}

/// Error returned while parsing a Grafana dashboard JSON payload.
#[derive(Debug, thiserror::Error)]
pub enum ModelError {
    #[error("invalid dashboard JSON: {0}")]
    Json(#[from] serde_json::Error),
    #[error("unsupported dashboard structure: {0}")]
    Structure(String),
}

/// Parse a Grafana dashboard JSON string (either classic schema or Grafana v2 schema,
/// and also accepts `{ "dashboard": { ... } }` envelopes returned by `/api/dashboards/uid/:uid`).
pub fn parse_dashboard_json(input: &str) -> Result<Dashboard, ModelError> {
    let raw: Value = serde_json::from_str(input)?;
    parse_dashboard_value(&raw)
}

/// Parse a Grafana dashboard from an already-decoded `serde_json::Value`.
pub fn parse_dashboard_value(raw: &Value) -> Result<Dashboard, ModelError> {
    // Handle `/api/dashboards/uid/:uid` envelope `{ "meta": ..., "dashboard": { ... } }`
    let root = raw.get("dashboard").unwrap_or(raw);

    // Detect Grafana Dashboard v2 schema (`apiVersion: "dashboard.grafana.app/v2..."`)
    if root
        .get("apiVersion")
        .and_then(Value::as_str)
        .is_some_and(|v| v.starts_with("dashboard.grafana.app/"))
    {
        return parse_v2_dashboard(root);
    }

    parse_classic_dashboard(root)
}

fn parse_classic_dashboard(root: &Value) -> Result<Dashboard, ModelError> {
    if !root.is_object() {
        return Err(ModelError::Structure(
            "root JSON value must be an object".to_owned(),
        ));
    }

    let uid = root
        .get("uid")
        .and_then(Value::as_str)
        .map(sanitize_terminal_text)
        .unwrap_or_else(|| "local".to_owned());
    let title = root
        .get("title")
        .and_then(Value::as_str)
        .map(sanitize_terminal_text)
        .unwrap_or_else(|| "Untitled".to_owned());
    let tags = root
        .get("tags")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(Value::as_str)
                .map(sanitize_terminal_text)
                .collect()
        })
        .unwrap_or_default();
    let timezone = root
        .get("timezone")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .unwrap_or("utc")
        .to_owned();
    let refresh = root
        .get("refresh")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned);
    let time = root
        .get("time")
        .and_then(|v| serde_json::from_value::<RawTimeRange>(v.clone()).ok())
        .unwrap_or_default();
    let schema_version = root
        .get("schemaVersion")
        .and_then(Value::as_u64)
        .and_then(|n| u32::try_from(n).ok())
        .unwrap_or(39);

    let variables = parse_classic_variables(root);
    let links = parse_links(root.get("links"));

    // Parse panels and expand collapsed rows on load (DESIGN.md:
    // "Rows saved as collapsed are expanded on load, and can be folded by key or click").
    let mut panels = Vec::new();
    let mut next_synthetic_id = 10_000_u32;
    if let Some(arr) = root.get("panels").and_then(Value::as_array) {
        let mut y_offset: u16 = 0;
        for raw_panel in arr {
            let mut panel = parse_classic_panel(raw_panel, &mut next_synthetic_id);
            panel.grid_pos.y = panel.grid_pos.y.saturating_add(y_offset);
            let nested = raw_panel
                .get("panels")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default();

            if panel.panel_type == PanelType::Row && !nested.is_empty() {
                // Expand collapsed row on load
                panel.collapsed = false;
                let row_bottom = panel.grid_pos.y.saturating_add(panel.grid_pos.h.max(1));
                panels.push(panel);

                let mut min_child_y = u16::MAX;
                let mut child_panels = Vec::with_capacity(nested.len());
                for child_val in &nested {
                    let child = parse_classic_panel(child_val, &mut next_synthetic_id);
                    min_child_y = min_child_y.min(child.grid_pos.y);
                    child_panels.push(child);
                }
                if min_child_y == u16::MAX {
                    min_child_y = 0;
                }

                let mut max_child_bottom = row_bottom;
                for mut child in child_panels {
                    let rel_y = child.grid_pos.y.saturating_sub(min_child_y);
                    child.grid_pos.y = row_bottom.saturating_add(rel_y);
                    max_child_bottom = max_child_bottom
                        .max(child.grid_pos.y.saturating_add(child.grid_pos.h.max(1)));
                    panels.push(child);
                }
                let added_h = max_child_bottom.saturating_sub(row_bottom);
                y_offset = y_offset.saturating_add(added_h);
            } else {
                panels.push(panel);
            }
        }
    }

    Ok(Dashboard {
        uid,
        title,
        tags,
        timezone,
        refresh,
        time,
        variables,
        panels,
        annotations: Vec::new(),
        links,
        schema_version,
    })
}

fn parse_classic_panel(raw: &Value, next_id: &mut u32) -> Panel {
    let id = raw
        .get("id")
        .and_then(Value::as_u64)
        .and_then(|n| u32::try_from(n).ok())
        .unwrap_or_else(|| {
            let assigned = *next_id;
            *next_id = next_id.saturating_add(1);
            assigned
        });
    let title = raw
        .get("title")
        .and_then(Value::as_str)
        .map(sanitize_terminal_text)
        .unwrap_or_default();
    let description = raw
        .get("description")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .map(sanitize_terminal_text);
    let raw_type = raw.get("type").and_then(Value::as_str).unwrap_or("unknown");
    let panel_type = PanelType::from_grafana_type(raw_type);
    let grid_pos = raw
        .get("gridPos")
        .and_then(|v| serde_json::from_value::<GridPos>(v.clone()).ok())
        .unwrap_or_else(|| {
            if panel_type == PanelType::Row {
                GridPos {
                    x: 0,
                    y: 0,
                    w: 24,
                    h: 1,
                }
            } else {
                GridPos::default()
            }
        });
    let collapsed = raw
        .get("collapsed")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let datasource = parse_datasource_ref(raw.get("datasource"));
    let targets = parse_targets(raw.get("targets"));
    let field_config = raw
        .get("fieldConfig")
        .and_then(|v| serde_json::from_value::<FieldConfigSource>(v.clone()).ok())
        .unwrap_or_default();
    let options = raw
        .get("options")
        .cloned()
        .unwrap_or_else(|| Value::Object(serde_json::Map::new()));
    let transformations = raw
        .get("transformations")
        .and_then(|v| serde_json::from_value::<Vec<TransformationSpec>>(v.clone()).ok())
        .unwrap_or_default();
    let repeat = raw
        .get("repeat")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned);
    let repeat_direction = raw
        .get("repeatDirection")
        .and_then(Value::as_str)
        .map(ToOwned::to_owned);
    let max_per_row = raw
        .get("maxPerRow")
        .and_then(Value::as_u64)
        .and_then(|n| u16::try_from(n).ok());
    let links = parse_links(raw.get("links"));
    let transparent = raw
        .get("transparent")
        .and_then(Value::as_bool)
        .unwrap_or(false);

    let mut unsupported = Vec::new();
    if let PanelType::Unknown(ref name) = panel_type {
        unsupported.push(UnsupportedNotice {
            category: "panel".to_owned(),
            name: name.clone(),
            detail: format!("panel type '{name}' rendered as fallback data table"),
        });
    }
    if let Some(ref u) = field_config.defaults.unit
        && !is_known_unit(u)
    {
        unsupported.push(UnsupportedNotice {
            category: "unit".to_owned(),
            name: u.clone(),
            detail: format!("unrecognized unit '{u}' formatted as plain number"),
        });
    }

    Panel {
        id,
        title,
        description,
        panel_type,
        grid_pos,
        collapsed,
        datasource,
        targets,
        field_config,
        options,
        transformations,
        repeat,
        repeat_direction,
        max_per_row,
        links,
        transparent,
        unsupported,
    }
}

fn parse_v2_dashboard(root: &Value) -> Result<Dashboard, ModelError> {
    let uid = root
        .get("metadata")
        .and_then(|m| m.get("name"))
        .and_then(Value::as_str)
        .map(sanitize_terminal_text)
        .unwrap_or_else(|| "v2-local".to_owned());
    let spec = root
        .get("spec")
        .ok_or_else(|| ModelError::Structure("v2 dashboard missing 'spec'".to_owned()))?;
    let title = spec
        .get("title")
        .and_then(Value::as_str)
        .map(sanitize_terminal_text)
        .unwrap_or_else(|| "Untitled".to_owned());
    let tags = spec
        .get("tags")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(Value::as_str)
                .map(sanitize_terminal_text)
                .collect()
        })
        .unwrap_or_default();

    let time = spec
        .get("timeSettings")
        .map(|ts| RawTimeRange {
            from: ts
                .get("from")
                .and_then(Value::as_str)
                .unwrap_or("now-1h")
                .to_owned(),
            to: ts
                .get("to")
                .and_then(Value::as_str)
                .unwrap_or("now")
                .to_owned(),
        })
        .unwrap_or_default();

    let mut panels = Vec::new();
    let mut next_id = 1_u32;

    if let Some(elements) = spec.get("elements").and_then(Value::as_object) {
        // Extract layout grid positions by element key if present
        let mut layout_positions = std::collections::BTreeMap::new();
        if let Some(items) = spec
            .get("layout")
            .and_then(|l| l.get("spec"))
            .and_then(|s| s.get("items"))
            .and_then(Value::as_array)
        {
            for item in items {
                if let Some(item_spec) = item.get("spec")
                    && let Some(key) = item_spec
                        .get("element")
                        .and_then(|e| e.get("name"))
                        .and_then(Value::as_str)
                {
                    let pos = GridPos {
                        x: item_spec
                            .get("x")
                            .and_then(Value::as_u64)
                            .and_then(|n| u16::try_from(n).ok())
                            .unwrap_or(0),
                        y: item_spec
                            .get("y")
                            .and_then(Value::as_u64)
                            .and_then(|n| u16::try_from(n).ok())
                            .unwrap_or(0),
                        w: item_spec
                            .get("width")
                            .and_then(Value::as_u64)
                            .and_then(|n| u16::try_from(n).ok())
                            .unwrap_or(12),
                        h: item_spec
                            .get("height")
                            .and_then(Value::as_u64)
                            .and_then(|n| u16::try_from(n).ok())
                            .unwrap_or(8),
                    };
                    layout_positions.insert(key.to_owned(), pos);
                }
            }
        }

        for (key, elem) in elements {
            let elem_spec = elem.get("spec").unwrap_or(elem);
            let viz = elem_spec.get("vizConfig");
            let kind = viz
                .and_then(|v| v.get("group"))
                .and_then(Value::as_str)
                .unwrap_or("timeseries");
            let mut panel = Panel::new(
                next_id,
                elem_spec
                    .get("title")
                    .and_then(Value::as_str)
                    .map(sanitize_terminal_text)
                    .unwrap_or_else(|| key.clone()),
                PanelType::from_grafana_type(kind),
            );
            next_id = next_id.saturating_add(1);
            if let Some(&pos) = layout_positions.get(key) {
                panel.grid_pos = pos;
            }
            if let Some(viz_spec) = viz.and_then(|v| v.get("spec")) {
                if let Some(fc) = viz_spec.get("fieldConfig")
                    && let Ok(parsed) = serde_json::from_value::<FieldConfigSource>(fc.clone())
                {
                    panel.field_config = parsed;
                }
                if let Some(opts) = viz_spec.get("options") {
                    panel.options = opts.clone();
                }
            }
            if let Some(queries) = elem_spec
                .get("data")
                .and_then(|d| d.get("spec"))
                .and_then(|s| s.get("queries"))
            {
                panel.targets = parse_targets(Some(queries));
            }
            panels.push(panel);
        }
    }

    Ok(Dashboard {
        uid,
        title,
        tags,
        timezone: "utc".to_owned(),
        refresh: None,
        time,
        variables: Vec::new(),
        panels,
        annotations: Vec::new(),
        links: Vec::new(),
        schema_version: 2,
    })
}

fn parse_classic_variables(root: &Value) -> Vec<TemplateVariable> {
    let Some(list) = root
        .get("templating")
        .and_then(|t| t.get("list"))
        .and_then(Value::as_array)
    else {
        return Vec::new();
    };
    let mut vars = Vec::with_capacity(list.len());
    for item in list {
        let Some(name) = item.get("name").and_then(Value::as_str) else {
            continue;
        };
        let kind = item
            .get("type")
            .and_then(Value::as_str)
            .and_then(|s| serde_json::from_value::<VariableType>(Value::String(s.to_owned())).ok())
            .unwrap_or(VariableType::Custom);
        let options = item
            .get("options")
            .and_then(Value::as_array)
            .map(|arr| {
                arr.iter()
                    .filter_map(|o| {
                        let text = o.get("text").and_then(Value::as_str)?;
                        let value = o.get("value").and_then(Value::as_str).unwrap_or(text);
                        Some(VariableOption {
                            text: sanitize_terminal_text(text),
                            value: value.to_owned(),
                        })
                    })
                    .collect()
            })
            .unwrap_or_default();

        let selected = match item.get("current").and_then(|c| c.get("value")) {
            Some(Value::String(s)) => vec![s.clone()],
            Some(Value::Array(arr)) => arr
                .iter()
                .filter_map(Value::as_str)
                .map(ToOwned::to_owned)
                .collect(),
            _ => Vec::new(),
        };

        let query = match item.get("query") {
            Some(Value::String(s)) => Some(s.clone()),
            Some(Value::Object(obj)) => obj
                .get("query")
                .and_then(Value::as_str)
                .map(ToOwned::to_owned),
            _ => None,
        };

        vars.push(TemplateVariable {
            name: sanitize_terminal_text(name),
            label: item
                .get("label")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
                .map(sanitize_terminal_text),
            kind,
            query,
            datasource: item
                .get("datasource")
                .and_then(|d| d.as_str().or_else(|| d.get("uid").and_then(Value::as_str)))
                .map(ToOwned::to_owned),
            multi: item.get("multi").and_then(Value::as_bool).unwrap_or(false),
            include_all: item
                .get("includeAll")
                .and_then(Value::as_bool)
                .unwrap_or(false),
            all_value: item
                .get("allValue")
                .and_then(Value::as_str)
                .map(ToOwned::to_owned),
            hide: item
                .get("hide")
                .and_then(Value::as_u64)
                .and_then(|n| u8::try_from(n).ok())
                .unwrap_or(0),
            options,
            selected,
        });
    }
    vars
}

fn parse_datasource_ref(val: Option<&Value>) -> Option<DatasourceRef> {
    let v = val?;
    match v {
        Value::String(s) => Some(DatasourceRef {
            kind: None,
            uid: Some(s.clone()),
        }),
        Value::Object(_) => serde_json::from_value::<DatasourceRef>(v.clone()).ok(),
        _ => None,
    }
}

fn parse_targets(val: Option<&Value>) -> Vec<QueryTarget> {
    let Some(arr) = val.and_then(Value::as_array) else {
        return Vec::new();
    };
    arr.iter()
        .enumerate()
        .map(|(idx, item)| {
            let ref_id = item
                .get("refId")
                .and_then(Value::as_str)
                .map(ToOwned::to_owned)
                .unwrap_or_else(|| {
                    let letter = char::from(b'A'.saturating_add((idx % 26) as u8));
                    letter.to_string()
                });
            let expr = item
                .get("expr")
                .or_else(|| item.get("rawSql"))
                .or_else(|| item.get("query"))
                .and_then(Value::as_str)
                .map(ToOwned::to_owned);
            QueryTarget {
                ref_id,
                datasource: parse_datasource_ref(item.get("datasource")),
                expr,
                legend_format: item
                    .get("legendFormat")
                    .and_then(Value::as_str)
                    .map(ToOwned::to_owned),
                interval: item
                    .get("interval")
                    .and_then(Value::as_str)
                    .map(ToOwned::to_owned),
                hide: item.get("hide").and_then(Value::as_bool).unwrap_or(false),
                raw: item.clone(),
            }
        })
        .collect()
}

fn parse_links(val: Option<&Value>) -> Vec<DataLink> {
    let Some(arr) = val.and_then(Value::as_array) else {
        return Vec::new();
    };
    arr.iter()
        .filter_map(|v| {
            let title = v.get("title").and_then(Value::as_str)?;
            let url = v.get("url").and_then(Value::as_str)?;
            Some(DataLink {
                title: sanitize_terminal_text(title),
                url: url.to_owned(),
                target_blank: v
                    .get("targetBlank")
                    .and_then(Value::as_bool)
                    .unwrap_or(false),
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn expands_collapsed_rows_on_load() {
        let json = r#"{
            "uid": "prod-1",
            "title": "Prod \u001b[31mOverview\u001b[0m",
            "panels": [
                {
                    "id": 1,
                    "type": "row",
                    "title": "Compute",
                    "collapsed": true,
                    "gridPos": {"x": 0, "y": 0, "w": 24, "h": 1},
                    "panels": [
                        {
                            "id": 2,
                            "type": "timeseries",
                            "title": "CPU",
                            "gridPos": {"x": 0, "y": 1, "w": 12, "h": 8}
                        }
                    ]
                },
                {
                    "id": 3,
                    "type": "stat",
                    "title": "Uptime",
                    "gridPos": {"x": 0, "y": 1, "w": 6, "h": 4}
                }
            ]
        }"#;

        let dash = parse_dashboard_json(json).unwrap();
        assert_eq!(dash.title, "Prod Overview");
        assert_eq!(dash.panels.len(), 3);
        assert!(!dash.panels[0].collapsed);
        assert_eq!(dash.panels[1].id, 2);
        assert_eq!(dash.panels[1].grid_pos.y, 1);
        assert_eq!(dash.panels[2].id, 3);
        assert_eq!(dash.panels[2].grid_pos.y, 9);
    }

    #[test]
    fn parses_v2_schema_dashboard() {
        let json = r#"{
            "apiVersion": "dashboard.grafana.app/v2alpha1",
            "metadata": {"name": "v2-dash"},
            "spec": {
                "title": "V2 Dashboard",
                "elements": {
                    "panel-1": {
                        "spec": {
                            "title": "Latency",
                            "vizConfig": {
                                "group": "timeseries",
                                "spec": {
                                    "fieldConfig": {"defaults": {"unit": "ms"}}
                                }
                            }
                        }
                    }
                },
                "layout": {
                    "spec": {
                        "items": [
                            {"spec": {"x": 0, "y": 0, "width": 24, "height": 10, "element": {"name": "panel-1"}}}
                        ]
                    }
                }
            }
        }"#;

        let dash = parse_dashboard_json(json).unwrap();
        assert_eq!(dash.uid, "v2-dash");
        assert_eq!(dash.panels.len(), 1);
        assert_eq!(dash.panels[0].panel_type, PanelType::Timeseries);
        assert_eq!(
            dash.panels[0].field_config.defaults.unit.as_deref(),
            Some("ms")
        );
        assert_eq!(dash.panels[0].grid_pos.w, 24);
    }
}
