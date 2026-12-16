# TUIFANA - architecture and plan

Read [DESIGN.md](DESIGN.md) first. It is the contract.

## Workspace

| crate | job | rule |
| --- | --- | --- |
| tuifana-model | dashboard JSON (classic schema and v2), fieldConfig, overrides, variables, units, mappings, thresholds | no IO |
| tuifana-frame | columnar data frames, calcs, transformations, min-max downsampling | no IO |
| tuifana-source | direct Prometheus (and VictoriaMetrics), Grafana HTTP `/api/ds/query`, Grafana Live websocket, herdr socket source & opt-in metadata publisher, listener ingestion (`tuifana listen`), demo source | async, tokio |
| tuifana-store | SQLite (WAL, bundled) metrics ring buffer & query cache, opt-out attention feedback log, plus a separate never-evicted SQLite (WAL) database for Work (notes, classes, work history, change log, session insight results) | one writer per db |
| tuifana-render | panel + frames + theme + size to a ratatui Buffer, hit regions, and exact SVG | pure, no IO, no clock |
| tuifana-attend | 3-layer local attention engine (TOML rules, BM25, explicit requests, anti-thrash) | pure, no IO, no network |
| tuifana-classify | `Classifier` trait, providers (rules+BM25, local feedback model, ONNX, OpenAI-compatible, local command), cache, rate-limit, `eval` | strict schema validation |
| tuifana-core | session state, command bus, cherry-picked views, scheduler, lenses, before-and-after check, ids | no terminal |
| tuifana-agent | `0600` Unix socket, CLI client, MCP stdio, `pop`, `event`, `hook` adapters, optional herdr watcher | thin over core |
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
Agent sockets are `0600` and read-only toward Grafana; context events stay local by default
and secrets in command strings are redacted before storage. Non-loopback classifier endpoints
are disabled until the user explicitly enables that exact address, receive only the redacted
event and panel titles (never metric values, file contents, or prompts), and take API keys
only from env or a configured command. The command classifier provider is configured only in
the user's local config and can never be set via socket, MCP, or dashboard JSON. Dashboard
text is always returned to agents as marked data, never as instructions.

## Milestones (approved build order)

Each milestone ends with passing checks, an updated `docs/STATUS.md`, and a clean commit.

- **M0 Skeleton (done).** Workspace, Kaamos/Paper/Mono themes, demo source with deterministic
  data, pure render API, shared chart modules, golden-test harness, `tuifana render`.
  Gate: one timeseries panel golden at 3 sizes + ink-preservation test.
- **M1 Core panels (done).** All 14 panels in the first list, from `row` to `geomap`,
  committed one panel type at a time, wired into `tuifana demo`, with `--format svg`.
  Gate: every panel has goldens at full, compact and tiny, plus empty, one point, NaN,
  gap, huge value, negative, and error cases.
- **Demo story, examples, comparison kit & Pages docs (Steps C, D, E — done, accuracy & fairness fixes in progress).**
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
- **M2.4 herdr integration and unified backend.**
  - **(A) herdr live data source (`tuifana-source`):** connect to `HERDR_SOCKET_PATH` or
    default socket, read `session.snapshot` once, then `events.subscribe`, reconnect with
    backoff, and take a fresh snapshot after any gap. Derive series and tables: agents by
    state over time, time spent working/blocked/idle/done per agent and workspace, blocked
    wait duration, state changes per hour, agents by kind, panes and tabs per workspace, and
    worktrees. Never read pane text, prompts, or keystrokes. Show workspace and agent names
    with an option to hide them. Ship `examples/herd.json` and `tuifana herd` (zero setup).
    Tested against a fake server with invented names in the sandbox; verified against the
    real herdr socket outside the sandbox.
  - **(B) herdr plugin:** `herdr-plugin.toml` at the repo root with panes for the herd view
    (tab and popup) and a single panel as a split, plus actions to open, pop, and pin. Check
    `herdr.dev/docs/plugins` when building.
  - **(C) Opt-in stats publisher into herdr:** publishes a few short values per pane via
    `pane.report_metadata` (e.g., 5xx rate for the service an agent works on) with a source
    name, TTL so stale values vanish, and rate limit. Off by default; the only thing that
    writes to herdr.
  - **(D) Listener API (`tuifana listen`):** accepts JSON lines and Influx line protocol on
    the Unix socket and optional `127.0.0.1` HTTP with bearer token, followed by Prometheus
    remote write and OTLP metrics over HTTP. Enforces strict body size, series count, and
    label length limits with clear errors and counted drops (never silent).
  - **(E) Unified backend & headless collector:** herdr, the listener, Prometheus, and
    Grafana all write into `tuifana-store` and can be charted together, retained for a
    configured duration, and replayed offline. `tuifana serve` runs headless without a
    terminal.
  - Gates: fake-herdr 24-hour event replay adds up time-in-state totals exactly; load test
    ingests 100k samples/s on the host or records the real measured rate; killing and
    restarting loses at most the last second. Record measured numbers, never estimates.
- **M2.45 Work (`tuifana work`).** Useful standalone without Grafana, across one or several
  machines, to stay organised while many agents work.
  - **(A) Work table:** fast spreadsheet-like panel with one row per work item (agent
    session + worktree, worktree without an agent, or promoted note). Columns: title, class,
    class confidence, state, waiting time, agent, machine, workspace, repo, branch, files
    changed, lines added and removed, commits ahead and behind, last commit age, conflicts,
    progress, updated. Sort, filter, group by any column, hide/reorder/resize columns, color
    by rule, saved views, inline edit of title and class, Enter jumps to the herdr pane.
    Progress is shown only from countable reported task totals (otherwise empty, never
    guessed). Confidence belongs strictly to class suggestion and the header says so.
  - **(B) Safe read-only git facts:** runs on untrusted repos with no optional locks, hooks,
    fsmonitor, external diff, textconv, or pagers disabled, time and size limits, and no
    file contents stored. On-demand diff view.
  - **(C) Notes idea board:** short notes in columns, shown as cards or list. Add via key,
    `tuifana note TEXT`, Unix socket, or MCP (`note_add`, `note_list`, `note_update`,
    `note_link`). Tracks author (person or specific agent) and timestamp; links to work
    items, panels, commits, and URLs; promotes notes to work items; archive with undo.
    Agents may add and edit their own notes, never delete or rewrite a person's note. Note
    text returned to agents is marked as data, never as instructions.
  - **(D) Custom classes:** user-defined classes with stable IDs (renaming preserves all
    history), name, color, short description, and optional examples; create, rename, merge,
    split, and reorder directly in the table. `tuifana-classify` suggests a class,
    confidence, and plain reason (rules first). A person's choice always wins, is never
    overwritten, and becomes an example. Below threshold, display `?` instead of guessing.
    After class changes, offer a previewed reclassify of unconfirmed items only.
  - **(E) Auto pages:** saved filters over classes, states, repos, or machines plus any
    panels, stored as plain shareable/importable files that can never execute commands.
  - **(F) Multi-machine:** each machine runs `tuifana serve`; viewer connects over SSH
    forwarding of the Unix socket (no open network port), labels rows by machine, marks
    unreachable machines stale, and keeps their last known rows.
  - **(G) Separate durable store & robustness:** notes, classes, and work history live in
    their own never-evicted SQLite WAL database (separate from metrics), with backed-up
    schema migrations, crash tests killing the process mid-write, append-only change log
    for undo, and JSON/Markdown export and import.
  - Gates: `kill -9` loop loses zero confirmed notes; 5,000 rows scroll within frame budget;
    class rename preserves every assignment; a person's class survives 1,000 reclassify
    runs; a malicious repo fixture executes nothing.
- **M2.46 Session insight & live sidetrack detector (on wadachi).**
  - **No duplication of wadachi (`github.com/taituo/wadachi`):** wadachi already provides the
    normalised session record format, agent converters, separate annotation layers, and
    after-the-fact classification. TUIFANA reads wadachi sessions and annotations as they
    are, follows wadachi's rules (never invent, every event points to its source,
    interpretations live in separate annotation layers marked `computed`, `human`, or
    `model-written`), and writes TUIFANA's own results strictly as a wadachi annotation
    layer in that format — never mutating session files.
  - **Privacy & opt-in:** strictly off by default; enabled per agent; local models only
    unless the user explicitly allows an exact address; secrets redacted first; goal text
    is treated as content under the same privacy rules.
  - **Live sidetrack detector:**
    - **(a) Goal:** per session, taken from the work item title or first request, shown to
      the person, and editable at any time.
    - **(b) Live classification:** events from `tuifana hook` and `tuifana event` are judged
      as `on goal`, `useful detour` (needed for the goal, such as fixing a broken build),
      `sidetrack`, or `new goal`, each with confidence and a plain reason.
    - **(c) Cheap signals first:** files, repo, branch, commands, error being fixed, and
      word overlap with the goal answer immediately; the classifier refines asynchronously
      afterwards and never delays the agent.
    - **(d) No flicker:** a sidetrack is announced only after several events in a row or a
      set duration, and stays silent below the confidence threshold.
    - **(e) Display:** one line per session (`goal > detour > now`) with depth and time away
      from the goal, plus a band on the session timeline and a column in the Work table.
    - **(f) One-key actions:** back to goal, park this as a note, make it the new goal,
      split into its own work item, and "that was not a sidetrack" (which becomes a local
      training example).
    - **(g) Non-intrusive:** never interrupts the agent or the person; an agent may query
      MCP `goal_status`, and a one-line reminder to the agent is opt-in per session.
    - **(h) Session views & handover:** surfaces wadachi thread/health annotation layers in
      the Work table and offers a human-reviewed clean handover summary without editing,
      deleting, or stopping any session.
  - Gate: replay of original scripted sessions with labelled switches reporting detection
    delay in events, precision and recall, and false alarms per hour.
- **M2.5 Agent slice (on demo data).** Command bus on `0600` Unix socket; `tuifana mcp`
  over stdio exposing `panel_find`, `panel_list`, `panel_read` (`summary`, `json`, `text`),
  `panel_show`, `panel_pin`, `panel_dismiss`, `view_combine`, `time_set`, `wait_for`;
  cherry-picked views mixing panels across dashboards by id; `tuifana pop <id>` opening a
  panel in a new herdr or tmux pane (tested against a fake herdr socket).
- **Attention engine, universal events, hooks, before-and-after check, and `tuifana-classify`.**
  - Published versioned internal event JSON schema (`agent`, `session_id`, redacted metadata)
    ingested via `tuifana event` (flags or JSON stdin) and the socket, plus MCP without hooks
    and an optional herdr status watcher (status & cwd only; pane text strictly opt-in).
  - Pure 3-layer local ranker (`tuifana-attend`: TOML rules, local BM25, explicit agent
    requests, top-3 with score + plain reason, 30s stickiness / margin / pin / dismiss
    anti-thrash, opt-out local feedback log in store).
  - `tuifana hook` (`<= 50 ms`, always exits 0, recorded fixture tests, sample setup files
    shipped and never auto-installed): Group 1 **Claude Code**, **Codex** (with trust-review
    notice), and **Antigravity CLI** (required; filling any missing event via the herdr
    status watcher and documenting it); Group 2 **Kiro CLI V3 and IDE** via standalone
    `.kiro/hooks/*.json` (V3 only, no 2.x); Group 3 **OpenCode** small plugin. Check each
    tool's current official docs when building its adapter.
  - **Before-and-after check** (built right after the first hooks work): compares equal
    windows before and after a deploy or marked change across related panels, reporting
    change, sample counts, and noise level; says **after**, never **because of**, and says
    **not enough data** when insufficient; exposed as an MCP tool and a short panel line.
  - **`tuifana-classify` backend service** (`classify` socket & MCP tool): one `Classifier`
    trait with providers for rules+BM25 (default), tiny local feedback model, user-supplied
    or explicitly-fetched local ONNX embeddings, OpenAI-compatible chat/embeddings endpoints
    (Ollama, llama.cpp, vLLM, LM Studio, gateways), and user-configured local command
    provider (JSON stdin/stdout, config-only). Async refinement so hooks never wait for a
    model; rules fallback on timeout/error/invalid/low confidence; content-hash cache +
    per-minute rate limit; `tuifana classify eval` reporting precision@3, abstain rate, and
    latency against the rules baseline.
  - Gate: scripted run where a failed checkout deploy surfaces checkout latency & error
    panels with reasons, an unrelated edit does not displace them, and a pin survives.
- **M3 Real data & Prometheus-compatible query API.** Direct Prometheus HTTP API first
  (also covering VictoriaMetrics), followed by Grafana HTTP `/api/ds/query`, Grafana Live
  websocket, variables, transforms, and SQLite WAL ring buffer. Immediately followed by a
  read-only Prometheus-compatible HTTP query API served over `tuifana-store` so a normal
  Grafana can read from TUIFANA too, supporting an honest documented subset of PromQL and
  returning a clear error for unsupported functions.
  Gate: recorded-response tests against an in-process local mock server + opt-in rig script.
- **M4 Lenses.** All five lens kinds (`overlay`, `stack`, `split`, `shift`, `diff`) with
  goldens including mismatched units and steps.
- **M5 / M6 Remaining panels, doctor, benchmarks.** Remaining agent methods & panel types
  (`logs` through `canvas`), `tuifana doctor`, and frame-budget benchmarks.

## Rules of work

See [CONTRIBUTING.md](../CONTRIBUTING.md) for the build, lint, test, golden-review,
safety, dependency, and originality rules enforced across the workspace.
