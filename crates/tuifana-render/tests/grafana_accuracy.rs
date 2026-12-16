//! Regression tests for data accuracy bugs discovered by comparing TUIFANA
//! side-by-side against Grafana 11.4.0 on identical recorded `/api/ds/query` responses.

use ratatui::layout::Size;
use ratatui::style::Color;
use tuifana_frame::parse_recorded_frames_json;
use tuifana_model::{Panel, parse_dashboard_json};
use tuifana_render::{PanelRenderInput, RenderContext, Theme, buffer_to_plain_text, render_panel};

const ATLAS_DASHBOARD: &str = include_str!("../../../examples/panel-atlas.json");
const ATLAS_RECORDED: &str = include_str!("fixtures/grafana_11_4/panel-atlas.recorded.json");
const INCIDENT_DASHBOARD: &str = include_str!("../../../examples/incident-room.json");
const INCIDENT_RECORDED: &str = include_str!("fixtures/grafana_11_4/incident-room.recorded.json");

fn load_atlas_panel(panel_id: u32) -> Option<(Panel, tuifana_frame::RecordedFrames)> {
    let dash = parse_dashboard_json(ATLAS_DASHBOARD).ok()?;
    let panel = dash.panels.into_iter().find(|p| p.id == panel_id)?;
    let recorded = parse_recorded_frames_json(ATLAS_RECORDED).ok()?;
    Some((panel, recorded))
}

fn load_incident_panel(panel_id: u32) -> Option<(Panel, tuifana_frame::RecordedFrames)> {
    let dash = parse_dashboard_json(INCIDENT_DASHBOARD).ok()?;
    let panel = dash.panels.into_iter().find(|p| p.id == panel_id)?;
    let recorded = parse_recorded_frames_json(INCIDENT_RECORDED).ok()?;
    Some((panel, recorded))
}

fn buffer_lines(buf: &ratatui::buffer::Buffer) -> Vec<String> {
    buffer_to_plain_text(buf)
        .lines()
        .map(ToOwned::to_owned)
        .collect()
}

/// Bug (1): status-history must never hide a missing-data null by downsampling
/// 16 samples into 13 cells. `us-east-1` has a null at 11:32 which must stay visible
/// both when 1 cell per sample fits AND when narrow widths force merging.
#[test]
fn bug1_status_history_preserves_us_east_1_gap() {
    let Some((panel, recorded)) = load_atlas_panel(7) else {
        panic!("panel 7 fixture missing");
    };
    let frames = recorded.frames_for_panel(7);
    let theme = Theme::kaamos();
    let ctx = RenderContext {
        time_range: recorded.time_range,
        ..RenderContext::default()
    };

    // Normal width (76x14): 16 samples easily fit 1-per-cell without merging.
    let out = render_panel(&PanelRenderInput {
        panel: &panel,
        frames: &frames,
        theme: &theme,
        size: Size::new(76, 14),
        context: ctx.clone(),
    });
    let plot = out.plot_area.unwrap_or_default();
    let lines = buffer_lines(&out.buffer);
    let us_east_row = lines
        .iter()
        .position(|l| l.contains("us-east-1"))
        .unwrap_or(0);
    assert!(us_east_row > 0, "us-east-1 lane must be rendered");

    // Around 11:32 (sample index 8 of 16 -> roughly middle of plot), us-east-1 must have an
    // explicit empty/unfilled gap cell (`·`), NOT a colored tile turning the gap into WRN.
    let mut found_gap_in_us_east = false;
    let mid_start = plot.x + plot.width / 3;
    let mid_end = plot.x + (plot.width * 2) / 3;
    for cx in mid_start..mid_end {
        if let Some(cell) = out.buffer.cell((cx, us_east_row as u16))
            && cell.symbol() == "·"
            && cell.bg == theme.ice()
        {
            found_gap_in_us_east = true;
            break;
        }
    }
    assert!(
        found_gap_in_us_east,
        "us-east-1 11:32 gap vanished at normal width!\n{}",
        lines.join("\n")
    );

    // Very narrow width forcing sample merging (< 16 plot columns): gap must still be visibly
    // marked (`·`, `◌`, or `▄` half-cell) rather than silently swallowed as a solid tile.
    let narrow = render_panel(&PanelRenderInput {
        panel: &panel,
        frames: &frames,
        theme: &theme,
        size: Size::new(28, 12),
        context: ctx.clone(),
    });
    let n_lines = buffer_lines(&narrow.buffer);
    let n_row = n_lines
        .iter()
        .position(|l| l.contains("us-east"))
        .unwrap_or(0);
    let n_plot = narrow.plot_area.unwrap_or_default();
    let mut marked_gap_narrow = false;
    for ry in n_row.saturating_sub(1)..=(n_row + 1).min(narrow.buffer.area.height as usize - 1) {
        for cx in n_plot.left()..n_plot.right() {
            if let Some(cell) = narrow.buffer.cell((cx, ry as u16))
                && matches!(cell.symbol(), "·" | "◌" | "▄")
            {
                marked_gap_narrow = true;
                break;
            }
        }
    }
    assert!(
        marked_gap_narrow,
        "merged narrow status-history must mark buckets containing gaps!\n{}",
        n_lines.join("\n")
    );
}

/// Bug (2): pre-bucketed heatmap must label its equal-height rows with their real bucket
/// bounds (15, 30, 50, 80, 120, 180, 250, 350 ms), never a misleading linear 0..400 axis.
#[test]
fn bug2_heatmap_labels_real_bucket_bounds() {
    let Some((panel, recorded)) = load_atlas_panel(12) else {
        panic!("panel 12 fixture missing");
    };
    let frames = recorded.frames_for_panel(12);
    let theme = Theme::kaamos();
    let out = render_panel(&PanelRenderInput {
        panel: &panel,
        frames: &frames,
        theme: &theme,
        size: Size::new(100, 24),
        context: RenderContext {
            time_range: recorded.time_range,
            ..RenderContext::default()
        },
    });
    let lines = buffer_lines(&out.buffer);
    let joined = lines.join("\n");

    // Must contain actual bucket bounds like 15 ms, 50 ms, 180 ms, 350 ms — NOT bogus "200 ms" / "400 ms".
    for expected in ["15 ms", "50 ms", "120 ms", "350 ms"] {
        assert!(
            joined.contains(expected),
            "heatmap Y-axis missing real bucket bound '{expected}':\n{joined}"
        );
    }
    assert!(
        !joined.contains("400 ms"),
        "heatmap Y-axis must not use linear 400 ms tick for 350 ms top bucket:\n{joined}"
    );
}

/// Bug (3): histogram follows Grafana's bucketSize/bucketCount rules on recorded panel 13
/// (8 buckets, peak ~81, all 280 samples accounted for).
#[test]
fn bug3_histogram_matches_grafana_buckets_and_peak() {
    let Some((panel, recorded)) = load_atlas_panel(13) else {
        panic!("panel 13 fixture missing");
    };
    let frames = recorded.frames_for_panel(13);
    let theme = Theme::kaamos();
    let out = render_panel(&PanelRenderInput {
        panel: &panel,
        frames: &frames,
        theme: &theme,
        size: Size::new(100, 24),
        context: RenderContext::default(),
    });
    let (xmin, xmax) = out.x_domain.unwrap_or((0.0, 0.0));
    assert!(
        (xmin - 0.0).abs() < 1e-6 && (xmax - 32_000.0).abs() < 1e-6,
        "expected aligned domain [0, 32000], got [{xmin}, {xmax}]"
    );
    let (_ymin, ymax) = out.y_domain.unwrap_or((0.0, 0.0));
    assert!(
        (80.0..=100.0).contains(&ymax),
        "expected Y axis top near Grafana's ~81 peak (80..=100), got {ymax}"
    );
}

/// Bug (4): percent-stacked timeseries fills continuously across every column with data,
/// never leaving unpainted vertical stripes between samples.
#[test]
fn bug4_percent_stacked_timeseries_fill_is_continuous() {
    let Some((panel, recorded)) = load_atlas_panel(2) else {
        panic!("panel 2 fixture missing");
    };
    let frames = recorded.frames_for_panel(2);
    let theme = Theme::kaamos();
    let out = render_panel(&PanelRenderInput {
        panel: &panel,
        frames: &frames,
        theme: &theme,
        size: Size::new(100, 24),
        context: RenderContext {
            time_range: recorded.time_range,
            ..RenderContext::default()
        },
    });
    let plot = out.plot_area.unwrap_or_default();
    assert!(plot.width >= 20 && plot.height >= 6);

    // Every single column in the plot must have tinted background fill (bg != theme.ice()).
    let mid_y = plot.top() + plot.height / 2;
    let mut unpainted_cols = Vec::new();
    for cx in plot.left()..plot.right() {
        let has_tint = (plot.top()..plot.bottom()).any(|cy| {
            out.buffer
                .cell((cx, cy))
                .is_some_and(|c| c.bg != Color::Reset && c.bg != theme.ice())
        });
        if !has_tint {
            unpainted_cols.push((cx, mid_y));
        }
    }
    assert!(
        unpainted_cols.is_empty(),
        "percent-stacked timeseries left unpainted vertical stripes at {} columns: {:?}",
        unpainted_cols.len(),
        &unpainted_cols[..unpainted_cols.len().min(10)]
    );
}

/// Bug (5): barchart and histogram must never paint stray white (`theme.snow()`) blocks
/// below the zero line on the bottom baseline row.
#[test]
fn bug5_barchart_and_histogram_no_stray_white_blocks_below_zero() {
    let theme = Theme::kaamos();
    let snow = theme.snow();

    for panel_id in [10u32, 13u32] {
        let Some((panel, recorded)) = load_atlas_panel(panel_id) else {
            panic!("panel {panel_id} fixture missing");
        };
        let frames = recorded.frames_for_panel(panel_id);
        let out = render_panel(&PanelRenderInput {
            panel: &panel,
            frames: &frames,
            theme: &theme,
            size: Size::new(100, 24),
            context: RenderContext::default(),
        });
        let plot = out.plot_area.unwrap_or_default();
        assert!(plot.width > 0 && plot.height > 0);

        for cy in plot.top()..plot.bottom() {
            for cx in plot.left()..plot.right() {
                if let Some(cell) = out.buffer.cell((cx, cy)) {
                    assert_ne!(
                        cell.bg,
                        snow,
                        "panel {panel_id} painted stray white background at ({cx},{cy}) sym={:?}",
                        cell.symbol()
                    );
                    if cell.symbol() == "▄" || cell.symbol() == "▁" || cell.symbol() == "▂" {
                        assert_ne!(
                            cell.fg,
                            snow,
                            "panel {panel_id} painted stray white lower block at ({cx},{cy}) sym={:?}",
                            cell.symbol()
                        );
                    }
                }
            }
        }
    }
}

/// Bug (6): stat panel must never print `-0.0%` or `+0.0%` for small non-zero percent changes;
/// on recorded availability panel 3 it must match Grafana's `-0.00369%` and `0.012%`.
#[test]
fn bug6_stat_percent_change_never_prints_signed_zero() {
    let Some((panel, recorded)) = load_atlas_panel(3) else {
        panic!("panel 3 fixture missing");
    };
    let frames = recorded.frames_for_panel(3);
    let theme = Theme::kaamos();
    let out = render_panel(&PanelRenderInput {
        panel: &panel,
        frames: &frames,
        theme: &theme,
        size: Size::new(100, 16),
        context: RenderContext {
            time_range: recorded.time_range,
            ..RenderContext::default()
        },
    });
    let text = buffer_to_plain_text(&out.buffer);
    assert!(
        !text.contains("-0.0%") && !text.contains("+0.0%"),
        "stat printed signed zero for non-zero change:\n{text}"
    );
    assert!(
        text.contains("-0.00369%"),
        "stat missing -0.00369% for checkout:\n{text}"
    );
    assert!(
        text.contains("+0.012%"),
        "stat missing +0.012% for search:\n{text}"
    );
}

/// Bug (7): axis ticks must strictly use round steps (1, 2, 2.5, 5 * 10^k) — never awkward
/// fractions like `166.7 ms`, `83.3 ms`, or `333.3 c/m` — and write `0` instead of `0K req/s`.
#[test]
fn bug7_axis_ticks_use_round_steps_and_plain_zero() {
    let theme = Theme::kaamos();

    // Panel 1 of panel-atlas: dual axis (ms left, req/s right)
    let Some((p1, rec1)) = load_atlas_panel(1) else {
        panic!("panel 1 fixture missing");
    };
    let out1 = render_panel(&PanelRenderInput {
        panel: &p1,
        frames: &rec1.frames_for_panel(1),
        theme: &theme,
        size: Size::new(100, 18),
        context: RenderContext {
            time_range: rec1.time_range,
            ..RenderContext::default()
        },
    });
    let text1 = buffer_to_plain_text(&out1.buffer);
    for forbidden in ["166.7", "83.3", " 0K req/s"] {
        assert!(
            !text1.contains(forbidden),
            "panel 1 contains awkward axis tick '{forbidden}':\n{text1}"
        );
    }

    // Panel 5 of incident-room: 5xx % left, Orders/m (c/m) right
    let Some((p5, rec5)) = load_incident_panel(5) else {
        panic!("incident panel 5 fixture missing");
    };
    let out5 = render_panel(&PanelRenderInput {
        panel: &p5,
        frames: &rec5.frames_for_panel(5),
        theme: &theme,
        size: Size::new(100, 18),
        context: RenderContext {
            time_range: rec5.time_range,
            ..RenderContext::default()
        },
    });
    let text5 = buffer_to_plain_text(&out5.buffer);
    assert!(
        !text5.contains("333.3") && !text5.contains("166.7"),
        "incident panel 5 contains awkward c/m tick:\n{text5}"
    );

    // Direct axis builder verification across forced-min ranges.
    for (hi, unit) in [
        (250.0, Some("ms")),
        (450.0, Some("cpm")),
        (1000.0, Some("reqps")),
    ] {
        for max_ticks in 3..=6 {
            let ax = tuifana_render::axis::build_numeric_axis(
                0.0,
                hi,
                Some(0.0),
                None,
                max_ticks,
                unit,
                None,
            );
            let exp = ax.step.log10().floor();
            let norm_step = ax.step / 10.0_f64.powf(exp);
            let is_nice = [1.0, 2.0, 2.5, 5.0, 10.0]
                .iter()
                .any(|&m| (norm_step - m).abs() < 1e-6);
            assert!(
                is_nice,
                "step {} (mantissa {norm_step}) for 0..{hi} ({max_ticks} ticks) is not in 1/2/2.5/5",
                ax.step
            );
            for t in &ax.ticks {
                assert!(
                    !t.label.contains("0K "),
                    "zero tick must not contain '0K ': {:?}",
                    t.label
                );
            }
        }
    }
}

/// Bug (8): piechart must honor `options.reduceOptions.values`: when false (Grafana default),
/// reduce each numeric field to a single slice; when true, emit one slice per row.
#[test]
fn bug8_piechart_honors_reduce_options_values() {
    let Some((mut panel, recorded)) = load_atlas_panel(9) else {
        panic!("panel 9 fixture missing");
    };
    let frames = recorded.frames_for_panel(9);
    let theme = Theme::kaamos();

    // Explicitly `values: false` -> Grafana reduces the single numeric field `Requests` to 1 slice.
    panel.options = serde_json::json!({
        "pieType": "donut",
        "reduceOptions": { "values": false, "calcs": ["lastNotNull"] }
    });
    let out_false = render_panel(&PanelRenderInput {
        panel: &panel,
        frames: &frames,
        theme: &theme,
        size: Size::new(80, 16),
        context: RenderContext::default(),
    });
    let txt_false = buffer_to_plain_text(&out_false.buffer);
    assert!(
        txt_false.contains("Requests") && !txt_false.contains("eu-north-1"),
        "reduceOptions.values=false must reduce to single Requests slice, not per-row regions:\n{txt_false}"
    );

    // Explicitly `values: true` -> one slice per row (regions).
    panel.options = serde_json::json!({
        "pieType": "donut",
        "reduceOptions": { "values": true, "calcs": ["lastNotNull"] }
    });
    let out_true = render_panel(&PanelRenderInput {
        panel: &panel,
        frames: &frames,
        theme: &theme,
        size: Size::new(80, 16),
        context: RenderContext::default(),
    });
    let txt_true = buffer_to_plain_text(&out_true.buffer);
    assert!(
        txt_true.contains("eu-north-1") && txt_true.contains("us-east-1"),
        "reduceOptions.values=true must emit per-row regional slices:\n{txt_true}"
    );
}

/// Bug (9): when a dashboard sets no mappings on state-timeline / status-history, TUIFANA
/// must never guess ok/warn/crit colors from words like "OK" or "WRN".
#[test]
fn bug9_timeline_does_not_guess_colors_without_mappings() {
    let Some((mut panel, recorded)) = load_incident_panel(7) else {
        panic!("incident panel 7 fixture missing");
    };
    let frames = recorded.frames_for_panel(7);
    let theme = Theme::kaamos();
    let ctx = RenderContext {
        time_range: recorded.time_range,
        ..RenderContext::default()
    };

    // Strip all mappings so dashboard defines none.
    panel.field_config.defaults.mappings.clear();
    let out_unmapped = render_panel(&PanelRenderInput {
        panel: &panel,
        frames: &frames,
        theme: &theme,
        size: Size::new(84, 14),
        context: ctx.clone(),
    });
    let ok_bg = theme.adapt_rgb(theme.ok_rgb);
    let warn_bg = theme.adapt_rgb(theme.warn_rgb);
    let crit_bg = theme.adapt_rgb(theme.crit_rgb);
    let plot = out_unmapped.plot_area.unwrap_or_default();
    let mut guessed_semantic_bg = false;
    for cy in plot.top()..plot.bottom() {
        for cx in plot.left()..plot.right() {
            if let Some(cell) = out_unmapped.buffer.cell((cx, cy))
                && (cell.bg == ok_bg || cell.bg == warn_bg || cell.bg == crit_bg)
            {
                guessed_semantic_bg = true;
            }
        }
    }
    assert!(
        !guessed_semantic_bg,
        "unmapped status-history guessed ok/warn/crit colors from OK/WRN/ERR words!"
    );

    // With explicit mappings, OK/WRN/ERR MUST honor green/yellow/red.
    panel.field_config.defaults.mappings = vec![tuifana_model::ValueMapping::Value {
        options: [("OK", "green"), ("WRN", "yellow"), ("ERR", "red")]
            .into_iter()
            .map(|(k, c)| {
                (
                    k.to_owned(),
                    tuifana_model::MappingResult {
                        text: None,
                        color: Some(c.to_owned()),
                        index: None,
                    },
                )
            })
            .collect(),
    }];
    let out_mapped = render_panel(&PanelRenderInput {
        panel: &panel,
        frames: &frames,
        theme: &theme,
        size: Size::new(84, 14),
        context: ctx,
    });
    let plot_m = out_mapped.plot_area.unwrap_or_default();
    let mut saw_ok = false;
    let mut saw_warn = false;
    let mut saw_crit = false;
    for cy in plot_m.top()..plot_m.bottom() {
        for cx in plot_m.left()..plot_m.right() {
            if let Some(cell) = out_mapped.buffer.cell((cx, cy)) {
                saw_ok |= cell.bg == ok_bg;
                saw_warn |= cell.bg == warn_bg;
                saw_crit |= cell.bg == crit_bg;
            }
        }
    }
    assert!(
        saw_ok && saw_warn && saw_crit,
        "explicit mappings must render green/yellow/red (ok={saw_ok}, warn={saw_warn}, crit={saw_crit})"
    );
}

/// Polish (1): Stacked bar slices must each get their true share of eighths, never
/// merging a small slice into a neighbour or drawing 5xx too tall on search/inventory,
/// and any slice too small to draw must be marked in the legend.
#[test]
fn polish1_stacked_barchart_small_slices_never_steal_neighbor_color_or_height() {
    let Some((panel, recorded)) = load_atlas_panel(10) else {
        panic!("panel 10 fixture missing");
    };
    let frames = recorded.frames_for_panel(10);
    let theme = Theme::kaamos();
    let out = render_panel(&PanelRenderInput {
        panel: &panel,
        frames: &frames,
        theme: &theme,
        size: Size::new(68, 14),
        context: RenderContext::default(),
    });
    let plot = out.plot_area.unwrap_or_default();
    let red = theme.adapt_rgb(theme.crit_rgb);

    // Search is category index 2 of 5 (center third of plot), inventory is index 4 (rightmost fifth).
    // On `search` (5xx = 8 out of ~1000) and `inventory` (5xx = 5 out of ~1000), 5xx must NEVER
    // occupy more than 1 cell row (previously it swallowed 4xx + upper 2xx into a tall red block).
    let search_x0 = plot.x + (plot.width * 2) / 5;
    let search_x1 = plot.x + (plot.width * 3) / 5;
    let inv_x0 = plot.x + (plot.width * 4) / 5;
    let inv_x1 = plot.right();

    let count_red_rows = |x0: u16, x1: u16| -> usize {
        (plot.top()..plot.bottom())
            .filter(|&cy| {
                (x0..x1).any(|cx| {
                    out.buffer
                        .cell((cx, cy))
                        .is_some_and(|c| c.fg == red || c.bg == red)
                })
            })
            .count()
    };

    assert!(
        count_red_rows(search_x0, search_x1) <= 1,
        "5xx slice on search must not exceed 1 row"
    );
    assert!(
        count_red_rows(inv_x0, inv_x1) <= 1,
        "5xx slice on inventory must not exceed 1 row"
    );

    // When 5xx on inventory is too small to draw without stealing height, legend marks it.
    let txt = buffer_to_plain_text(&out.buffer);
    assert!(
        txt.contains("(<1px)") || count_red_rows(inv_x0, inv_x1) == 1,
        "tiny undrawn slice must be marked in the legend:\n{txt}"
    );
}

/// Polish (4): SVG serializer draws block and braille characters as vector shapes
/// (`<rect>` / `<circle>`) so fonts never leave hairline gaps across solid bars.
#[test]
fn polish4_svg_draws_blocks_and_braille_as_vector_shapes() {
    let Some((panel, recorded)) = load_atlas_panel(10) else {
        panic!("panel 10 fixture missing");
    };
    let theme = Theme::kaamos();
    let out = render_panel(&PanelRenderInput {
        panel: &panel,
        frames: &recorded.frames_for_panel(10),
        theme: &theme,
        size: Size::new(68, 14),
        context: RenderContext::default(),
    });
    let svg = out.to_svg(&theme);
    assert!(
        svg.contains("<rect ") && !svg.contains(">█</text>") && !svg.contains(">▄</text>"),
        "block characters must be emitted as <rect> shapes, not <text>"
    );

    let Some((ts_panel, ts_rec)) = load_atlas_panel(1) else {
        panic!("panel 1 fixture missing");
    };
    let ts_out = render_panel(&PanelRenderInput {
        panel: &ts_panel,
        frames: &ts_rec.frames_for_panel(1),
        theme: &theme,
        size: Size::new(80, 18),
        context: RenderContext {
            time_range: ts_rec.time_range,
            ..RenderContext::default()
        },
    });
    let ts_svg = ts_out.to_svg(&theme);
    assert!(
        ts_svg.contains("<circle "),
        "braille characters must be emitted as <circle> dot shapes"
    );
}
