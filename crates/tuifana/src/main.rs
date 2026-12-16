//! `tuifana` — terminal-native Grafana dashboard viewer CLI.

use clap::{Parser, Subcommand, ValueEnum};
use ratatui::layout::Size;
use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use tuifana_model::{TimeRange, parse_dashboard_json};
use tuifana_render::{
    ColorMode, DashboardRenderInput, PanelRenderInput, RenderContext, StreamMode, Theme, ThemeName,
    buffer_to_ansi, buffer_to_plain_text, buffer_to_svg, layout_dashboard_grid, render_dashboard,
    render_panel,
};
use tuifana_source::demo::{DEMO_NOW_MS, demo_dashboard, demo_time_range, query_demo_panel};

#[derive(Debug, Parser)]
#[command(
    name = "tuifana",
    version,
    about = "Terminal-native viewer for Grafana dashboards"
)]
struct Cli {
    #[command(subcommand)]
    command: Commands,
}

#[derive(Debug, Subcommand)]
enum Commands {
    /// Render one panel frame to stdout and exit.
    Render {
        /// Dashboard JSON path or "demo" for the built-in deterministic dashboard.
        #[arg(long, default_value = "demo")]
        dashboard: String,
        /// Panel id (e.g. 1, d1:p1) or substring of panel title. Defaults to first panel.
        #[arg(long)]
        panel: Option<String>,
        /// Output width in terminal columns.
        #[arg(long, default_value_t = 80)]
        width: u16,
        /// Output height in terminal rows.
        #[arg(long, default_value_t = 24)]
        height: u16,
        /// Theme name: kaamos, paper, or mono.
        #[arg(long, default_value = "kaamos")]
        theme: String,
        /// Output format: ansi or text.
        #[arg(long, value_enum, default_value_t = RenderFormat::Ansi)]
        format: RenderFormat,
        /// Color capability override: auto, truecolor, 256, 16, or none.
        #[arg(long, default_value = "auto")]
        color_mode: String,
        /// Render the panel with focus accent bar enabled.
        #[arg(long)]
        focused: bool,
    },
    /// Render the deterministic multi-panel showcase dashboard.
    Demo {
        /// Output width in terminal columns.
        #[arg(long, default_value_t = 120)]
        width: u16,
        /// Output height in terminal rows (omit to fit all panels).
        #[arg(long)]
        height: Option<u16>,
        /// Theme name: kaamos, paper, or mono.
        #[arg(long, default_value = "kaamos")]
        theme: String,
        /// Output format: ansi or text.
        #[arg(long, value_enum, default_value_t = RenderFormat::Ansi)]
        format: RenderFormat,
        /// Color capability override: auto, truecolor, 256, 16, or none.
        #[arg(long, default_value = "auto")]
        color_mode: String,
    },
}

#[derive(Debug, Clone, Copy, ValueEnum)]
enum RenderFormat {
    Ansi,
    Text,
    Svg,
}

fn main() {
    let cli = Cli::parse();
    let exit_code = match run(cli) {
        Ok(()) => 0,
        Err(msg) => {
            eprintln!("tuifana: {msg}");
            1
        }
    };
    if exit_code != 0 {
        std::process::exit(exit_code);
    }
}

fn run(cli: Cli) -> Result<(), String> {
    match cli.command {
        Commands::Render {
            dashboard,
            panel,
            width,
            height,
            theme,
            format,
            color_mode,
            focused,
        } => cmd_render(
            &dashboard,
            panel.as_deref(),
            width,
            height,
            &theme,
            format,
            &color_mode,
            focused,
        ),
        Commands::Demo {
            width,
            height,
            theme,
            format,
            color_mode,
        } => cmd_demo(width, height, &theme, format, &color_mode),
    }
}

fn cmd_demo(
    width: u16,
    height_opt: Option<u16>,
    theme_arg: &str,
    format: RenderFormat,
    color_mode_arg: &str,
) -> Result<(), String> {
    let theme_name = ThemeName::parse(theme_arg)
        .ok_or_else(|| format!("unknown theme '{theme_arg}' (expected kaamos, paper, or mono)"))?;
    let color_mode = resolve_color_mode(color_mode_arg, theme_name)?;
    let theme = Theme::from_name(theme_name, color_mode);

    let dash = demo_dashboard();
    let range = demo_time_range();
    let mut frames_by_panel = BTreeMap::new();
    for panel in &dash.panels {
        frames_by_panel.insert(panel.id, query_demo_panel(panel, range));
    }

    let collapsed = BTreeSet::new();
    let (_, content_h) = layout_dashboard_grid(&dash.panels, width.max(20), &collapsed);
    let total_h = height_opt
        .unwrap_or_else(|| content_h.saturating_add(2))
        .max(6);

    let errors = BTreeMap::new();
    let marked = BTreeSet::new();
    let hidden = BTreeMap::new();
    let isolated = BTreeMap::new();
    let focused_panel = dash
        .panels
        .iter()
        .find(|p| p.panel_type != tuifana_model::PanelType::Row)
        .or_else(|| dash.panels.first())
        .map(|p| p.id);

    let out = render_dashboard(&DashboardRenderInput {
        dashboard: &dash,
        frames_by_panel: &frames_by_panel,
        errors_by_panel: &errors,
        theme: &theme,
        size: Size::new(width.max(20), total_h),
        time_range: range,
        now_ms: DEMO_NOW_MS,
        data_updated_ms: Some(DEMO_NOW_MS),
        stream_mode: StreamMode::Static,
        focused_panel,
        marked_panels: &marked,
        collapsed_rows: &collapsed,
        scroll_y: 0,
        crosshair_time_ms: None,
        hover_pos: None,
        hidden_series_by_panel: &hidden,
        isolated_series_by_panel: &isolated,
        key_hints: "",
        buffer_health: "mem",
    });

    match format {
        RenderFormat::Ansi => print!("{}", buffer_to_ansi(&out.buffer, color_mode)),
        RenderFormat::Text => print!("{}", buffer_to_plain_text(&out.buffer)),
        RenderFormat::Svg => print!("{}", buffer_to_svg(&out.buffer, &theme)),
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn cmd_render(
    dashboard_arg: &str,
    panel_selector: Option<&str>,
    width: u16,
    height: u16,
    theme_arg: &str,
    format: RenderFormat,
    color_mode_arg: &str,
    focused: bool,
) -> Result<(), String> {
    let theme_name = ThemeName::parse(theme_arg)
        .ok_or_else(|| format!("unknown theme '{theme_arg}' (expected kaamos, paper, or mono)"))?;
    let color_mode = resolve_color_mode(color_mode_arg, theme_name)?;
    let theme = Theme::from_name(theme_name, color_mode);

    let (dash, range, is_demo) = if dashboard_arg == "demo" {
        (demo_dashboard(), demo_time_range(), true)
    } else {
        let path = PathBuf::from(dashboard_arg);
        let raw = std::fs::read_to_string(&path)
            .map_err(|e| format!("failed to read '{}': {e}", path.display()))?;
        let d = parse_dashboard_json(&raw)
            .map_err(|e| format!("failed to parse '{}': {e}", path.display()))?;
        let r = d.time.resolve(DEMO_NOW_MS);
        (d, r, false)
    };

    let selected_panel = select_panel(&dash, panel_selector)
        .ok_or_else(|| "no matching panel found in dashboard".to_owned())?;

    let frames = if is_demo {
        query_demo_panel(selected_panel, range)
    } else {
        Vec::new()
    };

    let ctx = RenderContext {
        panel_id: None,
        time_range: Some(range),
        now_ms: Some(DEMO_NOW_MS),
        data_updated_ms: if is_demo { Some(DEMO_NOW_MS) } else { None },
        stream_mode: StreamMode::Static,
        focused,
        annotations: &dash.annotations,
        ..RenderContext::default()
    };

    let input = PanelRenderInput {
        panel: selected_panel,
        frames: &frames,
        theme: &theme,
        size: Size::new(width.max(1), height.max(1)),
        context: ctx,
    };

    let output = render_panel(&input);
    match format {
        RenderFormat::Ansi => print!("{}", output.to_ansi(color_mode)),
        RenderFormat::Text => print!("{}", output.to_plain_text()),
        RenderFormat::Svg => print!("{}", output.to_svg(&theme)),
    }
    Ok(())
}

fn select_panel<'a>(
    dash: &'a tuifana_model::Dashboard,
    selector: Option<&str>,
) -> Option<&'a tuifana_model::Panel> {
    let Some(sel) = selector else {
        return dash
            .panels
            .iter()
            .find(|p| p.panel_type != tuifana_model::PanelType::Row)
            .or_else(|| dash.panels.first());
    };
    if let Ok(id) = sel.parse::<u32>() {
        return dash.panels.iter().find(|p| p.id == id);
    }
    if let Some(pid) = sel.rsplit_once(":p").map(|(_, p)| p)
        && let Ok(id) = pid.parse::<u32>()
    {
        return dash.panels.iter().find(|p| p.id == id);
    }
    let lower = sel.to_ascii_lowercase();
    dash.panels
        .iter()
        .find(|p| p.title.to_ascii_lowercase().contains(&lower))
}

fn resolve_color_mode(arg: &str, theme_name: ThemeName) -> Result<ColorMode, String> {
    if theme_name == ThemeName::Mono || std::env::var_os("NO_COLOR").is_some() {
        return Ok(ColorMode::NoColor);
    }
    if arg.eq_ignore_ascii_case("auto") {
        return Ok(detect_terminal_color_mode());
    }
    ColorMode::parse(arg).ok_or_else(|| {
        format!("unknown color mode '{arg}' (expected auto, truecolor, 256, 16, or none)")
    })
}

fn detect_terminal_color_mode() -> ColorMode {
    if let Ok(ct) = std::env::var("COLORTERM") {
        let lower = ct.to_ascii_lowercase();
        if lower.contains("truecolor") || lower.contains("24bit") {
            return ColorMode::TrueColor;
        }
    }
    if let Ok(term) = std::env::var("TERM") {
        let lower = term.to_ascii_lowercase();
        if lower == "dumb" {
            return ColorMode::NoColor;
        }
        if lower.contains("256color") || lower.contains("direct") {
            return ColorMode::Ansi256;
        }
        if !lower.is_empty() {
            return ColorMode::Ansi16;
        }
    }
    ColorMode::TrueColor
}

#[allow(dead_code)]
fn _keep_time_range_used(_r: TimeRange) {}
