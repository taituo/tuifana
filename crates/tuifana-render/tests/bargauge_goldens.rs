mod common;

use ratatui::layout::Size;
use serde_json::json;
use tuifana_render::{PanelRenderInput, RenderContext, SizeClass, StreamMode, Theme, render_panel};
use tuifana_source::demo::{
    DEMO_NOW_MS, demo_bargauge_frames, demo_bargauge_panel, demo_time_range,
};

#[test]
fn bargauge_goldens_full_compact_tiny_modes_and_edges() {
    let panel = demo_bargauge_panel();
    let range = demo_time_range();
    let frames = demo_bargauge_frames(range);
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
        size: Size::new(80, 12),
        context: ctx.clone(),
    });
    assert_eq!(full.size_class, SizeClass::Full);
    common::assert_golden("bargauge_full_80x12", &full);

    let mut lcd_panel = panel.clone();
    lcd_panel.options = json!({ "displayMode": "lcd", "orientation": "horizontal" });
    let lcd = render_panel(&PanelRenderInput {
        panel: &lcd_panel,
        frames: &frames,
        theme: &theme,
        size: Size::new(44, 8),
        context: ctx.clone(),
    });
    assert_eq!(lcd.size_class, SizeClass::Compact);
    common::assert_golden("bargauge_compact_lcd_44x8", &lcd);

    let mut vert_panel = panel.clone();
    vert_panel.options = json!({ "displayMode": "basic", "orientation": "vertical" });
    let vert = render_panel(&PanelRenderInput {
        panel: &vert_panel,
        frames: &frames,
        theme: &theme,
        size: Size::new(56, 12),
        context: ctx.clone(),
    });
    common::assert_golden("bargauge_vertical_56x12", &vert);

    let tiny = render_panel(&PanelRenderInput {
        panel: &panel,
        frames: &frames,
        theme: &theme,
        size: Size::new(40, 1),
        context: ctx,
    });
    assert_eq!(tiny.size_class, SizeClass::Tiny);
    common::assert_golden("bargauge_tiny_40x1", &tiny);

    common::assert_panel_edge_goldens("bargauge", &panel);
}
