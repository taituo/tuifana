# TUIFANA vs Grafana side-by-side comparison kit

This directory contains the reproducible harness for comparing TUIFANA renders
side by side against a real throwaway Grafana instance using **identical
recorded query responses and the identical time range**.

## Rules of honesty

- Both sides read the exact same recorded data and time window (`fromMs`..`toMs`).
- TUIFANA renders exact, unretouched terminal cell buffers via `tuifana render --dashboard FILE --frames FILE --format svg`.
- Grafana renders solo panel views (`/d-solo/<uid>/<slug>?...&kiosk`) without the Grafana logo, navigation chrome, or menus.
- The throwaway Grafana container binds strictly to `127.0.0.1:3300` and is never exposed externally.

## Workflows

### 1. Render TUIFANA SVGs locally (no containers needed)

```sh
./compare/render-tuifana.sh
```

Reads `examples/panel-atlas.json`, `examples/incident-room.json`, and the
deterministic recorded Grafana `/api/ds/query` fixtures under `compare/fixtures/`,
writing crisp SVGs to `compare/out/tuifana/`.

### 2. Full side-by-side capture against throwaway Grafana (reviewer / manual run)

Requires Docker (or Podman) and Python 3 with Playwright (`playwright` + Chromium)
for clean solo-panel PNG captures:

```sh
./compare/capture-grafana.sh
```

What `capture-grafana.sh` does:
1. Embeds the exact recorded frame data as Grafana TestData `csv_content` into
   throwaway copies of `examples/panel-atlas.json` and `examples/incident-room.json`
   using `compare/inject_testdata.py`.
2. Starts a throwaway Grafana container bound strictly to `127.0.0.1:3300` with
   the built-in TestData datasource (`grafana-testdata-datasource`) provisioned.
3. Queries Grafana's `/api/ds/query` endpoint for every panel over the exact
   fixed window and records the live wire responses under `compare/out/recorded/`.
4. Screenshots every panel on its own via Grafana's solo panel URL
   (`/d-solo/<uid>/<slug>?orgId=1&panelId=<id>&from=<from>&to=<to>&theme=dark&kiosk`)
   with zero Grafana chrome, saving PNGs to `compare/out/grafana/`.
5. Runs `tuifana render --dashboard ... --frames compare/out/recorded/... --panel <id> --format svg`
   using the exact responses recorded from Grafana, saving SVGs to `compare/out/tuifana/`.
6. Stops and removes the throwaway container on exit.
