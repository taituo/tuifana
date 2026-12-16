//! Shared cartesian chart primitives: plot framing, axes, strokes, thresholds,
//! annotations, crosshair, legend, and floating tooltips.
//!
//! Reused across timeseries, barchart, histogram, heatmap, state-timeline,
//! status-history, trend, and lens visualizations.

pub mod axes;
pub mod legend;
pub mod strokes;
pub mod tooltip;

use crate::axis::NumericAxis;
use crate::output::{HitKind, HitRegion, SizeClass};
use crate::text::text_width;
use ratatui::layout::Rect;

/// Carved layout rectangles for any cartesian chart inside a panel body.
#[derive(Debug, Clone, Copy)]
pub struct PlotFrame {
    pub plot_area: Rect,
    pub left_axis_w: u16,
    pub right_axis_w: u16,
    pub x_axis_h: u16,
    pub show_x_rule: bool,
    pub legend_area: Option<Rect>,
}

impl PlotFrame {
    /// Compute clean non-overlapping areas for Y axes, plot canvas, X axis, and legend,
    /// and register standard interactive `HitRegion`s.
    #[must_use]
    pub fn compute(
        body: Rect,
        left_axis: Option<&NumericAxis>,
        right_axis: Option<&NumericAxis>,
        legend_h: u16,
        size_class: SizeClass,
        hit_regions: &mut Vec<HitRegion>,
    ) -> Option<Self> {
        let show_x_rule = size_class == SizeClass::Full && body.height >= legend_h + 7;
        let x_axis_h: u16 = if body.height >= legend_h + 4 {
            1 + u16::from(show_x_rule)
        } else {
            0
        };
        let plot_h = body
            .height
            .saturating_sub(legend_h)
            .saturating_sub(x_axis_h)
            .max(1);

        let left_unit_w = left_axis
            .map(|ax| {
                ax.ticks
                    .iter()
                    .map(|t| text_width(&t.label))
                    .max()
                    .unwrap_or(0)
            })
            .unwrap_or(0);
        let left_axis_w: u16 = if left_unit_w > 0 {
            ((left_unit_w as u16).saturating_add(2)).min(body.width / 3)
        } else {
            0
        };

        let right_unit_w = right_axis
            .map(|ax| {
                ax.ticks
                    .iter()
                    .map(|t| text_width(&t.label))
                    .max()
                    .unwrap_or(0)
            })
            .unwrap_or(0);
        let right_axis_w: u16 = if right_unit_w > 0 && body.width > left_axis_w + 18 {
            ((right_unit_w as u16).saturating_add(2)).min(body.width / 4)
        } else {
            0
        };

        let plot_x = body.x.saturating_add(left_axis_w);
        let plot_w = body
            .width
            .saturating_sub(left_axis_w)
            .saturating_sub(right_axis_w);
        if plot_w < 4 {
            return None;
        }

        let plot_area = Rect::new(plot_x, body.y, plot_w, plot_h);
        hit_regions.push(HitRegion {
            rect: plot_area,
            kind: HitKind::PlotArea,
        });
        if left_axis_w > 0 {
            hit_regions.push(HitRegion {
                rect: Rect::new(body.x, body.y, left_axis_w, plot_h),
                kind: HitKind::YAxisLeft,
            });
        }
        if right_axis_w > 0 {
            hit_regions.push(HitRegion {
                rect: Rect::new(plot_area.right(), body.y, right_axis_w, plot_h),
                kind: HitKind::YAxisRight,
            });
        }
        if x_axis_h > 0 {
            hit_regions.push(HitRegion {
                rect: Rect::new(plot_area.x, plot_area.bottom(), plot_area.width, x_axis_h),
                kind: HitKind::XAxis,
            });
        }

        let legend_area = if legend_h > 0 {
            let legend_y = plot_area.bottom().saturating_add(x_axis_h);
            Some(Rect::new(body.x, legend_y, body.width, legend_h))
        } else {
            None
        };

        Some(Self {
            plot_area,
            left_axis_w,
            right_axis_w,
            x_axis_h,
            show_x_rule,
            legend_area,
        })
    }
}

/// Map normalized `[0.0, 1.0]` value (0 = bottom, 1 = top) to braille pixel row `0..pixel_h`.
#[must_use]
pub fn norm_to_pixel_y(norm: f64, pixel_h: usize) -> usize {
    if pixel_h <= 1 {
        return 0;
    }
    let clamped = norm.clamp(0.0, 1.0);
    let y = ((1.0 - clamped) * ((pixel_h - 1) as f64)).round() as usize;
    y.min(pixel_h - 1)
}

/// Map normalized `[0.0, 1.0]` value (0 = bottom, 1 = top) to terminal cell row `0..cell_h`.
#[must_use]
pub fn norm_to_cell_y(norm: f64, cell_h: usize) -> usize {
    if cell_h <= 1 {
        return 0;
    }
    let clamped = norm.clamp(0.0, 1.0);
    let y = ((1.0 - clamped) * ((cell_h - 1) as f64)).round() as usize;
    y.min(cell_h - 1)
}

/// Map normalized `[0.0, 1.0]` value to vertical eighth-cell units measured upward from
/// the bottom edge of a `cell_h`-tall plot, aligned identically with `norm_to_cell_y`.
///
/// Cell row `cy` (0 = top, `cell_h - 1` = bottom) has its vertical midline at
/// `(cell_h - 1 - cy) * 8 + 4`. Therefore `norm = 0.0` maps to `4` (the midline of the
/// bottom `0 ┤` tick row) and `norm = 1.0` maps to `(cell_h - 1) * 8 + 4` (the midline
/// of the top `max ┤` tick row).
#[must_use]
pub fn norm_to_eighth_y(norm: f64, cell_h: usize) -> usize {
    if cell_h == 0 {
        return 0;
    }
    if cell_h == 1 {
        return (norm.clamp(0.0, 1.0) * 8.0).round() as usize;
    }
    let clamped = norm.clamp(0.0, 1.0);
    (4.0 + clamped * ((cell_h - 1) * 8) as f64).round() as usize
}
