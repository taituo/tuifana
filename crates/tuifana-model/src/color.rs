//! Pure RGB color representation and Grafana color-name parsing.

use serde::{Deserialize, Serialize};

/// An 8-bit RGB color.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Rgb {
    pub r: u8,
    pub g: u8,
    pub b: u8,
}

impl Rgb {
    #[must_use]
    pub const fn new(r: u8, g: u8, b: u8) -> Self {
        Self { r, g, b }
    }

    /// Linearly blend `self` toward `other` by `t` in `0.0..=1.0`.
    #[must_use]
    pub fn lerp(self, other: Self, t: f32) -> Self {
        let clamped = t.clamp(0.0, 1.0);
        let inv = 1.0 - clamped;
        let r = (f32::from(self.r) * inv + f32::from(other.r) * clamped)
            .round()
            .clamp(0.0, 255.0) as u8;
        let g = (f32::from(self.g) * inv + f32::from(other.g) * clamped)
            .round()
            .clamp(0.0, 255.0) as u8;
        let b = (f32::from(self.b) * inv + f32::from(other.b) * clamped)
            .round()
            .clamp(0.0, 255.0) as u8;
        Self { r, g, b }
    }

    /// Relative perceptual luminance in `0.0..=1.0` for contrast checks.
    #[must_use]
    pub fn luminance(self) -> f32 {
        (0.2126 * f32::from(self.r) + 0.7152 * f32::from(self.g) + 0.0722 * f32::from(self.b))
            / 255.0
    }
}

/// Semantic or literal color parsed from dashboard JSON.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ColorSpec {
    Rgb(Rgb),
    SemanticOk,
    SemanticWarn,
    SemanticCrit,
    SemanticUnknown,
    Text,
    Transparent,
}

/// Parse hex colors (`#RGB`, `#RRGGBB`, `#RRGGBBAA`), `rgb(r,g,b)`, or standard
/// Grafana threshold/override color names.
#[must_use]
pub fn parse_color_spec(raw: &str) -> Option<ColorSpec> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }

    if let Some(hex) = trimmed.strip_prefix('#') {
        return parse_hex(hex).map(ColorSpec::Rgb);
    }

    let lower = trimmed.to_ascii_lowercase();
    if let Some(inner) = lower
        .strip_prefix("rgb(")
        .and_then(|s| s.strip_suffix(')'))
        .or_else(|| {
            lower
                .strip_prefix("rgba(")
                .and_then(|s| s.strip_suffix(')'))
        })
    {
        let mut parts = inner.split(',');
        let r = parts.next()?.trim().parse::<u8>().ok()?;
        let g = parts.next()?.trim().parse::<u8>().ok()?;
        let b = parts.next()?.trim().parse::<u8>().ok()?;
        return Some(ColorSpec::Rgb(Rgb::new(r, g, b)));
    }

    // Named colors used in Grafana dashboard JSON thresholds and overrides.
    // Values are original Kaamos-compatible harmonious tones.
    match lower.as_str() {
        "transparent" | "none" => Some(ColorSpec::Transparent),
        "text" => Some(ColorSpec::Text),
        "green" | "ok" => Some(ColorSpec::SemanticOk),
        "yellow" | "warn" | "warning" => Some(ColorSpec::SemanticWarn),
        "red" | "crit" | "critical" | "error" => Some(ColorSpec::SemanticCrit),
        "gray" | "grey" | "unknown" => Some(ColorSpec::SemanticUnknown),
        "super-light-green" | "light-green" => Some(ColorSpec::Rgb(Rgb::new(0x88, 0xF0, 0xBA))),
        "semi-dark-green" | "dark-green" => Some(ColorSpec::Rgb(Rgb::new(0x2E, 0xA8, 0x72))),
        "super-light-yellow" | "light-yellow" => Some(ColorSpec::Rgb(Rgb::new(0xFF, 0xDF, 0x8E))),
        "semi-dark-yellow" | "dark-yellow" => Some(ColorSpec::Rgb(Rgb::new(0xD9, 0x9F, 0x2B))),
        "orange" | "light-orange" | "super-light-orange" => {
            Some(ColorSpec::Rgb(Rgb::new(0xFF, 0x9F, 0x5A)))
        }
        "semi-dark-orange" | "dark-orange" => Some(ColorSpec::Rgb(Rgb::new(0xD9, 0x6B, 0x2B))),
        "super-light-red" | "light-red" => Some(ColorSpec::Rgb(Rgb::new(0xFF, 0x8A, 0x9B))),
        "semi-dark-red" | "dark-red" => Some(ColorSpec::Rgb(Rgb::new(0xCC, 0x33, 0x4E))),
        "blue" | "light-blue" | "super-light-blue" => {
            Some(ColorSpec::Rgb(Rgb::new(0x5B, 0xC0, 0xFF)))
        }
        "semi-dark-blue" | "dark-blue" => Some(ColorSpec::Rgb(Rgb::new(0x3B, 0x82, 0xCC))),
        "purple" | "light-purple" | "super-light-purple" => {
            Some(ColorSpec::Rgb(Rgb::new(0xD5, 0x9B, 0xFF)))
        }
        "semi-dark-purple" | "dark-purple" => Some(ColorSpec::Rgb(Rgb::new(0x9A, 0x62, 0xCC))),
        "cyan" | "teal" => Some(ColorSpec::Rgb(Rgb::new(0x4D, 0xE1, 0xC1))),
        "pink" | "magenta" => Some(ColorSpec::Rgb(Rgb::new(0xFF, 0x6F, 0x91))),
        "white" => Some(ColorSpec::Rgb(Rgb::new(0xEE, 0xF4, 0xFC))),
        "black" => Some(ColorSpec::Rgb(Rgb::new(0x07, 0x0B, 0x14))),
        _ => None,
    }
}

fn parse_hex(hex: &str) -> Option<Rgb> {
    let bytes = hex.as_bytes();
    match bytes.len() {
        3 => {
            let r = hex_nibble(*bytes.first()?)?;
            let g = hex_nibble(*bytes.get(1)?)?;
            let b = hex_nibble(*bytes.get(2)?)?;
            Some(Rgb::new(r * 17, g * 17, b * 17))
        }
        6 | 8 => {
            let r = hex_byte(*bytes.first()?, *bytes.get(1)?)?;
            let g = hex_byte(*bytes.get(2)?, *bytes.get(3)?)?;
            let b = hex_byte(*bytes.get(4)?, *bytes.get(5)?)?;
            Some(Rgb::new(r, g, b))
        }
        _ => None,
    }
}

fn hex_nibble(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

fn hex_byte(hi: u8, lo: u8) -> Option<u8> {
    Some((hex_nibble(hi)? << 4) | hex_nibble(lo)?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_hex_and_named_colors() {
        assert_eq!(
            parse_color_spec("#4DE1C1"),
            Some(ColorSpec::Rgb(Rgb::new(0x4D, 0xE1, 0xC1)))
        );
        assert_eq!(
            parse_color_spec("#f80"),
            Some(ColorSpec::Rgb(Rgb::new(0xFF, 0x88, 0x00)))
        );
        assert_eq!(parse_color_spec("green"), Some(ColorSpec::SemanticOk));
        assert_eq!(parse_color_spec("red"), Some(ColorSpec::SemanticCrit));
        assert_eq!(
            parse_color_spec("rgb(10, 20, 30)"),
            Some(ColorSpec::Rgb(Rgb::new(10, 20, 30)))
        );
    }
}
