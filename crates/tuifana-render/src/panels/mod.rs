//! Panel visualization renderers and explicit fallback table renderer.

pub mod barchart;
pub mod bargauge;
pub mod gauge;
pub mod geomap;
pub mod heatmap;
pub mod histogram;
pub mod piechart;
pub mod row;
pub mod stat;
pub mod table;
pub mod text_panel;
pub mod timeline;
pub mod timeseries;

use crate::chrome::{paint_empty_state, paint_error_body, paint_panel_chrome};
use crate::output::{PanelRenderInput, PanelRenderOutput, SizeClass};
use crate::text::write_text;
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use tuifana_model::{PanelType, format_value};

/// Render any `Panel` purely according to its `PanelType`.
///
/// Unknown or not-yet-implemented panel types never fail silently: they explicitly
/// display their panel type name and render their underlying frame data as a table.
#[must_use]
pub fn dispatch_panel(input: &PanelRenderInput<'_>) -> PanelRenderOutput {
    match input.panel.panel_type {
        PanelType::Row => row::render_row(input),
        PanelType::Stat => stat::render_stat(input),
        PanelType::Gauge => gauge::render_gauge(input),
        PanelType::BarGauge => bargauge::render_bargauge(input),
        PanelType::StateTimeline => timeline::render_state_timeline(input),
        PanelType::StatusHistory => timeline::render_status_history(input),
        PanelType::Table => table::render_table(input),
        PanelType::PieChart => piechart::render_piechart(input),
        PanelType::BarChart => barchart::render_barchart(input),
        PanelType::Text => text_panel::render_text(input),
        PanelType::Heatmap => heatmap::render_heatmap(input),
        PanelType::Histogram => histogram::render_histogram(input),
        PanelType::Geomap => geomap::render_geomap(input),
        PanelType::Timeseries => timeseries::render_timeseries(input),
        _ => render_fallback_table(input),
    }
}

/// Honest fallback renderer (DESIGN.md: "Anything else shows its type and its data
/// as a table, so data is always reachable.").
#[must_use]
pub fn render_fallback_table(input: &PanelRenderInput<'_>) -> PanelRenderOutput {
    let area = Rect::new(0, 0, input.size.width, input.size.height);
    let mut buffer = Buffer::empty(area);
    let mut hit_regions = Vec::new();
    let size_class = SizeClass::from_size(input.size);
    let type_name = input.panel.panel_type.as_str();
    let notices = vec![format!("fallback-table: panel type '{type_name}'")];

    let chrome = paint_panel_chrome(input, &mut buffer, &mut hit_regions, size_class);

    if let Some(err) = input.context.error {
        paint_error_body(&mut buffer, chrome.body, err, input.theme);
        return PanelRenderOutput {
            buffer,
            hit_regions,
            size_class,
            plot_area: None,
            x_domain: None,
            y_domain: None,
            y_right_domain: None,
            notices,
        };
    }

    let body = chrome.body;
    if body.width == 0 || body.height == 0 {
        return PanelRenderOutput {
            buffer,
            hit_regions,
            size_class,
            plot_area: None,
            x_domain: None,
            y_domain: None,
            y_right_domain: None,
            notices,
        };
    }

    let badge = format!("[panel: {type_name}]");
    write_text(
        &mut buffer,
        body.x,
        body.y,
        body.width,
        &badge,
        input.theme.ember_style(),
    );

    if body.height <= 1 {
        return PanelRenderOutput {
            buffer,
            hit_regions,
            size_class,
            plot_area: Some(body),
            x_domain: None,
            y_domain: None,
            y_right_domain: None,
            notices,
        };
    }

    let Some(frame) = input.frames.first() else {
        let rest = Rect::new(
            body.x,
            body.y.saturating_add(1),
            body.width,
            body.height.saturating_sub(1),
        );
        paint_empty_state(&mut buffer, rest, "No data", input.theme);
        return PanelRenderOutput {
            buffer,
            hit_regions,
            size_class,
            plot_area: Some(rest),
            x_domain: None,
            y_domain: None,
            y_right_domain: None,
            notices,
        };
    };

    let col_count = frame.fields.len().clamp(1, 6);
    let col_w = (body.width / (col_count as u16)).max(6);
    let header_y = body.y.saturating_add(1);
    for (ci, field) in frame.fields.iter().take(col_count).enumerate() {
        let x = body.x.saturating_add((ci as u16).saturating_mul(col_w));
        write_text(
            &mut buffer,
            x,
            header_y,
            col_w.saturating_sub(1),
            &field.name,
            input.theme.fog_style(),
        );
    }

    let max_rows = usize::from(body.height.saturating_sub(2)).min(frame.row_count());
    for row in 0..max_rows {
        let y = header_y.saturating_add(1 + row as u16);
        for (ci, field) in frame.fields.iter().take(col_count).enumerate() {
            let x = body.x.saturating_add((ci as u16).saturating_mul(col_w));
            let cell_str = if let Some(s) = field.as_str(row) {
                s.to_owned()
            } else if let Some(v) = field.as_f64(row) {
                format_value(v, None, Some(2)).text
            } else if let Some(t) = field.as_time(row) {
                tuifana_model::UtcDateTime::from_epoch_ms(t).format_iso_seconds()
            } else {
                "—".to_owned()
            };
            write_text(
                &mut buffer,
                x,
                y,
                col_w.saturating_sub(1),
                &cell_str,
                input.theme.panel_surface_style(),
            );
        }
    }

    PanelRenderOutput {
        buffer,
        hit_regions,
        size_class,
        plot_area: Some(body),
        x_domain: None,
        y_domain: None,
        y_right_domain: None,
        notices,
    }
}
