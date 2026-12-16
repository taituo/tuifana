//! Regression tests for data accuracy bugs discovered by comparing TUIFANA
//! side-by-side against Grafana 11.4.0 on identical recorded `/api/ds/query` responses.

use ratatui::layout::Size;
use ratatui::style::Color;
use tuifana_frame::parse_recorded_frames_json;
use tuifana_model::{Panel, parse_dashboard_json};
use tuifana_render::{PanelRenderInput, RenderContext, Theme, buffer_to_plain_text, render_panel};

const ATLAS_DASHBOARD: &str = include_str!("../../../examples/panel-atlas.json");
const ATLAS_RECORDED: &str = include_str!("fixtures/grafana_11_4/panel-atlas.recorded.json");

fn load_atlas_panel(panel_id: u32) -> Option<(Panel, tuifana_frame::RecordedFrames)> {
    let dash = parse_dashboard_json(ATLAS_DASHBOARD).ok()?;
    let panel = dash.panels.into_iter().find(|p| p.id == panel_id)?;
    let recorded = parse_recorded_frames_json(ATLAS_RECORDED).ok()?;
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
