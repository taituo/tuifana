#!/usr/bin/env bash
set -euo pipefail

# Local no-container comparison renderer: renders every panel from examples/panel-atlas.json
# and examples/incident-room.json using the recorded Grafana /api/ds/query fixtures under
# compare/fixtures/ into unretouched SVGs under compare/out/tuifana/.

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
OUT_DIR="${1:-$ROOT/compare/out/tuifana}"
mkdir -p "$OUT_DIR/panel-atlas" "$OUT_DIR/incident-room"

cargo build --manifest-path "$ROOT/Cargo.toml" --quiet
BIN="$ROOT/target/debug/tuifana"

render_suite() {
  local name="$1"
  local dash="$2"
  local frames="$3"
  local target_dir="$OUT_DIR/$name"
  mkdir -p "$target_dir"

  python3 - "$dash" <<'PY' | while IFS=$'\t' read -r pid ptype width height; do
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
    local svg_path="$target_dir/panel-${pid}-${ptype}.svg"
    "$BIN" render \
      --dashboard "$dash" \
      --frames "$frames" \
      --panel "$pid" \
      --width "$width" \
      --height "$height" \
      --theme kaamos \
      --format svg \
      > "$svg_path"
  done
}

render_suite "panel-atlas" "$ROOT/examples/panel-atlas.json" "$ROOT/compare/fixtures/panel-atlas.frames.json"
render_suite "incident-room" "$ROOT/examples/incident-room.json" "$ROOT/compare/fixtures/incident-room.frames.json"

echo "Rendered TUIFANA comparison SVGs into $OUT_DIR"
