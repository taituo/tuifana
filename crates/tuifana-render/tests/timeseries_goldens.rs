mod common;

use ratatui::layout::Size;
use tuifana_model::ThresholdsStyleMode;
use tuifana_render::chart::strokes::is_series_ink_symbol;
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

#[test]
fn timeseries_edge_case_goldens() {
    let panel = demo_timeseries_panel();
    common::assert_panel_edge_goldens("timeseries", &panel);
}

#[test]
fn threshold_labels_never_overwrite_series_ink() {
    let range = demo_time_range();
    let frames = demo_timeseries_frames(range);
    let annotations = demo_annotations(range);
    let theme = Theme::kaamos();

    for (w, h) in [(100, 24), (80, 24), (44, 10), (36, 9)] {
        let panel_on = demo_timeseries_panel();
        let mut panel_off = demo_timeseries_panel();
        panel_off.field_config.defaults.custom.thresholds_style.mode = ThresholdsStyleMode::Off;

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

        let out_on = render_panel(&PanelRenderInput {
            panel: &panel_on,
            frames: &frames,
            theme: &theme,
            size: Size::new(w, h),
            context: ctx.clone(),
        });
        let out_off = render_panel(&PanelRenderInput {
            panel: &panel_off,
            frames: &frames,
            theme: &theme,
            size: Size::new(w, h),
            context: ctx,
        });

        let plot = out_on.plot_area.expect("plot_area present");
        assert_eq!(out_off.plot_area, Some(plot));

        for y in plot.top()..plot.bottom() {
            for x in plot.left()..plot.right() {
                let sym_off = out_off.buffer.cell((x, y)).unwrap().symbol();
                let sym_on = out_on.buffer.cell((x, y)).unwrap().symbol();
                if is_series_ink_symbol(sym_off) {
                    assert_eq!(
                        sym_on, sym_off,
                        "threshold label overwrote series ink at ({x},{y}) for {w}x{h}: expected {sym_off:?}, got {sym_on:?}"
                    );
                }
            }
        }
    }
}

#[test]
fn shared_braille_cells_keep_every_series_visible_within_two_columns() {
    use tuifana_frame::extract_time_series;

    let panel = demo_timeseries_panel();
    let range = demo_time_range();
    let frames = demo_timeseries_frames(range);
    let theme = Theme::kaamos();
    let extracted = extract_time_series(&frames);

    for (w, h) in [(80, 24), (130, 24)] {
        let out = render_panel(&PanelRenderInput {
            panel: &panel,
            frames: &frames,
            theme: &theme,
            size: Size::new(w, h),
            context: RenderContext {
                time_range: Some(range),
                now_ms: Some(DEMO_NOW_MS),
                data_updated_ms: Some(DEMO_NOW_MS),
                ..RenderContext::default()
            },
        });
        let plot = out.plot_area.expect("plot area");
        let span = range.duration_ms() as f64;

        for (s_idx, s) in extracted.iter().enumerate() {
            let expected_color = theme.series_color(s_idx);
            let mut missing_run = 0usize;

            for dx in 0..plot.width {
                let col_t0 =
                    range.from_ms + ((f64::from(dx) / f64::from(plot.width)) * span).round() as i64;
                let col_t1 = range.from_ms
                    + ((f64::from(dx + 1) / f64::from(plot.width)) * span).round() as i64;

                let has_data_in_col =
                    s.times.iter().zip(s.values.iter()).any(|(&t, &v)| {
                        t >= col_t0 && t <= col_t1 && v.is_some_and(f64::is_finite)
                    });

                if !has_data_in_col {
                    missing_run = 0;
                    continue;
                }

                let x = plot.left() + dx;
                let visible_in_col = (plot.top()..plot.bottom()).any(|y| {
                    let cell = out.buffer.cell((x, y)).unwrap();
                    cell.fg == expected_color && is_series_ink_symbol(cell.symbol())
                });

                if visible_in_col {
                    missing_run = 0;
                } else {
                    missing_run += 1;
                    assert!(
                        missing_run <= 2,
                        "series '{}' ({s_idx}) vanished for {missing_run} consecutive columns at dx={dx} ({w}x{h})",
                        s.name
                    );
                }
            }
        }
    }
}

#[test]
fn svg_export_preserves_every_non_blank_cell_and_color() {
    use tuifana_render::svg::{resolve_cell_colors, rgb_hex};

    let out = render_demo_timeseries(80, 24);
    let theme = Theme::kaamos();
    let svg = out.to_svg(&theme);
    let area = *out.buffer.area();

    for y in area.top()..area.bottom() {
        for x in area.left()..area.right() {
            let cell = out.buffer.cell((x, y)).unwrap();
            let sym = cell.symbol();
            if sym.is_empty() || sym == " " {
                continue;
            }
            let (fg, bg) = resolve_cell_colors(
                cell.fg,
                cell.bg,
                cell.modifier,
                theme.snow_rgb,
                theme.night_rgb,
                &theme,
            );
            let needle = format!(
                "fill=\"{}\" data-cell=\"{x},{y}\" data-bg=\"{}\"",
                rgb_hex(fg),
                rgb_hex(bg)
            );
            assert!(
                svg.contains(&needle),
                "SVG missing non-blank cell ({x},{y}) ({sym:?}): expected {needle}"
            );
        }
    }
}
