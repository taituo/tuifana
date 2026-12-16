#!/usr/bin/env bash
set -euo pipefail

# Opt-in side-by-side capture against a throwaway Grafana container bound strictly to 127.0.0.1:3300.
# Do NOT run in sandboxed CI; intended for reviewer / local visual comparison runs.
#
# Supports plain `podman`, `docker compose`, or plain `docker`, and accepts a custom Chromium path:
#   ./compare/capture-grafana.sh [--browser /path/to/chromium]
#   BROWSER_PATH=/usr/bin/chromium ./compare/capture-grafana.sh
#
# Prerequisites:
#   - podman or docker
#   - python3 with playwright (`pip install playwright`)

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
CMP="$ROOT/compare"
OUT="$CMP/out"
PROV="$OUT/provisioned-dashboards"
REC="$OUT/recorded"
GRAF_OUT="$OUT/grafana"
TUI_OUT="$OUT/tuifana"
BASE_URL="http://127.0.0.1:3300"
CONTAINER_NAME="tuifana-compare-grafana"
GRAFANA_IMAGE="${GRAFANA_IMAGE:-docker.io/grafana/grafana:11.4.0}"
BROWSER_PATH="${BROWSER_PATH:-}"

while [[ $# -gt 0 ]]; do
  case "$1" in
    --browser)
      if [[ $# -lt 2 ]]; then
        echo "error: --browser requires a path argument" >&2
        exit 2
      fi
      BROWSER_PATH="$2"
      shift 2
      ;;
    --browser=*)
      BROWSER_PATH="${1#*=}"
      shift
      ;;
    -h|--help)
      echo "usage: $0 [--browser /path/to/chromium]"
      exit 0
      ;;
    *)
      echo "error: unknown argument '$1'" >&2
      exit 2
      ;;
  esac
done

mkdir -p "$PROV" "$REC" "$GRAF_OUT/panel-atlas" "$GRAF_OUT/incident-room" "$TUI_OUT/panel-atlas" "$TUI_OUT/incident-room"

# 1. Inject exact deterministic NordShop datasets into throwaway dashboard copies.
python3 "$CMP/inject_testdata.py" \
  "$ROOT/examples/panel-atlas.json" \
  "$CMP/fixtures/panel-atlas.frames.json" \
  "$PROV/panel-atlas.json"

python3 "$CMP/inject_testdata.py" \
  "$ROOT/examples/incident-room.json" \
  "$CMP/fixtures/incident-room.frames.json" \
  "$PROV/incident-room.json"

# Choose container runtime: respect CONTAINER_ENGINE if set, otherwise prefer plain podman,
# then docker compose, then plain docker.
RUNTIME="${CONTAINER_ENGINE:-}"
if [[ -z "$RUNTIME" ]]; then
  if command -v podman >/dev/null 2>&1; then
    RUNTIME="podman"
  elif command -v docker >/dev/null 2>&1 && docker compose version >/dev/null 2>&1; then
    RUNTIME="docker-compose"
  elif command -v docker >/dev/null 2>&1; then
    RUNTIME="docker"
  else
    echo "error: neither podman nor docker found in PATH" >&2
    exit 1
  fi
fi

cleanup() {
  case "$RUNTIME" in
    docker-compose)
      docker compose -f "$CMP/docker-compose.yml" down --volumes --remove-orphans >/dev/null 2>&1 || true
      ;;
    podman)
      podman rm -f "$CONTAINER_NAME" >/dev/null 2>&1 || true
      ;;
    docker)
      docker rm -f "$CONTAINER_NAME" >/dev/null 2>&1 || true
      ;;
  esac
}
trap cleanup EXIT

# 2. Launch throwaway Grafana strictly on 127.0.0.1:3300.
case "$RUNTIME" in
  docker-compose)
    docker compose -f "$CMP/docker-compose.yml" up -d
    ;;
  podman|docker)
    "$RUNTIME" rm -f "$CONTAINER_NAME" >/dev/null 2>&1 || true
    "$RUNTIME" run -d --rm \
      --name "$CONTAINER_NAME" \
      -p 127.0.0.1:3300:3000 \
      -e GF_AUTH_ANONYMOUS_ENABLED=true \
      -e GF_AUTH_ANONYMOUS_ORG_ROLE=Admin \
      -e GF_AUTH_DISABLE_LOGIN_FORM=true \
      -e GF_USERS_DEFAULT_THEME=dark \
      -e GF_ANALYTICS_REPORTING_ENABLED=false \
      -e GF_ANALYTICS_CHECK_FOR_UPDATES=false \
      -e GF_ANALYTICS_CHECK_FOR_PLUGIN_UPDATES=false \
      -e GF_NEWS_NEWS_FEED_ENABLED=false \
      -e GF_PLUGINS_ENABLE_ALPHA=false \
      -e GF_SNAPSHOTS_EXTERNAL_ENABLED=false \
      -v "$CMP/provision/datasources:/etc/grafana/provisioning/datasources:ro,Z" \
      -v "$CMP/provision/dashboards:/etc/grafana/provisioning/dashboards:ro,Z" \
      -v "$PROV:/var/lib/grafana/dashboards:ro,Z" \
      "$GRAFANA_IMAGE" >/dev/null
    ;;
  *)
    echo "error: unsupported CONTAINER_ENGINE '$RUNTIME' (use podman, docker, or docker-compose)" >&2
    exit 2
    ;;
esac

echo "Waiting for throwaway Grafana ($RUNTIME) at $BASE_URL ..."
for _ in $(seq 1 60); do
  if curl -fsS "$BASE_URL/api/health" >/dev/null 2>&1; then
    break
  fi
  sleep 1
done
curl -fsS "$BASE_URL/api/health" >/dev/null

# 3. Post real deploy/rollback annotations, record live /api/ds/query responses from Grafana,
#    and screenshot each solo panel via /d-solo/<uid>/<slug>?...&theme=dark&kiosk
#    (zero Grafana logo, sidebar, or menus).
python3 - "$BASE_URL" "$PROV" "$CMP/fixtures" "$REC" "$GRAF_OUT" "$BROWSER_PATH" <<'PY'
import json, sys, urllib.request
from pathlib import Path
from playwright.sync_api import sync_playwright

base_url, prov_dir, fix_dir, rec_dir, graf_out, browser_path = sys.argv[1:7]

def post_json(url, obj):
    req = urllib.request.Request(
        url,
        data=json.dumps(obj).encode("utf-8"),
        headers={"Content-Type": "application/json"},
        method="POST",
    )
    with urllib.request.urlopen(req, timeout=15) as resp:
        return json.loads(resp.read().decode("utf-8"))

def walk(panels):
    for p in panels:
        yield p
        if isinstance(p.get("panels"), list):
            yield from walk(p["panels"])

launch_kwargs = {"headless": True}
if browser_path:
    launch_kwargs["executable_path"] = browser_path

with sync_playwright() as pw:
    browser = pw.chromium.launch(**launch_kwargs)
    page = browser.new_page(viewport={"width": 880, "height": 420}, device_scale_factor=2)

    for suite in ("panel-atlas", "incident-room"):
        dash = json.loads((Path(prov_dir) / f"{suite}.json").read_text(encoding="utf-8"))
        fixture = json.loads((Path(fix_dir) / f"{suite}.frames.json").read_text(encoding="utf-8"))
        tr = fixture["timeRange"]
        from_ms, to_ms = int(tr["fromMs"]), int(tr["toMs"])
        uid = dash["uid"]

        # Create exact deploy/rollback annotations on this dashboard in Grafana.
        for ann in fixture.get("annotations", []):
            try:
                post_json(
                    f"{base_url}/api/annotations",
                    {
                        "dashboardUID": uid,
                        "time": int(ann["time_ms"]),
                        "tags": ann.get("tags", ["deploy"]),
                        "text": ann.get("text", "deploy"),
                    },
                )
            except Exception as exc:
                print(f"warning: annotation post failed for {suite}: {exc}", file=sys.stderr)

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
                queries = []
                for t in targets:
                    q = {
                        "refId": t.get("refId", "A"),
                        "datasource": t.get("datasource", {"type": "grafana-testdata-datasource", "uid": "testdata"}),
                        "scenarioId": t.get("scenarioId", "csv_content"),
                        "intervalMs": 15000,
                        "maxDataPoints": 300,
                    }
                    if "csvContent" in t:
                        q["csvContent"] = t["csvContent"]
                    if "rawFrameContent" in t:
                        q["rawFrameContent"] = t["rawFrameContent"]
                    queries.append(q)
                if any(t.get("scenarioId") == "raw_frame" for t in targets):
                    # raw_frame is resolved in Grafana's browser code, so its server cannot answer it.
                    # Both sides then use the same fixture frames.
                    recorded_bundle["panels"][str(pid)] = fixture["panels"][str(pid)]
                else:
                    recorded_bundle["panels"][str(pid)] = post_json(
                        f"{base_url}/api/ds/query",
                        {"queries": queries, "from": str(from_ms), "to": str(to_ms)},
                    )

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
