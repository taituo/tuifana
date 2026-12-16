# TUIFANA - status

## Milestones

- [x] **M0 Skeleton** — complete.
  - 8-crate Cargo workspace (`tuifana-model`, `tuifana-frame`, `tuifana-source`, `tuifana-store`, `tuifana-render`, `tuifana-core`, `tuifana-agent`, `tuifana`) with workspace lints forbidding `unsafe_code`, `unwrap_used`, `expect_used`, `indexing_slicing`, `panic`, `todo`, and `unimplemented` outside tests.
  - Kaamos (polar night), Paper (light), and Mono themes with TrueColor -> ANSI 256 -> ANSI 16 -> NoColor adaptation and `NO_COLOR` support.
  - Pure `render_panel(PanelRenderInput) -> PanelRenderOutput` API returning `ratatui::Buffer`, panel-local `HitRegion`s, domains, and explicit notices with zero IO and zero clock reads.
  - Shared reusable chart modules under `tuifana-render::chart` (`PlotFrame`, `axes`, `strokes`, `legend`, `tooltip`).
  - Consistent per-axis unit scaling (`format_axis_ticks_consistent`, tested across `ms`, `s`, `KiB`).
  - Explicit overflow indicators (`+N`) whenever legend items or tooltip rows are omitted for space.
  - Distinct dotted gridlines (`·`) vs threshold lines (`═` crit, `╍`/`━` warn) with non-overlapping threshold labels (`✖ 120 ms`, `▲ 80 ms`) verified never to cover series ink.
  - Calm data-age formatting (`now`, `5s`, `2m`, `3h`, `2d`).
  - Golden-test harness with 3 visually inspected goldens (`timeseries_full_80x24`, `timeseries_compact_44x10`, `timeseries_tiny_40x1`) plus series-ink preservation test.
  - `tuifana render` CLI printing one ANSI or plain-text frame and exiting.
  - Public repository scaffolding: `README.md`, `LICENSE-MIT`, `LICENSE-APACHE`, `CONTRIBUTING.md`, and Cargo package metadata.
- [ ] **M1 Core panels** — not started. (Non-timeseries panel types currently render via the explicit fallback data table.)
- [ ] **M2 Interaction** — not started.
- [ ] **M3 Real data** — not started.
- [ ] **M4 Lenses** — not started.
- [ ] **M5 Agents** — not started.
- [ ] **M6 Remaining panels, doctor, benchmarks, README** — not started.

## Open questions

- **Local Grafana integration rig (M3):** Automated test suites run against an in-process mock HTTP/WebSocket server so `cargo test` requires no external services or containers. A standalone container rig script will be provided for opt-in manual end-to-end testing against a live Grafana instance.

## Verification log

### M0 Gate + Public Repository Setup

```text
cargo fmt --check: exit 0
cargo clippy --all-targets -- -D warnings: Finished `dev` profile [unoptimized + debuginfo] target(s) in 0.77s
tuifana (tests/render_cli.rs): test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.01s
tuifana-frame (lib): test result: ok. 3 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s
tuifana-model (lib): test result: ok. 15 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s
tuifana-render (lib): test result: ok. 8 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s
tuifana-render (tests/timeseries_goldens.rs): test result: ok. 4 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.01s
```
