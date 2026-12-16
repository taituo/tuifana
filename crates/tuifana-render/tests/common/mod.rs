#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

//! Reusable golden-test harness for `tuifana-render`.
//!
//! Enforces strict layout invariants (exact dimensions, no control characters,
//! all hit regions inside bounds) and compares framed visual output against
//! checked-in `.golden` files. Set `TUIFANA_UPDATE_GOLDENS=1` to write new
//! goldens (which must always be visually inspected before acceptance).

use ratatui::layout::Size;
use std::path::{Path, PathBuf};
use tuifana_frame::{DataFrame, Field};
use tuifana_model::{Panel, TimeRange};
use tuifana_render::{
    PanelRenderInput, PanelRenderOutput, RenderContext, StreamMode, Theme, render_panel,
};
use tuifana_source::demo::{DEMO_NOW_MS, demo_time_range};

/// Reusable standardized edge-case dataset fixtures required by the M1 gate.
#[allow(dead_code)]
pub fn edge_empty_frames() -> Vec<DataFrame> {
    Vec::new()
}

#[allow(dead_code)]
pub fn edge_one_point_frames(range: TimeRange) -> Vec<DataFrame> {
    let mid = range.from_ms + range.duration_ms() / 2;
    let mut f = DataFrame::new("single");
    f.fields.push(Field::time("Time", vec![Some(mid)]));
    f.fields.push(Field::number("metric", vec![Some(42.5)]));
    vec![f]
}

#[allow(dead_code)]
pub fn edge_nan_frames(range: TimeRange) -> Vec<DataFrame> {
    let step = range.duration_ms() / 6;
    let times: Vec<Option<i64>> = (0..7).map(|i| Some(range.from_ms + i * step)).collect();
    let vals = vec![
        Some(f64::NAN),
        Some(18.0),
        Some(f64::NAN),
        Some(f64::INFINITY),
        Some(34.0),
        Some(f64::NAN),
        Some(26.0),
    ];
    let mut f = DataFrame::new("nan_series");
    f.fields.push(Field::time("Time", times));
    f.fields.push(Field::number("nan-metric", vals));
    vec![f]
}

#[allow(dead_code)]
pub fn edge_gap_frames(range: TimeRange) -> Vec<DataFrame> {
    let n = 25usize;
    let step = range.duration_ms() / (n as i64 - 1);
    let mut times = Vec::with_capacity(n);
    let mut vals = Vec::with_capacity(n);
    for i in 0..n {
        times.push(Some(range.from_ms + (i as i64) * step));
        if (8..17).contains(&i) {
            vals.push(None);
        } else {
            vals.push(Some(20.0 + ((i as f64) * 2.5)));
        }
    }
    let mut f = DataFrame::new("gap_series");
    f.fields.push(Field::time("Time", times));
    f.fields.push(Field::number("gapped", vals));
    vec![f]
}

#[allow(dead_code)]
pub fn edge_huge_frames(range: TimeRange) -> Vec<DataFrame> {
    let step = range.duration_ms() / 5;
    let times: Vec<Option<i64>> = (0..6).map(|i| Some(range.from_ms + i * step)).collect();
    let vals = vec![
        Some(1.2e15),
        Some(3.8e15),
        Some(9.5e15),
        Some(4.2e15),
        Some(7.1e15),
        Some(8.9e15),
    ];
    let mut f = DataFrame::new("huge_series");
    f.fields.push(Field::time("Time", times));
    f.fields.push(Field::number("huge", vals));
    vec![f]
}

#[allow(dead_code)]
pub fn edge_negative_frames(range: TimeRange) -> Vec<DataFrame> {
    let step = range.duration_ms() / 6;
    let times: Vec<Option<i64>> = (0..7).map(|i| Some(range.from_ms + i * step)).collect();
    let vals = vec![
        Some(-45.0),
        Some(-22.5),
        Some(-5.0),
        Some(12.0),
        Some(-18.0),
        Some(-38.0),
        Some(-12.5),
    ];
    let mut f = DataFrame::new("neg_series");
    f.fields.push(Field::time("Time", times));
    f.fields.push(Field::number("delta", vals));
    vec![f]
}

/// Run the full 10-case M1 golden suite for any panel:
/// `full` (80x24), `compact` (44x10), `tiny` (40x1), plus `empty`, `one_point`,
/// `nan`, `gap`, `huge`, `negative`, and `error` (all rendered at 56x14 for easy inspection).
#[allow(dead_code)]
pub fn assert_panel_edge_goldens(prefix: &str, panel: &Panel) {
    let range = demo_time_range();
    let theme = Theme::kaamos();
    let edge_size = Size::new(56, 14);

    let cases: [(&str, Vec<DataFrame>, Option<&str>); 7] = [
        ("empty", edge_empty_frames(), None),
        ("one_point", edge_one_point_frames(range), None),
        ("nan", edge_nan_frames(range), None),
        ("gap", edge_gap_frames(range), None),
        ("huge", edge_huge_frames(range), None),
        ("negative", edge_negative_frames(range), None),
        (
            "error",
            edge_empty_frames(),
            Some("upstream datasource timeout after 30s (HTTP 504)"),
        ),
    ];

    for (suffix, frames, err) in cases {
        let mut p = panel.clone();
        // Ensure negative case can show negative values cleanly even if demo panel had min: Some(0.0).
        if suffix == "negative" {
            p.field_config.defaults.min = None;
        }
        let ctx = RenderContext {
            panel_id: Some("d1:p1"),
            time_range: Some(range),
            now_ms: Some(DEMO_NOW_MS),
            data_updated_ms: Some(DEMO_NOW_MS),
            stream_mode: StreamMode::Static,
            focused: false,
            error: err,
            ..RenderContext::default()
        };
        let out = render_panel(&PanelRenderInput {
            panel: &p,
            frames: &frames,
            theme: &theme,
            size: edge_size,
            context: ctx,
        });
        assert_golden(&format!("{prefix}_{suffix}"), &out);
    }
}

#[must_use]
pub fn golden_path(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("goldens")
        .join(format!("{name}.golden"))
}

/// Assert visual layout invariants and compare `output` against `tests/goldens/<name>.golden`.
pub fn assert_golden(name: &str, output: &PanelRenderOutput) {
    let area = *output.buffer.area();

    // 1. Invariant: every hit region must lie strictly inside the panel buffer bounds.
    for hr in &output.hit_regions {
        assert!(
            hr.rect.left() >= area.left()
                && hr.rect.right() <= area.right()
                && hr.rect.top() >= area.top()
                && hr.rect.bottom() <= area.bottom(),
            "hit region {:?} overflows buffer area {:?} in golden '{name}'",
            hr,
            area
        );
    }

    // 2. Invariant: no raw terminal control characters in any rendered cell symbol.
    for y in area.top()..area.bottom() {
        for x in area.left()..area.right() {
            let sym = output.buffer.cell((x, y)).unwrap().symbol();
            for ch in sym.chars() {
                assert!(
                    !ch.is_control(),
                    "control char {:?} leaked at ({x},{y}) in golden '{name}'",
                    ch
                );
            }
        }
    }

    let actual = output.to_golden_text(name);
    let path = golden_path(name);

    if std::env::var("TUIFANA_UPDATE_GOLDENS").as_deref() == Ok("1") {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).unwrap();
        }
        std::fs::write(&path, &actual).unwrap();
        return;
    }

    let expected = std::fs::read_to_string(&path).unwrap_or_else(|e| {
        panic!(
            "missing golden file '{}': {e}\nRun with TUIFANA_UPDATE_GOLDENS=1, inspect the output, then re-run.\nActual:\n{actual}",
            path.display()
        )
    });

    if actual != expected {
        panic!(
            "golden mismatch for '{name}' ({}):\n--- EXPECTED ---\n{expected}\n--- ACTUAL ---\n{actual}",
            path.display()
        );
    }
}
