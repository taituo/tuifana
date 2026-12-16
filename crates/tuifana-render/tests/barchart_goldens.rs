mod common;

use ratatui::layout::Size;
use serde_json::json;
use tuifana_render::{PanelRenderInput, RenderContext, SizeClass, StreamMode, Theme, render_panel};
use tuifana_source::demo::{
    DEMO_NOW_MS, demo_barchart_frames, demo_barchart_panel, demo_time_range,
};

#[test]
fn barchart_goldens_full_compact_tiny_modes_and_edges() {
    let panel = demo_barchart_panel();
    let range = demo_time_range();
    let frames = demo_barchart_frames();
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
        size: Size::new(72, 16),
        context: ctx.clone(),
    });
    assert_eq!(full.size_class, SizeClass::Full);
    common::assert_golden("barchart_full_stacked_72x16", &full);

    let mut grouped = panel.clone();
    grouped.options = json!({ "orientation": "vertical", "stacking": "none" });
    let compact = render_panel(&PanelRenderInput {
        panel: &grouped,
        frames: &frames,
        theme: &theme,
        size: Size::new(44, 10),
        context: ctx.clone(),
    });
    assert_eq!(compact.size_class, SizeClass::Compact);
    common::assert_golden("barchart_compact_grouped_44x10", &compact);

    let mut horiz = panel.clone();
    horiz.options = json!({ "orientation": "horizontal", "stacking": "percent" });
    let h_out = render_panel(&PanelRenderInput {
        panel: &horiz,
        frames: &frames,
        theme: &theme,
        size: Size::new(60, 12),
        context: ctx.clone(),
    });
    common::assert_golden("barchart_horiz_percent_60x12", &h_out);

    let tiny = render_panel(&PanelRenderInput {
        panel: &panel,
        frames: &frames,
        theme: &theme,
        size: Size::new(40, 1),
        context: ctx,
    });
    assert_eq!(tiny.size_class, SizeClass::Tiny);
    common::assert_golden("barchart_tiny_40x1", &tiny);

    common::assert_panel_edge_goldens("barchart", &panel);
}

fn is_bar_glyph(sym: &str) -> bool {
    matches!(
        sym,
        "▁" | "▂" | "▃" | "▄" | "▅" | "▆" | "▇" | "█" | "▀" | "▔"
    )
}

fn find_tick_row(
    buf: &ratatui::buffer::Buffer,
    plot: ratatui::layout::Rect,
    needle: &str,
) -> Option<u16> {
    for y in plot.top()..plot.bottom() {
        let mut row = String::new();
        for x in 0..plot.left() {
            row.push_str(buf.cell((x, y)).map(|c| c.symbol()).unwrap_or(" "));
        }
        if let Some((left, _)) = row.split_once('┤')
            && left.split_whitespace().last() == Some(needle)
        {
            return Some(y);
        }
    }
    None
}

#[test]
fn bars_align_with_zero_and_value_ticks_for_positive_and_negative_values() {
    let theme = Theme::kaamos();
    let ctx = RenderContext {
        stream_mode: StreamMode::Static,
        ..RenderContext::default()
    };

    // Signed panel spanning -100 to +100 with bars at exact tick values (-100, -50, 0, 50, 100).
    let mut panel =
        tuifana_model::Panel::new(99, "Signed Bars", tuifana_model::PanelType::BarChart);
    panel.field_config.defaults.min = Some(-100.0);
    panel.field_config.defaults.max = Some(100.0);
    panel.options = json!({
        "orientation": "vertical",
        "stacking": "none",
        "legend": { "showLegend": false }
    });

    let mut df = tuifana_frame::DataFrame::new("signed");
    df.fields.push(tuifana_frame::Field::string(
        "Cat",
        vec![
            Some("neg100".to_owned()),
            Some("neg50".to_owned()),
            Some("zero".to_owned()),
            Some("pos50".to_owned()),
            Some("pos100".to_owned()),
        ],
    ));
    df.fields.push(tuifana_frame::Field::number(
        "Val",
        vec![
            Some(-100.0),
            Some(-50.0),
            Some(0.0),
            Some(50.0),
            Some(100.0),
        ],
    ));

    // Plot height = 17 (body height 19, x_axis_h = 2): H - 1 = 16 divides evenly by 4,
    // and max_ticks = 5 puts ticks -100, -50, 0, 50, 100 at exact rows 16, 12, 8, 4, 0!
    let out = render_panel(&PanelRenderInput {
        panel: &panel,
        frames: &[df],
        theme: &theme,
        size: Size::new(62, 20),
        context: ctx,
    });
    let plot = out.plot_area.expect("plot area");
    assert_eq!(plot.height, 17);
    let row_pos100 = find_tick_row(&out.buffer, plot, "100").expect("tick 100");
    let row_pos50 = find_tick_row(&out.buffer, plot, "50").expect("tick 50");
    let row_zero = find_tick_row(&out.buffer, plot, "0").expect("tick 0");
    let row_neg50 = find_tick_row(&out.buffer, plot, "-50").expect("tick -50");
    let row_neg100 = find_tick_row(&out.buffer, plot, "-100").expect("tick -100");
    assert!(row_pos100 < row_pos50 && row_pos50 < row_zero);
    assert!(row_zero < row_neg50 && row_neg50 < row_neg100);

    let group_w = plot.width / 5;
    let bar_col = |ci: u16| plot.x + ci * group_w + group_w / 2;
    let bar_rows = |ci: u16| -> Vec<u16> {
        let cx = bar_col(ci);
        (plot.top()..plot.bottom())
            .filter(|&y| {
                out.buffer
                    .cell((cx, y))
                    .is_some_and(|c| is_bar_glyph(c.symbol()))
            })
            .collect()
    };

    // -100 bar: starts at row_zero (▄ going down) and ends at row_neg100 (▀ at midline)
    let r_n100 = bar_rows(0);
    assert_eq!(r_n100.first().copied(), Some(row_zero));
    assert_eq!(r_n100.last().copied(), Some(row_neg100));
    assert_eq!(
        out.buffer.cell((bar_col(0), row_zero)).unwrap().symbol(),
        "▄"
    );
    assert_eq!(
        out.buffer.cell((bar_col(0), row_neg100)).unwrap().symbol(),
        "▀"
    );

    // -50 bar: starts at row_zero (▄) and ends at row_neg50 (▀ at midline)
    let r_n50 = bar_rows(1);
    assert_eq!(r_n50.first().copied(), Some(row_zero));
    assert_eq!(r_n50.last().copied(), Some(row_neg50));
    assert_eq!(
        out.buffer.cell((bar_col(1), row_zero)).unwrap().symbol(),
        "▄"
    );
    assert_eq!(
        out.buffer.cell((bar_col(1), row_neg50)).unwrap().symbol(),
        "▀"
    );

    // 0 bar: no bar ink above or below zero line
    assert!(
        bar_rows(2).is_empty(),
        "zero-value bar must draw no bar ink"
    );

    // +50 bar: starts at row_zero (▀ going up) and ends at row_pos50 (▄ at midline)
    let r_p50 = bar_rows(3);
    assert_eq!(r_p50.first().copied(), Some(row_pos50));
    assert_eq!(r_p50.last().copied(), Some(row_zero));
    assert_eq!(
        out.buffer.cell((bar_col(3), row_zero)).unwrap().symbol(),
        "▀"
    );
    assert_eq!(
        out.buffer.cell((bar_col(3), row_pos50)).unwrap().symbol(),
        "▄"
    );

    // +100 bar: starts at row_zero (▀) and ends at row_pos100 (▄ at midline)
    let r_p100 = bar_rows(4);
    assert_eq!(r_p100.first().copied(), Some(row_pos100));
    assert_eq!(r_p100.last().copied(), Some(row_zero));
    assert_eq!(
        out.buffer.cell((bar_col(4), row_zero)).unwrap().symbol(),
        "▀"
    );
    assert_eq!(
        out.buffer.cell((bar_col(4), row_pos100)).unwrap().symbol(),
        "▄"
    );
}

#[test]
fn narrow_barchart_preserves_all_category_names() {
    let panel = demo_barchart_panel();
    let frames = demo_barchart_frames();
    let theme = Theme::kaamos();
    let out = render_panel(&PanelRenderInput {
        panel: &panel,
        frames: &frames,
        theme: &theme,
        size: Size::new(29, 12),
        context: RenderContext::default(),
    });
    let txt = out.to_plain_text();
    for prefix in ["api", "check", "sear", "auth", "bill"] {
        assert!(
            txt.contains(prefix),
            "expected category {prefix:?} to remain visible at narrow width:\n{txt}"
        );
    }
}
