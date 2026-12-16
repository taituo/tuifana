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
- [x] **Grafana 11.4.0 accuracy & comparison fairness fixes** — complete.
  - All 9 side-by-side data accuracy bugs fixed and locked down with regression tests against real recorded Grafana 11.4.0 responses in `crates/tuifana-render/tests/grafana_accuracy.rs`: status-history 1-cell-per-sample & gap-marked merging, heatmap ordinal bucket Y-axis labels, Grafana histogram `bucketSize`/`bucketCount` matching, continuous percent-stacked timeseries fill, zero-baseline bar cleanup, stat sig-fig percent change without signed zero, strict `1/2/2.5/5` axis ticks and plain `0`, piechart `reduceOptions.values` handling, and no guessed timeline colors without explicit mappings.
  - Comparison kit fairness: `reduceOptions.values: true` on row-per-slice piecharts, explicit color mappings on all state-timeline & status-history panels, built-in `-- Grafana --` annotations with real deploy/rollback events, nested DataFrame sparklines in `inject_testdata.py` and `tuifana-frame::grafana`, `showValue: "never"` on stacked barcharts, keyless `osm-standard` geomap basemap, collapsed-row panel hoisting, plain `podman` + `--browser` support in `compare/capture-grafana.sh`, and honest placeholder-free `docs/compare.html` + clearly marked Planned `docs/agent.html`.
- [x] **M2 Interaction (full mouse-first TUI + PTY byte-sequence tests)** — complete.
  - Terminal-free interactive `SessionState` and serializable `Command` bus (`command_schema()`) in `tuifana-core`: click focus, click row fold, click legend isolate / ctrl-click toggle, hover shared crosshair & tooltip across all time panels, drag time-range select, wheel zoom around cursor, shift-wheel pan, double-click zoom out, double-click title fullscreen toggle across 4 space levels (`Wall`, `Grid`, `Panel`, `Point`), drag table column edge to resize, click table header to sort; every mouse gesture paired with a keyboard shortcut and named command.
  - `tuifana tui` (`crates/tuifana/src/tui.rs`) using `crossterm` raw mode, alternate screen, SGR mouse capture, and `TerminalGuard` + `signal-hook` (`SIGINT`/`SIGTERM`) + panic hook restoring terminal modes cleanly.
  - Bottom bar lists only active working keys in interactive mode and remains omitted on static `tuifana demo`.
  - Real Linux PTY integration test (`crates/tuifana/tests/pty_interaction.rs`) driving real SGR mouse and key byte sequences and verifying `termios` (`ICANON`, `ECHO`) & escape-sequence restoration on both `'q'` exit and `SIGTERM`.
- [ ] **M2.4 herdr integration and unified backend** — herd view and automatic Work rows verified on a real herdr 0.9.1 (2026-12-16). The plugin and the pane metadata publisher are not yet tried on a real herdr.
  - Unified SQLite WAL metrics ring-buffer store (`tuifana-store::metrics`): `WITHOUT ROWID`, batched transactions, 10x/100x summary tiers, configurable retention & byte budget, multi-source unified querying, and offline replay.
  - Listener API (`tuifana-source::listener`, `tuifana listen`, headless `tuifana serve`): JSON lines and Influx line protocol over `0600` Unix socket, plus optional `127.0.0.1` HTTP with constant-time bearer token accepting JSONL, Influx LP, pure-Rust Snappy+protobuf Prometheus remote write, and OTLP JSON metrics; strict body/series/label limits and counted drops.
  - Live `herdr` protocol-22 data source (`tuifana-source::herdr`), original [examples/herd.json](../examples/herd.json), and `tuifana herd` (`--socket`, `--hide-names`, `--demo`, `--once`): strict `{result: {type: "session_snapshot", snapshot: {..., workspaces, panes, agents}}}` parsing (required fields, zero silent empty defaults), per-pane `pane.agent_status_changed` subscriptions with renewal on pane create/close, strict `{result: {type: "subscription_started"}}` verification before ever displaying `live`, visible error rendering on panels otherwise.
  - `herdr` plugin manifest at [herdr-plugin.toml](../herdr-plugin.toml) (`herd-tab`, `herd-popup`, `panel-split` panes and `open`/`pop`/`pin` actions).
  - Opt-in `pane.report_metadata` publisher (`tuifana-source::herdr_publish`, `--publish-herdr-metadata` on `tuifana serve`): off by default (`enabled: false`), strictly the only write path to herdr, source-tagged with TTL and per-pane rate limiting.
- [x] **M2.45 Work (`tuifana work`: table, safe git facts, notes, custom classes, auto pages, multi-machine)** — complete.
  - Durable never-evicted SQLite WAL work store (`tuifana-store::work`, `synchronous = FULL`), separate from metrics, with automatic pre-migration backups (`work.db.bak-v<old>-<ms>`), append-only change log behind undo, JSON & Markdown export/import, and plain data-only `AutoPage` files (`deny_unknown_fields`, can never run commands).
  - Custom classes with stable immutable IDs (`create`/`rename`/`reorder`/`merge`/`split`) and local-first `tuifana-classify` crate (`RulesBm25Classifier` + secret redaction + strict external schema validator): human-confirmed class always wins, becomes an example, and is never overwritten; unconfirmed items show previewed reclassify and `?` below confidence threshold.
  - Notes idea board (`tuifana note TEXT`, cards & list views, author+timestamp, work/panel/commit/URL links, promote to work item, archive+undo, strict actor permissions preventing agents from rewriting or deleting a person's note, untrusted data envelope for agent output).
  - Safe read-only Git worktree inspector (`tuifana-source::git_facts`): `GIT_OPTIONAL_LOCKS=0`, neutralizes hooks, fsmonitor, external diff, textconv, pagers, and repo-defined custom `filter.*`/`diff.*`/`merge.*` drivers from `.git/config`, enforces timeouts & byte caps, stores zero file contents, provides on-demand safe diff.
  - Multi-machine SSH-forwarded `0600` Unix socket sync (`tuifana-source::work_remote`, zero open network ports): labels rows by machine, marks unreachable machines stale, and retains their last known rows.
  - Pure virtualized Work Table & Notes Board renderer (`tuifana-render::work_board`, all columns including explicit `Class Conf.` header and countable-only `Progress`) and standalone `tuifana work` CLI/TUI (`--demo`, `--once`, `--remote`, `--scan-repo`, `--page`, `--export-json`, `--export-md`).
- [x] **M2.46 Session insight & live sidetrack detector (on wadachi)** — complete (offline replay gate verified).
  - Read-only `wadachi` session & annotation layer adapter (`tuifana-agent::wadachi`): never duplicates wadachi formats/converters, never mutates source session files, writes TUIFANA results strictly as separate wadachi annotation layers (`computed`/`human`/`model-written`) with source pointers, and drafts human-reviewed handover summaries.
  - Live sidetrack detector (`tuifana-agent::sidetrack`): off by default per agent, redacted goal & event fields, cheap local signals first (files/repo/branch/commands/error-fix/goal overlap) with async classifier refinement hook, anti-flicker hysteresis, `goal > detour > now` one-line display, timeline bands, Work table `Sidetrack` column, 5 one-key actions (`BackToGoal`, `ParkAsNote`, `MakeNewGoal`, `SplitIntoWorkItem`, `NotASidetrack` -> local training example), and non-intrusive MCP `goal_status` with opt-in per-session reminder.
- [ ] **M2.5 Agent slice (Unix socket, `tuifana mcp`, cherry-picked views, `tuifana pop`)** — planned.
- [ ] **Attention engine, hooks, before-and-after check, and `tuifana-classify`** — planned.
- [ ] **M3 Real data & Prometheus-compatible query API (Prometheus/VictoriaMetrics, Grafana HTTP & Live, SQLite WAL)** — planned.
- [ ] **M4 Lenses** — planned.
- [ ] **M6 Remaining panels, `tuifana doctor`, benchmarks** — planned.

## Open questions

- **Local Grafana integration rig (Step D / M3):** Automated test suites run against recorded fixtures and an in-process mock HTTP/WebSocket server so `cargo test` requires no external services or containers. Standalone container scripts bound to `127.0.0.1` are provided for opt-in manual capture and live verification.

## Verification log

### M2 Gate (Interactive mouse-first TUI, 9 accuracy fixes, and fresh-clone PTY verification)

```text
cargo fmt --check: exit 0
cargo clippy --all-targets -- -D warnings: exit 0
fresh clone (target/repro, separate CARGO_TARGET_DIR):
  cargo test: 75/75 passed (0 failed)
  pty_interaction (20 consecutive runs): 20/20 passed (0 failed)
```

### M2.4 Gate (herdr integration, unified SQLite WAL backend, listener, and fresh-clone verification)

```text
cargo fmt --check: exit 0
cargo clippy --all-targets -- -D warnings: exit 0
fresh clone (target/repro, separate CARGO_TARGET_DIR):
  cargo test: 90/90 passed (0 failed)
M2.4 measured numbers on this host:
  fake-herdr 24h replay (86,400,000 ms): exact 0 ms drift across all agents and workspaces
  disk SQLite WAL ingest (release, 10k-sample batches):
    pre-resolved raw batch (200,000 samples): 1,091,619 samples/sec (183.2 ms)
    full IngestSample batch (100,000 samples): 793,501 samples/sec (126.0 ms)
  disk SQLite WAL ingest (debug, 10k-sample batches):
    pre-resolved raw batch (200,000 samples): 354,934 samples/sec (563.5 ms)
    full IngestSample batch (100,000 samples): 233,614 samples/sec (428.1 ms)
  SIGKILL (kill -9) durability during live tuifana listen (1 sample / 10 ms):
    debug: 141 ms lost window (125/139 persisted); release: 142 ms lost window (125/139 persisted) — gate <= 1,000 ms
    post-restart ingest against same WAL DB: 10/10 new samples persisted alongside all pre-crash samples
```

### M2.45 Gate (Standalone Work, Notes, Custom Classes, Safe Git Facts, Multi-Machine, and fresh-clone verification)

```text
cargo fmt --check: exit 0
cargo clippy --all-targets -- -D warnings: exit 0
fresh clone (target/repro, separate CARGO_TARGET_DIR):
  cargo test: 106/106 passed (0 failed)
M2.45 measured numbers on this host:
  kill -9 loop (25 consecutive SIGKILLs right after stdout confirmation): 25/25 confirmed notes persisted (0 lost)
  5,000-row virtualized scroll at 140x36 (budget < 16.0 ms):
    release: sort=0.31 ms, scroll p50=0.278 ms, scroll max=0.578 ms
    debug:   sort=0.55 ms, scroll p50=3.315 ms, scroll max=4.904 ms
  class rename (30 work items across 2 renames): 30/30 assignments preserved by stable ID
  person's confirmed class across 1,000 adversarial reclassify runs: 0/1,000 overwritten
  malicious git repo fixture (fsmonitor, hooksPath, pager, diff.external, textconv, filter clean/smudge): 0 commands executed
```
