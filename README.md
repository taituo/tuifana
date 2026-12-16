# TUIFANA

A terminal-native viewer for Grafana dashboards written in Rust. Today TUIFANA renders built-in deterministic demo telemetry and local Grafana dashboard JSON files directly in terminal cells, with a pure render engine shared by the CLI, TUI, and agent interface; live Prometheus and Grafana servers arrive in M3.

Docs and gallery: https://taituo.github.io/tuifana/

TUIFANA is an independent project, not affiliated with or endorsed by Grafana Labs.

## Next to real Grafana

Same recorded data, same time range, made-up shop incident. Grafana 11.4.0 on the left, TUIFANA on the right. TUIFANA's side is drawn from its exact terminal output.

![Four panels side by side: latency, error rate, gauges and state timeline in Grafana and in TUIFANA](docs/assets/compare/side-by-side.png)

[More pairs](https://taituo.github.io/tuifana/compare.html), including what is left out and why.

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
| Dashboard JSON parser (`tuifana-model`) | Working | Classic Grafana schema and v2 schema, fieldConfig, overrides, thresholds, mappings, units, variable interpolation. `--dashboard FILE` renders titles, units, and layout; panels show `No data` until M3 live data sources land |
| Data frames & min-max downsampling (`tuifana-frame`) | Working | Columnar frames, calcs, spike-preserving min-max bucketing, gap preservation |
| M1 core panels (14/14 complete) | Working | All 14 M1 panel types: `timeseries`/`graph`, `row`, `stat`, `gauge`, `bargauge`, `state-timeline`, `status-history`, `table`/`table-old`, `piechart`, `barchart`, `text`, `heatmap`, `histogram`, `geomap` (plus honest fallback table for unknown/M6 types) |
| `tuifana render` & `tuifana demo` CLI | Working | Renders one panel or the full demo dashboard in ANSI, plain text, or exact unretouched SVG (`--format svg`), including `--frames` recorded responses |
| Interactive TUI (`tuifana tui`, M2) | Working | Full mouse & keyboard interaction (focus, row fold, legend isolate/toggle, shared crosshair & tooltip, drag time select, wheel zoom, shift-wheel pan, double-click zoom out & fullscreen, table sort & column resize) + clean exit/panic/signal terminal restoration, tested via real PTY byte sequences |
| herdr integration & unified backend (M2.4) | Mostly working | `tuifana herd` checked against a real herdr 0.9.1: agent states, names and workspaces match. Local store, `tuifana listen` and `tuifana serve` pass their load and crash tests. Not yet tried on a real herdr: the plugin and the opt-in values next to panes |
| Work (`tuifana work`, M2.45) | Working | Standalone work spreadsheet table (`tuifana work`, auto-joining herdr agents + safe read-only git worktree facts), durable notes idea board (`tuifana note TEXT`), custom classes with stable IDs + `tuifana-classify` rules/BM25, data-only auto pages, SSH-forwarded multi-machine sync |
| Session insight & live sidetrack detector (M2.46) | Early | Reads wadachi sessions and keeps its results in a separate annotation layer. The opt-in live sidetrack detector has only been tested on scripted sessions, not on real ones |
| Agent slice (Unix socket, `tuifana mcp`, `tuifana pop`, M2.5) | Planned | `0600` Unix socket, MCP stdio tools, cherry-picked views, `tuifana pop` |
| Attention engine, hooks, before-and-after, `tuifana-classify` | Planned | TOML rules, local BM25, `tuifana hook` (Claude Code, Codex, Antigravity CLI, Kiro V3, OpenCode), classifier providers |
| Real data & PromQL query API (M3) | Planned | Direct Prometheus / VictoriaMetrics first, then Grafana HTTP & Live, SQLite WAL, read-only Prometheus-compatible query endpoint |
| Lenses (`overlay`, `stack`, `split`, `shift`, `diff`, M4) | Planned | Multi-dashboard panel comparison lenses |
| Remaining panels (`logs`, `alertlist`, etc.), `tuifana doctor`, benchmarks | Planned | Scheduled in M6 |

## Quick start

Requires Rust 1.85 or newer.

```sh
# Launch the interactive mouse-and-keyboard TUI on demo data or recorded frames
cargo run -- tui --dashboard demo
cargo run -- tui --dashboard examples/incident-room.json --frames compare/fixtures/incident-room.frames.json

# Render the built-in deterministic demo timeseries panel in Kaamos TrueColor
cargo run -- render --width 80 --height 24 --focused

# Render in plain text (no ANSI escapes) or exact unretouched SVG
cargo run -- render --width 80 --height 24 --format text --focused
cargo run -- render --width 80 --height 24 --format svg --focused > panel.svg

# Render all implemented panels together on the deterministic demo dashboard
cargo run -- demo --width 120 --format text
cargo run -- demo --width 120 --format svg > demo.svg

# Preview compact and single-line tiny modes
cargo run -- render --width 44 --height 10 --format text --focused
cargo run -- render --width 40 --height 1 --format text --focused

# Preview paper (light) or mono (no color) themes
cargo run -- render --theme paper --width 80 --height 24
cargo run -- render --theme mono --width 80 --height 24

# Open a local Grafana dashboard JSON file (renders titles, units, and layout;
# panels show "No data" until M3 live data sources or recorded frames are wired)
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
3. **Humans and agents share one action surface.** Every key press and mouse click maps to a named command available over the agent socket and MCP bridge.
4. **Fast and quiet.** Pure rendering over terminal cells, designed for low latency and near-zero idle CPU.
5. **Read-only toward Grafana.** TUIFANA never writes to a Grafana server.

## Roadmap

See [docs/PLAN.md](docs/PLAN.md) for the full milestone order:

- **M0 (Done):** Cargo workspace, Kaamos/Paper/Mono themes, deterministic demo source, pure render API, shared chart modules, golden-test harness, `tuifana render`, and `timeseries`.
- **M1 (Done):** All 14 core panels (`row` through `geomap`) with full/compact/tiny + edge-case goldens, `--format svg`, and `tuifana demo`.
- **Story data, examples, comparison kit, and docs site:** Deterministic multi-service shop telemetry story, `examples/panel-atlas.json` and `examples/incident-room.json`, `compare/` recorded-frame side-by-side kit, and static Kaamos Pages site under `docs/`.
- **M2 Interaction:** Full mouse + keyboard TUI (click focus, row fold, legend isolate/toggle, shared crosshair & tooltip, drag time zoom, wheel zoom/pan, double-click zoom out & fullscreen, drag table column resize, click header sort), terminal restore on exit/panic/signals, and PTY byte-sequence tests.
- **M2.5 Agent slice:** `0600` Unix socket command bus, `tuifana mcp` stdio server, cherry-picked multi-dashboard views, and `tuifana pop <id>` for herdr/tmux.
- **Attention engine (`tuifana-attend`):** Pure local 3-layer panel ranking (TOML rules, local BM25, explicit agent requests), anti-thrash stickiness/pins/dismissals, opt-out local feedback store, and `tuifana hook` (`<= 50 ms`, always exits 0).
- **M3 Real data:** Direct Prometheus HTTP API (covering VictoriaMetrics), followed by Grafana HTTP `/api/ds/query`, Live websocket, template variables, transformations, and SQLite WAL ring buffer.
- **M4 Lenses & PromQL endpoint:** Combined views (`overlay`, `stack`, `split`, `shift`, `diff`) followed by a Prometheus-compatible query endpoint served by TUIFANA.
- **M6:** Additional panels (`logs`, `alertlist`, `dashlist`, `news`, `annolist`, `nodeGraph`, `flamegraph`, `candlestick`, `trend`, `xychart`, `canvas`), `tuifana doctor`, and benchmarks.

## Credits

The code is written by Gemini 4 Neon, Google's model, running in the Antigravity CLI. Directed by taituo.

## License

Dual-licensed under either of:

- [MIT License](LICENSE-MIT)
- [Apache License, Version 2.0](LICENSE-APACHE)

at your option.
