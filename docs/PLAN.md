# TUIFANA - architecture and plan

Read [DESIGN.md](DESIGN.md) first. It is the contract.

## Workspace

| crate | job | rule |
| --- | --- | --- |
| tuifana-model | dashboard JSON (classic schema and v2), fieldConfig, overrides, variables, units, mappings, thresholds | no IO |
| tuifana-frame | columnar data frames, calcs, transformations, min-max downsampling | no IO |
| tuifana-source | direct Prometheus (and VictoriaMetrics), Grafana HTTP `/api/ds/query`, Grafana Live websocket, demo source | async, tokio |
| tuifana-store | SQLite (WAL, bundled) ring buffer, query cache, and opt-out local attention feedback log | one writer |
| tuifana-render | panel + frames + theme + size to a ratatui Buffer, hit regions, and exact SVG | pure, no IO, no clock |
| tuifana-attend | 3-layer local attention engine (TOML rules, BM25, explicit requests, anti-thrash) | pure, no IO, no network |
| tuifana-core | session state, command bus, cherry-picked views, scheduler, lenses, ids | no terminal |
| tuifana-agent | `0600` Unix socket, CLI client, MCP stdio, `pop`, `hook` | thin over core |
| tuifana | binary: terminal loop and subcommands | thin |

The render crate being pure is what makes every panel testable and lets the TUI, the
agent, `tuifana render`, and the SVG comparison pipeline share one implementation.

## Data flow

scheduler -> source -> store -> frames -> transforms -> render

- One query per distinct (datasource, query, interval). Panels share results.
- Interval from panel width in braille columns, min interval respected. Interpolate
  `$__interval`, `$__interval_ms`, `$__rate_interval`, `$__range`, `$var`, `${var:fmt}`,
  `[[var]]`. Chained, multi-value, All, query, custom, interval, datasource, textbox,
  constant and ad hoc variables. Repeated panels and repeated rows.
- Refresh fetches only the new tail plus one overlap interval, and merges in the store.
- Streaming: Grafana Live where the datasource supports it, otherwise tail polling. The
  title rail always says which one is in use. Drop frames, never data.
- Store: default 256 MB cap, oldest evicted first, tiers raw, 10x and 100x keeping min,
  max, sum, count. `--no-store` keeps it in memory. Offline replay of buffered data works.
- Cancel queries that a zoom or a variable change made obsolete.

## Secrets and safety

Token from `TUIFANA_TOKEN`, a file, or a command given in config. Never on the command
line, in logs, the store, the socket, error text or snapshots. Recommend a Viewer token.
Strip terminal control sequences from all server-supplied text before drawing.
Agent sockets are `0600` and read-only toward Grafana; context events never leave the
machine; secrets in command strings are redacted before local storage; dashboard text is
always returned to agents as marked data, never as instructions.

## Milestones (approved build order)

Each milestone ends with passing checks, an updated `docs/STATUS.md`, and a clean commit.

- **M0 Skeleton (done).** Workspace, Kaamos/Paper/Mono themes, demo source with deterministic
  data, pure render API, shared chart modules, golden-test harness, `tuifana render`.
  Gate: one timeseries panel golden at 3 sizes + ink-preservation test.
- **M1 Core panels (in progress).** All 14 panels in the first list, from `row` to `geomap`,
  committed one panel type at a time, wired into `tuifana demo`, with `--format svg`.
  Gate: every panel has goldens at full, compact and tiny, plus empty, one point, NaN,
  gap, huge value, negative, and error cases.
- **Demo story, examples, comparison kit & Pages docs (Steps C, D, E).**
  - Step C: Deterministic seeded multi-service shop telemetry story (services, regions,
    deploys, incident & recovery) + two original Grafana dashboard JSONs under `examples/`
    (`panel-atlas.json` and `incident-room.json`).
  - Step D: Side-by-side comparison kit under `compare/`: `tuifana render --dashboard FILE
    --frames FILE`, exact unretouched `--format svg`, and opt-in throwaway Grafana container
    script bound to `127.0.0.1` (written, not auto-started).
  - Step E: Static Kaamos GitHub Pages site directly under `docs/` (`index.html`, gallery,
    keys, agent API, comparison page) generated from the repo, refreshing `docs/assets/`.
- **M2 Interaction.** Full mouse-first TUI with every mouse action paired with a key and a
  named command: click focus, click row to fold, click legend to isolate / ctrl-click to
  toggle, hover crosshair & shared tooltip across time panels, drag time-range select,
  wheel zoom around cursor, shift-wheel pan, double-click zoom out, double-click title for
  full-screen panel, drag table column edge to resize, click table header to sort; clean
  terminal restore on exit, panic, and signals.
  Gate: scripted PTY tests driving real key and mouse byte sequences.
- **M2.5 Agent slice (on demo data).** Command bus on `0600` Unix socket; `tuifana mcp`
  over stdio exposing `panel_find`, `panel_list`, `panel_read` (`summary`, `json`, `text`),
  `panel_show`, `panel_pin`, `panel_dismiss`, `view_combine`, `time_set`, `wait_for`;
  cherry-picked views mixing panels across dashboards by id; `tuifana pop <id>` opening a
  panel in a new herdr or tmux pane (tested against a fake herdr socket).
- **Attention engine (`tuifana-attend` & `tuifana hook`).** Pure 3-layer local ranker
  (TOML rules, local BM25 over titles/descriptions/queries/labels/units, explicit agent
  requests), top-3 output with score + plain reason, 30s stickiness / margin / pin /
  dismiss stability rules, opt-out local feedback log in store, `tuifana hook` (always
  exits 0, `< 50 ms`), sample hook configs shipped as files (never auto-installed).
  Gate: scripted run where a failed checkout deploy surfaces checkout latency & error
  panels with reasons, an unrelated edit does not displace them, and a pin survives.
- **M3 Real data.** Direct Prometheus HTTP API first (also covering VictoriaMetrics),
  followed by Grafana HTTP `/api/ds/query`, Grafana Live websocket, variables, transforms,
  and SQLite WAL ring buffer.
  Gate: recorded-response tests against an in-process local mock server + opt-in rig script.
- **M4 Lenses & PromQL query endpoint.** All five lens kinds (`overlay`, `stack`, `split`,
  `shift`, `diff`) with goldens including mismatched units and steps, followed by a
  Prometheus-compatible query endpoint served by TUIFANA.
- **M5 / M6 Remaining panels, doctor, benchmarks.** Remaining agent methods & panel types
  (`logs` through `canvas`), `tuifana doctor`, and frame-budget benchmarks.

## Rules of work

See [CONTRIBUTING.md](../CONTRIBUTING.md) for the build, lint, test, golden-review,
safety, dependency, and originality rules enforced across the workspace.
