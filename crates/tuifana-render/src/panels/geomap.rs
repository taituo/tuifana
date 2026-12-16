//! Geomap panel renderer: braille world coastlines (Natural Earth public-domain
//! simplified polylines), pan/zoom viewport projection, threshold-colored & sized
//! markers, spatial clustering with count badges, and Tiny 1-line mode.

use crate::canvas::BrailleCanvas;
use crate::chrome::{ChromeLayout, paint_empty_state, paint_error_body, paint_panel_chrome};
use crate::geodata::COASTLINES;
use crate::output::{
    GeoViewport, HitKind, HitRegion, PanelRenderInput, PanelRenderOutput, SizeClass,
};
use crate::text::{set_cell, text_width, write_text, write_text_right};
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use tuifana_frame::FieldKind;
use tuifana_model::{
    FieldConfig, Rgb, format_value, parse_color_spec, resolve_field_config, sanitize_terminal_text,
};

#[derive(Debug, Clone)]
struct GeoMarker {
    lat: f64,
    lon: f64,
    label: String,
    value: Option<f64>,
    rgb: Rgb,
    severity_rank: u8,
}

#[derive(Debug, Clone, Copy)]
struct GeoBounds {
    lon_min: f64,
    lon_max: f64,
    lat_min: f64,
    lat_max: f64,
}

#[derive(Debug, Clone)]
struct ScreenCluster {
    cx: u16,
    cy: u16,
    count: usize,
    label: String,
    peak_value: Option<f64>,
    rgb: Rgb,
    severity_rank: u8,
}

/// Render a Grafana `geomap` panel purely into a `PanelRenderOutput`.
#[must_use]
pub fn render_geomap(input: &PanelRenderInput<'_>) -> PanelRenderOutput {
    let area = Rect::new(0, 0, input.size.width, input.size.height);
    let mut buffer = Buffer::empty(area);
    let mut hit_regions = Vec::new();
    let mut notices = Vec::new();
    let size_class = SizeClass::from_size(input.size);
    let chrome = paint_panel_chrome(input, &mut buffer, &mut hit_regions, size_class);

    if let Some(err) = input.context.error {
        if area.height == 1 {
            let msg = format!("✖ {}: {err}", input.panel.title);
            write_text(
                &mut buffer,
                chrome.body.x,
                chrome.body.y,
                chrome.body.width,
                &msg,
                input.theme.crit_style(),
            );
        } else {
            paint_error_body(&mut buffer, chrome.body, err, input.theme);
        }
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

    let (markers, val_cfg, had_rows_without_coords) = extract_markers(input);
    if had_rows_without_coords {
        notices.push("missing lat/lon fields".to_owned());
    }

    if size_class == SizeClass::Tiny || chrome.body.height <= 2 {
        render_tiny_geomap(input, &mut buffer, chrome, &markers, &val_cfg);
        return PanelRenderOutput {
            buffer,
            hit_regions,
            size_class,
            plot_area: Some(chrome.body),
            x_domain: None,
            y_domain: None,
            y_right_domain: None,
            notices,
        };
    }

    let body = chrome.body;
    if input.frames.is_empty() || input.frames.iter().all(|f| f.row_count() == 0) {
        let no_val = input
            .panel
            .field_config
            .defaults
            .no_value
            .as_deref()
            .unwrap_or("No data");
        paint_empty_state(&mut buffer, body, no_val, input.theme);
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

    let show_footer = body.height >= 5;
    let footer_h = u16::from(show_footer);
    let map_area = Rect::new(
        body.x,
        body.y,
        body.width,
        body.height.saturating_sub(footer_h).max(1),
    );
    hit_regions.push(HitRegion {
        rect: map_area,
        kind: HitKind::PlotArea,
    });

    let vp = resolve_viewport(input);
    let mut canvas = BrailleCanvas::new(map_area.width, map_area.height);
    let pw = canvas.pixel_width() as f64;
    let ph = canvas.pixel_height() as f64;

    let zoom = vp.zoom.clamp(0.8, 32.0);
    let lon_span = 360.0 / zoom;
    // Preserve braille square proportions while ensuring world view always spans
    // latitudes from Patagonia to Scandinavia even on wide, short dashboard banners.
    let min_world_lat_span = 135.0 / zoom;
    let lat_span = (lon_span * (ph / pw.max(1.0)))
        .max(min_world_lat_span)
        .clamp(6.0, 168.0);
    let lon_min = vp.center_lon - lon_span * 0.5;
    let lon_max = vp.center_lon + lon_span * 0.5;
    let lat_min = (vp.center_lat - lat_span * 0.5).clamp(-85.0, 85.0);
    let lat_max = (vp.center_lat + lat_span * 0.5).clamp(-85.0, 85.0);

    let theme = input.theme;
    // Soft luminous fjord coastline tone on dark/light themes, clean dots in mono.
    let coast_rgb = theme.ridge_rgb.lerp(theme.fog_rgb, 0.45);
    let coast_color = theme.adapt_rgb(coast_rgb);

    // Subtle equator graticule underlay when Full
    if size_class == SizeClass::Full && lat_min < 0.0 && lat_max > 0.0 {
        let eq_y = ((lat_max / (lat_max - lat_min).max(1e-9))
            * f64::from(map_area.height.saturating_sub(1)))
        .round() as usize;
        canvas.draw_sparse_horizontal_underlay(eq_y, 4, "·", theme.ridge());
    }

    // Paint simplified Natural Earth world coastlines onto the braille canvas.
    let bounds = GeoBounds {
        lon_min,
        lon_max,
        lat_min,
        lat_max,
    };
    for poly in COASTLINES {
        for seg in poly.windows(2) {
            let (Some(&(lon0, lat0)), Some(&(lon1, lat1))) = (seg.first(), seg.get(1)) else {
                continue;
            };
            // Skip antimeridian wrap jumps
            if (lon1 - lon0).abs() > 120.0 {
                continue;
            }
            if let (Some((x0, y0)), Some((x1, y1))) = (
                project_px(lon0, lat0, bounds, pw, ph),
                project_px(lon1, lat1, bounds, pw, ph),
            ) {
                canvas.draw_line(x0, y0, x1, y1, coast_color);
            }
        }
    }

    canvas.paint(&mut buffer, map_area, theme.ice(), theme.is_no_color());

    // Project markers into cell coordinates and spatially cluster overlapping neighbors.
    let (v_min, v_max) = marker_value_bounds(&markers);
    let clusters = build_clusters(
        &markers, map_area, lon_min, lon_max, lat_min, lat_max, size_class,
    );

    // Track cells occupied by markers so labels never overwrite another marker!
    let mut occupied: Vec<(u16, u16)> = Vec::with_capacity(clusters.len() * 2);
    for cl in &clusters {
        occupied.push((cl.cx, cl.cy));
        if cl.count > 1 {
            occupied.push((cl.cx.saturating_add(1), cl.cy));
        }
    }

    // Paint markers & cluster badges
    for cl in &clusters {
        let style = if theme.is_no_color() {
            Style::default().add_modifier(Modifier::BOLD)
        } else {
            Style::default()
                .fg(theme.adapt_rgb(cl.rgb))
                .bg(theme.ice())
                .add_modifier(Modifier::BOLD)
        };
        if cl.count > 1 {
            let badge = format!("◉{}", cl.count);
            write_text(
                &mut buffer,
                cl.cx,
                cl.cy,
                map_area.right().saturating_sub(cl.cx),
                &badge,
                style,
            );
        } else {
            let glyph = marker_glyph(cl.peak_value, v_min, v_max);
            set_cell(&mut buffer, cl.cx, cl.cy, glyph, style);
        }
    }

    // Paint concise non-overlapping labels beside markers when Full or zoomed in
    if (size_class == SizeClass::Full || zoom >= 2.0) && !clusters.is_empty() {
        let lbl_style = if theme.is_no_color() {
            Style::default()
        } else {
            Style::default().fg(theme.snow()).bg(theme.ice())
        };
        for cl in &clusters {
            if cl.label.is_empty() {
                continue;
            }
            let badge_w = if cl.count > 1 {
                text_width(&format!("◉{}", cl.count)) as u16
            } else {
                1
            };
            let short_lbl: String = cl.label.chars().take(10).collect();
            let lw = text_width(&short_lbl) as u16;
            let lx = cl.cx.saturating_add(badge_w).saturating_add(1);
            if lx.saturating_add(lw) <= map_area.right() {
                let clear = (lx.saturating_sub(1)..=lx.saturating_add(lw)).all(|tx| {
                    tx == cl.cx.saturating_add(badge_w).saturating_sub(1)
                        || !occupied.contains(&(tx, cl.cy))
                });
                if clear {
                    set_cell(
                        &mut buffer,
                        cl.cx.saturating_add(badge_w),
                        cl.cy,
                        " ",
                        lbl_style,
                    );
                    write_text(&mut buffer, lx, cl.cy, lw, &short_lbl, lbl_style);
                    for tx in lx..lx.saturating_add(lw) {
                        occupied.push((tx, cl.cy));
                    }
                }
            }
        }
    }

    // Explicit notice if rows existed without lat/lon coordinates (Principle 2: never silent)
    if had_rows_without_coords && markers.is_empty() {
        let msg = "No lat/lon coordinate fields";
        let mw = (text_width(msg) as u16).min(map_area.width);
        let mx = map_area
            .x
            .saturating_add(map_area.width.saturating_sub(mw) / 2);
        let my = map_area.y.saturating_add(map_area.height / 2);
        write_text(&mut buffer, mx, my, mw, msg, theme.fog_style());
    }

    // Footer status line (marker count, clusters, peak value, viewport zoom)
    if show_footer {
        let fy = map_area.bottom();
        let left_info = if markers.is_empty() {
            "0 markers".to_owned()
        } else {
            let peak_str = markers
                .iter()
                .filter_map(|m| m.value)
                .fold(f64::NEG_INFINITY, f64::max);
            let clustered_n = clusters.iter().filter(|c| c.count > 1).count();
            let mut s = format!("{} points", markers.len());
            if clustered_n > 0 {
                s.push_str(&format!(" ({} clusters)", clusters.len()));
            }
            if peak_str.is_finite() {
                let fmt = format_value(peak_str, val_cfg.unit.as_deref(), val_cfg.decimals).text;
                s.push_str(&format!(" · max {fmt}"));
            }
            s
        };
        let right_info = format!("{:.1}x", zoom);
        let rw = (text_width(&right_info) as u16).min(body.width);
        write_text_right(
            &mut buffer,
            body.right(),
            fy,
            rw,
            &right_info,
            theme.fog_style(),
        );
        let lw = body.width.saturating_sub(rw).saturating_sub(1);
        if lw > 0 {
            write_text(&mut buffer, body.x, fy, lw, &left_info, theme.fog_style());
        }
    }

    PanelRenderOutput {
        buffer,
        hit_regions,
        size_class,
        plot_area: Some(map_area),
        x_domain: Some((lon_min, lon_max)),
        y_domain: Some((lat_min, lat_max)),
        y_right_domain: None,
        notices,
    }
}

fn resolve_viewport(input: &PanelRenderInput<'_>) -> GeoViewport {
    if let Some(vp) = input.context.geo_viewport {
        return vp;
    }
    let view = input.panel.options.get("view");
    let lat = view
        .and_then(|v| v.get("lat"))
        .and_then(serde_json::Value::as_f64)
        .filter(|v| v.is_finite())
        .unwrap_or(18.0);
    let lon = view
        .and_then(|v| v.get("lon"))
        .and_then(serde_json::Value::as_f64)
        .filter(|v| v.is_finite())
        .unwrap_or(10.0);
    let zoom = view
        .and_then(|v| v.get("zoom"))
        .and_then(serde_json::Value::as_f64)
        .filter(|v| v.is_finite() && *v > 0.0)
        .unwrap_or(1.0);
    GeoViewport {
        center_lat: lat,
        center_lon: lon,
        zoom,
    }
}

fn project_px(lon: f64, lat: f64, b: GeoBounds, pw: f64, ph: f64) -> Option<(i32, i32)> {
    let lon_span = (b.lon_max - b.lon_min).max(1e-9);
    let lat_span = (b.lat_max - b.lat_min).max(1e-9);
    let fx = (lon - b.lon_min) / lon_span;
    let fy = (b.lat_max - lat) / lat_span;
    // Allow slight off-screen slack so segments crossing the viewport edge clip cleanly.
    if !(-0.5..=1.5).contains(&fx) || !(-0.5..=1.5).contains(&fy) {
        return None;
    }
    let x = (fx * (pw - 1.0)).round() as i32;
    let y = (fy * (ph - 1.0)).round() as i32;
    Some((x, y))
}

fn extract_markers(input: &PanelRenderInput<'_>) -> (Vec<GeoMarker>, FieldConfig, bool) {
    let mut markers = Vec::new();
    let mut val_cfg = input.panel.field_config.defaults.clone();
    let mut had_rows_without_coords = false;

    for frame in input.frames {
        let rows = frame.row_count();
        if rows == 0 {
            continue;
        }
        let lat_idx = frame
            .fields
            .iter()
            .position(|f| f.kind() == FieldKind::Number && is_lat_name(&f.name));
        let lon_idx = frame
            .fields
            .iter()
            .position(|f| f.kind() == FieldKind::Number && is_lon_name(&f.name));
        let (Some(li), Some(lo)) = (lat_idx, lon_idx) else {
            had_rows_without_coords = true;
            continue;
        };
        let Some(lat_f) = frame.fields.get(li) else {
            continue;
        };
        let Some(lon_f) = frame.fields.get(lo) else {
            continue;
        };

        let val_field = frame
            .fields
            .iter()
            .enumerate()
            .find(|&(i, f)| i != li && i != lo && f.kind() == FieldKind::Number)
            .map(|(_, f)| f);
        let name_field = frame.fields.iter().find(|f| f.kind() == FieldKind::String);

        if let Some(vf) = val_field {
            val_cfg = resolve_field_config(
                &input.panel.field_config,
                &vf.name,
                "number",
                frame.ref_id.as_deref(),
                vf.config.as_ref(),
            );
        }

        let mut lo_v = f64::INFINITY;
        let mut hi_v = f64::NEG_INFINITY;
        if let Some(vf) = val_field {
            for r in 0..rows {
                if let Some(v) = vf.as_f64(r).filter(|x| x.is_finite()) {
                    lo_v = lo_v.min(v);
                    hi_v = hi_v.max(v);
                }
            }
        }
        let range_opt = if lo_v.is_finite() && hi_v.is_finite() && hi_v > lo_v {
            Some((lo_v, hi_v))
        } else {
            None
        };

        for r in 0..rows {
            let Some(lat) = lat_f
                .as_f64(r)
                .filter(|v| v.is_finite() && (-90.0..=90.0).contains(v))
            else {
                continue;
            };
            let Some(lon) = lon_f
                .as_f64(r)
                .filter(|v| v.is_finite() && (-180.0..=180.0).contains(v))
            else {
                continue;
            };
            let val = val_field
                .and_then(|vf| vf.as_f64(r))
                .filter(|v| v.is_finite());
            let label = name_field
                .and_then(|nf| nf.as_str(r))
                .map(sanitize_terminal_text)
                .unwrap_or_default();

            let tmatch = val.and_then(|v| val_cfg.thresholds.evaluate(v, range_opt));
            let severity_rank = tmatch.as_ref().map_or(0, |m| match m.severity {
                tuifana_model::ThresholdSeverity::Crit => 3,
                tuifana_model::ThresholdSeverity::Warn => 2,
                tuifana_model::ThresholdSeverity::Ok => 1,
                tuifana_model::ThresholdSeverity::Unknown => 0,
            });
            let rgb = tmatch
                .as_ref()
                .and_then(|m| parse_color_spec(&m.color))
                .and_then(|s| input.theme.resolve_color_spec(s))
                .unwrap_or_else(|| input.theme.series_rgb(0));

            markers.push(GeoMarker {
                lat,
                lon,
                label,
                value: val,
                rgb,
                severity_rank,
            });
        }
    }

    (markers, val_cfg, had_rows_without_coords)
}

fn build_clusters(
    markers: &[GeoMarker],
    map_area: Rect,
    lon_min: f64,
    lon_max: f64,
    lat_min: f64,
    lat_max: f64,
    size_class: SizeClass,
) -> Vec<ScreenCluster> {
    let lon_span = (lon_max - lon_min).max(1e-9);
    let lat_span = (lat_max - lat_min).max(1e-9);
    let cluster_dx: u16 = if size_class == SizeClass::Full { 2 } else { 3 };
    let cluster_dy: u16 = 1;

    let mut clusters: Vec<ScreenCluster> = Vec::new();
    for m in markers {
        if m.lon < lon_min || m.lon > lon_max || m.lat < lat_min || m.lat > lat_max {
            continue;
        }
        let fx = ((m.lon - lon_min) / lon_span).clamp(0.0, 1.0);
        let fy = ((lat_max - m.lat) / lat_span).clamp(0.0, 1.0);
        let cx = map_area
            .x
            .saturating_add((fx * f64::from(map_area.width.saturating_sub(1))).round() as u16);
        let cy = map_area
            .y
            .saturating_add((fy * f64::from(map_area.height.saturating_sub(1))).round() as u16);

        if let Some(existing) = clusters
            .iter_mut()
            .find(|c| c.cx.abs_diff(cx) <= cluster_dx && c.cy.abs_diff(cy) <= cluster_dy)
        {
            existing.count += 1;
            let replace_peak = match (existing.peak_value, m.value) {
                (Some(a), Some(b)) => b > a,
                (None, Some(_)) => true,
                _ => false,
            };
            if replace_peak {
                existing.peak_value = m.value;
            }
            if m.severity_rank > existing.severity_rank
                || (m.severity_rank == existing.severity_rank && replace_peak)
            {
                existing.severity_rank = m.severity_rank;
                existing.rgb = m.rgb;
                if !m.label.is_empty() {
                    existing.label = m.label.clone();
                }
            }
        } else {
            clusters.push(ScreenCluster {
                cx,
                cy,
                count: 1,
                label: m.label.clone(),
                peak_value: m.value,
                rgb: m.rgb,
                severity_rank: m.severity_rank,
            });
        }
    }
    clusters
}

fn marker_value_bounds(markers: &[GeoMarker]) -> (f64, f64) {
    let mut lo = f64::INFINITY;
    let mut hi = f64::NEG_INFINITY;
    for m in markers {
        if let Some(v) = m.value.filter(|x| x.is_finite()) {
            lo = lo.min(v);
            hi = hi.max(v);
        }
    }
    if !lo.is_finite() || !hi.is_finite() {
        (0.0, 1.0)
    } else {
        (lo, hi)
    }
}

fn marker_glyph(val: Option<f64>, v_min: f64, v_max: f64) -> &'static str {
    let Some(v) = val else {
        return "●";
    };
    if (v_max - v_min).abs() < 1e-12 {
        return "●";
    }
    let norm = ((v - v_min) / (v_max - v_min)).clamp(0.0, 1.0);
    if norm >= 0.75 {
        "◉"
    } else if norm >= 0.35 {
        "●"
    } else {
        "•"
    }
}

fn is_lat_name(name: &str) -> bool {
    let l = name.trim().to_ascii_lowercase();
    l == "lat" || l == "latitude"
}

fn is_lon_name(name: &str) -> bool {
    let l = name.trim().to_ascii_lowercase();
    l == "lon" || l == "lng" || l == "long" || l == "longitude"
}

fn render_tiny_geomap(
    input: &PanelRenderInput<'_>,
    buf: &mut Buffer,
    chrome: ChromeLayout,
    markers: &[GeoMarker],
    val_cfg: &FieldConfig,
) {
    let body = chrome.body;
    if body.width == 0 || body.height == 0 {
        return;
    }
    let right = if markers.is_empty() {
        "No data".to_owned()
    } else if let Some(top) = markers.iter().max_by(|a, b| {
        a.value
            .unwrap_or(f64::NEG_INFINITY)
            .total_cmp(&b.value.unwrap_or(f64::NEG_INFINITY))
    }) {
        let val_txt = top.value.map_or_else(String::new, |v| {
            format!(
                " {}",
                format_value(v, val_cfg.unit.as_deref(), val_cfg.decimals).text
            )
        });
        let more = if markers.len() > 1 {
            format!(" +{}", markers.len() - 1)
        } else {
            String::new()
        };
        if top.label.is_empty() {
            format!("{} pts{val_txt}", markers.len())
        } else {
            format!("{}{val_txt}{more}", top.label)
        }
    } else {
        format!("{} pts", markers.len())
    };
    let rw = (text_width(&right) as u16).min(body.width);
    write_text_right(
        buf,
        body.x.saturating_add(body.width),
        body.y,
        rw,
        &right,
        input.theme.fog_style(),
    );
    let rem = body.width.saturating_sub(rw).saturating_sub(1);
    if rem > 0 {
        let title = if input.panel.title.is_empty() {
            "geomap"
        } else {
            input.panel.title.as_str()
        };
        write_text(buf, body.x, body.y, rem, title, input.theme.title_style());
    }
}
