mod common;

use ratatui::layout::Size;
use tuifana_render::{
    GeoViewport, PanelRenderInput, RenderContext, SizeClass, StreamMode, Theme, render_panel,
};
use tuifana_source::demo::{DEMO_NOW_MS, demo_geomap_frames, demo_geomap_panel, demo_time_range};

#[test]
fn geomap_goldens_full_compact_zoomed_tiny_and_edges() {
    let panel = demo_geomap_panel();
    let range = demo_time_range();
    let frames = demo_geomap_frames();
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
        size: Size::new(80, 18),
        context: ctx.clone(),
    });
    assert_eq!(full.size_class, SizeClass::Full);
    // At world zoom, nearby EU POPs cluster with a count badge `◉`.
    assert!(full.to_plain_text().contains('◉'));
    common::assert_golden("geomap_full_world_80x18", &full);

    // Zoomed into Europe: clusters separate cleanly and show zoomed factor.
    let zoomed = render_panel(&PanelRenderInput {
        panel: &panel,
        frames: &frames,
        theme: &theme,
        size: Size::new(64, 14),
        context: RenderContext {
            geo_viewport: Some(GeoViewport {
                center_lat: 54.0,
                center_lon: 12.0,
                zoom: 4.0,
            }),
            ..ctx.clone()
        },
    });
    assert!(zoomed.to_plain_text().contains("4.0x"));
    common::assert_golden("geomap_zoomed_eu_64x14", &zoomed);

    let compact = render_panel(&PanelRenderInput {
        panel: &panel,
        frames: &frames,
        theme: &theme,
        size: Size::new(44, 10),
        context: ctx.clone(),
    });
    assert_eq!(compact.size_class, SizeClass::Compact);
    common::assert_golden("geomap_compact_44x10", &compact);

    let tiny = render_panel(&PanelRenderInput {
        panel: &panel,
        frames: &frames,
        theme: &theme,
        size: Size::new(40, 1),
        context: ctx,
    });
    assert_eq!(tiny.size_class, SizeClass::Tiny);
    common::assert_golden("geomap_tiny_40x1", &tiny);

    common::assert_panel_edge_goldens("geomap", &panel);
}
