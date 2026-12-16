mod common;

use ratatui::layout::Size;
use tuifana_render::{PanelRenderInput, RenderContext, SizeClass, StreamMode, Theme, render_panel};
use tuifana_source::demo::{DEMO_NOW_MS, demo_stat_frames, demo_stat_panel, demo_time_range};

#[test]
fn stat_goldens_full_compact_tiny_and_edges() {
    let panel = demo_stat_panel();
    let range = demo_time_range();
    let frames = demo_stat_frames(range);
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
    common::assert_golden("stat_full_80x14", &full);

    let compact = render_panel(&PanelRenderInput {
        panel: &panel,
        frames: &frames,
        theme: &theme,
        size: Size::new(40, 8),
        context: ctx.clone(),
    });
    assert_eq!(compact.size_class, SizeClass::Compact);
    common::assert_golden("stat_compact_40x8", &compact);

    let tiny = render_panel(&PanelRenderInput {
        panel: &panel,
        frames: &frames,
        theme: &theme,
        size: Size::new(40, 1),
        context: ctx,
    });
    assert_eq!(tiny.size_class, SizeClass::Tiny);
    common::assert_golden("stat_tiny_40x1", &tiny);

    common::assert_panel_edge_goldens("stat", &panel);
}
