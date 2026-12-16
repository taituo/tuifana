# TUIFANA - status

## Milestones

- [x] **M0 Skeleton** — complete.
  - 8-crate Cargo workspace (`tuifana-model`, `tuifana-frame`, `tuifana-source`, `tuifana-store`, `tuifana-render`, `tuifana-core`, `tuifana-agent`, `tuifana`) with workspace lints forbidding `unsafe_code`, `unwrap_used`, `expect_used`, `indexing_slicing`, `panic`, `todo`, and `unimplemented` outside tests.
  - Kaamos (polar night), Paper (light), and Mono themes with TrueColor -> ANSI 256 -> ANSI 16 -> NoColor adaptation and `NO_COLOR` support.
  - Pure `render_panel(PanelRenderInput) -> PanelRenderOutput` API returning `ratatui::Buffer`, panel-local `HitRegion`s, domains, and explicit notices with zero IO and zero clock reads.
  - Shared reusable chart modules under `tuifana-render::chart` (`PlotFrame`, `axes`, `strokes`, `legend`, `tooltip`).
  - Consistent per-axis unit scaling (`format_axis_ticks_consistent`, `format_values_auto` with 3-sig-fig neighbor disambiguation and `5.4K req/s` formatting).
  - Public repository scaffolding: `README.md`, `LICENSE-MIT`, `LICENSE-APACHE`, `CONTRIBUTING.md`, and Cargo package metadata.
- [x] **M1 Core panels (14/14)** — complete.
  - All 14 M1 panel types implemented purely and wired into `tuifana demo`:
    1. `timeseries` / `graph` (braille lines/bars/points/steps, under-curve gradient fill, multi-series shared-cell alternation, stacking/percent, dual Y axes, log scale, distinct thresholds with ink-safe labels, annotations, legend)
    2. `row` (collapsible section rules)
    3. `stat` (3-size big digits `Large`/`Medium`/`Small`, sparklines, multi-series grid, percent change)
    4. `gauge` (symmetric braille arc, separated threshold ring, sparse mono track, auto-fit big digits inside arc)
    5. `bargauge` (`basic`/`gradient`/`lcd`, horizontal & vertical, eighth-block seamless track)
    6. `state-timeline` (merged spans, fixed label column, deterministic per-state colors, tall bands)
    7. `status-history` (discrete tiles with worst-severity downsampling, deterministic per-state colors, tall cells)
    8. `table` / `table-old` (sort, filter, scroll, priority column fitting at narrow widths, cell modes `auto`/`color-text`/`color-background`/`gauge`/`sparkline`, sticky header, footer calcs, `+Nc` / `+N more rows`)
    9. `piechart` (braille pie & donut with seams, centered donut total, auto-precision value+percent legend)
    10. `barchart` (grouped/stacked/percent, vertical/horizontal, exact zero-line & tick alignment for positive and negative values, staggered narrow category labels)
    11. `text` (markdown, plain, safe HTML reducer)
    12. `heatmap` (half-block sequential aurora ramp, mono shade ramp, pre-bucketed & native, log Y, colour scale legend)
    13. `histogram` (calculated & pre-bucketed, consistent X units, exact zero/tick alignment)
    14. `geomap` (braille world coastlines from Natural Earth public-domain coordinates, pan/zoom viewport, value-sized/threshold-colored markers, spatial clustering with `◉N` count badges)
  - Pure `buffer_to_svg` and `--format svg` on `tuifana render` and `tuifana demo`, tested for exact non-blank cell & hex color fidelity.
  - Every panel covered by full, compact, tiny, and 7 edge-case goldens (`empty`, `one_point`, `nan`, `gap`, `huge`, `negative`, `error`).
- [x] **Steps C, D, E (Shop story demo, `examples/`, `compare/` kit, `docs/` Pages site)** — complete.
  - Seed-deterministic NordShop telemetry story (`tuifana-source::story::ShopStory`: 7 services, 10 edge POPs, deploy `checkout v4.18.0` -> DB pool saturation + scrape gap -> rollback `v4.17.9` -> recovery).
  - Original Grafana dashboards [examples/panel-atlas.json](../examples/panel-atlas.json) (all 14 M1 panels with overrides, mappings, thresholds, stacking, dual axes, repeats, transforms, collapsed row) and [examples/incident-room.json](../examples/incident-room.json).
  - Recorded Grafana `/api/ds/query` frame codec in `tuifana-frame::grafana`, `tuifana render --dashboard FILE --frames FILE --format svg`, `tuifana export-frames`, and comparison kit under [compare/](../compare/README.md) (local SVG renderer verified + opt-in `127.0.0.1` Grafana capture script written and syntax-checked).
  - Static Kaamos GitHub Pages site generated directly under [docs/](../docs/index.html) (`index.html`, `gallery.html`, `keys.html`, `agent.html`, `compare.html`, refreshed `docs/assets/demo-*.json`, gallery SVGs, and comparison SVGs via `scripts/build-docs.py`).
- [ ] **M2 Interaction (full mouse-first TUI + PTY byte-sequence tests)** — not started.
- [ ] **M2.5 Agent slice (Unix socket, `tuifana mcp`, cherry-picked views, `tuifana pop`)** — not started.
- [ ] **Attention engine, hooks, before-and-after check, and `tuifana-classify`** — not started.
- [ ] **M3 Real data (Prometheus/VictoriaMetrics, Grafana HTTP & Live, SQLite WAL)** — not started.
- [ ] **M4 Lenses & Prometheus-compatible query endpoint** — not started.
- [ ] **M6 Remaining panels, `tuifana doctor`, benchmarks** — not started.

## Open questions

- **Local Grafana integration rig (Step D / M3):** Automated test suites run against recorded fixtures and an in-process mock HTTP/WebSocket server so `cargo test` requires no external services or containers. Standalone container scripts bound to `127.0.0.1` are provided for opt-in manual capture and live verification.

## Verification log

### M1 Gate (all 14 core panels complete)

```text
cargo fmt --check: exit 0
cargo clippy --all-targets -- -D warnings: Finished `dev` profile [unoptimized + debuginfo] target(s) in 2.16s
tuifana (tests/render_cli.rs): test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.03s
tuifana-frame (lib): test result: ok. 3 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s
tuifana-model (lib): test result: ok. 16 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s
tuifana-render (lib): test result: ok. 11 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s
tuifana-render (14 panel golden & regression suites): 26 passed; 0 failed (barchart 3, bargauge 1, gauge 2, geomap 1, heatmap 2, histogram 1, piechart 1, row 1, stat 1, state_timeline 1, status_history 2, table 2, text 1, timeseries 7)
```
