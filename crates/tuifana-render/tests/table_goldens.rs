mod common;

use ratatui::layout::Size;
use tuifana_render::{
    HitKind, PanelRenderInput, RenderContext, SizeClass, StreamMode, TableViewState, Theme,
    render_panel,
};
use tuifana_source::demo::{DEMO_NOW_MS, demo_table_frames, demo_table_panel, demo_time_range};

#[test]
fn table_goldens_full_compact_tiny_filter_and_edges() {
    let panel = demo_table_panel();
    let range = demo_time_range();
    let frames = demo_table_frames();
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
        size: Size::new(80, 14),
        context: ctx.clone(),
    });
    assert_eq!(full.size_class, SizeClass::Full);
    assert!(
        full.hit_regions
            .iter()
            .any(|h| matches!(h.kind, HitKind::TableHeader { .. }))
    );
    assert!(
        full.hit_regions
            .iter()
            .any(|h| matches!(h.kind, HitKind::TableCell { .. }))
    );
    common::assert_golden("table_full_80x14", &full);

    let compact = render_panel(&PanelRenderInput {
        panel: &panel,
        frames: &frames,
        theme: &theme,
        size: Size::new(44, 8),
        context: ctx.clone(),
    });
    assert_eq!(compact.size_class, SizeClass::Compact);
    common::assert_golden("table_compact_44x8", &compact);

    let tiny = render_panel(&PanelRenderInput {
        panel: &panel,
        frames: &frames,
        theme: &theme,
        size: Size::new(40, 1),
        context: ctx.clone(),
    });
    assert_eq!(tiny.size_class, SizeClass::Tiny);
    common::assert_golden("table_tiny_40x1", &tiny);

    // Verify interactive filtering works cleanly
    let tv = TableViewState {
        filter: Some("check".to_owned()),
        ..TableViewState::default()
    };
    let filtered = render_panel(&PanelRenderInput {
        panel: &panel,
        frames: &frames,
        theme: &theme,
        size: Size::new(80, 10),
        context: RenderContext {
            table_state: Some(&tv),
            ..ctx
        },
    });
    let txt = filtered.to_plain_text();
    assert!(txt.contains("checkout"));
    assert!(!txt.contains("billing"));

    common::assert_panel_edge_goldens("table", &panel);
}
