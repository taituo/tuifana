//! Pure render API types, hit regions, and Buffer -> plain-text / ANSI serializers.

use crate::theme::{ColorMode, Theme};
use ratatui::buffer::Buffer;
use ratatui::layout::{Rect, Size};
use ratatui::style::{Color, Modifier};
use std::collections::{BTreeMap, BTreeSet};
use tuifana_frame::DataFrame;
use tuifana_model::{Annotation, Panel, TimeRange};

/// Adaptive panel layout density chosen purely from the panel's `Size`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SizeClass {
    Full,
    Compact,
    Tiny,
}

impl SizeClass {
    #[must_use]
    pub const fn from_size(size: Size) -> Self {
        if size.height <= 2 || size.width < 22 {
            Self::Tiny
        } else if size.height <= 11 || size.width < 52 {
            Self::Compact
        } else {
            Self::Full
        }
    }

    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Full => "full",
            Self::Compact => "compact",
            Self::Tiny => "tiny",
        }
    }
}

/// Active data transport state displayed honestly on the panel title rail.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub enum StreamMode {
    #[default]
    Static,
    Live,
    Tail,
    Paused,
    Offline,
}

impl StreamMode {
    #[must_use]
    pub const fn glyph(self) -> &'static str {
        match self {
            Self::Live => "●",
            Self::Tail => "◐",
            Self::Static => "○",
            Self::Paused => "⏸",
            Self::Offline => "◌",
        }
    }

    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Live => "live",
            Self::Tail => "tail",
            Self::Static => "demo",
            Self::Paused => "paused",
            Self::Offline => "offline",
        }
    }
}

/// Optional interactive view state for table panels.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TableViewState {
    pub scroll_row: usize,
    pub scroll_col: usize,
    pub sort_col: Option<usize>,
    pub sort_desc: bool,
    pub filter: Option<String>,
    /// User-resized explicit column widths (column index -> width in cells).
    pub col_widths: BTreeMap<usize, u16>,
}

/// Optional viewport state for geomap panels.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GeoViewport {
    pub center_lat: f64,
    pub center_lon: f64,
    pub zoom: f64,
}

impl Default for GeoViewport {
    fn default() -> Self {
        Self {
            center_lat: 20.0,
            center_lon: 0.0,
            zoom: 1.0,
        }
    }
}

/// Pure, clock-free context passed alongside a panel and its frames.
#[derive(Debug, Clone)]
pub struct RenderContext<'a> {
    pub panel_id: Option<&'a str>,
    pub time_range: Option<TimeRange>,
    /// Explicit reference timestamp for computing data age (no system clock calls in render).
    pub now_ms: Option<i64>,
    pub data_updated_ms: Option<i64>,
    pub stream_mode: StreamMode,
    pub focused: bool,
    pub marked: bool,
    pub loading: bool,
    pub loading_tick: u64,
    pub error: Option<&'a str>,
    pub crosshair_time_ms: Option<i64>,
    pub hover_pos: Option<(u16, u16)>,
    pub hidden_series: Option<&'a BTreeSet<String>>,
    pub isolated_series: Option<&'a str>,
    pub y_scale_override: Option<(f64, f64)>,
    pub annotations: &'a [Annotation],
    pub table_state: Option<&'a TableViewState>,
    pub scroll_offset: u16,
    pub geo_viewport: Option<GeoViewport>,
    /// Fixed UTC offset in seconds for time axes/tooltips (default `0` = UTC).
    pub tz_offset_secs: i32,
    /// Optional timezone label shown on time axes (e.g. `"EET"`, `"UTC"`).
    pub tz_label: Option<&'a str>,
}

impl Default for RenderContext<'_> {
    fn default() -> Self {
        Self {
            panel_id: None,
            time_range: None,
            now_ms: None,
            data_updated_ms: None,
            stream_mode: StreamMode::Static,
            focused: false,
            marked: false,
            loading: false,
            loading_tick: 0,
            error: None,
            crosshair_time_ms: None,
            hover_pos: None,
            hidden_series: None,
            isolated_series: None,
            y_scale_override: None,
            annotations: &[],
            table_state: None,
            scroll_offset: 0,
            geo_viewport: None,
            tz_offset_secs: 0,
            tz_label: None,
        }
    }
}

/// The complete input contract for pure panel rendering:
/// `(panel, frames, theme, size, context) -> PanelRenderOutput`.
#[derive(Debug, Clone)]
pub struct PanelRenderInput<'a> {
    pub panel: &'a Panel,
    pub frames: &'a [DataFrame],
    pub theme: &'a Theme,
    pub size: Size,
    pub context: RenderContext<'a>,
}

/// Clickable / interactive region in panel-local coordinates (`0..width`, `0..height`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HitRegion {
    pub rect: Rect,
    pub kind: HitKind,
}

impl HitRegion {
    /// Offset this hit region into screen coordinates when compositing panels into a grid.
    #[must_use]
    pub fn translated(self, dx: u16, dy: u16) -> Self {
        Self {
            rect: Rect {
                x: self.rect.x.saturating_add(dx),
                y: self.rect.y.saturating_add(dy),
                width: self.rect.width,
                height: self.rect.height,
            },
            kind: self.kind,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HitKind {
    PanelBody,
    TitleRail,
    PlotArea,
    YAxisLeft,
    YAxisRight,
    XAxis,
    LegendSeries {
        series_name: String,
        series_index: usize,
    },
    TableHeader {
        column_index: usize,
        column_name: String,
    },
    TableColEdge {
        column_index: usize,
    },
    TableCell {
        row_index: usize,
        column_index: usize,
    },
    RowToggle {
        panel_id: u32,
    },
    DataLink {
        index: usize,
        url: String,
    },
    VariableChip {
        name: String,
    },
}

/// Complete pure rendering output: a `ratatui::Buffer`, interactive `HitRegion`s,
/// and coordinate metadata for crosshair/zoom mapping.
#[derive(Debug, Clone)]
pub struct PanelRenderOutput {
    pub buffer: Buffer,
    pub hit_regions: Vec<HitRegion>,
    pub size_class: SizeClass,
    pub plot_area: Option<Rect>,
    pub x_domain: Option<(f64, f64)>,
    pub y_domain: Option<(f64, f64)>,
    pub y_right_domain: Option<(f64, f64)>,
    pub notices: Vec<String>,
}

impl PanelRenderOutput {
    /// Render the buffer to exact plain text (one line per row, preserving exact cell grid).
    #[must_use]
    pub fn to_plain_text(&self) -> String {
        buffer_to_plain_text(&self.buffer)
    }

    /// Render the buffer to ANSI SGR escape sequences using `color_mode`.
    #[must_use]
    pub fn to_ansi(&self, color_mode: ColorMode) -> String {
        buffer_to_ansi(&self.buffer, color_mode)
    }

    /// Render the exact cell buffer to a crisp, unretouched SVG document.
    #[must_use]
    pub fn to_svg(&self, theme: &Theme) -> String {
        crate::svg::buffer_to_svg(&self.buffer, theme)
    }

    /// Render a readable framed golden snapshot showing metadata, exact visual cell grid
    /// inside an outer inspection frame, and hit-region summary.
    #[must_use]
    pub fn to_golden_text(&self, title: &str) -> String {
        let area = *self.buffer.area();
        let w = usize::from(area.width);
        let mut out = String::new();
        out.push_str(&format!(
            "# {title} ({}x{}, class={})\n",
            area.width,
            area.height,
            self.size_class.as_str()
        ));
        if !self.notices.is_empty() {
            out.push_str(&format!("# notices: {}\n", self.notices.join("; ")));
        }
        out.push('┌');
        for _ in 0..w {
            out.push('─');
        }
        out.push_str("┐\n");

        for y in area.top()..area.bottom() {
            out.push('│');
            for x in area.left()..area.right() {
                let sym = self.buffer.cell((x, y)).map(|c| c.symbol()).unwrap_or(" ");
                if sym.is_empty() {
                    // Second cell of a double-width glyph already occupied visual column.
                } else {
                    out.push_str(sym);
                }
            }
            out.push_str("│\n");
        }

        out.push('└');
        for _ in 0..w {
            out.push('─');
        }
        out.push_str("┘\n");
        out
    }

    /// Find the most specific hit region containing `(x, y)` (searches in reverse paint order).
    #[must_use]
    pub fn hit_test(&self, x: u16, y: u16) -> Option<&HitRegion> {
        self.hit_regions.iter().rev().find(|hr| {
            x >= hr.rect.left() && x < hr.rect.right() && y >= hr.rect.top() && y < hr.rect.bottom()
        })
    }
}

/// Convert any `ratatui::Buffer` to exact plain-text lines.
#[must_use]
pub fn buffer_to_plain_text(buffer: &Buffer) -> String {
    let area = *buffer.area();
    let mut out = String::new();
    for y in area.top()..area.bottom() {
        for x in area.left()..area.right() {
            let sym = buffer.cell((x, y)).map(|c| c.symbol()).unwrap_or(" ");
            if !sym.is_empty() {
                out.push_str(sym);
            }
        }
        out.push('\n');
    }
    out
}

/// Convert any `ratatui::Buffer` to ANSI SGR output honoring `color_mode`.
#[must_use]
pub fn buffer_to_ansi(buffer: &Buffer, color_mode: ColorMode) -> String {
    let area = *buffer.area();
    let mut out = String::with_capacity(usize::from(area.width) * usize::from(area.height) * 8);

    for y in area.top()..area.bottom() {
        let mut last_fg: Option<Color> = None;
        let mut last_bg: Option<Color> = None;
        let mut last_mod = Modifier::empty();

        for x in area.left()..area.right() {
            let Some(cell) = buffer.cell((x, y)) else {
                continue;
            };
            let sym = cell.symbol();
            if sym.is_empty() {
                continue;
            }
            let fg = if color_mode == ColorMode::NoColor {
                Color::Reset
            } else {
                cell.fg
            };
            let bg = if color_mode == ColorMode::NoColor {
                Color::Reset
            } else {
                cell.bg
            };
            let modifier = cell.modifier;

            if last_fg != Some(fg) || last_bg != Some(bg) || last_mod != modifier {
                write_sgr(&mut out, fg, bg, modifier, color_mode);
                last_fg = Some(fg);
                last_bg = Some(bg);
                last_mod = modifier;
            }
            out.push_str(sym);
        }
        out.push_str("\x1b[0m\n");
    }
    out
}

fn write_sgr(out: &mut String, fg: Color, bg: Color, modifier: Modifier, mode: ColorMode) {
    out.push_str("\x1b[0");
    if modifier.contains(Modifier::BOLD) {
        out.push_str(";1");
    }
    if modifier.contains(Modifier::DIM) {
        out.push_str(";2");
    }
    if modifier.contains(Modifier::ITALIC) {
        out.push_str(";3");
    }
    if modifier.contains(Modifier::UNDERLINED) {
        out.push_str(";4");
    }
    if modifier.contains(Modifier::REVERSED) {
        out.push_str(";7");
    }
    if mode != ColorMode::NoColor {
        append_color_code(out, fg, false);
        append_color_code(out, bg, true);
    }
    out.push('m');
}

fn append_color_code(out: &mut String, color: Color, is_bg: bool) {
    let base: u8 = if is_bg { 40 } else { 30 };
    let bright_base: u8 = if is_bg { 100 } else { 90 };
    match color {
        Color::Reset => {}
        Color::Black => out.push_str(&format!(";{}", base)),
        Color::Red => out.push_str(&format!(";{}", base + 1)),
        Color::Green => out.push_str(&format!(";{}", base + 2)),
        Color::Yellow => out.push_str(&format!(";{}", base + 3)),
        Color::Blue => out.push_str(&format!(";{}", base + 4)),
        Color::Magenta => out.push_str(&format!(";{}", base + 5)),
        Color::Cyan => out.push_str(&format!(";{}", base + 6)),
        Color::Gray => out.push_str(&format!(";{}", base + 7)),
        Color::DarkGray => out.push_str(&format!(";{}", bright_base)),
        Color::LightRed => out.push_str(&format!(";{}", bright_base + 1)),
        Color::LightGreen => out.push_str(&format!(";{}", bright_base + 2)),
        Color::LightYellow => out.push_str(&format!(";{}", bright_base + 3)),
        Color::LightBlue => out.push_str(&format!(";{}", bright_base + 4)),
        Color::LightMagenta => out.push_str(&format!(";{}", bright_base + 5)),
        Color::LightCyan => out.push_str(&format!(";{}", bright_base + 6)),
        Color::White => out.push_str(&format!(";{}", bright_base + 7)),
        Color::Indexed(idx) => {
            let prefix = if is_bg { 48 } else { 38 };
            out.push_str(&format!(";{prefix};5;{idx}"));
        }
        Color::Rgb(r, g, b) => {
            let prefix = if is_bg { 48 } else { 38 };
            out.push_str(&format!(";{prefix};2;{r};{g};{b}"));
        }
    }
}

/// Composite a rendered child panel `Buffer` into `dst` at `target_area` safely.
pub fn blit_buffer(src: &Buffer, dst: &mut Buffer, target_area: Rect) {
    let clipped = target_area.intersection(*dst.area());
    let src_area = *src.area();
    for dy in 0..clipped.height {
        let sy = src_area.top().saturating_add(dy);
        if sy >= src_area.bottom() {
            break;
        }
        let ty = clipped.top().saturating_add(dy);
        for dx in 0..clipped.width {
            let sx = src_area.left().saturating_add(dx);
            if sx >= src_area.right() {
                break;
            }
            let tx = clipped.left().saturating_add(dx);
            if let (Some(sc), Some(tc)) = (src.cell((sx, sy)), dst.cell_mut((tx, ty))) {
                *tc = sc.clone();
            }
        }
    }
}
