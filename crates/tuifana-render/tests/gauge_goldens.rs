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
fn demo_gauge_uses_big_digits_when_fit_and_one_line_when_small() {
    let panel = demo_gauge_panel();
    let range = demo_time_range();
    let frames = demo_gauge_frames(range);
    let theme = Theme::kaamos();

    // Full-size gauge panel (80x14): big digits fit cleanly inside each arc with margin.
    let full = render_panel(&PanelRenderInput {
        panel: &panel,
        frames: &frames,
        theme: &theme,
        size: Size::new(80, 14),
        context: RenderContext::default(),
    });
    let full_txt = full.to_plain_text();
    assert!(
        full_txt.contains('▛') || full_txt.contains('█'),
        "expected big digits inside full-size 80x14 gauges:\n{full_txt}"
    );

    // Small demo gauge tile (63x9 with 3 gauges side-by-side): big digits would touch
    // the arc walls, so it must fall back cleanly to 1-line text inside the arc.
    let small = render_panel(&PanelRenderInput {
        panel: &panel,
        frames: &frames,
        theme: &theme,
        size: Size::new(63, 9),
        context: RenderContext::default(),
    });
    let small_txt = small.to_plain_text();
    assert!(
        small_txt.contains("64%") && small_txt.contains("78%") && small_txt.contains("91%"),
        "small demo gauges should use clean 1-line text instead of crowding the arc:\n{small_txt}"
    );
}
