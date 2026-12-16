# TUIFANA - architecture and plan

Read DESIGN.md first. It is the contract. If the two disagree, stop and ask.

## Workspace

| crate | job | rule |
| --- | --- | --- |
| tuifana-model | dashboard JSON (classic schema and v2), fieldConfig, overrides, variables, units, mappings, thresholds | no IO |
| tuifana-frame | columnar data frames, calcs, transformations, min-max downsampling | no IO |
| tuifana-source | Grafana HTTP `/api/ds/query`, Grafana Live websocket, direct Prometheus, demo source | async, tokio |
| tuifana-store | SQLite (WAL, bundled) ring buffer and query cache | one writer |
| tuifana-render | panel + frames + theme + size to a ratatui Buffer and hit regions | pure, no IO, no clock |
| tuifana-core | session state, command bus, scheduler, lenses, ids | no terminal |
| tuifana-agent | socket, CLI client, MCP stdio | thin over core |
| tuifana | binary: terminal loop and subcommands | thin |

The render crate being pure is what makes every panel testable and lets the TUI, the
agent and `tuifana render` share one implementation.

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

## Secrets

Token from `TUIFANA_TOKEN`, a file, or a command given in config. Never on the command
line, in logs, the store, the socket, error text or snapshots. Recommend a Viewer token.
Strip terminal control sequences from all server-supplied text before drawing.

## Milestones

Each ends with a commit and an entry in docs/STATUS.md. Do not start the next one until
the gate passes.

- M0 Skeleton. Workspace, theme, demo source with deterministic data, pure render API,
  golden-test harness, `tuifana render`. Gate: one timeseries panel golden at 3 sizes.
- M1 All panels in the first list, from row to geomap, on the demo source. Gate: every
  panel has goldens at full, compact and tiny, plus empty, one point, NaN, gap, huge
  value, negative, and error cases. `tuifana demo` shows them all on one dashboard.
- M2 Interaction. Grid layout, focus, mouse, four zoom levels, time zoom, crosshair,
  tooltip, legend. Gate: scripted pty tests drive real key and mouse bytes.
- M3 Real data. Grafana API, variables, transforms, store, live and tail. Gate:
  recorded-response tests against a local mock server, and a round trip on the test rig.
- M4 Lenses. Gate: goldens for all five kinds, including mismatched units and steps.
- M5 Agents. Socket, CLI, MCP, pop, serve, schema. Gate: an integration test performs a
  whole investigation over the socket only. Every UI command is in `schema`.
- M6 Remaining panels, doctor, benchmarks, README. Gate: frame budget from DESIGN.md met.

## Rules of work

- `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings` and `cargo test` pass
  before every commit. Paste the real result lines into docs/STATUS.md.
- No todo, unimplemented, stub or placeholder behind a finished item. If it is not done,
  STATUS.md says so in plain words.
- Never bless a golden without looking at it. Render it, read it, then accept it.
- No panics on server data: no unwrap, expect or unchecked indexing outside tests.
- unsafe code is forbidden. Dependencies need a reason in one line and a permissive licence.
- Write original code. Do not copy source, themes, icons or assets from Grafana or others.
- Work only inside this repository. Local commits only: no push, no remotes, no publish.
- Do not touch other projects, herdr workspaces, services or global config on this host.
- Build with at most 4 jobs. The host is shared. Keep target/ under 6 GB.
- Containers are not started without the owner's approval. Write the rig script, leave it.
