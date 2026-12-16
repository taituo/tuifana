mod common;

use ratatui::layout::Size;
use serde_json::json;
use tuifana_render::{PanelRenderInput, RenderContext, SizeClass, StreamMode, Theme, render_panel};
use tuifana_source::demo::{DEMO_NOW_MS, demo_heatmap_frames, demo_heatmap_panel, demo_time_range};

#[test]
fn heatmap_goldens_full_compact_tiny_mono_and_edges() {
    let panel = demo_heatmap_panel();
    let range = demo_time_range();
    let frames = demo_heatmap_frames(range);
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
    common::assert_golden("heatmap_full_72x14", &full);

    // Mono theme uses perceptual density shades (░▒▓█) cleanly!
    let mono = render_panel(&PanelRenderInput {
        panel: &panel,
        frames: &frames,
        theme: &Theme::mono(),
        size: Size::new(44, 10),
        context: ctx.clone(),
    });
    assert_eq!(mono.size_class, SizeClass::Compact);
    common::assert_golden("heatmap_compact_mono_44x10", &mono);

    let mut log_panel = panel.clone();
    log_panel.options = json!({
        "calculate": false,
        "yAxis": { "scaleDistribution": { "type": "log", "log": 2 } }
    });
    let log_out = render_panel(&PanelRenderInput {
        panel: &log_panel,
        frames: &frames,
        theme: &theme,
        size: Size::new(56, 12),
        context: ctx.clone(),
    });
    assert!(log_out.plot_area.is_some());

    let tiny = render_panel(&PanelRenderInput {
        panel: &panel,
        frames: &frames,
        theme: &theme,
        size: Size::new(40, 1),
        context: ctx,
    });
    assert_eq!(tiny.size_class, SizeClass::Tiny);
    common::assert_golden("heatmap_tiny_40x1", &tiny);

    common::assert_panel_edge_goldens("heatmap", &panel);
}

#[test]
fn heatmap_shows_color_scale_when_room_allows() {
    let panel = demo_heatmap_panel();
    let range = demo_time_range();
    let frames = demo_heatmap_frames(range);
    let theme = Theme::kaamos();
    // Matches the compact size inside `tuifana demo --width 130` (42x11).
    let out = render_panel(&PanelRenderInput {
        panel: &panel,
        frames: &frames,
        theme: &theme,
        size: Size::new(42, 11),
        context: RenderContext::default(),
    });
    let txt = out.to_plain_text();
    assert!(
        txt.contains("0 ██") && txt.contains(" 120"),
        "expected heatmap colour scale legend with lowest and highest values:\n{txt}"
    );
}
