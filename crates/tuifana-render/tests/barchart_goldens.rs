mod common;

use ratatui::layout::Size;
use serde_json::json;
use tuifana_render::{PanelRenderInput, RenderContext, SizeClass, StreamMode, Theme, render_panel};
use tuifana_source::demo::{
    DEMO_NOW_MS, demo_barchart_frames, demo_barchart_panel, demo_time_range,
};

#[test]
fn barchart_goldens_full_compact_tiny_modes_and_edges() {
    let panel = demo_barchart_panel();
    let range = demo_time_range();
    let frames = demo_barchart_frames();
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
        size: Size::new(72, 16),
        context: ctx.clone(),
    });
    assert_eq!(full.size_class, SizeClass::Full);
    common::assert_golden("barchart_full_stacked_72x16", &full);

    let mut grouped = panel.clone();
    grouped.options = json!({ "orientation": "vertical", "stacking": "none" });
    let compact = render_panel(&PanelRenderInput {
        panel: &grouped,
        frames: &frames,
        theme: &theme,
        size: Size::new(44, 10),
        context: ctx.clone(),
    });
    assert_eq!(compact.size_class, SizeClass::Compact);
    common::assert_golden("barchart_compact_grouped_44x10", &compact);

    let mut horiz = panel.clone();
    horiz.options = json!({ "orientation": "horizontal", "stacking": "percent" });
    let h_out = render_panel(&PanelRenderInput {
        panel: &horiz,
        frames: &frames,
        theme: &theme,
        size: Size::new(60, 12),
        context: ctx.clone(),
    });
    common::assert_golden("barchart_horiz_percent_60x12", &h_out);

    let tiny = render_panel(&PanelRenderInput {
        panel: &panel,
        frames: &frames,
        theme: &theme,
        size: Size::new(40, 1),
        context: ctx,
    });
    assert_eq!(tiny.size_class, SizeClass::Tiny);
    common::assert_golden("barchart_tiny_40x1", &tiny);

    common::assert_panel_edge_goldens("barchart", &panel);
}
