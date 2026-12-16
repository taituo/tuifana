mod common;

use ratatui::layout::Size;
use tuifana_frame::{DataFrame, Field};
use tuifana_render::{PanelRenderInput, RenderContext, SizeClass, StreamMode, Theme, render_panel};
use tuifana_source::demo::{
    DEMO_NOW_MS, demo_histogram_frames, demo_histogram_panel, demo_time_range,
};

#[test]
fn histogram_goldens_full_compact_tiny_prebucketed_and_edges() {
    let panel = demo_histogram_panel();
    let range = demo_time_range();
    let frames = demo_histogram_frames();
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
    common::assert_golden("histogram_full_72x14", &full);

    let compact = render_panel(&PanelRenderInput {
        panel: &panel,
        frames: &frames,
        theme: &theme,
        size: Size::new(44, 10),
        context: ctx.clone(),
    });
    assert_eq!(compact.size_class, SizeClass::Compact);
    common::assert_golden("histogram_compact_44x10", &compact);

    // Pre-bucketed frame test
    let mut pre = DataFrame::new("pre_buckets");
    pre.fields.push(Field::string(
        "bucket",
        vec![
            Some("<10ms".to_owned()),
            Some("25ms".to_owned()),
            Some("50ms".to_owned()),
            Some("100ms".to_owned()),
            Some("250ms".to_owned()),
        ],
    ));
    pre.fields.push(Field::number(
        "count",
        vec![Some(18.0), Some(64.0), Some(92.0), Some(31.0), Some(7.0)],
    ));
    let pre_out = render_panel(&PanelRenderInput {
        panel: &panel,
        frames: &[pre],
        theme: &theme,
        size: Size::new(56, 12),
        context: ctx.clone(),
    });
    assert!(pre_out.to_plain_text().contains("50ms"));

    let tiny = render_panel(&PanelRenderInput {
        panel: &panel,
        frames: &frames,
        theme: &theme,
        size: Size::new(40, 1),
        context: ctx,
    });
    assert_eq!(tiny.size_class, SizeClass::Tiny);
    common::assert_golden("histogram_tiny_40x1", &tiny);

    common::assert_panel_edge_goldens("histogram", &panel);
}
