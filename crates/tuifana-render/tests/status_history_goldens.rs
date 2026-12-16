mod common;

use ratatui::layout::Size;
use tuifana_render::{PanelRenderInput, RenderContext, SizeClass, StreamMode, Theme, render_panel};
use tuifana_source::demo::{
    DEMO_NOW_MS, demo_status_history_frames, demo_status_history_panel, demo_time_range,
};

#[test]
fn status_history_goldens_full_compact_tiny_and_edges() {
    let panel = demo_status_history_panel();
    let range = demo_time_range();
    let frames = demo_status_history_frames(range);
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
    common::assert_golden("status_history_full_80x12", &full);

    let compact = render_panel(&PanelRenderInput {
        panel: &panel,
        frames: &frames,
        theme: &theme,
        size: Size::new(44, 7),
        context: ctx.clone(),
    });
    assert_eq!(compact.size_class, SizeClass::Compact);
    common::assert_golden("status_history_compact_44x7", &compact);

    let tiny = render_panel(&PanelRenderInput {
        panel: &panel,
        frames: &frames,
        theme: &theme,
        size: Size::new(40, 1),
        context: ctx,
    });
    assert_eq!(tiny.size_class, SizeClass::Tiny);
    common::assert_golden("status_history_tiny_40x1", &tiny);

    common::assert_panel_edge_goldens("status_history", &panel);
}

#[test]
fn identical_states_always_share_the_same_color_across_lanes() {
    let panel = demo_status_history_panel();
    let range = demo_time_range();
    let frames = demo_status_history_frames(range);
    let theme = Theme::kaamos();
    let ctx = RenderContext {
        time_range: Some(range),
        now_ms: Some(DEMO_NOW_MS),
        data_updated_ms: Some(DEMO_NOW_MS),
        stream_mode: StreamMode::Static,
        ..RenderContext::default()
    };

    let out = render_panel(&PanelRenderInput {
        panel: &panel,
        frames: &frames,
        theme: &theme,
        size: Size::new(63, 10),
        context: ctx.clone(),
    });

    // Find every "WRN" tile cell in the rendered buffer across all lanes and verify
    // every single one has the exact same warning background and foreground color.
    let mut wrn_styles = Vec::new();
    let area = out.buffer.area();
    for y in area.top()..area.bottom() {
        for x in area.left()..area.right().saturating_sub(2) {
            let s0 = out.buffer.cell((x, y)).map(|c| c.symbol()).unwrap_or("");
            let s1 = out
                .buffer
                .cell((x + 1, y))
                .map(|c| c.symbol())
                .unwrap_or("");
            let s2 = out
                .buffer
                .cell((x + 2, y))
                .map(|c| c.symbol())
                .unwrap_or("");
            if s0 == "W" && s1 == "R" && s2 == "N" {
                let c = out.buffer.cell((x, y)).unwrap();
                wrn_styles.push((y, c.fg, c.bg));
            }
        }
    }
    assert!(
        wrn_styles.len() >= 2,
        "expected WRN tiles on both eu-north-1 and ap-northeast-1, found {wrn_styles:?}"
    );
    let expected_bg = theme.adapt_rgb(theme.warn_rgb);
    for &(y, fg, bg) in &wrn_styles {
        assert_eq!(bg, expected_bg, "WRN at row {y} must use warn_rgb");
        assert_eq!(fg, wrn_styles[0].1, "all WRN tiles must share fg color");
    }

    // Arbitrary unmapped custom states across distinct lanes must also share identical colors.
    let mut df = tuifana_frame::DataFrame::new("custom_states");
    let step = range.duration_ms() / 3;
    df.fields.push(tuifana_frame::Field::time(
        "Time",
        vec![
            Some(range.from_ms),
            Some(range.from_ms + step),
            Some(range.from_ms + step * 2),
            Some(range.to_ms),
        ],
    ));
    df.fields.push(tuifana_frame::Field::string(
        "lane-alpha",
        vec![
            Some("OK".to_owned()),
            Some("MNT".to_owned()),
            Some("OK".to_owned()),
            Some("OK".to_owned()),
        ],
    ));
    df.fields.push(tuifana_frame::Field::string(
        "lane-beta",
        vec![
            Some("OK".to_owned()),
            Some("OK".to_owned()),
            Some("OK".to_owned()),
            Some("OK".to_owned()),
        ],
    ));
    df.fields.push(tuifana_frame::Field::string(
        "lane-gamma",
        vec![
            Some("OK".to_owned()),
            Some("OK".to_owned()),
            Some("MNT".to_owned()),
            Some("OK".to_owned()),
        ],
    ));
    let custom_out = render_panel(&PanelRenderInput {
        panel: &panel,
        frames: &[df],
        theme: &theme,
        size: Size::new(64, 10),
        context: ctx,
    });
    let mut mnt_styles = Vec::new();
    let carea = custom_out.buffer.area();
    for y in carea.top()..carea.bottom() {
        for x in carea.left()..carea.right().saturating_sub(2) {
            let s0 = custom_out
                .buffer
                .cell((x, y))
                .map(|c| c.symbol())
                .unwrap_or("");
            let s1 = custom_out
                .buffer
                .cell((x + 1, y))
                .map(|c| c.symbol())
                .unwrap_or("");
            let s2 = custom_out
                .buffer
                .cell((x + 2, y))
                .map(|c| c.symbol())
                .unwrap_or("");
            if s0 == "M" && s1 == "N" && s2 == "T" {
                let c = custom_out.buffer.cell((x, y)).unwrap();
                mnt_styles.push((y, c.fg, c.bg));
            }
        }
    }
    assert!(
        mnt_styles.len() >= 2,
        "expected MNT tiles in lane-alpha and lane-gamma, found {mnt_styles:?}"
    );
    assert_eq!(mnt_styles[0].2, mnt_styles[1].2);
    assert_eq!(mnt_styles[0].1, mnt_styles[1].1);
}
