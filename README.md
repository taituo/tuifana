# TUIFANA

A terminal-native viewer for Grafana dashboards written in Rust. Point TUIFANA at a Grafana dashboard JSON file or server and render panels directly in terminal cells, with a pure render engine shared by the CLI, TUI, and agent interface.

TUIFANA is an independent project, not affiliated with or endorsed by Grafana Labs.

## Sample output

Generated directly by `cargo run -- render --width 80 --height 24 --format text --focused`:

```text
▌ API Request Latency                                           ms  ○ demo  now
▌ 150 ms ┤· · · · · · · · · · · · · · ▼ · · · · · · · · · · · · · · · · · · · ·
▌        │                            ┆
▌        │                            ┆             ⢸
▌        │                            ┆             ⢸
▌ 120 ms ┤════════════════════════════┆═════════════⡸⡄════════════════ ✖ 120 ms
▌        │                            ┆             ⡇⡇
▌        │                            ┆             ⡇⡇
▌        │                            ┆             ⡇⡇
▌  90 ms ┤· · · · · · · · · · · · · · ┆ · · · · · · ⡇⡇· · · · · · · · · · · · ·
▌        │╍╍╍╍╍╍╍╍╍╍╍╍╍╍╍╍╍╍╍╍╍╍╍╍╍╍╍╍┆╍╍╍╍╍╍╍╍╍╍╍╍╍⡇⡇╍╍╍╍╍╍╍╍╍╍╍╍╍╍╍╍╍ ▲ 80 ms
▌        │             ⣀⢀⣤⢀⢀          ┆             ⡇⡇       ⢀⣤⣤⡀⢀
▌  60 ms ┤· · ⡀ ⢀⣀·⢠⣀⡶⠜⠙⠁⠉⠉⠚⠲⣤⡀ · · · ┆ · · · · · · ⡇⡇· · ·⢠⠋⠋⠁⠁⠑⠋⢣⢴⡤⣀⡀ ⡀⣀⡀ · ·
▌        │⡰⠾⠚⠖⠹⠻⠎⠏⠞⠚         ⠁⠱⡄      ┆             ⡇⡇   ⢀⡜⠃         ⠉⠉⠛⠛⠉⠛⠳⠑⠹⠢
▌        │ ⢀⢠⣴⣠⣄               ⠙⢦⡀    ┆             ⡇⡇ ⡀⡶⠏
▌        │⠴⠊⠉  ⠈⠙⢤⢄              ⠳⢲⣄  ┆ ⢀⣤⢤⣶⣴⣤⠤⢤⡤⡴⠦⠒⡗⡟⣢⣿⡀                    ⢀⡠
▌  30 ms ┤· · · · ⠈⠓⢤⢤⣄⣀⣠⣄⣀⡀· · · ·⠛⠙⡶⣄⠞⠪⠷⠋⠛⠘⠁⠗⠞⡤⡶⣄⡴⠃⠉⠁ ⠉⠶⡀ · · · · · · · ·⣀⡠⠋·
▌        │           ⠈ ⠉  ⠈⠙⠱⡠⡀    ⢀⡠⠞┆   ⠴⠶⠒⠶⠒⠒⠖⠲⠒⠶⠒⠤⠤⣄⣀⣠⣋⢦⣄    ⢀⣄⠶⠦⠿⠊⠑⠊⠛⠊
▌        │⣀⣀              ⣀⣀⣀⡤⣨⡭⠶⠴⠶⠛  ┆                    ⠉⠉⠛⠓⠺⠷⣭⡥⣄⣀⢀⣀
▌        │ ⠉⠉⠛⠙⠛⠚⠖⠔⠛⠒⠛⠒⠚⠒⠉⠈⠁⠈         ┆                            ⠈⠁⠉⠁⠑⠒⠒⠓⠙⠓⠋⠋
▌   0 ms ┤· · · · · · · · · · · · · · ┆ · · · · · · · · · · · · · · · · · · · ·
▌        └───────────┬───────────┬──────────┬──────────┬───────────┬──────────┬
▌         11:00    11:10       11:20      11:30      11:40       11:50    12:00
▌ ━ api-gateway 54.6 ms  ━ auth-service 40.2 ms  ━ billing-worker 13.1 ms
```

Notice the single-sample spike reaching past the `120 ms` threshold (preserved by min-max downsampling), the explicit outage gap in `billing-worker` left empty instead of bridged, the deployment annotation marker (`▼`), consistent `ms` axis ticks, and threshold lines distinguishable even without color.

## Current status

TUIFANA is under active milestone-by-milestone development. See [docs/STATUS.md](docs/STATUS.md) for the full verification log.

| Area | Status | Notes |
| --- | --- | --- |
| Workspace & pure render API (`tuifana-render`) | Working | Panel + frames + theme + size -> `ratatui::Buffer` and hit regions; zero IO, zero clock |
| Themes (`kaamos`, `paper`, `mono`) & `NO_COLOR` | Working | TrueColor, ANSI 256, ANSI 16, and no-color adaptation |
| Dashboard JSON parser (`tuifana-model`) | Working | Classic Grafana schema and v2 schema, fieldConfig, overrides, thresholds, mappings, units, variable interpolation |
| Data frames & min-max downsampling (`tuifana-frame`) | Working | Columnar frames, calcs, spike-preserving min-max bucketing, gap preservation |
| `timeseries` / `graph` panel | Working | Braille lines, steps, bars, points, area fill, stacking/percent, dual Y axes, log scale, thresholds, annotations, legend, full/compact/tiny |
| `tuifana render` CLI | Working | Renders one frame in ANSI or plain text and exits |
| Core panels (`row`, `stat`, `gauge`, `bargauge`, `state-timeline`, `status-history`, `table`, `piechart`, `barchart`, `text`, `heatmap`, `histogram`, `geomap`) | Not yet | Currently shown via explicit fallback table; scheduled in M1 |
| Interactive TUI (grid, focus, mouse, 4 zoom levels, crosshair, tooltip) | Not yet | Scheduled in M2 |
| Real data (Grafana HTTP, Live websocket, Prometheus, SQLite WAL store) | Not yet | Scheduled in M3 |
| Lenses (`overlay`, `stack`, `split`, `shift`, `diff`) | Not yet | Scheduled in M4 |
| Agent interface (Unix socket, CLI client, MCP stdio, `pop`, `serve`) | Not yet | Scheduled in M5 |
| Remaining panels (`logs`, `alertlist`, etc.), `tuifana doctor`, benchmarks | Not yet | Scheduled in M6 |

## Quick start

Requires Rust 1.85 or newer.

```sh
# Render the built-in deterministic demo timeseries panel in Kaamos TrueColor
cargo run -- render --width 80 --height 24 --focused

# Render in plain text (no ANSI escapes)
cargo run -- render --width 80 --height 24 --format text --focused

# Preview compact and single-line tiny modes
cargo run -- render --width 44 --height 10 --format text --focused
cargo run -- render --width 40 --height 1 --format text --focused

# Preview paper (light) or mono (no color) themes
cargo run -- render --theme paper --width 80 --height 24
cargo run -- render --theme mono --width 80 --height 24

# Render from a local Grafana dashboard JSON file
cargo run -- render --dashboard path/to/dashboard.json --width 80 --height 24
```

Run checks and tests:

```sh
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo test
```

## Design principles

From [docs/DESIGN.md](docs/DESIGN.md):

1. **Honest pixels.** Never draw a value that is not in the data. Gaps stay gaps. Min-max column downsampling ensures a spike cannot vanish.
2. **Nothing fails silently.** Unsupported panel types, transforms, units, or options are surfaced explicitly on the panel and reported by diagnostics.
3. **Humans and agents share one action surface.** Every key press and click maps to a named command available over the agent socket and MCP bridge.
4. **Fast and quiet.** Pure rendering over terminal cells, designed for low latency and near-zero idle CPU.
5. **Read-only toward Grafana.** TUIFANA never writes to a Grafana server.

## Roadmap

See [docs/PLAN.md](docs/PLAN.md) for the full milestone plan:

- **M0 (Done):** Cargo workspace, Kaamos/Paper/Mono themes, deterministic demo source, pure render API, shared chart modules, golden-test harness, `tuifana render`, and `timeseries`.
- **M1:** All 14 core panels (`row` through `geomap`) with full/compact/tiny + edge-case goldens and `tuifana demo`.
- **M2:** Interactive terminal loop, 24-column grid, focus, mouse, four zoom levels, time zoom, crosshair, tooltips, legend toggling, and scripted PTY tests.
- **M3:** Grafana HTTP `/api/ds/query`, Grafana Live websocket, direct Prometheus, template variables, transformations, SQLite WAL ring buffer, and mock-server integration tests.
- **M4:** Combined views (lenses): `overlay`, `stack`, `split`, `shift`, and `diff`.
- **M5:** Unix socket, CLI client, MCP stdio server, `tuifana pop`, `tuifana serve`, and full `schema`.
- **M6:** Additional panels (`logs`, `alertlist`, `dashlist`, `news`, `annolist`, `nodeGraph`, `flamegraph`, `candlestick`, `trend`, `xychart`, `canvas`), `tuifana doctor`, and benchmarks.

## License

Dual-licensed under either of:

- [MIT License](LICENSE-MIT)
- [Apache License, Version 2.0](LICENSE-APACHE)

at your option.
