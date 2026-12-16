//! Pure 2x4 Unicode Braille sub-pixel canvas with background tinting and grid layers.

use crate::text::set_cell;
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Color, Style};

#[derive(Debug, Clone, Default)]
struct BrailleCell {
    bits: u8,
    /// Distinct series foreground colors contributing dots to this cell (up to 4).
    /// When multiple series share a cell, `paint` alternates color by column so no
    /// series disappears behind another.
    fg_colors: [Option<Color>; 4],
    fg_count: u8,
    bg: Option<Color>,
    /// Underlying subtle gridline or annotation glyph drawn only when `bits == 0` and `overlay` is None.
    underlay: Option<(&'static str, Color)>,
    /// Foreground overlay glyph (e.g. crosshair or bar block) that renders cleanly with priority.
    overlay: Option<(&'static str, Color)>,
}

impl BrailleCell {
    fn record_fg(&mut self, color: Color) {
        let count = usize::from(self.fg_count);
        for i in 0..count {
            if self.fg_colors.get(i).copied().flatten() == Some(color) {
                return;
            }
        }
        if count < self.fg_colors.len()
            && let Some(slot) = self.fg_colors.get_mut(count)
        {
            *slot = Some(color);
            self.fg_count = self.fg_count.saturating_add(1);
        }
    }

    fn pick_fg(&self, cx: usize) -> Option<Color> {
        let count = usize::from(self.fg_count);
        if count == 0 {
            return None;
        }
        let idx = cx % count;
        self.fg_colors.get(idx).copied().flatten()
    }
}

/// 2x4 sub-pixel braille canvas backed by a flat cell grid.
#[derive(Debug, Clone)]
pub struct BrailleCanvas {
    cell_w: usize,
    cell_h: usize,
    cells: Vec<BrailleCell>,
}

impl BrailleCanvas {
    #[must_use]
    pub fn new(cell_w: u16, cell_h: u16) -> Self {
        let w = usize::from(cell_w);
        let h = usize::from(cell_h);
        Self {
            cell_w: w,
            cell_h: h,
            cells: vec![BrailleCell::default(); w.saturating_mul(h)],
        }
    }

    #[must_use]
    pub const fn pixel_width(&self) -> usize {
        self.cell_w * 2
    }

    #[must_use]
    pub const fn pixel_height(&self) -> usize {
        self.cell_h * 4
    }

    #[must_use]
    pub const fn cell_width(&self) -> usize {
        self.cell_w
    }

    #[must_use]
    pub const fn cell_height(&self) -> usize {
        self.cell_h
    }

    fn cell_mut(&mut self, cx: usize, cy: usize) -> Option<&mut BrailleCell> {
        if cx >= self.cell_w || cy >= self.cell_h {
            return None;
        }
        self.cells.get_mut(cy * self.cell_w + cx)
    }

    /// Set a single braille dot at pixel coordinates `(px, py)` where `py = 0` is the TOP row.
    pub fn set_dot(&mut self, px: usize, py: usize, color: Color) {
        let cx = px / 2;
        let cy = py / 4;
        let dx = px % 2;
        let dy = py % 4;
        let bit = braille_bit(dx, dy);
        if let Some(cell) = self.cell_mut(cx, cy) {
            cell.bits |= bit;
            cell.record_fg(color);
        }
    }

    /// Draw a crisp Bresenham line between `(x0, y0)` and `(x1, y1)` in braille pixels.
    pub fn draw_line(&mut self, x0: i32, y0: i32, x1: i32, y1: i32, color: Color) {
        let mut x = x0;
        let mut y = y0;
        let dx = (x1 - x0).abs();
        let dy = -(y1 - y0).abs();
        let sx = if x0 < x1 { 1 } else { -1 };
        let sy = if y0 < y1 { 1 } else { -1 };
        let mut err = dx + dy;

        let max_steps = (dx.saturating_add(-dy)).saturating_add(2);
        for _ in 0..max_steps {
            if x >= 0 && y >= 0 {
                self.set_dot(x as usize, y as usize, color);
            }
            if x == x1 && y == y1 {
                break;
            }
            let e2 = err * 2;
            if e2 >= dy {
                err += dy;
                x += sx;
            }
            if e2 <= dx {
                err += dx;
                y += sy;
            }
        }
    }

    /// Set a subtle background tint on cell `(cx, cy)` (for gradient fills or threshold bands).
    pub fn set_bg(&mut self, cx: usize, cy: usize, color: Color) {
        if let Some(cell) = self.cell_mut(cx, cy) {
            cell.bg = Some(color);
        }
    }

    /// Draw a horizontal grid or threshold line as underlay at cell row `cy`.
    pub fn draw_horizontal_underlay(&mut self, cy: usize, glyph: &'static str, color: Color) {
        for cx in 0..self.cell_w {
            if let Some(cell) = self.cell_mut(cx, cy) {
                cell.underlay = Some((glyph, color));
            }
        }
    }

    /// Draw a quiet dotted horizontal gridline as underlay every `stride` cells on row `cy`.
    pub fn draw_sparse_horizontal_underlay(
        &mut self,
        cy: usize,
        stride: usize,
        glyph: &'static str,
        color: Color,
    ) {
        let step = stride.max(1);
        let mut cx = 0;
        while cx < self.cell_w {
            if let Some(cell) = self.cell_mut(cx, cy) {
                cell.underlay = Some((glyph, color));
            }
            cx += step;
        }
    }

    /// Draw a vertical hairline (annotation or crosshair) as underlay at cell column `cx`.
    pub fn draw_vertical_underlay(&mut self, cx: usize, glyph: &'static str, color: Color) {
        for cy in 0..self.cell_h {
            if let Some(cell) = self.cell_mut(cx, cy) {
                cell.underlay = Some((glyph, color));
            }
        }
    }

    /// Set an explicit cell glyph overlay (used for eighth-block bars or crosshair markers).
    pub fn set_overlay(&mut self, cx: usize, cy: usize, glyph: &'static str, color: Color) {
        if let Some(cell) = self.cell_mut(cx, cy) {
            cell.overlay = Some((glyph, color));
        }
    }

    /// Return `true` if any cell inside `[cx0..cx0+w, cy0..cy0+h)` contains painted braille dots.
    #[must_use]
    pub fn rect_has_dots(&self, cx0: usize, cy0: usize, w: usize, h: usize) -> bool {
        let x1 = cx0.saturating_add(w).min(self.cell_w);
        let y1 = cy0.saturating_add(h).min(self.cell_h);
        for cy in cy0..y1 {
            for cx in cx0..x1 {
                if self
                    .cells
                    .get(cy * self.cell_w + cx)
                    .is_some_and(|c| c.bits != 0)
                {
                    return true;
                }
            }
        }
        false
    }

    /// Blit the canvas cleanly into `buf` at `area` with `default_bg`.
    pub fn paint(&self, buf: &mut Buffer, area: Rect, default_bg: Color, no_color: bool) {
        let mut utf8 = [0u8; 4];
        for cy in 0..self.cell_h {
            let y = area.y.saturating_add(cy as u16);
            if y >= area.bottom() {
                break;
            }
            for cx in 0..self.cell_w {
                let x = area.x.saturating_add(cx as u16);
                if x >= area.right() {
                    break;
                }
                let Some(cell) = self.cells.get(cy * self.cell_w + cx) else {
                    continue;
                };
                let bg = if no_color {
                    Color::Reset
                } else {
                    cell.bg.unwrap_or(default_bg)
                };

                if let Some((sym, fg)) = cell.overlay {
                    let style = if no_color {
                        Style::default()
                    } else {
                        Style::default().fg(fg).bg(bg)
                    };
                    set_cell(buf, x, y, sym, style);
                } else if cell.bits != 0 {
                    let ch = char::from_u32(0x2800 + u32::from(cell.bits)).unwrap_or('⠀');
                    let sym = ch.encode_utf8(&mut utf8);
                    let style = if no_color {
                        Style::default()
                    } else {
                        let mut s = Style::default().bg(bg);
                        if let Some(fg) = cell.pick_fg(cx) {
                            s = s.fg(fg);
                        }
                        s
                    };
                    set_cell(buf, x, y, sym, style);
                } else if let Some((sym, fg)) = cell.underlay {
                    let style = if no_color {
                        Style::default()
                    } else {
                        Style::default().fg(fg).bg(bg)
                    };
                    set_cell(buf, x, y, sym, style);
                } else if !no_color && cell.bg.is_some() {
                    set_cell(buf, x, y, " ", Style::default().bg(bg));
                }
            }
        }
    }
}

const fn braille_bit(dx: usize, dy: usize) -> u8 {
    match (dx, dy) {
        (0, 0) => 0x01,
        (0, 1) => 0x02,
        (0, 2) => 0x04,
        (0, 3) => 0x40,
        (1, 0) => 0x08,
        (1, 1) => 0x10,
        (1, 2) => 0x20,
        (1, 3) => 0x80,
        _ => 0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maps_all_eight_braille_dots_correctly() {
        let mut c = BrailleCanvas::new(1, 1);
        for dx in 0..2 {
            for dy in 0..4 {
                c.set_dot(dx, dy, Color::White);
            }
        }
        assert_eq!(c.cells[0].bits, 0xFF);
        assert_eq!(char::from_u32(0x2800 + 0xFF), Some('⣿'));
    }
}
