mod common;

use ratatui::layout::Size;
use tuifana_render::{PanelRenderInput, RenderContext, SizeClass, StreamMode, Theme, render_panel};
use tuifana_source::demo::{DEMO_NOW_MS, demo_gauge_frames, demo_gauge_panel, demo_time_range};

#[test]
fn gauge_goldens_full_compact_tiny_and_edges() {
    let panel = demo_gauge_panel();
    let range = demo_time_range();
    let frames = demo_gauge_frames(range);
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
    common::assert_golden("gauge_full_80x14", &full);

    let compact = render_panel(&PanelRenderInput {
        panel: &panel,
        frames: &frames,
        theme: &theme,
        size: Size::new(42, 9),
        context: ctx.clone(),
    });
    assert_eq!(compact.size_class, SizeClass::Compact);
    common::assert_golden("gauge_compact_42x9", &compact);

    let tiny = render_panel(&PanelRenderInput {
        panel: &panel,
        frames: &frames,
        theme: &theme,
        size: Size::new(40, 1),
        context: ctx,
    });
    assert_eq!(tiny.size_class, SizeClass::Tiny);
    common::assert_golden("gauge_tiny_40x1", &tiny);

    common::assert_panel_edge_goldens("gauge", &panel);
}

#[test]
fn demo_gauge_uses_big_digits_inside_arc() {
    let panel = demo_gauge_panel();
    let range = demo_time_range();
    let frames = demo_gauge_frames(range);
    let theme = Theme::kaamos();
    let out = render_panel(&PanelRenderInput {
        panel: &panel,
        frames: &frames,
        theme: &theme,
        size: Size::new(63, 9),
        context: RenderContext::default(),
    });
    let txt = out.to_plain_text();
    assert!(
        txt.contains('▛') && txt.contains('▙') && txt.contains('▟'),
        "expected Medium 3-row big digits inside demo gauges:\n{txt}"
    );
    assert!(
        !txt.contains("64%"),
        "expected 64% to render in big digits instead of 1-line text:\n{txt}"
    );
}
