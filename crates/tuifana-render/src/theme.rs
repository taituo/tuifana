//! Kaamos (polar night), Paper (light), and Mono (no color) themes with
//! TrueColor -> ANSI 256 -> ANSI 16 -> NoColor degradation.

use ratatui::style::{Color, Modifier, Style};
use tuifana_model::{ColorSpec, Rgb, ThresholdSeverity};

/// Built-in TUIFANA theme identifiers.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub enum ThemeName {
    #[default]
    Kaamos,
    Paper,
    Mono,
}

impl ThemeName {
    #[must_use]
    pub fn parse(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "kaamos" | "dark" | "default" => Some(Self::Kaamos),
            "paper" | "light" => Some(Self::Paper),
            "mono" | "none" | "nocolor" => Some(Self::Mono),
            _ => None,
        }
    }

    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Kaamos => "kaamos",
            Self::Paper => "paper",
            Self::Mono => "mono",
        }
    }
}

/// Terminal color capability level.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub enum ColorMode {
    #[default]
    TrueColor,
    Ansi256,
    Ansi16,
    NoColor,
}

impl ColorMode {
    #[must_use]
    pub fn parse(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "truecolor" | "24bit" | "rgb" => Some(Self::TrueColor),
            "256" | "ansi256" => Some(Self::Ansi256),
            "16" | "ansi16" => Some(Self::Ansi16),
            "none" | "nocolor" | "mono" => Some(Self::NoColor),
            _ => None,
        }
    }
}

/// Complete resolved theme tokens and color adaptation logic.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Theme {
    pub name: ThemeName,
    pub color_mode: ColorMode,
    pub night_rgb: Rgb,
    pub ice_rgb: Rgb,
    pub ridge_rgb: Rgb,
    pub fog_rgb: Rgb,
    pub snow_rgb: Rgb,
    pub ember_rgb: Rgb,
    pub ok_rgb: Rgb,
    pub warn_rgb: Rgb,
    pub crit_rgb: Rgb,
    pub unknown_rgb: Rgb,
    pub series_rgb: [Rgb; 8],
}

impl Default for Theme {
    fn default() -> Self {
        Self::kaamos()
    }
}

impl Theme {
    /// Default theme: Kaamos (polar night) — exact tokens from DESIGN.md.
    #[must_use]
    pub const fn kaamos() -> Self {
        Self {
            name: ThemeName::Kaamos,
            color_mode: ColorMode::TrueColor,
            night_rgb: Rgb::new(0x07, 0x0B, 0x14),
            ice_rgb: Rgb::new(0x0D, 0x14, 0x24),
            ridge_rgb: Rgb::new(0x1C, 0x27, 0x40),
            fog_rgb: Rgb::new(0x6B, 0x7A, 0x99),
            snow_rgb: Rgb::new(0xDC, 0xE6, 0xF5),
            ember_rgb: Rgb::new(0xFF, 0x8A, 0x5B),
            ok_rgb: Rgb::new(0x4A, 0xDE, 0x9C),
            warn_rgb: Rgb::new(0xFF, 0xC8, 0x57),
            crit_rgb: Rgb::new(0xFF, 0x54, 0x70),
            unknown_rgb: Rgb::new(0x6B, 0x7A, 0x99),
            series_rgb: [
                Rgb::new(0x4D, 0xE1, 0xC1), // #4DE1C1
                Rgb::new(0x8C, 0x9E, 0xFF), // #8C9EFF
                Rgb::new(0xFF, 0xC8, 0x57), // #FFC857
                Rgb::new(0xFF, 0x6F, 0x91), // #FF6F91
                Rgb::new(0x5B, 0xC0, 0xFF), // #5BC0FF
                Rgb::new(0xB8, 0xE9, 0x86), // #B8E986
                Rgb::new(0xD5, 0x9B, 0xFF), // #D59BFF
                Rgb::new(0xFF, 0xA4, 0x5B), // #FFA45B
            ],
        }
    }

    /// Light theme: Paper.
    #[must_use]
    pub const fn paper() -> Self {
        Self {
            name: ThemeName::Paper,
            color_mode: ColorMode::TrueColor,
            night_rgb: Rgb::new(0xE8, 0xEC, 0xF4),
            ice_rgb: Rgb::new(0xF8, 0xFA, 0xFD),
            ridge_rgb: Rgb::new(0xCB, 0xD4, 0xE4),
            fog_rgb: Rgb::new(0x5A, 0x67, 0x80),
            snow_rgb: Rgb::new(0x16, 0x20, 0x33),
            ember_rgb: Rgb::new(0xD9, 0x53, 0x1E),
            ok_rgb: Rgb::new(0x13, 0x8A, 0x56),
            warn_rgb: Rgb::new(0xB8, 0x79, 0x00),
            crit_rgb: Rgb::new(0xC9, 0x24, 0x42),
            unknown_rgb: Rgb::new(0x6B, 0x78, 0x90),
            series_rgb: [
                Rgb::new(0x0D, 0x8A, 0x72),
                Rgb::new(0x46, 0x57, 0xC9),
                Rgb::new(0xBD, 0x7C, 0x00),
                Rgb::new(0xC9, 0x2D, 0x56),
                Rgb::new(0x0E, 0x75, 0xBA),
                Rgb::new(0x4E, 0x8C, 0x1D),
                Rgb::new(0x7E, 0x45, 0xB8),
                Rgb::new(0xC7, 0x5C, 0x18),
            ],
        }
    }

    /// Monochrome theme (no color).
    #[must_use]
    pub const fn mono() -> Self {
        let mut t = Self::kaamos();
        t.name = ThemeName::Mono;
        t.color_mode = ColorMode::NoColor;
        t
    }

    #[must_use]
    pub fn from_name(name: ThemeName, color_mode: ColorMode) -> Self {
        let mut t = match name {
            ThemeName::Kaamos => Self::kaamos(),
            ThemeName::Paper => Self::paper(),
            ThemeName::Mono => Self::mono(),
        };
        if name == ThemeName::Mono {
            t.color_mode = ColorMode::NoColor;
        } else {
            t.color_mode = color_mode;
        }
        t
    }

    #[must_use]
    pub const fn with_color_mode(mut self, mode: ColorMode) -> Self {
        self.color_mode = mode;
        self
    }

    #[must_use]
    pub const fn is_no_color(&self) -> bool {
        matches!(self.color_mode, ColorMode::NoColor)
    }

    /// Quantize an RGB color according to the active `ColorMode`.
    #[must_use]
    pub fn adapt_rgb(&self, rgb: Rgb) -> Color {
        match self.color_mode {
            ColorMode::TrueColor => Color::Rgb(rgb.r, rgb.g, rgb.b),
            ColorMode::Ansi256 => Color::Indexed(rgb_to_ansi256(rgb)),
            ColorMode::Ansi16 => rgb_to_ansi16(rgb),
            ColorMode::NoColor => Color::Reset,
        }
    }

    #[must_use]
    pub fn night(&self) -> Color {
        self.adapt_rgb(self.night_rgb)
    }

    #[must_use]
    pub fn ice(&self) -> Color {
        self.adapt_rgb(self.ice_rgb)
    }

    #[must_use]
    pub fn ridge(&self) -> Color {
        self.adapt_rgb(self.ridge_rgb)
    }

    #[must_use]
    pub fn fog(&self) -> Color {
        self.adapt_rgb(self.fog_rgb)
    }

    #[must_use]
    pub fn snow(&self) -> Color {
        self.adapt_rgb(self.snow_rgb)
    }

    #[must_use]
    pub fn ember(&self) -> Color {
        self.adapt_rgb(self.ember_rgb)
    }

    #[must_use]
    pub fn ok(&self) -> Color {
        self.adapt_rgb(self.ok_rgb)
    }

    #[must_use]
    pub fn warn(&self) -> Color {
        self.adapt_rgb(self.warn_rgb)
    }

    #[must_use]
    pub fn crit(&self) -> Color {
        self.adapt_rgb(self.crit_rgb)
    }

    #[must_use]
    pub fn unknown(&self) -> Color {
        self.adapt_rgb(self.unknown_rgb)
    }

    #[must_use]
    pub fn series_rgb(&self, index: usize) -> Rgb {
        self.series_rgb
            .get(index % self.series_rgb.len())
            .copied()
            .unwrap_or(self.ember_rgb)
    }

    #[must_use]
    pub fn series_color(&self, index: usize) -> Color {
        self.adapt_rgb(self.series_rgb(index))
    }

    #[must_use]
    pub fn severity_rgb(&self, sev: ThresholdSeverity) -> Rgb {
        match sev {
            ThresholdSeverity::Ok => self.ok_rgb,
            ThresholdSeverity::Warn => self.warn_rgb,
            ThresholdSeverity::Crit => self.crit_rgb,
            ThresholdSeverity::Unknown => self.unknown_rgb,
        }
    }

    #[must_use]
    pub fn severity_color(&self, sev: ThresholdSeverity) -> Color {
        self.adapt_rgb(self.severity_rgb(sev))
    }

    /// Resolve a `ColorSpec` parsed from dashboard JSON, preserving JSON overrides over defaults.
    #[must_use]
    pub fn resolve_color_spec(&self, spec: ColorSpec) -> Option<Rgb> {
        match spec {
            ColorSpec::Rgb(rgb) => Some(rgb),
            ColorSpec::SemanticOk => Some(self.ok_rgb),
            ColorSpec::SemanticWarn => Some(self.warn_rgb),
            ColorSpec::SemanticCrit => Some(self.crit_rgb),
            ColorSpec::SemanticUnknown => Some(self.unknown_rgb),
            ColorSpec::Text => Some(self.snow_rgb),
            ColorSpec::Transparent => None,
        }
    }

    /// Blend `accent` softly into the `ice` panel surface for gradient fills and threshold bands.
    #[must_use]
    pub fn surface_tint(&self, accent: Rgb, alpha: f32) -> Color {
        if self.is_no_color() {
            return Color::Reset;
        }
        self.adapt_rgb(self.ice_rgb.lerp(accent, alpha))
    }

    /// Base panel style (`snow` text on `ice` surface).
    #[must_use]
    pub fn panel_surface_style(&self) -> Style {
        if self.is_no_color() {
            Style::default()
        } else {
            Style::default().fg(self.snow()).bg(self.ice())
        }
    }

    /// Subtle secondary text on panel surface (`fog` on `ice`).
    #[must_use]
    pub fn fog_style(&self) -> Style {
        if self.is_no_color() {
            Style::default().add_modifier(Modifier::DIM)
        } else {
            Style::default().fg(self.fog()).bg(self.ice())
        }
    }

    /// Hairline / grid / gauge-track style (`ridge` on `ice`).
    #[must_use]
    pub fn ridge_style(&self) -> Style {
        if self.is_no_color() {
            Style::default().add_modifier(Modifier::DIM)
        } else {
            Style::default().fg(self.ridge()).bg(self.ice())
        }
    }

    /// Primary title style (`snow` bold on `ice`).
    #[must_use]
    pub fn title_style(&self) -> Style {
        if self.is_no_color() {
            Style::default().add_modifier(Modifier::BOLD)
        } else {
            Style::default()
                .fg(self.snow())
                .bg(self.ice())
                .add_modifier(Modifier::BOLD)
        }
    }

    /// Focus bar / accent style (`ember` on `ice`).
    #[must_use]
    pub fn ember_style(&self) -> Style {
        if self.is_no_color() {
            Style::default().add_modifier(Modifier::BOLD)
        } else {
            Style::default().fg(self.ember()).bg(self.ice())
        }
    }

    /// Critical / error rail style.
    #[must_use]
    pub fn crit_style(&self) -> Style {
        if self.is_no_color() {
            Style::default().add_modifier(Modifier::BOLD | Modifier::REVERSED)
        } else {
            Style::default()
                .fg(self.crit())
                .bg(self.ice())
                .add_modifier(Modifier::BOLD)
        }
    }

    /// Choose crisp contrasting text color (`night` or `snow`) on top of a colored background.
    #[must_use]
    pub fn contrasting_fg(&self, bg: Rgb) -> Color {
        if self.is_no_color() {
            return Color::Reset;
        }
        if bg.luminance() > 0.45 {
            self.adapt_rgb(Rgb::new(0x07, 0x0B, 0x14))
        } else {
            self.adapt_rgb(Rgb::new(0xEE, 0xF4, 0xFC))
        }
    }
}

/// Convert RGB to nearest xterm 256-color index (indices 16..=255).
#[must_use]
pub fn rgb_to_ansi256(rgb: Rgb) -> u8 {
    const CUBE_LEVELS: [u8; 6] = [0, 95, 135, 175, 215, 255];

    let mut best_idx: u8 = 16;
    let mut best_dist: u32 = u32::MAX;

    for (ri, &rv) in CUBE_LEVELS.iter().enumerate() {
        for (gi, &gv) in CUBE_LEVELS.iter().enumerate() {
            for (bi, &bv) in CUBE_LEVELS.iter().enumerate() {
                let d = color_dist_sq(rgb, Rgb::new(rv, gv, bv));
                if d < best_dist {
                    best_dist = d;
                    best_idx = 16 + (ri as u8) * 36 + (gi as u8) * 6 + (bi as u8);
                }
            }
        }
    }

    // Check 24-step grayscale ramp (232..=255: 8, 18, ..., 238)
    for step in 0..24_u8 {
        let g = 8 + step * 10;
        let d = color_dist_sq(rgb, Rgb::new(g, g, g));
        if d < best_dist {
            best_dist = d;
            best_idx = 232 + step;
        }
    }

    best_idx
}

/// Convert RGB to nearest standard 16 ANSI terminal color.
#[must_use]
pub fn rgb_to_ansi16(rgb: Rgb) -> Color {
    const PALETTE: [(Color, Rgb); 16] = [
        (Color::Black, Rgb::new(0, 0, 0)),
        (Color::Red, Rgb::new(170, 0, 0)),
        (Color::Green, Rgb::new(0, 170, 0)),
        (Color::Yellow, Rgb::new(170, 130, 0)),
        (Color::Blue, Rgb::new(0, 0, 170)),
        (Color::Magenta, Rgb::new(170, 0, 170)),
        (Color::Cyan, Rgb::new(0, 170, 170)),
        (Color::Gray, Rgb::new(170, 170, 170)),
        (Color::DarkGray, Rgb::new(85, 85, 85)),
        (Color::LightRed, Rgb::new(255, 85, 85)),
        (Color::LightGreen, Rgb::new(85, 255, 85)),
        (Color::LightYellow, Rgb::new(255, 255, 85)),
        (Color::LightBlue, Rgb::new(85, 85, 255)),
        (Color::LightMagenta, Rgb::new(255, 85, 255)),
        (Color::LightCyan, Rgb::new(85, 255, 255)),
        (Color::White, Rgb::new(255, 255, 255)),
    ];

    let mut best = Color::White;
    let mut best_dist = u32::MAX;
    for (color, sample) in PALETTE {
        let d = color_dist_sq(rgb, sample);
        if d < best_dist {
            best_dist = d;
            best = color;
        }
    }
    best
}

fn color_dist_sq(a: Rgb, b: Rgb) -> u32 {
    let dr = i32::from(a.r) - i32::from(b.r);
    let dg = i32::from(a.g) - i32::from(b.g);
    let db = i32::from(a.b) - i32::from(b.b);
    (dr * dr + dg * dg + db * db) as u32
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kaamos_matches_design_contract() {
        let t = Theme::kaamos();
        assert_eq!(t.night_rgb, Rgb::new(0x07, 0x0B, 0x14));
        assert_eq!(t.ice_rgb, Rgb::new(0x0D, 0x14, 0x24));
        assert_eq!(t.ridge_rgb, Rgb::new(0x1C, 0x27, 0x40));
        assert_eq!(t.fog_rgb, Rgb::new(0x6B, 0x7A, 0x99));
        assert_eq!(t.snow_rgb, Rgb::new(0xDC, 0xE6, 0xF5));
        assert_eq!(t.ember_rgb, Rgb::new(0xFF, 0x8A, 0x5B));
        assert_eq!(t.series_rgb[0], Rgb::new(0x4D, 0xE1, 0xC1));
        assert_eq!(t.series_rgb[7], Rgb::new(0xFF, 0xA4, 0x5B));
    }

    #[test]
    fn degrades_gracefully_across_color_modes() {
        let t256 = Theme::kaamos().with_color_mode(ColorMode::Ansi256);
        assert!(matches!(t256.ember(), Color::Indexed(_)));
        let t16 = Theme::kaamos().with_color_mode(ColorMode::Ansi16);
        assert!(!matches!(t16.ember(), Color::Rgb(_, _, _)));
        let mono = Theme::mono();
        assert_eq!(mono.ember(), Color::Reset);
    }
}
