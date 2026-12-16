//! `tuifana` — terminal-native Grafana dashboard viewer CLI.

use clap::{Parser, Subcommand, ValueEnum};
use ratatui::layout::Size;
use std::path::PathBuf;
use tuifana_model::{TimeRange, parse_dashboard_json};
use tuifana_render::{
    ColorMode, PanelRenderInput, RenderContext, StreamMode, Theme, ThemeName, render_panel,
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
}

#[derive(Debug, Clone, Copy, ValueEnum)]
enum RenderFormat {
    Ansi,
    Text,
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
    }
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
    }
    Ok(())
}

fn select_panel<'a>(
    dash: &'a tuifana_model::Dashboard,
    selector: Option<&str>,
) -> Option<&'a tuifana_model::Panel> {
    let Some(sel) = selector else {
        return dash.panels.first();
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
