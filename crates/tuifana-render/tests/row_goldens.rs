mod common;

use ratatui::layout::Size;
use tuifana_render::{HitKind, PanelRenderInput, RenderContext, Theme, render_panel};
use tuifana_source::demo::demo_row_panel;

#[test]
fn row_goldens_full_compact_tiny_and_edges() {
    let panel = demo_row_panel(100, "Core Telemetry", 0);
    let theme = Theme::kaamos();

    for (name, w, h, collapsed) in [
        ("row_full_80x3", 80, 3, false),
        ("row_compact_44x1", 44, 1, false),
        ("row_tiny_20x1", 20, 1, true),
    ] {
        let mut p = panel.clone();
        p.collapsed = collapsed;
        let out = render_panel(&PanelRenderInput {
            panel: &p,
            frames: &[],
            theme: &theme,
            size: Size::new(w, h),
            context: RenderContext {
                focused: name == "row_full_80x3",
                ..RenderContext::default()
            },
        });
        assert!(
            out.hit_regions
                .iter()
                .any(|hr| matches!(hr.kind, HitKind::RowToggle { panel_id: 100 }))
        );
        common::assert_golden(name, &out);
    }

    common::assert_panel_edge_goldens("row", &panel);
}
