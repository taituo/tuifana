//! Pure, retouch-free SVG serializer for `ratatui::Buffer`.
//!
//! Draws the exact terminal cell grid as a crisp monospace SVG: every cell's
//! background color and every non-blank glyph with its exact foreground color
//! and text modifiers (bold, dim, italic, underline, reversed).

use crate::theme::Theme;
use ratatui::buffer::Buffer;
use ratatui::style::{Color, Modifier};
use tuifana_model::Rgb;

const CELL_W: u32 = 9;
const CELL_H: u32 = 18;
const PAD_X: u32 = 8;
const PAD_Y: u32 = 8;
const BASELINE_OFFSET: u32 = 14;

/// Convert a `ratatui::Buffer` into an exact, deterministic SVG document with zero retouching.
#[must_use]
pub fn buffer_to_svg(buffer: &Buffer, theme: &Theme) -> String {
    let area = *buffer.area();
    let cols = u32::from(area.width);
    let rows = u32::from(area.height);
    let svg_w = cols.saturating_mul(CELL_W).saturating_add(PAD_X * 2);
    let svg_h = rows.saturating_mul(CELL_H).saturating_add(PAD_Y * 2);

    let default_bg = if theme.is_no_color() {
        Rgb::new(0x0D, 0x11, 0x17)
    } else {
        theme.night_rgb
    };
    let default_fg = if theme.is_no_color() {
        Rgb::new(0xE6, 0xED, 0xF3)
    } else {
        theme.snow_rgb
    };
    let default_bg_hex = rgb_hex(default_bg);

    let mut out = String::with_capacity((cols * rows) as usize * 48 + 512);
    out.push_str(&format!(
        "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"{svg_w}\" height=\"{svg_h}\" viewBox=\"0 0 {svg_w} {svg_h}\" data-cols=\"{cols}\" data-rows=\"{rows}\">\n"
    ));
    out.push_str(
        "  <style>text{font-family:'JetBrains Mono','Fira Code','DejaVu Sans Mono','Liberation Mono',monospace;font-size:14px;white-space:pre;}</style>\n",
    );
    out.push_str(&format!(
        "  <rect x=\"0\" y=\"0\" width=\"{svg_w}\" height=\"{svg_h}\" fill=\"{default_bg_hex}\"/>\n"
    ));

    // Layer 1: Cell backgrounds (coalesce adjacent identical-color cells per row for clean SVG).
    out.push_str("  <g id=\"bg\">\n");
    for y in area.top()..area.bottom() {
        let py = PAD_Y + u32::from(y.saturating_sub(area.top())) * CELL_H;
        let mut x = area.left();
        while x < area.right() {
            let Some(cell) = buffer.cell((x, y)) else {
                x = x.saturating_add(1);
                continue;
            };
            let (_, bg_rgb) = resolve_cell_colors(
                cell.fg,
                cell.bg,
                cell.modifier,
                default_fg,
                default_bg,
                theme,
            );
            let mut end_x = x.saturating_add(1);
            while end_x < area.right() {
                if let Some(next_cell) = buffer.cell((end_x, y)) {
                    let (_, next_bg) = resolve_cell_colors(
                        next_cell.fg,
                        next_cell.bg,
                        next_cell.modifier,
                        default_fg,
                        default_bg,
                        theme,
                    );
                    if next_bg == bg_rgb {
                        end_x = end_x.saturating_add(1);
                        continue;
                    }
                }
                break;
            }
            if bg_rgb != default_bg {
                let px = PAD_X + u32::from(x.saturating_sub(area.left())) * CELL_W;
                let rw = u32::from(end_x.saturating_sub(x)) * CELL_W;
                out.push_str(&format!(
                    "    <rect x=\"{px}\" y=\"{py}\" width=\"{rw}\" height=\"{CELL_H}\" fill=\"{}\"/>\n",
                    rgb_hex(bg_rgb)
                ));
            }
            x = end_x;
        }
    }
    out.push_str("  </g>\n");

    // Layer 2: Every non-blank cell rendered at its exact cell position and colors.
    // Block elements and braille patterns are drawn as crisp SVG shapes (`<rect>` / `<circle>`)
    // so font metrics never leave hairline gaps that make solid bars look striped.
    out.push_str("  <g id=\"cells\">\n");
    for y in area.top()..area.bottom() {
        let row_idx = y.saturating_sub(area.top());
        let py = PAD_Y + u32::from(row_idx) * CELL_H;
        let ty = py + BASELINE_OFFSET;
        for x in area.left()..area.right() {
            let Some(cell) = buffer.cell((x, y)) else {
                continue;
            };
            let sym = cell.symbol();
            if sym.is_empty() || sym == " " {
                continue;
            }
            let col_idx = x.saturating_sub(area.left());
            let tx = PAD_X + u32::from(col_idx) * CELL_W;
            let (fg_rgb, bg_rgb) = resolve_cell_colors(
                cell.fg,
                cell.bg,
                cell.modifier,
                default_fg,
                default_bg,
                theme,
            );
            let fg_hex = rgb_hex(fg_rgb);
            let bg_hex = rgb_hex(bg_rgb);
            let dim = cell.modifier.contains(Modifier::DIM);

            if push_vector_glyph(
                &mut out, sym, tx, py, col_idx, row_idx, &fg_hex, &bg_hex, dim,
            ) {
                continue;
            }

            out.push_str(&format!(
                "    <text x=\"{tx}\" y=\"{ty}\" fill=\"{fg_hex}\" data-cell=\"{col_idx},{row_idx}\" data-bg=\"{bg_hex}\""
            ));
            if cell.modifier.contains(Modifier::BOLD) {
                out.push_str(" font-weight=\"bold\"");
            }
            if cell.modifier.contains(Modifier::ITALIC) {
                out.push_str(" font-style=\"italic\"");
            }
            if cell.modifier.contains(Modifier::UNDERLINED) {
                out.push_str(" text-decoration=\"underline\"");
            }
            if dim {
                out.push_str(" opacity=\"0.65\"");
            }
            out.push('>');
            push_xml_escaped(&mut out, sym);
            out.push_str("</text>\n");
        }
    }
    out.push_str("  </g>\n</svg>\n");
    out
}

/// Emit exact SVG vector geometry for block elements and braille patterns inside the
/// cell rectangle `(tx, py, CELL_W, CELL_H)` so solid bars, heatmaps, and braille plots
/// render cleanly with zero font-metric gaps. Returns `true` if handled as vector shapes.
#[allow(clippy::too_many_arguments)]
fn push_vector_glyph(
    out: &mut String,
    sym: &str,
    tx: u32,
    py: u32,
    col_idx: u16,
    row_idx: u16,
    fg_hex: &str,
    bg_hex: &str,
    dim: bool,
) -> bool {
    let mut chars = sym.chars();
    let Some(ch) = chars.next() else {
        return false;
    };
    if chars.next().is_some() {
        return false;
    }

    let x0 = f64::from(tx);
    let y0 = f64::from(py);
    let w = f64::from(CELL_W);
    let h = f64::from(CELL_H);
    let dim_attr = if dim { " opacity=\"0.65\"" } else { "" };

    // 1. Braille patterns (U+2800..=U+28FF): 2x4 grid of crisp dots.
    if ('\u{2800}'..='\u{28FF}').contains(&ch) {
        let bits = (ch as u32) - 0x2800;
        const DOTS: [(f64, f64); 8] = [
            (0.25, 0.125),
            (0.25, 0.375),
            (0.25, 0.625),
            (0.75, 0.125),
            (0.75, 0.375),
            (0.75, 0.625),
            (0.25, 0.875),
            (0.75, 0.875),
        ];
        out.push_str(&format!(
            "    <g fill=\"{fg_hex}\" data-cell=\"{col_idx},{row_idx}\" data-bg=\"{bg_hex}\"{dim_attr}>"
        ));
        for (bit, &(fx, fy)) in DOTS.iter().enumerate() {
            if (bits >> bit) & 1 != 0 {
                let cx = x0 + w * fx;
                let cy = y0 + h * fy;
                out.push_str(&format!(
                    "<circle cx=\"{cx:.2}\" cy=\"{cy:.2}\" r=\"1.5\"/>"
                ));
            }
        }
        out.push_str("</g>\n");
        return true;
    }

    // 2. Block elements and shade blocks: exact cell-aligned `<rect>` geometry.
    let rect_spec: Option<(f64, f64, f64, f64, Option<&str>)> = match ch {
        '█' => Some((x0, y0, w, h, None)),
        '▁' => Some((x0, y0 + h * 7.0 / 8.0, w, h / 8.0, None)),
        '▂' => Some((x0, y0 + h * 6.0 / 8.0, w, h * 2.0 / 8.0, None)),
        '▃' => Some((x0, y0 + h * 5.0 / 8.0, w, h * 3.0 / 8.0, None)),
        '▄' => Some((x0, y0 + h * 4.0 / 8.0, w, h * 4.0 / 8.0, None)),
        '▅' => Some((x0, y0 + h * 3.0 / 8.0, w, h * 5.0 / 8.0, None)),
        '▆' => Some((x0, y0 + h * 2.0 / 8.0, w, h * 6.0 / 8.0, None)),
        '▇' => Some((x0, y0 + h / 8.0, w, h * 7.0 / 8.0, None)),
        '▀' => Some((x0, y0, w, h / 2.0, None)),
        '▔' => Some((x0, y0, w, h / 8.0, None)),
        '▉' => Some((x0, y0, w * 7.0 / 8.0, h, None)),
        '▊' => Some((x0, y0, w * 6.0 / 8.0, h, None)),
        '▋' => Some((x0, y0, w * 5.0 / 8.0, h, None)),
        '▌' => Some((x0, y0, w * 4.0 / 8.0, h, None)),
        '▍' => Some((x0, y0, w * 3.0 / 8.0, h, None)),
        '▎' => Some((x0, y0, w * 2.0 / 8.0, h, None)),
        '▏' => Some((x0, y0, w / 8.0, h, None)),
        '▐' => Some((x0 + w / 2.0, y0, w / 2.0, h, None)),
        '▕' => Some((x0 + w * 7.0 / 8.0, y0, w / 8.0, h, None)),
        '░' => Some((x0, y0, w, h, Some("0.25"))),
        '▒' => Some((x0, y0, w, h, Some("0.50"))),
        '▓' => Some((x0, y0, w, h, Some("0.75"))),
        '▖' => Some((x0, y0 + h / 2.0, w / 2.0, h / 2.0, None)),
        '▗' => Some((x0 + w / 2.0, y0 + h / 2.0, w / 2.0, h / 2.0, None)),
        '▘' => Some((x0, y0, w / 2.0, h / 2.0, None)),
        '▝' => Some((x0 + w / 2.0, y0, w / 2.0, h / 2.0, None)),
        _ => None,
    };

    if let Some((rx, ry, rw, rh, shade_op)) = rect_spec {
        let op_attr = match shade_op {
            Some(op) => format!(" opacity=\"{op}\""),
            None => dim_attr.to_owned(),
        };
        out.push_str(&format!(
            "    <rect x=\"{rx:.2}\" y=\"{ry:.2}\" width=\"{rw:.2}\" height=\"{rh:.2}\" fill=\"{fg_hex}\" data-cell=\"{col_idx},{row_idx}\" data-bg=\"{bg_hex}\"{op_attr}/>\n"
        ));
        return true;
    }

    // 3. Quadrant compound blocks (▛ ▜ ▙ ▟ ▚ ▞) used in Medium big digits: 2 exact rects.
    let quad_rects: Option<&[(f64, f64, f64, f64)]> = match ch {
        '▛' => Some(&[(0.0, 0.0, 1.0, 0.5), (0.0, 0.5, 0.5, 0.5)]),
        '▜' => Some(&[(0.0, 0.0, 1.0, 0.5), (0.5, 0.5, 0.5, 0.5)]),
        '▙' => Some(&[(0.0, 0.0, 0.5, 0.5), (0.0, 0.5, 1.0, 0.5)]),
        '▟' => Some(&[(0.5, 0.0, 0.5, 0.5), (0.0, 0.5, 1.0, 0.5)]),
        '▚' => Some(&[(0.0, 0.0, 0.5, 0.5), (0.5, 0.5, 0.5, 0.5)]),
        '▞' => Some(&[(0.5, 0.0, 0.5, 0.5), (0.0, 0.5, 0.5, 0.5)]),
        _ => None,
    };
    if let Some(parts) = quad_rects {
        out.push_str(&format!(
            "    <g fill=\"{fg_hex}\" data-cell=\"{col_idx},{row_idx}\" data-bg=\"{bg_hex}\"{dim_attr}>"
        ));
        for &(fx, fy, fw, fh) in parts {
            out.push_str(&format!(
                "<rect x=\"{:.2}\" y=\"{:.2}\" width=\"{:.2}\" height=\"{:.2}\"/>",
                x0 + w * fx,
                y0 + h * fy,
                w * fw,
                h * fh
            ));
        }
        out.push_str("</g>\n");
        return true;
    }

    false
}

/// Resolve a cell's effective `(fg_rgb, bg_rgb)` including `REVERSED` modifier and `NoColor`.
#[must_use]
pub fn resolve_cell_colors(
    fg: Color,
    bg: Color,
    modifier: Modifier,
    default_fg: Rgb,
    default_bg: Rgb,
    theme: &Theme,
) -> (Rgb, Rgb) {
    let mut f = if theme.is_no_color() {
        default_fg
    } else {
        color_to_rgb(fg, default_fg)
    };
    let mut b = if theme.is_no_color() {
        default_bg
    } else {
        color_to_rgb(bg, default_bg)
    };
    if modifier.contains(Modifier::REVERSED) {
        std::mem::swap(&mut f, &mut b);
    }
    (f, b)
}

#[must_use]
pub fn rgb_hex(rgb: Rgb) -> String {
    format!("#{:02X}{:02X}{:02X}", rgb.r, rgb.g, rgb.b)
}

fn color_to_rgb(color: Color, fallback: Rgb) -> Rgb {
    match color {
        Color::Reset => fallback,
        Color::Rgb(r, g, b) => Rgb::new(r, g, b),
        Color::Black => Rgb::new(0x00, 0x00, 0x00),
        Color::Red => Rgb::new(0xAA, 0x00, 0x00),
        Color::Green => Rgb::new(0x00, 0xAA, 0x00),
        Color::Yellow => Rgb::new(0xAA, 0x82, 0x00),
        Color::Blue => Rgb::new(0x00, 0x00, 0xAA),
        Color::Magenta => Rgb::new(0xAA, 0x00, 0xAA),
        Color::Cyan => Rgb::new(0x00, 0xAA, 0xAA),
        Color::Gray => Rgb::new(0xAA, 0xAA, 0xAA),
        Color::DarkGray => Rgb::new(0x55, 0x55, 0x55),
        Color::LightRed => Rgb::new(0xFF, 0x55, 0x55),
        Color::LightGreen => Rgb::new(0x55, 0xFF, 0x55),
        Color::LightYellow => Rgb::new(0xFF, 0xFF, 0x55),
        Color::LightBlue => Rgb::new(0x55, 0x55, 0xFF),
        Color::LightMagenta => Rgb::new(0xFF, 0x55, 0xFF),
        Color::LightCyan => Rgb::new(0x55, 0xFF, 0xFF),
        Color::White => Rgb::new(0xFF, 0xFF, 0xFF),
        Color::Indexed(idx) => ansi256_to_rgb(idx),
    }
}

fn ansi256_to_rgb(idx: u8) -> Rgb {
    const ANSI16: [Rgb; 16] = [
        Rgb::new(0x00, 0x00, 0x00),
        Rgb::new(0xAA, 0x00, 0x00),
        Rgb::new(0x00, 0xAA, 0x00),
        Rgb::new(0xAA, 0x82, 0x00),
        Rgb::new(0x00, 0x00, 0xAA),
        Rgb::new(0xAA, 0x00, 0xAA),
        Rgb::new(0x00, 0xAA, 0xAA),
        Rgb::new(0xAA, 0xAA, 0xAA),
        Rgb::new(0x55, 0x55, 0x55),
        Rgb::new(0xFF, 0x55, 0x55),
        Rgb::new(0x55, 0xFF, 0x55),
        Rgb::new(0xFF, 0xFF, 0x55),
        Rgb::new(0x55, 0x55, 0xFF),
        Rgb::new(0xFF, 0x55, 0xFF),
        Rgb::new(0x55, 0xFF, 0xFF),
        Rgb::new(0xFF, 0xFF, 0xFF),
    ];
    const CUBE: [u8; 6] = [0, 95, 135, 175, 215, 255];

    if let Some(&rgb) = ANSI16.get(usize::from(idx)) {
        return rgb;
    }
    if idx >= 232 {
        let g = 8 + (idx - 232) * 10;
        return Rgb::new(g, g, g);
    }
    let c = usize::from(idx - 16);
    let r = CUBE.get(c / 36).copied().unwrap_or(0);
    let g = CUBE.get((c / 6) % 6).copied().unwrap_or(0);
    let b = CUBE.get(c % 6).copied().unwrap_or(0);
    Rgb::new(r, g, b)
}

fn push_xml_escaped(out: &mut String, text: &str) {
    for ch in text.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            c => out.push(c),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::layout::Rect;
    use ratatui::style::Style;

    #[test]
    fn every_non_blank_cell_appears_in_svg_with_exact_colors() {
        let theme = Theme::kaamos();
        let mut buf = Buffer::empty(Rect::new(0, 0, 10, 3));
        buf.cell_mut((0, 0))
            .unwrap()
            .set_symbol("▌")
            .set_style(Style::default().fg(theme.ember()).bg(theme.ice()));
        buf.cell_mut((2, 1))
            .unwrap()
            .set_symbol("⣿")
            .set_style(Style::default().fg(theme.series_color(0)).bg(theme.ice()));
        buf.cell_mut((5, 2))
            .unwrap()
            .set_symbol("&")
            .set_style(Style::default().fg(theme.crit()).bg(theme.night()));

        let svg = buffer_to_svg(&buf, &theme);
        assert!(svg.starts_with("<svg "));
        assert!(svg.ends_with("</svg>\n"));

        for y in 0..3_u16 {
            for x in 0..10_u16 {
                let cell = buf.cell((x, y)).unwrap();
                let sym = cell.symbol();
                if sym.is_empty() || sym == " " {
                    continue;
                }
                let (fg, bg) = resolve_cell_colors(
                    cell.fg,
                    cell.bg,
                    cell.modifier,
                    theme.snow_rgb,
                    theme.night_rgb,
                    &theme,
                );
                let expected_attr = format!(
                    "fill=\"{}\" data-cell=\"{x},{y}\" data-bg=\"{}\"",
                    rgb_hex(fg),
                    rgb_hex(bg)
                );
                assert!(
                    svg.contains(&expected_attr),
                    "missing cell ({x},{y}) with {expected_attr} in SVG"
                );
            }
        }
        assert!(svg.contains(">&amp;</text>"));
    }
}
