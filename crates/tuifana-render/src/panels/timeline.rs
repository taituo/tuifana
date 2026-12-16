//! State-Timeline and Status-History panel renderers.
//!
//! - `state-timeline`: merges contiguous identical states into colored horizontal
//!   spans with state labels centered inside each span when they fit, leaving gaps empty.
//! - `status-history`: renders discrete per-bucket status tiles across time.

use crate::chart::axes::paint_time_x_axis_tz;
use crate::chrome::{ChromeLayout, paint_empty_state, paint_error_body, paint_panel_chrome};
use crate::output::{HitKind, HitRegion, PanelRenderInput, PanelRenderOutput, SizeClass};
use crate::text::{set_cell, text_width, write_text, write_text_right};
use crate::theme::Theme;
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use tuifana_frame::FieldKind;
use tuifana_model::{
    Rgb, TimeRange, apply_value_mappings, classify_threshold_color, format_value, parse_color_spec,
    resolve_field_config, sanitize_terminal_text,
};

#[derive(Debug, Clone)]
pub(crate) struct StatePoint {
    pub time_ms: i64,
    pub state: Option<ResolvedState>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ResolvedState {
    pub label: String,
    pub glyph: &'static str,
    pub rgb: Rgb,
}

#[derive(Debug, Clone)]
pub(crate) struct StateLane {
    pub name: String,
    pub points: Vec<StatePoint>,
}

/// Render a Grafana `state-timeline` panel (merged spans with labels inside).
#[must_use]
pub fn render_state_timeline(input: &PanelRenderInput<'_>) -> PanelRenderOutput {
    render_timeline_impl(input, false)
}

/// Render a Grafana `status-history` panel (discrete status cells across time).
#[must_use]
pub fn render_status_history(input: &PanelRenderInput<'_>) -> PanelRenderOutput {
    render_timeline_impl(input, true)
}

fn render_timeline_impl(input: &PanelRenderInput<'_>, discrete_cells: bool) -> PanelRenderOutput {
    let area = Rect::new(0, 0, input.size.width, input.size.height);
    let mut buffer = Buffer::empty(area);
    let mut hit_regions = Vec::new();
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
            notices: Vec::new(),
        };
    }

    let lanes = extract_lanes(input);
    let has_any = lanes
        .iter()
        .any(|l| l.points.iter().any(|p| p.state.is_some()));

    if size_class == SizeClass::Tiny || chrome.body.height <= 2 {
        render_tiny_timeline(input, &mut buffer, chrome, &lanes);
        return PanelRenderOutput {
            buffer,
            hit_regions,
            size_class,
            plot_area: Some(chrome.body),
            x_domain: compute_lane_range(&lanes, input.context.time_range)
                .map(|r| (r.from_ms as f64, r.to_ms as f64)),
            y_domain: None,
            y_right_domain: None,
            notices: Vec::new(),
        };
    }

    let body = chrome.body;
    if !has_any {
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
            x_domain: input
                .context
                .time_range
                .map(|r| (r.from_ms as f64, r.to_ms as f64)),
            y_domain: None,
            y_right_domain: None,
            notices: Vec::new(),
        };
    }

    let Some(x_range) = compute_lane_range(&lanes, input.context.time_range) else {
        paint_empty_state(&mut buffer, body, "No data", input.theme);
        return PanelRenderOutput {
            buffer,
            hit_regions,
            size_class,
            plot_area: Some(body),
            x_domain: None,
            y_domain: None,
            y_right_domain: None,
            notices: Vec::new(),
        };
    };

    let base_x_axis_h: u16 = u16::from(body.height >= 4);
    let max_lanes_avail = body.height.saturating_sub(base_x_axis_h).max(1);

    // Fixed clean left label column (bounded consistently so lanes align vertically).
    let raw_max_label = lanes.iter().map(|l| text_width(&l.name)).max().unwrap_or(6);
    let max_label_w = (raw_max_label.clamp(6, 16) as u16).min(body.width / 3);
    let label_col_w = if max_label_w > 0 {
        max_label_w.saturating_add(2)
    } else {
        0
    };
    let plot_x = body.x.saturating_add(label_col_w);
    let plot_w = body.width.saturating_sub(label_col_w);
    if plot_w < 6 {
        paint_empty_state(&mut buffer, body, "Too narrow", input.theme);
        return PanelRenderOutput {
            buffer,
            hit_regions,
            size_class,
            plot_area: None,
            x_domain: None,
            y_domain: None,
            y_right_domain: None,
            notices: Vec::new(),
        };
    }

    // Let lanes grow taller to fill available vertical space without empty dead rows
    // at the bottom, and place the X axis directly beneath the last lane.
    let max_lanes = usize::from(max_lanes_avail).max(1);
    let overflowed = lanes.len() > max_lanes;
    let shown = if overflowed && max_lanes >= 2 {
        max_lanes - 1
    } else {
        lanes.len().min(max_lanes)
    };
    // Reserve the crisp X-axis rule line when full or when a spare row remains after growing lanes.
    let want_rule_first = size_class == SizeClass::Full && body.height >= 7;
    let mut show_x_rule = want_rule_first;
    let mut x_axis_h: u16 = if body.height >= 4 {
        1 + u16::from(show_x_rule)
    } else {
        0
    };
    let mut lanes_h = body.height.saturating_sub(x_axis_h).max(1);
    let usable_lanes_h = if overflowed {
        lanes_h.saturating_sub(1)
    } else {
        lanes_h
    };
    let (band_h, gap_h, thin_seam) = if shown == 0 {
        (1u16, 0u16, false)
    } else if shown == 1 {
        (usable_lanes_h.clamp(1, 5), 0, false)
    } else {
        let gaps = (shown - 1) as u16;
        let band_with_gap = usable_lanes_h.saturating_sub(gaps) / (shown as u16);
        if band_with_gap >= 2 {
            (band_with_gap.min(5), 1, false)
        } else if usable_lanes_h >= (shown as u16).saturating_mul(2) {
            (2, 0, true)
        } else {
            let g = u16::from(usize::from(usable_lanes_h) >= shown + (shown - 1));
            (1, g, false)
        }
    };
    let used_lanes_h = (shown as u16)
        .saturating_mul(band_h)
        .saturating_add(((shown.saturating_sub(1)) as u16).saturating_mul(gap_h))
        .saturating_add(u16::from(overflowed))
        .min(lanes_h);
    // If we have an extra unused row and didn't show the X-axis rule yet, show it now!
    if !show_x_rule && x_axis_h == 1 && used_lanes_h.saturating_add(2) <= body.height {
        show_x_rule = true;
        x_axis_h = 2;
        lanes_h = body.height.saturating_sub(x_axis_h).max(1);
    }
    let plot_area = Rect::new(plot_x, body.y, plot_w, used_lanes_h.min(lanes_h));
    hit_regions.push(HitRegion {
        rect: plot_area,
        kind: HitKind::PlotArea,
    });

    // Compute shared sorted discrete timestamps across lanes inside x_range for status-history
    // so every sample gets its own cell whenever it fits and all lanes align vertically.
    let discrete_grid: Vec<i64> = if discrete_cells {
        collect_discrete_grid(&lanes, x_range)
    } else {
        Vec::new()
    };

    for (idx, lane) in lanes.iter().take(shown).enumerate() {
        let y0 = body
            .y
            .saturating_add((idx as u16).saturating_mul(band_h.saturating_add(gap_h)));
        if y0 >= plot_area.bottom() {
            break;
        }
        let label_y = if thin_seam {
            y0
        } else {
            y0.saturating_add(band_h.saturating_sub(1) / 2)
                .min(plot_area.bottom().saturating_sub(1))
        };
        write_text(
            &mut buffer,
            body.x,
            label_y,
            max_label_w,
            &lane.name,
            input.theme.panel_surface_style(),
        );
        if discrete_cells {
            paint_status_history_lane(
                &mut buffer,
                plot_x,
                y0,
                plot_w,
                band_h,
                thin_seam && idx + 1 < shown,
                lane,
                &discrete_grid,
                x_range,
                input.theme,
            );
        } else {
            paint_state_timeline_lane(
                &mut buffer,
                plot_x,
                y0,
                plot_w,
                band_h,
                thin_seam && idx + 1 < shown,
                lane,
                x_range,
                input.theme,
            );
        }
    }

    if overflowed {
        let omitted = lanes.len().saturating_sub(shown);
        let y = plot_area.bottom().saturating_sub(1);
        write_text(
            &mut buffer,
            body.x,
            y,
            body.width,
            &format!("+{omitted} more"),
            input.theme.fog_style(),
        );
    }

    // Shared crosshair highlight
    if let Some(ch_ms) = input.context.crosshair_time_ms
        && ch_ms >= x_range.from_ms
        && ch_ms <= x_range.to_ms
        && x_range.duration_ms() > 0
    {
        let frac =
            ((ch_ms - x_range.from_ms) as f64 / (x_range.duration_ms() as f64)).clamp(0.0, 1.0);
        let cx = plot_x.saturating_add((frac * f64::from(plot_w.saturating_sub(1))).round() as u16);
        for ry in plot_area.top()..plot_area.bottom() {
            set_cell(&mut buffer, cx, ry, "│", input.theme.ember_style());
        }
    }

    if x_axis_h > 0 {
        hit_regions.push(HitRegion {
            rect: Rect::new(plot_area.x, plot_area.bottom(), plot_area.width, x_axis_h),
            kind: HitKind::XAxis,
        });
        paint_time_x_axis_tz(
            &mut buffer,
            plot_area,
            plot_area.bottom(),
            show_x_rule,
            false,
            false,
            x_range,
            input.theme,
            input.context.tz_offset_secs,
            input.context.tz_label,
        );
    }

    PanelRenderOutput {
        buffer,
        hit_regions,
        size_class,
        plot_area: Some(plot_area),
        x_domain: Some((x_range.from_ms as f64, x_range.to_ms as f64)),
        y_domain: None,
        y_right_domain: None,
        notices: Vec::new(),
    }
}

#[allow(clippy::too_many_arguments)]
fn paint_state_timeline_lane(
    buf: &mut Buffer,
    x: u16,
    y0: u16,
    width: u16,
    band_h: u16,
    thin_bottom_seam: bool,
    lane: &StateLane,
    x_range: TimeRange,
    theme: &Theme,
) {
    let w = usize::from(width);
    if w == 0 || band_h == 0 || x_range.duration_ms() <= 0 {
        return;
    }

    let mut cols: Vec<Option<ResolvedState>> = vec![None; w];
    for (ci, slot) in cols.iter_mut().enumerate() {
        // Sample interior columns at column midpoint; sample the final column at `to_ms` so a
        // single live snapshot at `now == to_ms` paints its observed rightmost column while
        // leaving everything strictly before the first observed timestamp honestly empty.
        let t = if ci + 1 == w {
            x_range.to_ms
        } else {
            let frac = (ci as f64 + 0.5) / (w as f64);
            x_range.from_ms + (frac * (x_range.duration_ms() as f64)).round() as i64
        };
        *slot = state_at_time(&lane.points, t);
    }

    let text_y = if thin_bottom_seam && band_h == 2 {
        y0
    } else {
        y0.saturating_add(band_h.saturating_sub(1) / 2)
    };

    let mut i = 0usize;
    while i < w {
        let Some(st) = cols.get(i).and_then(Option::as_ref) else {
            i += 1;
            continue;
        };
        let mut j = i + 1;
        while j < w && cols.get(j).and_then(Option::as_ref) == Some(st) {
            j += 1;
        }
        let span_w = (j - i) as u16;
        let sx = x.saturating_add(i as u16);

        let span_style = if theme.is_no_color() {
            Style::default().add_modifier(Modifier::REVERSED)
        } else {
            let bg = theme.adapt_rgb(st.rgb);
            let fg = theme.contrasting_fg(st.rgb);
            Style::default().fg(fg).bg(bg).add_modifier(Modifier::BOLD)
        };
        let seam_style = if theme.is_no_color() {
            Style::default().add_modifier(Modifier::REVERSED)
        } else {
            Style::default().fg(theme.ice()).bg(theme.adapt_rgb(st.rgb))
        };

        let has_right_gap = j < w && cols.get(j).and_then(Option::as_ref).is_none();
        for dy in 0..band_h {
            let ry = y0.saturating_add(dy);
            let is_seam_row = thin_bottom_seam && dy + 1 == band_h;
            let (fill_glyph, row_style) = if is_seam_row {
                ("▁", seam_style)
            } else {
                (" ", span_style)
            };
            for dx in 0..span_w {
                set_cell(buf, sx.saturating_add(dx), ry, fill_glyph, row_style);
            }
            if !is_seam_row && span_w >= 3 {
                set_cell(buf, sx, ry, "▏", span_style);
                if has_right_gap && span_w >= 4 {
                    set_cell(buf, sx.saturating_add(span_w - 1), ry, "▕", span_style);
                }
            }
        }

        let (inner_x, inner_w) = if span_w >= 3 {
            if has_right_gap && span_w >= 4 {
                (sx.saturating_add(1), span_w.saturating_sub(2))
            } else {
                (sx.saturating_add(1), span_w.saturating_sub(1))
            }
        } else {
            (sx, span_w)
        };

        // Never print a label unless it fits strictly inside its span without truncation.
        let full_label = format!("{} {}", st.glyph, st.label);
        let full_w = text_width(&full_label) as u16;
        let short_w = text_width(&st.label) as u16;
        if inner_w >= full_w {
            let lx = inner_x.saturating_add(inner_w.saturating_sub(full_w) / 2);
            write_text(buf, lx, text_y, full_w, &full_label, span_style);
        } else if inner_w >= short_w {
            let lx = inner_x.saturating_add(inner_w.saturating_sub(short_w) / 2);
            write_text(buf, lx, text_y, short_w, &st.label, span_style);
        } else if inner_w >= 1 {
            let lx = inner_x.saturating_add(inner_w / 2);
            write_text(buf, lx, text_y, 1, st.glyph, span_style);
        }

        i = j;
    }
}

fn collect_discrete_grid(lanes: &[StateLane], x_range: TimeRange) -> Vec<i64> {
    let mut times: Vec<i64> = Vec::new();
    for lane in lanes {
        for p in &lane.points {
            if p.time_ms >= x_range.from_ms && p.time_ms <= x_range.to_ms {
                times.push(p.time_ms);
            }
        }
    }
    times.sort_unstable();
    times.dedup();
    times
}

#[derive(Debug, Clone)]
struct BucketCell {
    state: Option<ResolvedState>,
    has_gap: bool,
}

#[allow(clippy::too_many_arguments)]
fn paint_status_history_lane(
    buf: &mut Buffer,
    x: u16,
    y0: u16,
    width: u16,
    band_h: u16,
    thin_bottom_seam: bool,
    lane: &StateLane,
    grid_times: &[i64],
    x_range: TimeRange,
    theme: &Theme,
) {
    let w = usize::from(width);
    if w == 0 || band_h == 0 || x_range.duration_ms() <= 0 {
        return;
    }

    let text_y = if thin_bottom_seam && band_h == 2 {
        y0
    } else {
        y0.saturating_add(band_h.saturating_sub(1) / 2)
    };

    // Rule: never silently merge samples when one cell per sample fits in `plot_w`.
    // Use uniform cell widths across all `n` samples (adapting down to 1 column before merging).
    if !grid_times.is_empty() && grid_times.len() <= w {
        let n = grid_times.len();
        let tile_w = if n == 1 {
            w.min(6)
        } else if n * 2 - 1 <= w {
            ((w + 1) / n).saturating_sub(1).max(1)
        } else {
            1usize
        };
        let bw = tile_w as u16;
        let max_offset = w.saturating_sub(tile_w);
        for (i, &t) in grid_times.iter().enumerate() {
            let offset = if n <= 1 {
                0
            } else {
                (i * max_offset) / (n - 1)
            };
            let bx = x.saturating_add(offset as u16);
            if bx >= x.saturating_add(width) {
                break;
            }
            let clamped_bw = bw.min(x.saturating_add(width).saturating_sub(bx));
            let cell = sample_at_exact_time(&lane.points, t);
            paint_status_cell(
                buf,
                bx,
                y0,
                clamped_bw,
                band_h,
                text_y,
                thin_bottom_seam,
                &cell,
                theme,
            );
        }
        return;
    }

    // Only when there are strictly more samples than terminal columns do we merge into
    // 1-column buckets, explicitly marking any merged bucket that contains a gap.
    let buckets = w.max(1);
    let span = x_range.duration_ms() as f64;
    for b in 0..buckets {
        let t0 = x_range.from_ms + ((b as f64) / (buckets as f64) * span).round() as i64;
        let t1 = x_range.from_ms + (((b + 1) as f64) / (buckets as f64) * span).round() as i64;
        let bx = x.saturating_add(b as u16);
        let cell = bucket_state_with_gap(&lane.points, t0, t1, b + 1 == buckets);
        paint_status_cell(
            buf,
            bx,
            y0,
            1,
            band_h,
            text_y,
            thin_bottom_seam,
            &cell,
            theme,
        );
    }
}

fn sample_at_exact_time(points: &[StatePoint], t: i64) -> BucketCell {
    match points.binary_search_by_key(&t, |p| p.time_ms) {
        Ok(idx) => {
            let st = points.get(idx).and_then(|p| p.state.clone());
            BucketCell {
                has_gap: st.is_none(),
                state: st,
            }
        }
        Err(_) => BucketCell {
            state: None,
            has_gap: true,
        },
    }
}

#[allow(clippy::too_many_arguments)]
fn paint_status_cell(
    buf: &mut Buffer,
    bx: u16,
    y0: u16,
    bw: u16,
    band_h: u16,
    text_y: u16,
    thin_bottom_seam: bool,
    cell: &BucketCell,
    theme: &Theme,
) {
    let Some(ref st) = cell.state else {
        // Empty missing-data cell: draw quiet dotted placeholder (no colored fill).
        for dy in 0..band_h {
            for dx in 0..bw {
                set_cell(
                    buf,
                    bx.saturating_add(dx),
                    y0.saturating_add(dy),
                    "·",
                    theme.ridge_style(),
                );
            }
        }
        return;
    };

    let style = if theme.is_no_color() {
        Style::default().add_modifier(Modifier::REVERSED)
    } else {
        Style::default()
            .fg(theme.contrasting_fg(st.rgb))
            .bg(theme.adapt_rgb(st.rgb))
            .add_modifier(Modifier::BOLD)
    };
    let seam_style = if theme.is_no_color() {
        Style::default().add_modifier(Modifier::REVERSED)
    } else {
        Style::default().fg(theme.ice()).bg(theme.adapt_rgb(st.rgb))
    };

    // Merged cell containing both data and a gap: visibly mark the gap with a half-height
    // fill / hollow gap indicator so missing data is never silently hidden.
    if cell.has_gap {
        let gap_fg_style = if theme.is_no_color() {
            Style::default().add_modifier(Modifier::BOLD)
        } else {
            Style::default()
                .fg(theme.adapt_rgb(st.rgb))
                .bg(theme.ice())
                .add_modifier(Modifier::BOLD)
        };
        for dy in 0..band_h {
            let ry = y0.saturating_add(dy);
            for dx in 0..bw {
                if band_h >= 2 && dy == 0 {
                    set_cell(buf, bx.saturating_add(dx), ry, "◌", gap_fg_style);
                } else {
                    set_cell(buf, bx.saturating_add(dx), ry, "▄", gap_fg_style);
                }
            }
        }
        return;
    }

    for dy in 0..band_h {
        let is_seam_row = thin_bottom_seam && dy + 1 == band_h;
        let (fill_glyph, row_style) = if is_seam_row {
            ("▁", seam_style)
        } else {
            (" ", style)
        };
        for dx in 0..bw {
            set_cell(
                buf,
                bx.saturating_add(dx),
                y0.saturating_add(dy),
                fill_glyph,
                row_style,
            );
        }
    }
    if bw >= 2 && text_width(&st.label) <= usize::from(bw) {
        let lw = text_width(&st.label) as u16;
        let lx = bx.saturating_add(bw.saturating_sub(lw) / 2);
        write_text(buf, lx, text_y, lw, &st.label, style);
    } else {
        let lx = bx.saturating_add(bw / 2);
        write_text(buf, lx, text_y, 1, st.glyph, style);
    }
}

fn state_at_time(points: &[StatePoint], t: i64) -> Option<ResolvedState> {
    if points.is_empty() {
        return None;
    }
    let idx = points.partition_point(|p| p.time_ms <= t);
    if idx == 0 {
        // Nothing is known before the first observed sample — never invent prior history.
        return None;
    }
    points.get(idx - 1).and_then(|p| p.state.clone())
}

/// Aggregate all samples falling in `[t0, t1)` (inclusive of `t1` on the final bucket) by worst
/// severity while recording whether any sample in the bucket was a null/missing-data gap.
fn bucket_state_with_gap(
    points: &[StatePoint],
    t0: i64,
    t1: i64,
    inclusive_end: bool,
) -> BucketCell {
    let mut found_in_bucket = false;
    let mut has_gap = false;
    let mut best: Option<ResolvedState> = None;
    let mut best_rank: u8 = 0;

    for p in points {
        let in_bucket = if inclusive_end {
            p.time_ms >= t0 && p.time_ms <= t1
        } else {
            p.time_ms >= t0 && p.time_ms < t1
        };
        if in_bucket {
            found_in_bucket = true;
            if let Some(ref st) = p.state {
                let rank = severity_rank(st.glyph);
                if best.is_none() || rank >= best_rank {
                    best = Some(st.clone());
                    best_rank = rank;
                }
            } else {
                has_gap = true;
            }
        }
    }

    if found_in_bucket {
        BucketCell {
            state: best,
            has_gap,
        }
    } else {
        let mid = t0 + (t1.saturating_sub(t0)) / 2;
        let st = state_at_time(points, mid);
        BucketCell {
            has_gap: st.is_none(),
            state: st,
        }
    }
}

const fn severity_rank(glyph: &str) -> u8 {
    match glyph.as_bytes() {
        b"\xe2\x9c\x96" => 4, // ✖ crit
        b"\xe2\x96\xb2" => 3, // ▲ warn
        b"\xe2\x96\xaa" => 2, // ▪ custom/other
        _ => 1,               // ● ok
    }
}

fn extract_lanes(input: &PanelRenderInput<'_>) -> Vec<StateLane> {
    let mut lanes = Vec::new();

    for frame in input.frames {
        let Some(time_field) = frame.first_time_field() else {
            continue;
        };
        let n = time_field.len();
        for field in &frame.fields {
            if field.kind() == FieldKind::Time {
                continue;
            }
            let raw_name = field.display_name(frame.name.as_deref());
            let cfg = resolve_field_config(
                &input.panel.field_config,
                &raw_name,
                field.kind().as_grafana_type(),
                frame.ref_id.as_deref(),
                field.config.as_ref(),
            );
            let name = sanitize_terminal_text(
                cfg.display_name
                    .as_deref()
                    .filter(|s| !s.is_empty())
                    .unwrap_or(&raw_name),
            );
            let mut points = Vec::with_capacity(n.min(field.len()));
            for i in 0..n.min(field.len()) {
                let Some(t) = time_field.as_time(i) else {
                    continue;
                };
                let state = match field.kind() {
                    FieldKind::String => field
                        .as_str(i)
                        .map(|s| resolve_string_state(s, &cfg, input.theme)),
                    FieldKind::Number | FieldKind::Boolean => field
                        .as_f64(i)
                        .filter(|v| v.is_finite())
                        .map(|v| resolve_numeric_state(v, &cfg, input.theme)),
                    FieldKind::Time => None,
                };
                points.push(StatePoint { time_ms: t, state });
            }
            lanes.push(StateLane { name, points });
        }
    }
    lanes
}

/// Deterministic neutral palette color derived strictly from a normalized state label so
/// identical unmapped states always share the exact same color across every lane without
/// colliding with semantic `ok`/`warn`/`crit` threshold colors.
fn neutral_state_rgb(normalized_label: &str, theme: &Theme) -> Rgb {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for &b in normalized_label.as_bytes() {
        hash ^= u64::from(b);
        hash = hash.wrapping_mul(0x0100_0000_01b3);
    }
    let neutral: Vec<Rgb> = theme
        .series_rgb
        .iter()
        .copied()
        .filter(|&c| c != theme.ok_rgb && c != theme.warn_rgb && c != theme.crit_rgb)
        .collect();
    if neutral.is_empty() {
        theme.series_rgb((hash as usize) % theme.series_rgb.len().max(1))
    } else {
        neutral
            .get((hash as usize) % neutral.len())
            .copied()
            .unwrap_or(theme.unknown_rgb)
    }
}

fn resolve_string_state(
    raw: &str,
    cfg: &tuifana_model::FieldConfig,
    theme: &Theme,
) -> ResolvedState {
    let clean = sanitize_terminal_text(raw);
    let mapped = apply_value_mappings(&cfg.mappings, None, Some(&clean));
    let label = mapped
        .as_ref()
        .and_then(|m| m.text.clone())
        .map(|s| sanitize_terminal_text(&s))
        .unwrap_or_else(|| clean.clone());

    // Never guess semantic ok/warn/crit colors from words like "OK" or "WRN" when a
    // dashboard sets no mappings; honor explicit mappings or fixed colors, otherwise
    // assign a deterministic neutral series color per distinct state label.
    let mapped_color_str = mapped.as_ref().and_then(|m| m.color.as_deref());
    let rgb = mapped_color_str
        .and_then(parse_color_spec)
        .and_then(|s| theme.resolve_color_spec(s))
        .or_else(|| {
            cfg.color
                .as_ref()
                .filter(|c| c.mode == "fixed")
                .and_then(|c| c.fixed_color.as_deref())
                .and_then(parse_color_spec)
                .and_then(|s| theme.resolve_color_spec(s))
        })
        .unwrap_or_else(|| neutral_state_rgb(&label.to_ascii_lowercase(), theme));

    let glyph = mapped_color_str
        .map(|c| match classify_threshold_color(c) {
            tuifana_model::ThresholdSeverity::Unknown => "▪",
            sev => sev.glyph(),
        })
        .unwrap_or("▪");

    ResolvedState { label, glyph, rgb }
}

fn resolve_numeric_state(
    val: f64,
    cfg: &tuifana_model::FieldConfig,
    theme: &Theme,
) -> ResolvedState {
    let mapped = apply_value_mappings(&cfg.mappings, Some(val), None);
    let tmatch = cfg.thresholds.evaluate(val, None);

    let label = mapped
        .as_ref()
        .and_then(|m| m.text.clone())
        .map(|s| sanitize_terminal_text(&s))
        .unwrap_or_else(|| format_value(val, cfg.unit.as_deref(), cfg.decimals).text);

    let glyph = tmatch.as_ref().map(|m| m.severity.glyph()).unwrap_or("▪");

    let rgb = mapped
        .as_ref()
        .and_then(|m| m.color.as_deref())
        .and_then(parse_color_spec)
        .and_then(|s| theme.resolve_color_spec(s))
        .or_else(|| {
            tmatch
                .as_ref()
                .and_then(|m| parse_color_spec(&m.color))
                .and_then(|s| theme.resolve_color_spec(s))
        })
        .unwrap_or_else(|| neutral_state_rgb(&label.to_ascii_lowercase(), theme));

    ResolvedState { label, glyph, rgb }
}

fn compute_lane_range(lanes: &[StateLane], explicit: Option<TimeRange>) -> Option<TimeRange> {
    if let Some(r) = explicit
        && r.duration_ms() > 0
    {
        return Some(r);
    }
    let mut lo = i64::MAX;
    let mut hi = i64::MIN;
    for lane in lanes {
        for p in &lane.points {
            lo = lo.min(p.time_ms);
            hi = hi.max(p.time_ms);
        }
    }
    if lo == i64::MAX || hi == i64::MIN {
        return explicit;
    }
    if lo == hi {
        return Some(TimeRange::new(
            lo.saturating_sub(30_000),
            hi.saturating_add(30_000),
        ));
    }
    Some(TimeRange::new(lo, hi))
}

fn render_tiny_timeline(
    input: &PanelRenderInput<'_>,
    buf: &mut Buffer,
    chrome: ChromeLayout,
    lanes: &[StateLane],
) {
    let body = chrome.body;
    if body.width == 0 || body.height == 0 {
        return;
    }
    let theme = input.theme;
    let last_state = lanes
        .first()
        .and_then(|l| l.points.iter().rev().find_map(|p| p.state.as_ref()));

    let val_str = last_state.map_or_else(
        || "No data".to_owned(),
        |st| format!("{} {}", st.glyph, st.label),
    );
    let suffix = if lanes.len() > 1 {
        format!("{val_str} +{}", lanes.len() - 1)
    } else {
        val_str
    };
    let val_style = last_state.map_or_else(
        || theme.fog_style(),
        |st| {
            if theme.is_no_color() {
                Style::default().add_modifier(Modifier::BOLD)
            } else {
                Style::default()
                    .fg(theme.adapt_rgb(st.rgb))
                    .bg(theme.ice())
                    .add_modifier(Modifier::BOLD)
            }
        },
    );
    let val_w = (text_width(&suffix) as u16).min(body.width);
    write_text_right(
        buf,
        body.x.saturating_add(body.width),
        body.y,
        val_w,
        &suffix,
        val_style,
    );
    let rem = body.width.saturating_sub(val_w).saturating_sub(1);
    if rem > 0 {
        let title = if input.panel.title.is_empty() {
            input.panel.panel_type.as_str()
        } else {
            input.panel.title.as_str()
        };
        write_text(buf, body.x, body.y, rem, title, theme.title_style());
    }
}
