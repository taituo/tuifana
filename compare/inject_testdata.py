#!/usr/bin/env python3
"""Inject recorded Grafana wire frames into throwaway dashboard copies as TestData queries.

Ensures the throwaway Grafana instance and TUIFANA render the exact same data values
and timestamps over the identical fixed time range:
- Hoists panels inside collapsed rows to top level so `/d-solo/` can capture them.
- Uses TestData `raw_frame` with nested sparkline DataFrames for tables with sparkline
  columns so Grafana renders real sparklines instead of "no data".
- Keeps built-in `-- Grafana --` annotations so TestData does not emit periodic dummy lines.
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


def sparkline_field_names(panel: dict) -> set[str]:
    names: set[str] = set()
    overrides = panel.get("fieldConfig", {}).get("overrides", [])
    for ov in overrides:
        matcher = ov.get("matcher", {})
        if matcher.get("id") != "byName":
            continue
        col_name = matcher.get("options")
        if not isinstance(col_name, str):
            continue
        for prop in ov.get("properties", []):
            if prop.get("id") == "custom.cellOptions":
                val = prop.get("value", {})
                if isinstance(val, dict) and val.get("type") == "sparkline":
                    names.add(col_name)
    return names


def convert_frame_for_sparklines(frame: dict, spark_cols: set[str]) -> dict:
    """Convert comma-separated sparkline strings into nested Grafana DataFrames (`type: other`)."""
    schema_fields = frame.get("schema", {}).get("fields", [])
    raw_values = frame.get("data", {}).get("values", [])
    new_fields = []
    new_values = []

    for idx, f in enumerate(schema_fields):
        col = raw_values[idx] if idx < len(raw_values) else []
        fname = f.get("name", f"col{idx}")
        if fname in spark_cols:
            new_fields.append({"name": fname, "type": "other"})
            converted_col = []
            for cell in col:
                nums = []
                if isinstance(cell, str):
                    for part in cell.split(","):
                        part = part.strip()
                        if part:
                            try:
                                nums.append(float(part))
                            except ValueError:
                                pass
                if nums:
                    converted_col.append(
                        {
                            "fields": [
                                {"name": "y", "type": "number", "values": nums},
                            ]
                        }
                    )
                else:
                    converted_col.append(None)
            new_values.append(converted_col)
        else:
            new_fields.append(f)
            new_values.append(col)

    return {
        "schema": {
            "name": frame.get("schema", {}).get("name", ""),
            "fields": new_fields,
        },
        "data": {"values": new_values},
    }


def hoist_collapsed_row_panels(panels: list[dict]) -> list[dict]:
    """Hoist panels nested inside collapsed rows to top level for `/d-solo/` capture."""
    flat: list[dict] = []
    for p in panels:
        if p.get("type") == "row":
            nested = p.get("panels")
            p["collapsed"] = False
            p["panels"] = []
            flat.append(p)
            if isinstance(nested, list):
                flat.extend(hoist_collapsed_row_panels(nested))
        else:
            flat.append(p)
    return flat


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

    # Use Grafana's built-in dashboard annotations store so TestData never injects periodic
    # synthetic annotations; capture-grafana.sh posts the exact recorded deploy annotations.
    dash["annotations"] = {
        "list": [
            {
                "builtIn": 1,
                "datasource": {"type": "grafana", "uid": "-- Grafana --"},
                "enable": True,
                "hide": False,
                "iconColor": "rgba(255, 138, 91, 1)",
                "name": "Deploys",
                "type": "dashboard",
            }
        ]
    }

    dash["panels"] = hoist_collapsed_row_panels(dash.get("panels", []))

    panels_data = bundle.get("panels", {})
    for panel in dash["panels"]:
        if panel.get("type") == "row":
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

        panel["datasource"] = {"type": "grafana-testdata-datasource", "uid": "testdata"}
        spark_cols = sparkline_field_names(panel)
        if panel.get("type") == "table" and spark_cols:
            raw_frame = convert_frame_for_sparklines(first_frame, spark_cols)
            panel["targets"] = [
                {
                    "refId": "A",
                    "datasource": {"type": "grafana-testdata-datasource", "uid": "testdata"},
                    "scenarioId": "raw_frame",
                    "rawFrameContent": json.dumps([raw_frame]),
                }
            ]
        else:
            csv_text = frame_to_csv(first_frame)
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
