//! `tuifana` — terminal-native Grafana dashboard viewer CLI and interactive TUI.

mod tui;
mod work_cli;

use clap::{Parser, Subcommand, ValueEnum};
use ratatui::layout::Size;
use serde_json::json;
use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use tuifana_core::SessionState;
use tuifana_frame::{encode_grafana_ds_query_response, parse_recorded_frames_json};
use tuifana_model::{PanelType, TimeRange, parse_dashboard_json};
use tuifana_render::{
    ColorMode, DashboardRenderInput, PanelRenderInput, RenderContext, StreamMode, Theme, ThemeName,
    buffer_to_ansi, buffer_to_plain_text, buffer_to_svg, layout_dashboard_grid, render_dashboard,
    render_panel,
};
use tuifana_source::demo::{DEMO_NOW_MS, demo_dashboard, demo_time_range, query_demo_panel};
use tuifana_source::story::{DEFAULT_STORY_SEED, ShopStory};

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
    /// Launch the interactive mouse-and-keyboard terminal UI.
    Tui {
        /// Dashboard JSON path or "demo" for the built-in 14-panel showcase.
        #[arg(long, default_value = "demo")]
        dashboard: String,
        /// Optional recorded query-response JSON file for local dashboard files.
        #[arg(long)]
        frames: Option<PathBuf>,
        /// Theme name: kaamos, paper, or mono.
        #[arg(long, default_value = "kaamos")]
        theme: String,
        /// Color capability override: auto, truecolor, 256, 16, or none.
        #[arg(long, default_value = "auto")]
        color_mode: String,
    },
    /// Render one panel frame to stdout and exit.
    Render {
        /// Dashboard JSON path or "demo" for the built-in deterministic dashboard.
        #[arg(long, default_value = "demo")]
        dashboard: String,
        /// Optional recorded query-response JSON file (Grafana /api/ds/query or multi-panel bundle).
        #[arg(long)]
        frames: Option<PathBuf>,
        /// Panel id (e.g. 1, d1:p1) or substring of panel title. Defaults to first panel.
        #[arg(long)]
        panel: Option<String>,
        /// Optional explicit start timestamp (epoch ms) overriding the dashboard/recorded time range.
        #[arg(long)]
        from_ms: Option<i64>,
        /// Optional explicit end timestamp (epoch ms) overriding the dashboard/recorded time range.
        #[arg(long)]
        to_ms: Option<i64>,
        /// Output width in terminal columns.
        #[arg(long, default_value_t = 80)]
        width: u16,
        /// Output height in terminal rows.
        #[arg(long, default_value_t = 24)]
        height: u16,
        /// Theme name: kaamos, paper, or mono.
        #[arg(long, default_value = "kaamos")]
        theme: String,
        /// Output format: ansi, text, or svg.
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
        /// Output format: ansi, text, or svg.
        #[arg(long, value_enum, default_value_t = RenderFormat::Ansi)]
        format: RenderFormat,
        /// Color capability override: auto, truecolor, 256, 16, or none.
        #[arg(long, default_value = "auto")]
        color_mode: String,
    },
    /// Export deterministic story frames in Grafana /api/ds/query wire format for side-by-side comparison.
    ExportFrames {
        /// Dashboard JSON path whose story:* targets will be recorded.
        #[arg(long)]
        dashboard: PathBuf,
        /// Output path for the recorded frames JSON bundle.
        #[arg(long)]
        out: PathBuf,
        /// Deterministic PRNG seed for the NordShop telemetry story.
        #[arg(long, default_value_t = DEFAULT_STORY_SEED)]
        seed: u64,
    },
    /// Open the live herdr fleet dashboard (examples/herd.json) with zero setup.
    Herd {
        /// Optional herdr Unix socket path (defaults to HERDR_SOCKET_PATH or default socket).
        #[arg(long)]
        socket: Option<PathBuf>,
        /// Anonymize workspace and agent names into opaque aliases (ws-1, agent-1).
        #[arg(long)]
        hide_names: bool,
        /// Use deterministic synthetic herd data (useful when no live herdr daemon is running).
        #[arg(long)]
        demo: bool,
        /// Render one frame to stdout and exit instead of launching the interactive TUI.
        #[arg(long)]
        once: bool,
        /// Output width in columns (used with --once).
        #[arg(long, default_value_t = 120)]
        width: u16,
        /// Output height in rows (used with --once; omit to fit all panels).
        #[arg(long)]
        height: Option<u16>,
        /// Theme name: kaamos, paper, or mono.
        #[arg(long, default_value = "kaamos")]
        theme: String,
        /// Output format (used with --once): ansi, text, or svg.
        #[arg(long, value_enum, default_value_t = RenderFormat::Ansi)]
        format: RenderFormat,
        /// Color capability override: auto, truecolor, 256, 16, or none.
        #[arg(long, default_value = "auto")]
        color_mode: String,
    },
    /// Accept metrics over a 0600 Unix socket and optional 127.0.0.1 HTTP (with bearer token from env).
    Listen {
        /// SQLite WAL database path for unified metrics storage.
        #[arg(long)]
        db: PathBuf,
        /// Unix domain socket path (mode 0600) accepting JSON lines and Influx line protocol.
        #[arg(long)]
        socket: Option<PathBuf>,
        /// Optional loopback HTTP bind address (strictly 127.0.0.1:<port>) for JSONL, Influx, Prom remote write, and OTLP.
        #[arg(long)]
        http: Option<String>,
        /// Environment variable holding the HTTP bearer token (required when --http is set; never passed on argv).
        #[arg(long, default_value = "TUIFANA_INGEST_TOKEN")]
        token_env: String,
        /// Retention window in hours (default 24h).
        #[arg(long, default_value_t = 24)]
        retention_hours: u64,
        /// Maximum SQLite database size in MiB before oldest eviction (default 256 MiB).
        #[arg(long, default_value_t = 256)]
        max_mb: u64,
    },
    /// Run TUIFANA headless as a background collector writing all sources into the unified store.
    Serve {
        /// SQLite WAL database path for unified metrics storage.
        #[arg(long)]
        db: PathBuf,
        /// Unix domain socket path (mode 0600) accepting JSON lines and Influx line protocol.
        #[arg(long)]
        socket: Option<PathBuf>,
        /// Optional loopback HTTP bind address (strictly 127.0.0.1:<port>).
        #[arg(long)]
        http: Option<String>,
        /// Environment variable holding the HTTP bearer token (required when --http is set).
        #[arg(long, default_value = "TUIFANA_INGEST_TOKEN")]
        token_env: String,
        /// Retention window in hours (default 24h).
        #[arg(long, default_value_t = 24)]
        retention_hours: u64,
        /// Maximum SQLite database size in MiB before oldest eviction (default 256 MiB).
        #[arg(long, default_value_t = 256)]
        max_mb: u64,
        /// Opt-in: publish short summary tokens to herdr panes via pane.report_metadata (off by default).
        #[arg(long, default_value_t = false)]
        publish_herdr_metadata: bool,
        /// Path to herdr Unix socket when --publish-herdr-metadata is enabled.
        #[arg(long)]
        herdr_socket: Option<PathBuf>,
        /// Metadata TTL in milliseconds for --publish-herdr-metadata (so stale values vanish).
        #[arg(long, default_value_t = 30_000)]
        herdr_ttl_ms: u64,
        /// Per-pane minimum publish interval in milliseconds for --publish-herdr-metadata.
        #[arg(long, default_value_t = 2_000)]
        herdr_min_interval_ms: u64,
    },
    /// Standalone multi-agent Work table and Notes idea board (works with zero Grafana).
    Work {
        /// Path to durable SQLite WAL work database (separate from metrics, never evicted).
        #[arg(long)]
        db: Option<PathBuf>,
        /// Preview built-in deterministic multi-machine demo work items and notes.
        #[arg(long, default_value_t = false)]
        demo: bool,
        /// Render one static frame and exit instead of launching the interactive TUI.
        #[arg(long, default_value_t = false)]
        once: bool,
        /// Path to herdr Unix socket (defaults to HERDR_SOCKET_PATH or $XDG_RUNTIME_DIR/herdr/herdr.sock).
        #[arg(long)]
        herdr_socket: Option<PathBuf>,
        /// Skip automatic live herdr agent/worktree discovery.
        #[arg(long, default_value_t = false)]
        no_herdr: bool,
        /// Notes layout mode: cards or list.
        #[arg(long, default_value = "cards")]
        notes_mode: String,
        /// Initial sort column (title, class, class_confidence, state, waiting_time, agent, machine, repo, branch, updated, ...).
        #[arg(long, default_value = "updated")]
        sort: String,
        /// Sort descending.
        #[arg(long, default_value_t = false)]
        desc: bool,
        /// Substring filter across title, class, state, agent, machine, workspace, repo, branch.
        #[arg(long, default_value = "")]
        filter: String,
        /// Optional column to group rows by.
        #[arg(long)]
        group_by: Option<String>,
        /// Optional path to a plain data-only AutoPage JSON filter file.
        #[arg(long)]
        page: Option<PathBuf>,
        /// Repeatable remote machine SSH-forwarded Unix socket (`machine=/path/to/work.sock`).
        #[arg(long = "remote")]
        remotes: Vec<String>,
        /// Repeatable git repository/worktree path to inspect safely (read-only, zero hooks/filters).
        #[arg(long = "scan-repo")]
        scan_repos: Vec<PathBuf>,
        /// Export the durable work store as JSON to stdout and exit.
        #[arg(long, default_value_t = false)]
        export_json: bool,
        /// Export the durable work store as Markdown to stdout and exit.
        #[arg(long, default_value_t = false)]
        export_md: bool,
        /// Viewport width in terminal cells (for --once).
        #[arg(long, default_value_t = 130)]
        width: u16,
        /// Viewport height in terminal cells (for --once).
        #[arg(long, default_value_t = 34)]
        height: u16,
        /// Theme name: kaamos, paper, or mono.
        #[arg(long, default_value = "kaamos")]
        theme: String,
        /// Output format for --once: ansi, text, or svg.
        #[arg(long, value_enum, default_value_t = RenderFormat::Ansi)]
        format: RenderFormat,
        /// Color mode override: auto, truecolor, 256, 16, or none.
        #[arg(long, default_value = "auto")]
        color_mode: String,
    },
    /// Add a durable note card to the Work idea board (committed with synchronous = FULL).
    Note {
        /// Short note text.
        text: String,
        /// Path to durable SQLite WAL work database.
        #[arg(long)]
        db: Option<PathBuf>,
        /// Idea board column name (e.g. inbox, next, parked, done).
        #[arg(long, default_value = "inbox")]
        column: String,
        /// Author as an agent name (omit to record as person).
        #[arg(long)]
        agent: Option<String>,
        /// Optional explicit note ID.
        #[arg(long)]
        id: Option<String>,
        /// Link note to a work item ID.
        #[arg(long)]
        link_work: Option<String>,
        /// Link note to a dashboard panel ID.
        #[arg(long)]
        link_panel: Option<String>,
        /// Link note to a git commit SHA.
        #[arg(long)]
        link_commit: Option<String>,
        /// Link note to a URL.
        #[arg(long)]
        link_url: Option<String>,
        /// Print saved note as JSON (wrapped in agent data-only envelope).
        #[arg(long, default_value_t = false)]
        json: bool,
    },
}

#[derive(Debug, Clone, Copy, ValueEnum)]
pub(crate) enum RenderFormat {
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
        Commands::Tui {
            dashboard,
            frames,
            theme,
            color_mode,
        } => cmd_tui(&dashboard, frames.as_deref(), &theme, &color_mode),
        Commands::Render {
            dashboard,
            frames,
            panel,
            from_ms,
            to_ms,
            width,
            height,
            theme,
            format,
            color_mode,
            focused,
        } => cmd_render(RenderCmdArgs {
            dashboard: &dashboard,
            frames_path: frames.as_deref(),
            panel_selector: panel.as_deref(),
            from_ms,
            to_ms,
            width,
            height,
            theme: &theme,
            format,
            color_mode: &color_mode,
            focused,
        }),
        Commands::Demo {
            width,
            height,
            theme,
            format,
            color_mode,
        } => cmd_demo(width, height, &theme, format, &color_mode),
        Commands::ExportFrames {
            dashboard,
            out,
            seed,
        } => cmd_export_frames(&dashboard, &out, seed),
        Commands::Herd {
            socket,
            hide_names,
            demo,
            once,
            width,
            height,
            theme,
            format,
            color_mode,
        } => cmd_herd(HerdCmdArgs {
            socket,
            hide_names,
            demo,
            once,
            width,
            height,
            theme: &theme,
            format,
            color_mode: &color_mode,
        }),
        Commands::Listen {
            db,
            socket,
            http,
            token_env,
            retention_hours,
            max_mb,
        } => cmd_serve(ServeCmdArgs {
            db_path: &db,
            socket,
            http_arg: http.as_deref(),
            token_env: &token_env,
            retention_hours,
            max_mb,
            publish_herdr_metadata: false,
            herdr_socket: None,
            herdr_ttl_ms: 30_000,
            herdr_min_interval_ms: 2_000,
        }),
        Commands::Serve {
            db,
            socket,
            http,
            token_env,
            retention_hours,
            max_mb,
            publish_herdr_metadata,
            herdr_socket,
            herdr_ttl_ms,
            herdr_min_interval_ms,
        } => cmd_serve(ServeCmdArgs {
            db_path: &db,
            socket,
            http_arg: http.as_deref(),
            token_env: &token_env,
            retention_hours,
            max_mb,
            publish_herdr_metadata,
            herdr_socket,
            herdr_ttl_ms,
            herdr_min_interval_ms,
        }),
        Commands::Work {
            db,
            demo,
            once,
            herdr_socket,
            no_herdr,
            notes_mode,
            sort,
            desc,
            filter,
            group_by,
            page,
            remotes,
            scan_repos,
            export_json,
            export_md,
            width,
            height,
            theme,
            format,
            color_mode,
        } => work_cli::cmd_work(work_cli::WorkCmdArgs {
            db,
            demo,
            once,
            herdr_socket,
            no_herdr,
            notes_mode: &notes_mode,
            sort: &sort,
            desc,
            filter: &filter,
            group_by: group_by.as_deref(),
            page,
            remotes,
            scan_repos,
            export_json,
            export_md,
            width,
            height,
            theme: &theme,
            format,
            color_mode: &color_mode,
        }),
        Commands::Note {
            text,
            db,
            column,
            agent,
            id,
            link_work,
            link_panel,
            link_commit,
            link_url,
            json,
        } => work_cli::cmd_note(work_cli::NoteCmdArgs {
            db,
            text: &text,
            column: &column,
            agent: agent.as_deref(),
            id: id.as_deref(),
            link_work: link_work.as_deref(),
            link_panel: link_panel.as_deref(),
            link_commit: link_commit.as_deref(),
            link_url: link_url.as_deref(),
            json,
        }),
    }
}

struct HerdCmdArgs<'a> {
    socket: Option<PathBuf>,
    hide_names: bool,
    demo: bool,
    once: bool,
    width: u16,
    height: Option<u16>,
    theme: &'a str,
    format: RenderFormat,
    color_mode: &'a str,
}

const HERD_DASHBOARD_JSON: &str = include_str!("../../../examples/herd.json");

fn cmd_herd(args: HerdCmdArgs<'_>) -> Result<(), String> {
    use tuifana_source::herdr::{
        HerdrStateTracker, default_herdr_socket_path, demo_herd_tracker,
        fetch_verified_herdr_session,
    };

    let theme_name = ThemeName::parse(args.theme).ok_or_else(|| {
        format!(
            "unknown theme '{}' (expected kaamos, paper, or mono)",
            args.theme
        )
    })?;
    let color_mode = resolve_color_mode(
        args.color_mode,
        theme_name,
        if args.once { Some(args.format) } else { None },
    )?;
    let theme = Theme::from_name(theme_name, color_mode);

    let dash = parse_dashboard_json(HERD_DASHBOARD_JSON)
        .map_err(|e| format!("failed to parse built-in herd dashboard: {e}"))?;

    let (tracker, range, stream_mode, herdr_error) = if args.demo {
        let (trk, r) = demo_herd_tracker(args.hide_names);
        (trk, r, StreamMode::Static, None)
    } else {
        let sock = args.socket.unwrap_or_else(default_herdr_socket_path);
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .map_err(|e| format!("tokio runtime failed: {e}"))?;
        let now_ms = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_millis() as i64)
            .unwrap_or(DEMO_NOW_MS);
        let range = TimeRange::new(now_ms.saturating_sub(3_600_000), now_ms);
        match rt.block_on(fetch_verified_herdr_session(&sock)) {
            Ok(snap) => {
                let mut trk = HerdrStateTracker::new(args.hide_names);
                let _ = trk.apply_snapshot(&snap, now_ms);
                // Strictly Live ONLY when both a valid snapshot AND an accepted
                // `events.subscribe` ({type: "subscription_started"}) exist.
                (trk, range, StreamMode::Live, None)
            }
            Err(e) => (
                HerdrStateTracker::new(args.hide_names),
                range,
                StreamMode::Offline,
                Some(format!("herdr error: {e}")),
            ),
        }
    };

    let mut frames_by_panel = BTreeMap::new();
    let mut errors_by_panel = BTreeMap::new();
    for panel in &dash.panels {
        if panel.panel_type != PanelType::Row {
            if let Some(ref err_msg) = herdr_error {
                errors_by_panel.insert(panel.id, err_msg.clone());
            } else {
                frames_by_panel.insert(panel.id, tracker.query_panel(panel, range));
            }
        }
    }
    let data_updated_ms = if herdr_error.is_some() {
        None
    } else {
        Some(range.to_ms)
    };

    let local_tz = tuifana_model::time::TimeZoneSpec::detect_local();

    if args.once {
        let collapsed = BTreeSet::new();
        let (_, content_h) = layout_dashboard_grid(&dash.panels, args.width.max(20), &collapsed);
        let total_h = args
            .height
            .unwrap_or_else(|| content_h.saturating_add(2))
            .max(6);
        let marked = BTreeSet::new();
        let hidden = BTreeMap::new();
        let isolated = BTreeMap::new();
        let focused_panel = dash
            .panels
            .iter()
            .find(|p| p.panel_type != PanelType::Row)
            .map(|p| p.id);
        let input = DashboardRenderInput {
            dashboard: &dash,
            frames_by_panel: &frames_by_panel,
            errors_by_panel: &errors_by_panel,
            theme: &theme,
            size: Size::new(args.width.max(20), total_h),
            time_range: range,
            now_ms: range.to_ms,
            data_updated_ms,
            stream_mode,
            focused_panel,
            marked_panels: &marked,
            collapsed_rows: &collapsed,
            scroll_y: 0,
            crosshair_time_ms: None,
            hover_pos: None,
            hidden_series_by_panel: &hidden,
            isolated_series_by_panel: &isolated,
            key_hints: "",
            buffer_health: if herdr_error.is_some() {
                "herdr error"
            } else {
                "herdr"
            },
        };
        let opts = tuifana_render::DashboardViewOptions {
            tz_offset_secs: local_tz.offset_secs,
            tz_label: Some(local_tz.label.as_str()),
            ..tuifana_render::DashboardViewOptions::default()
        };
        let out = tuifana_render::render_dashboard_view(&input, &opts);
        match args.format {
            RenderFormat::Ansi => print!("{}", buffer_to_ansi(&out.buffer, color_mode)),
            RenderFormat::Text => print!("{}", buffer_to_plain_text(&out.buffer)),
            RenderFormat::Svg => print!("{}", buffer_to_svg(&out.buffer, &theme)),
        }
        return Ok(());
    }

    let mut session = SessionState::new(dash, range);
    session.panel_frames = frames_by_panel;
    session.panel_errors = errors_by_panel;
    session.stream_mode = stream_mode;
    session.data_updated_ms = data_updated_ms;
    session.tz_offset_secs = local_tz.offset_secs;
    session.tz_label = Some(local_tz.label);
    tui::run_tui(session, theme_name, color_mode)
}

struct ServeCmdArgs<'a> {
    db_path: &'a std::path::Path,
    socket: Option<PathBuf>,
    http_arg: Option<&'a str>,
    token_env: &'a str,
    retention_hours: u64,
    max_mb: u64,
    publish_herdr_metadata: bool,
    herdr_socket: Option<PathBuf>,
    herdr_ttl_ms: u64,
    herdr_min_interval_ms: u64,
}

fn cmd_serve(args: ServeCmdArgs<'_>) -> Result<(), String> {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::time::Duration;
    use tuifana_source::herdr::default_herdr_socket_path;
    use tuifana_source::herdr_publish::{HerdrMetadataPublisher, HerdrPublisherConfig};
    use tuifana_source::listener::{ListenerConfig, RunningListener};
    use tuifana_store::{MetricsStore, StoreConfig};

    let http_bind = match args.http_arg {
        Some(raw) => Some(
            raw.parse::<std::net::SocketAddr>()
                .map_err(|e| format!("invalid --http address '{raw}': {e}"))?,
        ),
        None => None,
    };
    let http_token = if http_bind.is_some() {
        let tok = std::env::var(args.token_env).map_err(|_| {
            format!(
                "--http requires bearer token in environment variable {}",
                args.token_env
            )
        })?;
        if tok.trim().is_empty() {
            return Err(format!("environment variable {} is empty", args.token_env));
        }
        Some(tok)
    } else {
        None
    };

    let unix_socket = args.socket.or_else(|| {
        if http_bind.is_none() {
            let base = std::env::var_os("XDG_RUNTIME_DIR")
                .map(PathBuf::from)
                .unwrap_or_else(std::env::temp_dir);
            Some(base.join("tuifana").join("ingest.sock"))
        } else {
            None
        }
    });

    if args.publish_herdr_metadata {
        let pub_cfg = HerdrPublisherConfig {
            enabled: true,
            socket_path: args.herdr_socket.unwrap_or_else(default_herdr_socket_path),
            ttl_ms: args.herdr_ttl_ms,
            min_interval_ms: args.herdr_min_interval_ms,
            ..HerdrPublisherConfig::default()
        };
        let publisher = HerdrMetadataPublisher::new(pub_cfg)
            .map_err(|e| format!("invalid herdr metadata publisher config: {e}"))?;
        eprintln!(
            "tuifana: opt-in herdr pane metadata publisher enabled (source={}, ttl={}ms, min_interval={}ms, socket={})",
            publisher.config().source,
            publisher.config().ttl_ms,
            publisher.config().min_interval_ms,
            publisher.config().socket_path.display()
        );
    }

    let store_cfg = StoreConfig {
        max_bytes: args.max_mb.saturating_mul(1024 * 1024),
        retention_ms: (args.retention_hours as i64).saturating_mul(3_600 * 1_000),
        ..StoreConfig::default()
    };
    let store = MetricsStore::open(args.db_path, store_cfg)
        .map_err(|e| format!("open store failed: {e}"))?;

    let cfg = ListenerConfig {
        unix_socket,
        http_bind,
        http_token,
        ..ListenerConfig::default()
    };
    cfg.validate().map_err(|e| e.to_string())?;

    let rt = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .map_err(|e| format!("tokio runtime failed: {e}"))?;

    rt.block_on(async move {
        let running = RunningListener::start(store, cfg)
            .await
            .map_err(|e| format!("listener failed to start: {e}"))?;

        if let Some(ref p) = running.unix_path {
            eprintln!(
                "tuifana: listening on unix socket {} (mode 0600)",
                p.display()
            );
        }
        if let Some(addr) = running.http_addr {
            eprintln!("tuifana: listening on http://{addr} (bearer token required)");
        }

        let shutdown = Arc::new(AtomicBool::new(false));
        #[cfg(unix)]
        {
            let _ = signal_hook::flag::register(signal_hook::consts::SIGINT, Arc::clone(&shutdown));
            let _ =
                signal_hook::flag::register(signal_hook::consts::SIGTERM, Arc::clone(&shutdown));
        }

        while !shutdown.load(Ordering::Relaxed) {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        running.stop().await;
        Ok(())
    })
}

struct RenderCmdArgs<'a> {
    dashboard: &'a str,
    frames_path: Option<&'a std::path::Path>,
    panel_selector: Option<&'a str>,
    from_ms: Option<i64>,
    to_ms: Option<i64>,
    width: u16,
    height: u16,
    theme: &'a str,
    format: RenderFormat,
    color_mode: &'a str,
    focused: bool,
}

fn cmd_tui(
    dashboard_arg: &str,
    frames_path: Option<&std::path::Path>,
    theme_arg: &str,
    color_mode_arg: &str,
) -> Result<(), String> {
    let theme_name = ThemeName::parse(theme_arg)
        .ok_or_else(|| format!("unknown theme '{theme_arg}' (expected kaamos, paper, or mono)"))?;
    let color_mode = resolve_color_mode(color_mode_arg, theme_name, None)?;

    let (mut dash, mut range, is_demo) = if dashboard_arg == "demo" {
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

    let mut panel_frames = BTreeMap::new();
    if let Some(fpath) = frames_path {
        let raw = std::fs::read_to_string(fpath)
            .map_err(|e| format!("failed to read frames '{}': {e}", fpath.display()))?;
        let rec = parse_recorded_frames_json(&raw)
            .map_err(|e| format!("failed to parse frames '{}': {e}", fpath.display()))?;
        if let Some(tr) = rec.time_range {
            range = tr;
        }
        if !rec.annotations.is_empty() {
            dash.annotations = rec.annotations.clone();
        }
        for p in &dash.panels {
            if p.panel_type != PanelType::Row && p.panel_type != PanelType::Text {
                let pf = rec.frames_for_panel(p.id);
                if !pf.is_empty() {
                    panel_frames.insert(p.id, pf);
                }
            }
        }
    } else if is_demo {
        for p in &dash.panels {
            panel_frames.insert(p.id, query_demo_panel(p, range));
        }
    }

    let mut session = SessionState::new(dash, range);
    session.panel_frames = panel_frames;
    tui::run_tui(session, theme_name, color_mode)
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
    let color_mode = resolve_color_mode(color_mode_arg, theme_name, Some(format))?;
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

fn cmd_export_frames(
    dashboard_path: &std::path::Path,
    out_path: &std::path::Path,
    seed: u64,
) -> Result<(), String> {
    let raw = std::fs::read_to_string(dashboard_path)
        .map_err(|e| format!("failed to read '{}': {e}", dashboard_path.display()))?;
    let dash = parse_dashboard_json(&raw)
        .map_err(|e| format!("failed to parse '{}': {e}", dashboard_path.display()))?;
    let range = demo_time_range();
    let story = ShopStory::new(seed, range);

    let mut panels_map = serde_json::Map::new();
    for panel in &dash.panels {
        if panel.panel_type == PanelType::Row || panel.panel_type == PanelType::Text {
            continue;
        }
        let frames = story.query_panel(panel);
        panels_map.insert(
            panel.id.to_string(),
            encode_grafana_ds_query_response(&frames),
        );
    }

    let bundle = json!({
        "dashboardUid": dash.uid,
        "seed": seed,
        "timeRange": {
            "fromMs": range.from_ms,
            "toMs": range.to_ms
        },
        "annotations": story.annotations(),
        "panels": panels_map
    });

    if let Some(parent) = out_path.parent()
        && !parent.as_os_str().is_empty()
    {
        std::fs::create_dir_all(parent)
            .map_err(|e| format!("failed to create '{}': {e}", parent.display()))?;
    }
    let text = serde_json::to_string_pretty(&bundle)
        .map_err(|e| format!("failed to serialize bundle: {e}"))?;
    std::fs::write(out_path, format!("{text}\n"))
        .map_err(|e| format!("failed to write '{}': {e}", out_path.display()))?;
    Ok(())
}

fn cmd_render(args: RenderCmdArgs<'_>) -> Result<(), String> {
    let theme_name = ThemeName::parse(args.theme).ok_or_else(|| {
        format!(
            "unknown theme '{}' (expected kaamos, paper, or mono)",
            args.theme
        )
    })?;
    let color_mode = resolve_color_mode(args.color_mode, theme_name, Some(args.format))?;
    let theme = Theme::from_name(theme_name, color_mode);

    let (mut dash, mut range, is_demo) = if args.dashboard == "demo" {
        (demo_dashboard(), demo_time_range(), true)
    } else {
        let path = PathBuf::from(args.dashboard);
        let raw = std::fs::read_to_string(&path)
            .map_err(|e| format!("failed to read '{}': {e}", path.display()))?;
        let d = parse_dashboard_json(&raw)
            .map_err(|e| format!("failed to parse '{}': {e}", path.display()))?;
        let r = d.time.resolve(DEMO_NOW_MS);
        (d, r, false)
    };

    let selected_panel = select_panel(&dash, args.panel_selector)
        .ok_or_else(|| "no matching panel found in dashboard".to_owned())?
        .clone();

    let (frames, has_recorded_data, ref_now_ms) = if let Some(fpath) = args.frames_path {
        let raw = std::fs::read_to_string(fpath)
            .map_err(|e| format!("failed to read frames '{}': {e}", fpath.display()))?;
        let rec = parse_recorded_frames_json(&raw)
            .map_err(|e| format!("failed to parse frames '{}': {e}", fpath.display()))?;
        if let Some(tr) = rec.time_range {
            range = tr;
        }
        if !rec.annotations.is_empty() {
            dash.annotations = rec.annotations.clone();
        }
        let panel_frames = rec.frames_for_panel(selected_panel.id);
        (panel_frames, true, range.to_ms)
    } else if is_demo {
        (query_demo_panel(&selected_panel, range), true, DEMO_NOW_MS)
    } else {
        (Vec::new(), false, DEMO_NOW_MS)
    };

    if let (Some(f), Some(t)) = (args.from_ms, args.to_ms) {
        range = TimeRange::new(f, t);
    }

    let ctx = RenderContext {
        panel_id: None,
        time_range: Some(range),
        now_ms: Some(ref_now_ms),
        data_updated_ms: if has_recorded_data {
            Some(ref_now_ms)
        } else {
            None
        },
        stream_mode: StreamMode::Static,
        focused: args.focused,
        annotations: &dash.annotations,
        ..RenderContext::default()
    };

    let input = PanelRenderInput {
        panel: &selected_panel,
        frames: &frames,
        theme: &theme,
        size: Size::new(args.width.max(1), args.height.max(1)),
        context: ctx,
    };

    let output = render_panel(&input);
    match args.format {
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

pub(crate) fn resolve_color_mode(
    arg: &str,
    theme_name: ThemeName,
    format: Option<RenderFormat>,
) -> Result<ColorMode, String> {
    if theme_name == ThemeName::Mono {
        return Ok(ColorMode::NoColor);
    }
    if arg.eq_ignore_ascii_case("auto") {
        // Standalone SVG output must never depend on terminal env vars (COLORTERM / NO_COLOR):
        // always render in full TrueColor unless `--color-mode` or `--theme mono` is passed.
        if matches!(format, Some(RenderFormat::Svg)) {
            return Ok(ColorMode::TrueColor);
        }
        if std::env::var_os("NO_COLOR").is_some() {
            return Ok(ColorMode::NoColor);
        }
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
