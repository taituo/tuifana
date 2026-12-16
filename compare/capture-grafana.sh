#!/usr/bin/env bash
set -euo pipefail

# Opt-in side-by-side capture against a throwaway Grafana container bound strictly to 127.0.0.1:3300.
# Do NOT run in sandboxed CI; intended for reviewer / local visual comparison runs.
#
# Prerequisites:
#   - docker (with `docker compose`) or podman-compose
#   - python3 with playwright (`pip install playwright && playwright install chromium`)

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
CMP="$ROOT/compare"
OUT="$CMP/out"
PROV="$OUT/provisioned-dashboards"
REC="$OUT/recorded"
GRAF_OUT="$OUT/grafana"
TUI_OUT="$OUT/tuifana"
BASE_URL="http://127.0.0.1:3300"

mkdir -p "$PROV" "$REC" "$GRAF_OUT/panel-atlas" "$GRAF_OUT/incident-room" "$TUI_OUT/panel-atlas" "$TUI_OUT/incident-room"

# 1. Inject exact deterministic NordShop CSV datasets into throwaway dashboard copies.
python3 "$CMP/inject_testdata.py" \
  "$ROOT/examples/panel-atlas.json" \
  "$CMP/fixtures/panel-atlas.frames.json" \
  "$PROV/panel-atlas.json"

python3 "$CMP/inject_testdata.py" \
  "$ROOT/examples/incident-room.json" \
  "$CMP/fixtures/incident-room.frames.json" \
  "$PROV/incident-room.json"

cleanup() {
  docker compose -f "$CMP/docker-compose.yml" down --volumes --remove-orphans >/dev/null 2>&1 || true
}
trap cleanup EXIT

# 2. Launch throwaway Grafana strictly on 127.0.0.1:3300.
docker compose -f "$CMP/docker-compose.yml" up -d

echo "Waiting for throwaway Grafana at $BASE_URL ..."
for _ in $(seq 1 60); do
  if curl -fsS "$BASE_URL/api/health" >/dev/null 2>&1; then
    break
  fi
  sleep 1
done
curl -fsS "$BASE_URL/api/health" >/dev/null

# 3. Record live /api/ds/query responses from Grafana and screenshot each solo panel
#    via /d-solo/<uid>/<slug>?orgId=1&panelId=<id>&from=<from>&to=<to>&theme=dark&kiosk
#    (zero Grafana logo, sidebar, or menus).
python3 - "$BASE_URL" "$PROV" "$CMP/fixtures" "$REC" "$GRAF_OUT" <<'PY'
import json, sys, urllib.request
from pathlib import Path
from playwright.sync_api import sync_playwright

base_url, prov_dir, fix_dir, rec_dir, graf_out = sys.argv[1:6]

def walk(panels):
    for p in panels:
        yield p
        if isinstance(p.get("panels"), list):
            yield from walk(p["panels"])

with sync_playwright() as pw:
    browser = pw.chromium.launch(headless=True)
    page = browser.new_page(viewport={"width": 880, "height": 420}, device_scale_factor=2)

    for suite in ("panel-atlas", "incident-room"):
        dash = json.loads((Path(prov_dir) / f"{suite}.json").read_text(encoding="utf-8"))
        fixture = json.loads((Path(fix_dir) / f"{suite}.frames.json").read_text(encoding="utf-8"))
        tr = fixture["timeRange"]
        from_ms, to_ms = int(tr["fromMs"]), int(tr["toMs"])
        uid = dash["uid"]

        recorded_bundle = {
            "dashboardUid": uid,
            "timeRange": {"fromMs": from_ms, "toMs": to_ms},
            "annotations": fixture.get("annotations", []),
            "panels": {},
        }

        for p in walk(dash.get("panels", [])):
            ptype = p.get("type", "")
            if ptype == "row":
                continue
            pid = int(p["id"])
            targets = p.get("targets", [])
            if targets:
                payload = json.dumps({
                    "queries": [
                        {
                            "refId": t.get("refId", "A"),
                            "datasource": t.get("datasource", {"type": "grafana-testdata-datasource", "uid": "testdata"}),
                            "scenarioId": t.get("scenarioId", "csv_content"),
                            "csvContent": t.get("csvContent", ""),
                            "intervalMs": 15000,
                            "maxDataPoints": 300,
                        }
                        for t in targets
                    ],
                    "from": str(from_ms),
                    "to": str(to_ms),
                }).encode("utf-8")
                req = urllib.request.Request(
                    f"{base_url}/api/ds/query",
                    data=payload,
                    headers={"Content-Type": "application/json"},
                    method="POST",
                )
                with urllib.request.urlopen(req, timeout=15) as resp:
                    recorded_bundle["panels"][str(pid)] = json.loads(resp.read().decode("utf-8"))

            solo_url = (
                f"{base_url}/d-solo/{uid}/{suite}"
                f"?orgId=1&panelId={pid}&from={from_ms}&to={to_ms}&theme=dark&kiosk"
            )
            page.goto(solo_url, wait_until="networkidle")
            page.wait_for_timeout(1200)
            png_path = Path(graf_out) / suite / f"panel-{pid}-{ptype}.png"
            page.screenshot(path=str(png_path))

        (Path(rec_dir) / f"{suite}.recorded.json").write_text(
            json.dumps(recorded_bundle, indent=2) + "\n", encoding="utf-8"
        )

    browser.close()
PY

# 4. Render TUIFANA SVGs from the exact responses recorded from Grafana over the same window.
cargo build --manifest-path "$ROOT/Cargo.toml" --quiet
BIN="$ROOT/target/debug/tuifana"

for suite in panel-atlas incident-room; do
  python3 - "$ROOT/examples/${suite}.json" <<'PY' | while IFS=$'\t' read -r pid ptype width height; do
import json, sys
dash = json.load(open(sys.argv[1], encoding="utf-8"))
def walk(panels):
    for p in panels:
        yield p
        if isinstance(p.get("panels"), list):
            yield from walk(p["panels"])
for p in walk(dash.get("panels", [])):
    t = p.get("type", "")
    if t == "row":
        continue
    w = 80 if p.get("gridPos", {}).get("w", 12) >= 14 else 68
    h = 18 if t in ("timeseries", "geomap") else 14
    print(f"{p['id']}\t{t}\t{w}\t{h}")
PY
    "$BIN" render \
      --dashboard "$ROOT/examples/${suite}.json" \
      --frames "$REC/${suite}.recorded.json" \
      --panel "$pid" \
      --width "$width" \
      --height "$height" \
      --theme kaamos \
      --format svg \
      > "$TUI_OUT/${suite}/panel-${pid}-${ptype}.svg"
  done
done

echo "Side-by-side capture complete:"
echo "  Grafana solo PNGs:  $GRAF_OUT"
echo "  Recorded responses: $REC"
echo "  TUIFANA exact SVGs: $TUI_OUT"
