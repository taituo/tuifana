mod common;

use ratatui::layout::Size;
use tuifana_render::{
    ColorMode, HitKind, PanelRenderInput, RenderContext, SizeClass, StreamMode, Theme, render_panel,
};
use tuifana_source::demo::{
    DEMO_NOW_MS, demo_annotations, demo_time_range, demo_timeseries_frames, demo_timeseries_panel,
};

fn render_demo_timeseries(width: u16, height: u16) -> tuifana_render::PanelRenderOutput {
    let panel = demo_timeseries_panel();
    let range = demo_time_range();
    let frames = demo_timeseries_frames(range);
    let annotations = demo_annotations(range);
    let theme = Theme::kaamos();

    let ctx = RenderContext {
        panel_id: Some("d1:p1"),
        time_range: Some(range),
        now_ms: Some(DEMO_NOW_MS),
        data_updated_ms: Some(DEMO_NOW_MS),
        stream_mode: StreamMode::Static,
        focused: true,
        annotations: &annotations,
        ..RenderContext::default()
    };

    let input = PanelRenderInput {
        panel: &panel,
        frames: &frames,
        theme: &theme,
        size: Size::new(width, height),
        context: ctx,
    };

    render_panel(&input)
}

#[test]
fn timeseries_golden_full_80x24() {
    let out = render_demo_timeseries(80, 24);
    assert_eq!(out.size_class, SizeClass::Full);
    assert!(out.plot_area.is_some());
    assert!(
        out.hit_regions
            .iter()
            .any(|h| matches!(h.kind, HitKind::LegendSeries { .. }))
    );
    assert!(out.hit_regions.iter().any(|h| h.kind == HitKind::PlotArea));
    assert!(out.hit_regions.iter().any(|h| h.kind == HitKind::YAxisLeft));
    assert!(out.hit_regions.iter().any(|h| h.kind == HitKind::XAxis));

    // Verify ANSI serialization contains truecolor escapes for Kaamos.
    let ansi = out.to_ansi(ColorMode::TrueColor);
    assert!(ansi.contains("\x1b["));
    assert!(ansi.contains("API Request Latency"));

    common::assert_golden("timeseries_full_80x24", &out);
}

#[test]
fn timeseries_golden_compact_44x10() {
    let out = render_demo_timeseries(44, 10);
    assert_eq!(out.size_class, SizeClass::Compact);
    assert!(out.plot_area.is_some());
    common::assert_golden("timeseries_compact_44x10", &out);
}

#[test]
fn timeseries_golden_tiny_40x1() {
    let out = render_demo_timeseries(40, 1);
    assert_eq!(out.size_class, SizeClass::Tiny);
    common::assert_golden("timeseries_tiny_40x1", &out);
}
