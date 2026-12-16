mod common;

use ratatui::layout::Size;
use serde_json::json;
use tuifana_render::{
    HitKind, PanelRenderInput, RenderContext, SizeClass, StreamMode, Theme, render_panel,
};
use tuifana_source::demo::{
    DEMO_NOW_MS, demo_piechart_frames, demo_piechart_panel, demo_time_range,
};

#[test]
fn piechart_goldens_full_compact_tiny_and_edges() {
    let panel = demo_piechart_panel();
    let range = demo_time_range();
    let frames = demo_piechart_frames();
    let theme = Theme::kaamos();

    let ctx = RenderContext {
        time_range: Some(range),
        now_ms: Some(DEMO_NOW_MS),
        data_updated_ms: Some(DEMO_NOW_MS),
        stream_mode: StreamMode::Static,
        focused: true,
        ..RenderContext::default()
    };

    let full = render_panel(&PanelRenderInput {
        panel: &panel,
        frames: &frames,
        theme: &theme,
        size: Size::new(72, 14),
        context: ctx.clone(),
    });
    assert_eq!(full.size_class, SizeClass::Full);
    assert!(
        full.hit_regions
            .iter()
            .any(|h| matches!(h.kind, HitKind::LegendSeries { .. }))
    );
    common::assert_golden("piechart_full_donut_72x14", &full);

    let mut solid_pie = panel.clone();
    solid_pie.options = json!({
        "pieType": "pie",
        "reduceOptions": { "values": true, "calcs": ["lastNotNull"] }
    });
    let compact = render_panel(&PanelRenderInput {
        panel: &solid_pie,
        frames: &frames,
        theme: &theme,
        size: Size::new(44, 10),
        context: ctx.clone(),
    });
    assert_eq!(compact.size_class, SizeClass::Compact);
    common::assert_golden("piechart_compact_pie_44x10", &compact);

    let tiny = render_panel(&PanelRenderInput {
        panel: &panel,
        frames: &frames,
        theme: &theme,
        size: Size::new(40, 1),
        context: ctx,
    });
    assert_eq!(tiny.size_class, SizeClass::Tiny);
    common::assert_golden("piechart_tiny_40x1", &tiny);

    common::assert_panel_edge_goldens("piechart", &panel);
}
