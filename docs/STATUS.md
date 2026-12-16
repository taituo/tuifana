# TUIFANA - status

## Milestones

- [x] **M0 Skeleton** — complete.
  - 8-crate Cargo workspace (`tuifana-model`, `tuifana-frame`, `tuifana-source`, `tuifana-store`, `tuifana-render`, `tuifana-core`, `tuifana-agent`, `tuifana`) with workspace lints forbidding `unsafe_code`, `unwrap_used`, `expect_used`, `indexing_slicing`, `panic`, `todo`, and `unimplemented` outside tests.
  - Kaamos (polar night), Paper (light), and Mono themes with TrueColor -> ANSI 256 -> ANSI 16 -> NoColor adaptation and `NO_COLOR` support.
  - Pure `render_panel(PanelRenderInput) -> PanelRenderOutput` API returning `ratatui::Buffer`, panel-local `HitRegion`s, domains, and explicit notices with zero IO and zero clock reads.
  - Deterministic demo source (`DEMO_NOW_MS`, SplitMix64 waveforms, spike + explicit gap + annotation).
  - Timeseries renderer with braille lines, steps, bars, points, gradient fill, stacking/percent, left/right axes, log scale, thresholds, annotations, crosshair, hover tooltip, list/table legends, and Full/Compact/Tiny sizing.
  - Golden-test harness with 3 visually inspected goldens (`timeseries_full_80x24`, `timeseries_compact_44x10`, `timeseries_tiny_40x1`).
  - `tuifana render` CLI printing one ANSI or plain-text frame and exiting.
- [ ] **M1 Core panels** — not started. (Non-timeseries panel types currently render via the explicit fallback data table.)
- [ ] **M2 Interaction** — not started.
- [ ] **M3 Real data** — not started. (SQLite WAL store, Grafana HTTP, Live websocket, Prometheus, and rig script pending.)
- [ ] **M4 Lenses** — not started.
- [ ] **M5 Agents** — not started. (Wire envelope types only; socket, CLI client, MCP stdio, `pop`, and `serve` pending.)
- [ ] **M6 Remaining panels, doctor, benchmarks, README** — not started.

## Open questions

- **M3 test rig vs container rule**: `PLAN.md` specifies "a round trip on the test rig" for M3 and "Containers are not started without the owner's approval. Write the rig script, leave it." When reaching M3, TUIFANA will run automated round-trip tests against an in-process local mock Grafana/Prometheus HTTP + WebSocket server, and write the container test-rig script (`scripts/test-rig.sh`) without starting containers.

## Verification log

### M0 Gate (`cargo fmt --check && cargo clippy --all-targets -- -D warnings && cargo test`)

```text
cargo fmt --check: exit 0
cargo clippy --all-targets -- -D warnings: Finished `dev` profile [unoptimized + debuginfo] target(s) in 0.29s
tuifana (tests/render_cli.rs): test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.01s
tuifana-frame (lib): test result: ok. 3 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s
tuifana-model (lib): test result: ok. 13 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s
tuifana-render (lib): test result: ok. 7 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s
tuifana-render (tests/timeseries_goldens.rs): test result: ok. 3 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.00s
```
