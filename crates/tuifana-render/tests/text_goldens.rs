mod common;

use ratatui::layout::Size;
use serde_json::json;
use tuifana_render::{PanelRenderInput, RenderContext, SizeClass, StreamMode, Theme, render_panel};
use tuifana_source::demo::{DEMO_NOW_MS, demo_text_panel, demo_time_range};

#[test]
fn text_goldens_full_compact_tiny_html_and_edges() {
    let panel = demo_text_panel();
    let range = demo_time_range();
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
        frames: &[],
        theme: &theme,
        size: Size::new(64, 14),
        context: ctx.clone(),
    });
    assert_eq!(full.size_class, SizeClass::Full);
    common::assert_golden("text_full_markdown_64x14", &full);

    let mut html_panel = panel.clone();
    html_panel.options = json!({
        "mode": "html",
        "content": "<h1>Status &amp; Notes</h1><script>evil()</script><p>All systems &lt;nominal&gt;.</p><ul><li>Primary healthy</li><li>Replica lag 12ms</li></ul>"
    });
    let compact = render_panel(&PanelRenderInput {
        panel: &html_panel,
        frames: &[],
        theme: &theme,
        size: Size::new(44, 9),
        context: ctx.clone(),
    });
    assert_eq!(compact.size_class, SizeClass::Compact);
    assert!(!compact.to_plain_text().contains("evil"));
    common::assert_golden("text_compact_html_44x9", &compact);

    let tiny = render_panel(&PanelRenderInput {
        panel: &panel,
        frames: &[],
        theme: &theme,
        size: Size::new(40, 1),
        context: ctx,
    });
    assert_eq!(tiny.size_class, SizeClass::Tiny);
    common::assert_golden("text_tiny_40x1", &tiny);

    common::assert_panel_edge_goldens("text", &panel);
}
