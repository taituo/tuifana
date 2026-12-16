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

use std::path::{Path, PathBuf};
use tuifana_render::PanelRenderOutput;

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
