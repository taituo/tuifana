# TUIFANA - design

A terminal-native viewer for Grafana dashboards. Point it at a Grafana server or a
dashboard JSON file and the whole dashboard renders in cells: every panel, live,
zoomable, clickable, and equally operable by an agent.

TUIFANA has its own identity. It reads Grafana's public dashboard JSON and HTTP API.
It does not use Grafana's logo, icons, artwork, theme files or source code.

## Principles

1. Honest pixels. Never draw a value that is not in the data. Gaps stay gaps.
   Downsampling keeps min and max per column, so a spike can never disappear.
2. Nothing fails silently. An unsupported panel, transform, unit or query option is
   shown as such on the panel, with its name, and is listed by `tuifana doctor`.
3. Humans and agents use the same actions. Every key and click maps to a named
   command, and the same command exists on the socket. No UI-only features.
4. Fast. Input to frame under 16 ms at 200x60 with 30 panels. Idle CPU near zero.
5. Read-only toward Grafana. TUIFANA never writes to the server.

## Look: Kaamos (polar night)

The default theme. Deep blue-black sky, data glowing like aurora. Chrome is quiet so
that only data has saturated colour.

| token | hex | use |
| --- | --- | --- |
| night | #070B14 | screen background |
| ice | #0D1424 | panel surface |
| ridge | #1C2740 | hairlines, grid, gauge tracks |
| fog | #6B7A99 | axis labels, secondary text |
| snow | #DCE6F5 | titles, primary text |
| ember | #FF8A5B | focus bar, selection, the brand accent |

Series palette, in order: #4DE1C1 #8C9EFF #FFC857 #FF6F91 #5BC0FF #B8E986 #D59BFF #FFA45B.
State colours ok #4ADE9C, warn #FFC857, crit #FF5470, unknown #6B7A99. State is never
colour alone: it also has a glyph or a word. Colours set in the dashboard JSON win over
the palette. Also ship `paper` (light) and `mono` (no colour). Honour NO_COLOR. Detect
truecolor, fall back to 256 and then 16 colours.

Panel chrome: no boxes around everything. Each panel is an `ice` surface separated by
one-cell `night` gutters. Line one is the title rail: title left; unit, live dot and data
age right. Focus is a thick ember bar on the left edge. Loading is a thin moving rail
under the title and never blanks the old data. An error turns the rail crit and shows
the server message.

Top bar: dashboard breadcrumb, variables as clickable chips, time range, refresh state,
buffer health. Bottom bar: only the keys that work right now.

## Panels

All take options, fieldConfig, overrides, thresholds, mappings, units and decimals.
Each adapts to its size: full, compact, tiny (one line), and never overflows.

| type | rendering |
| --- | --- |
| timeseries, graph | braille lines, bars, points, steps; half-block gradient fill; stacking and percent; left and right axes; log scale; threshold lines and bands; null handling; annotations; legend as list or table with calcs |
| stat | big digits at three sizes chosen by fit; sparkline behind or below; grid for several series; colour by value or background; percent change |
| gauge | braille arc with threshold ring, value in big digits; grid for several |
| bargauge | basic, gradient and lcd; horizontal and vertical; eighth-block precision |
| state-timeline, status-history | merged spans with labels inside when they fit |
| table, table-old | sort, filter, resize and scroll columns; cell modes colour text, colour background, gauge, sparkline; sticky header; footer calcs |
| piechart | braille pie and donut, legend with value and percent |
| barchart | grouped, stacked, percent; horizontal and vertical |
| text | markdown and plain; html reduced to safe text |
| row | a rule with a title. Rows saved as collapsed are expanded on load, and can be folded by key or click |
| heatmap | half-block cells, sequential ramp, native and pre-bucketed, log y |
| histogram | bucket calculation and pre-bucketed |
| geomap | braille coastline from Natural Earth public-domain data, markers sized and coloured by value, clusters, pan and zoom |
| logs, alertlist, dashlist, news, annolist, nodeGraph, flamegraph, candlestick, trend, xychart, canvas | after the list above, in this order |

Anything else shows its type and its data as a table, so data is always reachable.

## Zoom, in three senses

- Time: wheel zooms around the cursor. Drag selects a range. Shift-wheel pans. Double
  click zooms out. `[` and `]` walk the zoom history. Zoom redraws at once from the
  buffer, then sharpens when the finer query lands.
- Space: `+` and `-` move through four levels. Wall: every panel as one line or tile.
  Grid: the real layout. Panel: one panel full screen. Point: inspect raw values, query,
  labels and timing under the cursor.
- Value: ctrl-wheel on the axis scales y; `0` resets.

A crosshair is shared by all time panels. Hover shows a tooltip. Legend click isolates a
series, ctrl-click toggles. Data links and drilldowns open the target dashboard.

## Lenses: combined views

Mark panels with space, from any dashboard, then press `c`:

- overlay: all series on one time axis; one y axis per unit, at most two, else indexed to 100
- stack: small multiples with one shared time axis and crosshair
- split: side by side with linked time
- shift: one panel against itself 1h, 1d or 1w ago
- diff: A minus B or A over B, aligned on time

A lens is a first-class panel with its own id. Save it to `lenses.toml`.

## Agents

Modelled on how herdr is driven: small id space, one read surface, one act surface, a
schema call, and waits. Ids: `d1` dashboard, `d1:p4` panel, `l2` lens.

Socket: newline-delimited JSON at `$XDG_RUNTIME_DIR/tuifana/<session>.sock`, mode 0600.
The CLI and the MCP server (`tuifana mcp`, stdio) are thin clients of the same methods.

- read: `session.snapshot`, `dashboard.list`, `dashboard.get`, `panel.list`, `panel.get`,
  `panel.read` (format text, ansi, json, csv or summary), `panel.query`, `panel.wait_for`,
  `panel.before_after`, `classify`, `events.wait`, `events.subscribe`, `schema`
- act: `dashboard.open`, `panel.focus`, `panel.zoom`, `panel.show`, `panel.pin`, `panel.dismiss`,
  `view.combine`, `time.set`, `time.zoom`, `time.pan`, `var.set`, `series.toggle`,
  `lens.create`, `lens.remove`, `row.toggle`, `refresh.set`, `event.send`

`panel.read` summary gives per series: last, min, max, mean, trend, gaps, threshold state
and when it was last crossed, with units. `panel.wait_for` takes a condition such as
`last(cpu) > 90 for 2m`. `--read-only` removes the act surface. All text coming from
dashboards and datasources is returned to agents as marked data, never as instructions.

Every panel also runs alone: `tuifana panel <dashboard>/<panel>` fills one terminal, and
`tuifana pop d1:p4` opens it in a new herdr or tmux pane linked to the session's time.
Cherry-picked views mix panels from several dashboards by id. `tuifana serve` runs headless.
`tuifana render` prints one frame (ANSI, plain text, or SVG) and exits.

## Attention engine, hooks, and classification

TUIFANA works with any coding agent and any model.

### Events and adapters

All context inputs map into one small, versioned internal JSON schema carrying `agent`,
`session_id` (so multiple concurrent agents can be followed at once), event kind (files
touched, commands, exit codes, errors, deploys, marked changes, explicit requests), and
redacted metadata:

- **Universal ingestion:** `tuifana event` accepts the internal schema via CLI flags or JSON
  on stdin, and the Unix socket accepts it directly, so any tool, script, git hook, or CI job
  can emit events. Any MCP-capable agent can use `tuifana mcp` tools without hooks.
- **Hook adapters (`tuifana hook`):** read agent-native hook JSON on stdin, translate to the
  internal event schema, forward to the local socket, redact secrets before storage, always
  exit 0, and return within 50 ms. Adapters are built in groups against each tool's current
  official docs, with recorded sample events kept as test fixtures and setup files shipped
  without ever installing them automatically:
  1. **Claude Code**, **Codex** (documenting that users must review and trust the hook), and
     **Antigravity CLI** (required; if any event is missing in its official hook/plugin docs,
     fill the gap with the herdr status watcher and document the gap).
  2. **Kiro CLI V3 and IDE** via standalone `.kiro/hooks/*.json` files (V3 only, no 2.x).
  3. **OpenCode** via a small plugin.
- **Herdr status watcher:** optional watcher for agents without hooks (or missing hook
  events) reading only agent status and working directory, never pane text unless the user
  explicitly opts in.

### Local ranking and `tuifana-classify`

`tuifana-attend` performs pure local ranking returning at most three panels with scores and
plain reasons, with stability rules to prevent UI thrash: pinned panels always stay, a shown
panel stays at least 30 seconds, a newcomer must beat it by a clear margin, and a dismissed
panel stays away for that topic. Local feedback (`shown`, `kept`, `pinned`, `dismissed`) is
recorded in the store (toggleable off with one setting).

Panel classification lives behind one `Classifier` trait in `tuifana-classify`, taking a
redacted event plus candidate panels and returning a score in `0..=1` and a short reason per
panel, or `abstain`. It is exposed as `classify` on the socket and as an MCP tool, with five
providers:

- **Rules + local BM25 (default):** TOML rules plus local BM25 over panel titles,
  descriptions, queries, labels, and units. Zero network, zero model download.
- **Tiny local feedback model:** trained strictly on the user's own local `kept`, `pinned`,
  and `dismissed` history.
- **Local ONNX embeddings:** loads an ONNX model supplied by the user or fetched via an
  explicit user command.
- **OpenAI-compatible endpoint:** chat or embeddings API covering Ollama, llama.cpp, vLLM,
  LM Studio, and gateways, with the model name in config and strictly validated JSON-schema
  output.
- **Command provider:** runs a user-configured external program with the redacted classify
  input as JSON on stdin and reads strictly validated score JSON from stdout, with a timeout.
  Configured strictly in the user's local config file — never settable over the socket, by
  MCP, or by a dashboard.

Hook calls never wait for a model: rules answer immediately and the classifier may refine the
ranking asynchronously afterward. On timeout, error, invalid output, or low confidence, keep
the rules result. Non-loopback endpoints are off by default until the user enables that exact
address, and receive only the redacted event and panel titles — never metric values, file
contents, or prompts. API keys come from environment variables or a configured command, never
from config files or logs. Results are cached by content hash and subject to a calls-per-minute
limit.

`tuifana classify eval` replays the local feedback log and reports precision@3, abstain rate,
and latency for each provider against the rules baseline. A provider becomes the default only
if the user explicitly chooses it.

### Before-and-after check

After a deploy or a marked change, TUIFANA compares equal time windows before and after the
event across related panels and reports the observed delta with sample counts and noise
level. Copy always states **after**, never **because of**, and explicitly reports **not
enough data** when sample coverage is insufficient. Available both as an MCP tool
(`panel_before_after`) and as a short summary line on the panel.
