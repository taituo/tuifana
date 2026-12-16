use ratatui::layout::Size;
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use tuifana_model::{AxisPlacement, PanelType, StackingMode, parse_dashboard_json};
use tuifana_render::{
    DashboardRenderInput, StreamMode, Theme, buffer_to_plain_text, layout_dashboard_grid,
    render_dashboard,
};
use tuifana_source::story::ShopStory;

fn workspace_root() -> std::path::PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(Path::parent)
        .unwrap_or_else(|| Path::new("."))
        .to_path_buf()
}

fn render_story_dashboard(
    dash: &tuifana_model::Dashboard,
    story: &ShopStory,
    width: u16,
    focused_panel: Option<u32>,
) -> String {
    let mut dash_with_ann = dash.clone();
    dash_with_ann.annotations = story.annotations();

    let mut frames_by_panel = BTreeMap::new();
    for p in &dash_with_ann.panels {
        if p.panel_type != PanelType::Row && p.panel_type != PanelType::Text {
            frames_by_panel.insert(p.id, story.query_panel(p));
        }
    }
    let empty_errors = BTreeMap::new();
    let empty_set = BTreeSet::new();
    let empty_hidden = BTreeMap::new();
    let empty_iso = BTreeMap::new();
    let (_, total_h) = layout_dashboard_grid(&dash_with_ann.panels, width, &empty_set);
    let content_h = total_h.max(24).saturating_add(3);

    let theme = Theme::kaamos();
    let out = render_dashboard(&DashboardRenderInput {
        dashboard: &dash_with_ann,
        frames_by_panel: &frames_by_panel,
        errors_by_panel: &empty_errors,
        theme: &theme,
        size: Size::new(width, content_h),
        time_range: story.range,
        now_ms: story.now_ms(),
        data_updated_ms: Some(story.now_ms()),
        stream_mode: StreamMode::Static,
        focused_panel,
        marked_panels: &empty_set,
        collapsed_rows: &empty_set,
        scroll_y: 0,
        crosshair_time_ms: None,
        hover_pos: None,
        hidden_series_by_panel: &empty_hidden,
        isolated_series_by_panel: &empty_iso,
        key_hints: "",
        buffer_health: "mem",
    });
    buffer_to_plain_text(&out.buffer)
}

#[test]
fn panel_atlas_covers_all_14_m1_panels_and_complex_configs() {
    let path = workspace_root().join("examples/panel-atlas.json");
    let raw = std::fs::read_to_string(&path).expect("read examples/panel-atlas.json");
    let dash = parse_dashboard_json(&raw).expect("parse examples/panel-atlas.json");

    for required in [
        PanelType::Row,
        PanelType::Timeseries,
        PanelType::Stat,
        PanelType::Gauge,
        PanelType::BarGauge,
        PanelType::StateTimeline,
        PanelType::StatusHistory,
        PanelType::Table,
        PanelType::PieChart,
        PanelType::BarChart,
        PanelType::Text,
        PanelType::Heatmap,
        PanelType::Histogram,
        PanelType::Geomap,
    ] {
        assert!(
            dash.panels.iter().any(|p| p.panel_type == required),
            "panel-atlas.json must include panel type {required:?}"
        );
    }

    // Verify complex Grafana features are present and parsed cleanly:
    assert!(
        dash.panels
            .iter()
            .any(|p| !p.field_config.overrides.is_empty())
    );
    assert!(
        dash.panels
            .iter()
            .any(|p| !p.field_config.defaults.mappings.is_empty())
    );
    assert!(
        dash.panels
            .iter()
            .any(|p| !p.field_config.defaults.thresholds.steps.is_empty())
    );
    assert!(
        dash.panels
            .iter()
            .any(|p| p.field_config.defaults.custom.stacking.mode == StackingMode::Percent)
    );
    assert!(dash.panels.iter().any(|p| {
        let right = tuifana_model::resolve_field_config(
            &p.field_config,
            "total_rps",
            "number",
            Some("A"),
            None,
        );
        right.custom.axis_placement == AxisPlacement::Right
    }));
    assert!(dash.panels.iter().any(|p| p.repeat.is_some()));
    assert!(dash.panels.iter().any(|p| !p.transformations.is_empty()));

    // Render full dashboard with deterministic NordShop story frames at width 130 and 60.
    let story = ShopStory::default();
    for width in [130u16, 60u16] {
        let text = render_story_dashboard(&dash, &story, width, Some(1));
        assert!(text.contains("TUIFANA Panel Atlas"));
        assert!(
            !text.contains("No data"),
            "all atlas panels should render real story data at width {width}"
        );
    }
}

#[test]
fn incident_room_parses_and_renders_cleanly_at_wide_and_narrow_widths() {
    let path = workspace_root().join("examples/incident-room.json");
    let raw = std::fs::read_to_string(&path).expect("read examples/incident-room.json");
    let dash = parse_dashboard_json(&raw).expect("parse examples/incident-room.json");
    assert_eq!(dash.uid, "tuifana-incident-room");

    let story = ShopStory::default();
    for width in [130u16, 60u16] {
        let text = render_story_dashboard(&dash, &story, width, Some(4));
        if width >= 100 {
            assert!(text.contains("NordShop Incident Room"));
        } else {
            assert!(text.contains("NordShop"));
        }
        assert!(
            !text.contains("No data"),
            "all incident panels should render real story data at width {width}"
        );
    }
}
