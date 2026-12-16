#!/usr/bin/env python3
"""Inject recorded Grafana wire frames into throwaway dashboard copies as TestData csv_content.

Ensures the throwaway Grafana instance and TUIFANA render the exact same data values
and timestamps over the identical fixed time range.
"""

from __future__ import annotations

import csv
import datetime as dt
import io
import json
import sys
from pathlib import Path


def frame_to_csv(frame: dict) -> str:
    fields = frame.get("schema", {}).get("fields", [])
    values = frame.get("data", {}).get("values", [])
    if not fields:
        return ""

    row_count = max((len(col) for col in values), default=0)
    buf = io.StringIO()
    writer = csv.writer(buf, lineterminator="\n")
    writer.writerow([f.get("name", f"col{i}") for i, f in enumerate(fields)])

    for r in range(row_count):
        row = []
        for c, f in enumerate(fields):
            col = values[c] if c < len(values) else []
            v = col[r] if r < len(col) else None
            if v is None:
                row.append("")
            elif f.get("type") == "time" and isinstance(v, (int, float)):
                ts = dt.datetime.fromtimestamp(v / 1000.0, tz=dt.timezone.utc)
                row.append(ts.strftime("%Y-%m-%dT%H:%M:%SZ"))
            else:
                row.append(str(v))
        writer.writerow(row)
    return buf.getvalue()


def iter_panels(panels: list[dict]):
    for p in panels:
        yield p
        nested = p.get("panels")
        if isinstance(nested, list):
            yield from iter_panels(nested)


def inject_dashboard(dashboard_path: Path, frames_path: Path, out_path: Path) -> None:
    dash = json.loads(dashboard_path.read_text(encoding="utf-8"))
    bundle = json.loads(frames_path.read_text(encoding="utf-8"))

    tr = bundle.get("timeRange")
    if tr:
        from_iso = dt.datetime.fromtimestamp(tr["fromMs"] / 1000.0, tz=dt.timezone.utc).strftime(
            "%Y-%m-%dT%H:%M:%SZ"
        )
        to_iso = dt.datetime.fromtimestamp(tr["toMs"] / 1000.0, tz=dt.timezone.utc).strftime(
            "%Y-%m-%dT%H:%M:%SZ"
        )
        dash["time"] = {"from": from_iso, "to": to_iso}

    panels_data = bundle.get("panels", {})
    for panel in iter_panels(dash.get("panels", [])):
        if panel.get("type") == "row":
            panel["collapsed"] = False
            continue
        pid = str(panel.get("id", ""))
        rec = panels_data.get(pid)
        if not rec:
            continue
        results = rec.get("results", {})
        first_frame = None
        for res in results.values():
            frames = res.get("frames", [])
            if frames:
                first_frame = frames[0]
                break
        if first_frame is None:
            continue
        csv_text = frame_to_csv(first_frame)
        panel["datasource"] = {"type": "grafana-testdata-datasource", "uid": "testdata"}
        panel["targets"] = [
            {
                "refId": "A",
                "datasource": {"type": "grafana-testdata-datasource", "uid": "testdata"},
                "scenarioId": "csv_content",
                "csvContent": csv_text,
            }
        ]

    out_path.parent.mkdir(parents=True, exist_ok=True)
    out_path.write_text(json.dumps(dash, indent=2) + "\n", encoding="utf-8")


def main() -> int:
    if len(sys.argv) != 4:
        print(
            "usage: inject_testdata.py <dashboard.json> <frames.json> <out.json>",
            file=sys.stderr,
        )
        return 2
    inject_dashboard(Path(sys.argv[1]), Path(sys.argv[2]), Path(sys.argv[3]))
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
