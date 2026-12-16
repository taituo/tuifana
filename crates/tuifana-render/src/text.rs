//! Safe, overflow-proof Unicode cell writing and sparkline helpers.

use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::Style;
use tuifana_model::sanitize_terminal_text;
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

/// Cell display width of a string (after stripping control chars).
#[must_use]
pub fn text_width(s: &str) -> usize {
    UnicodeWidthStr::width(s)
}

/// Truncate a string to fit within `max_width` terminal columns, adding `…` when clipped.
#[must_use]
pub fn truncate_to_width(raw: &str, max_width: usize) -> String {
    let clean = sanitize_terminal_text(raw);
    if max_width == 0 {
        return String::new();
    }
    if text_width(&clean) <= max_width {
        return clean;
    }
    if max_width == 1 {
        return "…".to_owned();
    }
    let limit = max_width.saturating_sub(1);
    let mut out = String::new();
    let mut used = 0usize;
    for ch in clean.chars() {
        let w = UnicodeWidthChar::width(ch).unwrap_or(0);
        if used + w > limit {
            break;
        }
        out.push(ch);
        used += w;
    }
    out.push('…');
    out
}

/// Bounds-checked single-cell write into a ratatui `Buffer`.
pub fn set_cell(buf: &mut Buffer, x: u16, y: u16, symbol: &str, style: Style) {
    if let Some(cell) = buf.cell_mut((x, y)) {
        cell.set_symbol(symbol);
        cell.set_style(style);
    }
}

/// Fill a rectangle in `buf` with `symbol` and `style`, clipped strictly to `buf.area`.
pub fn fill_rect(buf: &mut Buffer, rect: Rect, symbol: &str, style: Style) {
    let clipped = rect.intersection(*buf.area());
    for y in clipped.top()..clipped.bottom() {
        for x in clipped.left()..clipped.right() {
            set_cell(buf, x, y, symbol, style);
        }
    }
}

/// Write sanitized, truncated text starting at `(x, y)` with width budget `max_width`.
/// Returns the number of cells actually written.
pub fn write_text(
    buf: &mut Buffer,
    x: u16,
    y: u16,
    max_width: u16,
    raw: &str,
    style: Style,
) -> u16 {
    if max_width == 0 || y < buf.area().top() || y >= buf.area().bottom() {
        return 0;
    }
    let avail_right = buf.area().right().saturating_sub(x);
    let budget = max_width.min(avail_right);
    if budget == 0 {
        return 0;
    }
    let text = truncate_to_width(raw, usize::from(budget));
    let mut col = x;
    let end = x.saturating_add(budget);
    for ch in text.chars() {
        let cw = UnicodeWidthChar::width(ch).unwrap_or(0) as u16;
        if cw == 0 {
            continue;
        }
        if col.saturating_add(cw) > end {
            break;
        }
        let mut utf8 = [0u8; 4];
        let sym = ch.encode_utf8(&mut utf8);
        set_cell(buf, col, y, sym, style);
        // Clear continuation cell for wide glyphs.
        if cw == 2 {
            set_cell(buf, col.saturating_add(1), y, "", style);
        }
        col = col.saturating_add(cw);
    }
    col.saturating_sub(x)
}

/// Write right-aligned text ending at `right_exclusive` (`x + width`), strictly inside `max_width`.
pub fn write_text_right(
    buf: &mut Buffer,
    right_exclusive: u16,
    y: u16,
    max_width: u16,
    raw: &str,
    style: Style,
) -> u16 {
    if max_width == 0 {
        return 0;
    }
    let text = truncate_to_width(raw, usize::from(max_width));
    let w = (text_width(&text) as u16).min(max_width);
    let start_x = right_exclusive.saturating_sub(w);
    write_text(buf, start_x, y, w, &text, style)
}

/// Word-wrap multiline text into lines fitting within `max_width` terminal columns.
#[must_use]
pub fn wrap_lines(raw: &str, max_width: usize) -> Vec<String> {
    if max_width == 0 {
        return Vec::new();
    }
    let clean = tuifana_model::sanitize_multiline_text(raw);
    let mut lines = Vec::new();
    for para in clean.split('\n') {
        if para.is_empty() {
            lines.push(String::new());
            continue;
        }
        let mut current = String::new();
        let mut curr_w = 0usize;
        for word in para.split_whitespace() {
            let ww = text_width(word);
            if curr_w == 0 {
                if ww <= max_width {
                    current.push_str(word);
                    curr_w = ww;
                } else {
                    // Break oversized token cleanly
                    for ch in word.chars() {
                        let cw = UnicodeWidthChar::width(ch).unwrap_or(0);
                        if curr_w + cw > max_width && curr_w > 0 {
                            lines.push(std::mem::take(&mut current));
                            curr_w = 0;
                        }
                        current.push(ch);
                        curr_w += cw;
                    }
                }
            } else if curr_w + 1 + ww <= max_width {
                current.push(' ');
                current.push_str(word);
                curr_w += 1 + ww;
            } else {
                lines.push(std::mem::take(&mut current));
                if ww <= max_width {
                    current.push_str(word);
                    curr_w = ww;
                } else {
                    curr_w = 0;
                    for ch in word.chars() {
                        let cw = UnicodeWidthChar::width(ch).unwrap_or(0);
                        if curr_w + cw > max_width && curr_w > 0 {
                            lines.push(std::mem::take(&mut current));
                            curr_w = 0;
                        }
                        current.push(ch);
                        curr_w += cw;
                    }
                }
            }
        }
        if !current.is_empty() {
            lines.push(current);
        }
    }
    lines
}

/// Render an honest eighth-block sparkline (`▁▂▃▄▅▆▇█`) of exact `width` cells.
/// Gaps stay blank spaces (never fabricated values).
#[must_use]
pub fn sparkline_cells(values: &[Option<f64>], width: usize) -> String {
    const BARS: [char; 8] = ['▁', '▂', '▃', '▄', '▅', '▆', '▇', '█'];
    if width == 0 || values.is_empty() {
        return String::new();
    }

    let mut min_v = f64::INFINITY;
    let mut max_v = f64::NEG_INFINITY;
    for &opt in values {
        if let Some(v) = opt.filter(|x| x.is_finite()) {
            min_v = min_v.min(v);
            max_v = max_v.max(v);
        }
    }
    if !min_v.is_finite() || !max_v.is_finite() {
        return " ".repeat(width);
    }
    let span = max_v - min_v;

    let mut out = String::with_capacity(width * 3);
    let n = values.len();
    for col in 0..width {
        let start = col * n / width;
        let end = ((col + 1) * n / width).max(start + 1).min(n);
        // Preserve peak in bucket so spikes remain visible in tiny sparklines!
        let mut bucket_max: Option<f64> = None;
        for idx in start..end {
            if let Some(v) = values.get(idx).copied().flatten().filter(|x| x.is_finite()) {
                bucket_max = Some(bucket_max.map_or(v, |m| m.max(v)));
            }
        }
        match bucket_max {
            None => out.push(' '),
            Some(v) => {
                let norm = if span <= 1e-12 {
                    0.5
                } else {
                    ((v - min_v) / span).clamp(0.0, 1.0)
                };
                let level = ((norm * 7.0).round() as usize).min(7);
                let ch = BARS.get(level).copied().unwrap_or('▄');
                out.push(ch);
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn truncates_cleanly_without_overflow() {
        assert_eq!(truncate_to_width("API Latency", 20), "API Latency");
        assert_eq!(truncate_to_width("API Latency", 6), "API L…");
        assert_eq!(truncate_to_width("API Latency", 1), "…");
        assert_eq!(truncate_to_width("API Latency", 0), "");
    }

    #[test]
    fn sparkline_preserves_gaps_and_spikes() {
        let data = [Some(0.0), Some(100.0), None, Some(50.0)];
        let s = sparkline_cells(&data, 4);
        assert_eq!(s, "▁█ ▅");
    }
}
