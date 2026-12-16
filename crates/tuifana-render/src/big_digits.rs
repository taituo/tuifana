//! Original three-size geometric big-digit renderer for Stat and Gauge panels.
//!
//! Uses crisp Unicode block/quadrant glyphs at Large (5-row) and Medium (3-row)
//! sizes, falling back gracefully to 1-row bold text when space is tight or text
//! contains arbitrary words.

use crate::text::{text_width, write_text};
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DigitSize {
    /// 5 rows tall block numerals.
    Large,
    /// 3 rows tall crisp quadrant numerals.
    Medium,
    /// 1 row tall standard bold terminal text.
    Small,
}

impl DigitSize {
    #[must_use]
    pub const fn height(self) -> u16 {
        match self {
            Self::Large => 5,
            Self::Medium => 3,
            Self::Small => 1,
        }
    }
}

/// Choose the largest big-digit font that fits strictly inside `(avail_w, avail_h)`
/// and has glyphs for every character in `text`.
#[must_use]
pub fn choose_digit_size(text: &str, avail_w: u16, avail_h: u16) -> DigitSize {
    if avail_h >= 5
        && text.chars().all(has_large_glyph)
        && measure_big_width(text, DigitSize::Large) <= usize::from(avail_w)
    {
        return DigitSize::Large;
    }
    if avail_h >= 3
        && text.chars().all(has_medium_glyph)
        && measure_big_width(text, DigitSize::Medium) <= usize::from(avail_w)
    {
        return DigitSize::Medium;
    }
    DigitSize::Small
}

/// Exact cell width of `text` rendered at `size`.
#[must_use]
pub fn measure_big_width(text: &str, size: DigitSize) -> usize {
    match size {
        DigitSize::Small => text_width(text),
        DigitSize::Medium => {
            let mut total = 0usize;
            for (idx, ch) in text.chars().enumerate() {
                if idx > 0 {
                    total += 1;
                }
                total += medium_glyph(ch).map_or(1, |rows| text_width(rows[0]));
            }
            total
        }
        DigitSize::Large => {
            let mut total = 0usize;
            for (idx, ch) in text.chars().enumerate() {
                if idx > 0 {
                    total += 1;
                }
                total += large_glyph(ch).map_or(1, |rows| text_width(rows[0]));
            }
            total
        }
    }
}

/// Paint `text` centered inside `area` at `size`, clipped strictly inside `area`.
pub fn paint_big_text(
    buf: &mut Buffer,
    area: Rect,
    text: &str,
    size: DigitSize,
    style: Style,
) -> Rect {
    if area.width == 0 || area.height == 0 {
        return Rect::default();
    }

    match size {
        DigitSize::Small => {
            let w = (text_width(text) as u16).min(area.width);
            let x = area.x.saturating_add(area.width.saturating_sub(w) / 2);
            let y = area.y.saturating_add(area.height / 2);
            write_text(
                buf,
                x,
                y,
                area.width,
                text,
                style.add_modifier(Modifier::BOLD),
            );
            Rect::new(x, y, w, 1)
        }
        DigitSize::Medium => {
            let total_w = (measure_big_width(text, DigitSize::Medium) as u16).min(area.width);
            let start_x = area
                .x
                .saturating_add(area.width.saturating_sub(total_w) / 2);
            let start_y = area.y.saturating_add(area.height.saturating_sub(3) / 2);
            let mut cx = start_x;
            for ch in text.chars() {
                let rows = medium_glyph(ch).unwrap_or(["   ", " ? ", "   "]);
                let gw = text_width(rows[0]) as u16;
                if cx.saturating_add(gw) > area.right() {
                    break;
                }
                for (ry, row_str) in rows.iter().enumerate() {
                    let y = start_y.saturating_add(ry as u16);
                    if y < area.bottom() {
                        write_text(buf, cx, y, area.right().saturating_sub(cx), row_str, style);
                    }
                }
                cx = cx.saturating_add(gw).saturating_add(1);
            }
            Rect::new(start_x, start_y, total_w, 3.min(area.height))
        }
        DigitSize::Large => {
            let total_w = (measure_big_width(text, DigitSize::Large) as u16).min(area.width);
            let start_x = area
                .x
                .saturating_add(area.width.saturating_sub(total_w) / 2);
            let start_y = area.y.saturating_add(area.height.saturating_sub(5) / 2);
            let mut cx = start_x;
            for ch in text.chars() {
                let rows = large_glyph(ch).unwrap_or(["    ", " ?? ", "    ", "    ", "    "]);
                let gw = text_width(rows[0]) as u16;
                if cx.saturating_add(gw) > area.right() {
                    break;
                }
                for (ry, row_str) in rows.iter().enumerate() {
                    let y = start_y.saturating_add(ry as u16);
                    if y < area.bottom() {
                        write_text(buf, cx, y, area.right().saturating_sub(cx), row_str, style);
                    }
                }
                cx = cx.saturating_add(gw).saturating_add(1);
            }
            Rect::new(start_x, start_y, total_w, 5.min(area.height))
        }
    }
}

fn has_medium_glyph(ch: char) -> bool {
    medium_glyph(ch).is_some()
}

fn has_large_glyph(ch: char) -> bool {
    large_glyph(ch).is_some()
}

fn medium_glyph(ch: char) -> Option<[&'static str; 3]> {
    let g = match ch {
        '0' => ["▛▀▜", "▌ ▐", "▙▄▟"],
        '1' => [" ▗ ", " ▐ ", " ▟▖"],
        '2' => ["▀▀▜", "▗▄▛", "▙▄▄"],
        '3' => ["▀▀▜", " ▀▜", "▄▄▟"],
        '4' => ["▌ ▐", "▙▄▜", "  ▐"],
        '5' => ["▛▀▀", "▙▄▖", "▄▄▟"],
        '6' => ["▛▀▀", "▛▄▜", "▙▄▟"],
        '7' => ["▀▀▜", "  ▐", "  ▐"],
        '8' => ["▛▀▜", "▙▄▟", "▙▄▟"],
        '9' => ["▛▀▜", "▙▄▜", "▄▄▟"],
        '.' => [" ", " ", "▄"],
        ',' => [" ", " ", "▗"],
        '-' => ["  ", "━━", "  "],
        '+' => ["   ", "━╋━", "   "],
        '%' => ["▘ ▞", " ▞ ", "▞ ▖"],
        ' ' => [" ", " ", " "],
        ':' => [" ", "▪", "▪"],
        'K' | 'k' => ["▌▞ ", "▛▄ ", "▌ ▚"],
        'M' => ["▛▚▛", "▌ ▐", "▌ ▐"],
        'G' => ["▛▀▀", "▌ ▜", "▙▄▟"],
        'T' => ["▀▛▀", " ▌ ", " ▌ "],
        'P' => ["▛▀▜", "▛▀▘", "▌  "],
        'E' => ["▛▀▀", "▛▀ ", "▙▄▄"],
        'B' => ["▛▀▖", "▛▀▜", "▙▄▟"],
        's' => [" ▄▖", " ▀▄", " ▀ "],
        'm' => ["   ", "▙▟▙", "▌▌▌"],
        'h' => ["▌  ", "▛▀▖", "▌ ▐"],
        'd' => ["  ▐", "▗▀▐", "▙▄▐"],
        'y' => ["   ", "▌ ▐", "▀▀▟"],
        'i' => [" ▖", " ▌", " ▌"],
        '/' => ["  ▞", " ▞ ", "▞  "],
        '$' => ["▗█▖", "▀█▄", "▄█▀"],
        _ => return None,
    };
    Some(g)
}

fn large_glyph(ch: char) -> Option<[&'static str; 5]> {
    let g = match ch {
        '0' => ["████", "█  █", "█  █", "█  █", "████"],
        '1' => ["  █ ", " ██ ", "  █ ", "  █ ", " ███"],
        '2' => ["████", "   █", "████", "█   ", "████"],
        '3' => ["████", "   █", " ███", "   █", "████"],
        '4' => ["█  █", "█  █", "████", "   █", "   █"],
        '5' => ["████", "█   ", "████", "   █", "████"],
        '6' => ["████", "█   ", "████", "█  █", "████"],
        '7' => ["████", "   █", "  █ ", "  █ ", "  █ "],
        '8' => ["████", "█  █", "████", "█  █", "████"],
        '9' => ["████", "█  █", "████", "   █", "████"],
        '.' => ["  ", "  ", "  ", "  ", "██"],
        ',' => ["  ", "  ", "  ", " █", "█ "],
        '-' => ["   ", "   ", "███", "   ", "   "],
        '+' => ["   ", " █ ", "███", " █ ", "   "],
        '%' => ["█  █", "  █ ", " █  ", "█  █", "    "],
        ' ' => ["  ", "  ", "  ", "  ", "  "],
        ':' => ["  ", "██", "  ", "██", "  "],
        'K' | 'k' => ["█  █", "█ █ ", "██  ", "█ █ ", "█  █"],
        'M' => ["█   █", "██ ██", "█ █ █", "█   █", "█   █"],
        'G' => ["████", "█   ", "█ ██", "█  █", "████"],
        'T' => ["████", " ██ ", " ██ ", " ██ ", " ██ "],
        'P' => ["████", "█  █", "████", "█   ", "█   "],
        'E' => ["████", "█   ", "███ ", "█   ", "████"],
        'B' => ["███ ", "█  █", "███ ", "█  █", "███ "],
        's' => ["    ", " ███", "██  ", "  ██", "███ "],
        'm' => ["     ", "█████", "█ █ █", "█ █ █", "█   █"],
        'y' => ["    ", "█  █", "████", "   █", "███ "],
        _ => return None,
    };
    Some(g)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn selects_largest_fitting_digit_size() {
        assert_eq!(choose_digit_size("99.4%", 40, 8), DigitSize::Large);
        assert_eq!(choose_digit_size("99.4%", 22, 4), DigitSize::Medium);
        assert_eq!(choose_digit_size("99.4%", 10, 4), DigitSize::Small);
        assert_eq!(choose_digit_size("HEALTHY", 40, 8), DigitSize::Small);
    }
}
