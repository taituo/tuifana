//! Grafana `/api/ds/query` wire-format frame decoder, encoder, recorded bundle loader,
//! and RFC-4180 CSV exporter for Grafana TestData `csv_content`.
//!
//! Pure, no IO, no clock reads.

use crate::frame::{DataFrame, Field, FieldValues, FrameMeta, FrameNotice};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use tuifana_model::{Annotation, FieldConfig, TimeRange, UtcDateTime, parse_iso8601_utc};

/// Recorded query responses for either a single panel or a whole dashboard, with
/// optional recorded time range and annotations so replay matches the exact capture.
#[derive(Debug, Clone, Default)]
pub struct RecordedFrames {
    pub time_range: Option<TimeRange>,
    pub annotations: Vec<Annotation>,
    /// Per-panel frames keyed by numeric panel id (when loaded from a multi-panel bundle).
    pub by_panel: BTreeMap<u32, Vec<DataFrame>>,
    /// Default frames when loaded from a single-panel `/api/ds/query` response or frame list.
    pub single: Vec<DataFrame>,
}

impl RecordedFrames {
    /// Resolve recorded frames for `panel_id`, falling back to `single` if not a multi-panel bundle.
    #[must_use]
    pub fn frames_for_panel(&self, panel_id: u32) -> Vec<DataFrame> {
        if let Some(f) = self.by_panel.get(&panel_id) {
            return f.clone();
        }
        self.single.clone()
    }
}

/// Parse recorded frames JSON in any of three supported shapes:
/// 1. Multi-panel recorded bundle: `{ "timeRange": { "fromMs", "toMs" }, "panels": { "1": <ds_query_or_frames> } }`
/// 2. Real Grafana `/api/ds/query` response: `{ "results": { "A": { "frames": [ { "schema": ..., "data": ... } ] } } }`
/// 3. Direct array of `tuifana_frame::DataFrame` or Grafana wire frames.
pub fn parse_recorded_frames_json(raw: &str) -> Result<RecordedFrames, String> {
    let val: Value =
        serde_json::from_str(raw).map_err(|e| format!("invalid recorded frames JSON: {e}"))?;
    parse_recorded_frames_value(&val)
}

/// Parse recorded frames from an already-parsed JSON `Value`.
pub fn parse_recorded_frames_value(val: &Value) -> Result<RecordedFrames, String> {
    let mut out = RecordedFrames::default();

    if let Some(tr) = val.get("timeRange").or_else(|| val.get("time_range"))
        && let (Some(from_ms), Some(to_ms)) = (
            tr.get("fromMs")
                .or_else(|| tr.get("from_ms"))
                .and_then(Value::as_i64),
            tr.get("toMs")
                .or_else(|| tr.get("to_ms"))
                .and_then(Value::as_i64),
        )
    {
        out.time_range = Some(TimeRange::new(from_ms, to_ms));
    }

    if let Some(anns) = val.get("annotations").and_then(Value::as_array) {
        for a in anns {
            if let Ok(parsed) = serde_json::from_value::<Annotation>(a.clone()) {
                out.annotations.push(parsed);
            }
        }
    }

    if let Some(panels_obj) = val.get("panels").and_then(Value::as_object) {
        for (k, v) in panels_obj {
            let pid = k
                .parse::<u32>()
                .map_err(|_| format!("invalid panel id key '{k}' in recorded frames"))?;
            let frames = parse_grafana_frames_any(v)?;
            out.by_panel.insert(pid, frames);
        }
        return Ok(out);
    }

    out.single = parse_grafana_frames_any(val)?;
    Ok(out)
}

/// Parse a Grafana `/api/ds/query` JSON response, a single Grafana wire frame, or
/// an array of `DataFrame`s into `Vec<DataFrame>`.
pub fn parse_grafana_frames_any(val: &Value) -> Result<Vec<DataFrame>, String> {
    if let Some(results) = val.get("results").and_then(Value::as_object) {
        let mut all = Vec::new();
        for (ref_id, res) in results {
            if let Some(err) = res.get("error").and_then(Value::as_str)
                && !err.is_empty()
            {
                return Err(format!("query refId '{ref_id}' returned error: {err}"));
            }
            if let Some(frames) = res.get("frames").and_then(Value::as_array) {
                for f in frames {
                    let mut df = parse_single_grafana_frame(f)?;
                    if df.ref_id.is_none() {
                        df.ref_id = Some(ref_id.clone());
                    }
                    all.push(df);
                }
            }
        }
        return Ok(all);
    }

    if val.get("schema").is_some() && val.get("data").is_some() {
        return Ok(vec![parse_single_grafana_frame(val)?]);
    }

    if let Some(arr) = val.as_array() {
        if arr.is_empty() {
            return Ok(Vec::new());
        }
        if arr
            .first()
            .is_some_and(|first| first.get("schema").is_some() && first.get("data").is_some())
        {
            let mut out = Vec::with_capacity(arr.len());
            for item in arr {
                out.push(parse_single_grafana_frame(item)?);
            }
            return Ok(out);
        }
        if let Ok(dfs) = serde_json::from_value::<Vec<DataFrame>>(val.clone()) {
            return Ok(dfs);
        }
    }

    if let Some(frames) = val.get("frames").and_then(Value::as_array) {
        let mut out = Vec::with_capacity(frames.len());
        for item in frames {
            out.push(parse_single_grafana_frame(item)?);
        }
        return Ok(out);
    }

    Err("unrecognized frames JSON shape (expected Grafana /api/ds/query results, frames array, or panel bundle)".to_owned())
}

/// Decode one Grafana wire data frame (`{ "schema": {...}, "data": { "values": [...] } }`).
pub fn parse_single_grafana_frame(val: &Value) -> Result<DataFrame, String> {
    let schema = val
        .get("schema")
        .ok_or_else(|| "grafana frame missing 'schema'".to_owned())?;
    let data = val
        .get("data")
        .ok_or_else(|| "grafana frame missing 'data'".to_owned())?;
    let schema_fields = schema
        .get("fields")
        .and_then(Value::as_array)
        .ok_or_else(|| "grafana frame schema missing 'fields' array".to_owned())?;
    let col_values = data
        .get("values")
        .and_then(Value::as_array)
        .ok_or_else(|| "grafana frame data missing 'values' array".to_owned())?;

    let name = schema
        .get("name")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);
    let ref_id = schema
        .get("refId")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);

    let mut meta = FrameMeta::default();
    if let Some(m) = schema.get("meta") {
        meta.executed_query = m
            .get("executedQueryString")
            .and_then(Value::as_str)
            .map(str::to_owned);
        meta.preferred_viz = m
            .get("preferredVisualisationType")
            .and_then(Value::as_str)
            .map(str::to_owned);
        if let Some(notices) = m.get("notices").and_then(Value::as_array) {
            for n in notices {
                if let Some(text) = n.get("text").and_then(Value::as_str) {
                    meta.notices.push(FrameNotice {
                        severity: n
                            .get("severity")
                            .and_then(Value::as_str)
                            .unwrap_or("info")
                            .to_owned(),
                        text: text.to_owned(),
                    });
                }
            }
        }
    }

    let mut fields = Vec::with_capacity(schema_fields.len());
    for (idx, sf) in schema_fields.iter().enumerate() {
        let fname = sf
            .get("name")
            .and_then(Value::as_str)
            .unwrap_or("value")
            .to_owned();
        let ftype = sf.get("type").and_then(Value::as_str).unwrap_or("number");
        let mut labels = BTreeMap::new();
        if let Some(lobj) = sf.get("labels").and_then(Value::as_object) {
            for (lk, lv) in lobj {
                if let Some(s) = lv.as_str() {
                    labels.insert(lk.clone(), s.to_owned());
                } else {
                    labels.insert(lk.clone(), lv.to_string());
                }
            }
        }
        let config = sf
            .get("config")
            .and_then(|c| serde_json::from_value::<FieldConfig>(c.clone()).ok());

        let raw_col = col_values
            .get(idx)
            .and_then(Value::as_array)
            .map(Vec::as_slice)
            .unwrap_or(&[]);

        let values = match ftype {
            "time" => {
                let mut vec = Vec::with_capacity(raw_col.len());
                for item in raw_col {
                    let ts = if let Some(ms) = item.as_i64() {
                        Some(ms)
                    } else if let Some(f) = item.as_f64() {
                        Some(f.round() as i64)
                    } else if let Some(s) = item.as_str() {
                        parse_iso8601_utc(s)
                    } else {
                        None
                    };
                    vec.push(ts);
                }
                FieldValues::Time(vec)
            }
            "string" => {
                let mut vec = Vec::with_capacity(raw_col.len());
                for item in raw_col {
                    let s = if item.is_null() {
                        None
                    } else if let Some(st) = item.as_str() {
                        Some(st.to_owned())
                    } else {
                        Some(item.to_string())
                    };
                    vec.push(s);
                }
                FieldValues::String(vec)
            }
            "boolean" => {
                let mut vec = Vec::with_capacity(raw_col.len());
                for item in raw_col {
                    vec.push(item.as_bool());
                }
                FieldValues::Boolean(vec)
            }
            "frame" | "other" => {
                let mut vec = Vec::with_capacity(raw_col.len());
                for item in raw_col {
                    let s = extract_sparkline_or_text(item);
                    vec.push(s);
                }
                FieldValues::String(vec)
            }
            _ => {
                let mut vec = Vec::with_capacity(raw_col.len());
                for item in raw_col {
                    let n = if let Some(f) = item.as_f64() {
                        Some(f)
                    } else if let Some(s) = item.as_str() {
                        s.parse::<f64>().ok()
                    } else {
                        None
                    };
                    vec.push(n);
                }
                FieldValues::Number(vec)
            }
        };

        fields.push(Field {
            name: fname,
            labels,
            config,
            values,
        });
    }

    Ok(DataFrame {
        name,
        ref_id,
        fields,
        meta,
    })
}

/// Extract comma-separated numeric values from a nested Grafana sparkline DataFrame
/// (`{ "fields": [{ "values": [...] }] }` or `{ "data": { "values": [[...]] } }`) or
/// JSON numeric array, falling back to stringified JSON for other structured values.
fn extract_sparkline_or_text(item: &Value) -> Option<String> {
    if item.is_null() {
        return None;
    }
    if let Some(st) = item.as_str() {
        return Some(st.to_owned());
    }
    if let Some(arr) = item.as_array()
        && let Some(csv) = join_number_array(arr)
    {
        return Some(csv);
    }
    // Grafana frontend DataFrame shape: `{ "fields": [{ "type": "number", "values": [...] }] }`
    if let Some(fields) = item.get("fields").and_then(Value::as_array) {
        for f in fields {
            if f.get("type").and_then(Value::as_str) != Some("time")
                && let Some(vals) = f.get("values").and_then(Value::as_array)
                && let Some(csv) = join_number_array(vals)
            {
                return Some(csv);
            }
        }
    }
    // Wire DataFrame shape: `{ "data": { "values": [[...]] } }`
    if let Some(cols) = item
        .get("data")
        .and_then(|d| d.get("values"))
        .and_then(Value::as_array)
    {
        for col in cols {
            if let Some(arr) = col.as_array()
                && let Some(csv) = join_number_array(arr)
            {
                return Some(csv);
            }
        }
    }
    Some(item.to_string())
}

fn join_number_array(arr: &[Value]) -> Option<String> {
    let mut parts = Vec::with_capacity(arr.len());
    let mut num_count = 0usize;
    for v in arr {
        if let Some(n) = v.as_f64().filter(|x| x.is_finite()) {
            parts.push(format!("{n}"));
            num_count += 1;
        }
    }
    if num_count >= 2 {
        Some(parts.join(","))
    } else {
        None
    }
}

/// Encode `DataFrame`s into Grafana's exact `/api/ds/query` JSON wire format.
#[must_use]
pub fn encode_grafana_ds_query_response(frames: &[DataFrame]) -> Value {
    let mut results = serde_json::Map::new();
    let mut grouped: BTreeMap<String, Vec<Value>> = BTreeMap::new();

    for df in frames {
        let ref_id = df.ref_id.clone().unwrap_or_else(|| "A".to_owned());
        grouped
            .entry(ref_id)
            .or_default()
            .push(encode_single_grafana_frame(df));
    }

    for (ref_id, frame_vals) in grouped {
        results.insert(
            ref_id,
            json!({
                "status": 200,
                "frames": frame_vals
            }),
        );
    }

    json!({ "results": results })
}

/// Encode one `DataFrame` into Grafana's `{ "schema": ..., "data": ... }` wire object.
#[must_use]
pub fn encode_single_grafana_frame(df: &DataFrame) -> Value {
    let mut schema_fields = Vec::with_capacity(df.fields.len());
    let mut values_cols = Vec::with_capacity(df.fields.len());

    for f in &df.fields {
        let mut fobj = serde_json::Map::new();
        fobj.insert("name".to_owned(), Value::String(f.name.clone()));
        fobj.insert(
            "type".to_owned(),
            Value::String(f.kind().as_grafana_type().to_owned()),
        );
        if !f.labels.is_empty() {
            let lmap: serde_json::Map<String, Value> = f
                .labels
                .iter()
                .map(|(k, v)| (k.clone(), Value::String(v.clone())))
                .collect();
            fobj.insert("labels".to_owned(), Value::Object(lmap));
        }
        if let Some(ref cfg) = f.config
            && let Ok(cv) = serde_json::to_value(cfg)
        {
            fobj.insert("config".to_owned(), cv);
        }
        schema_fields.push(Value::Object(fobj));

        let col_json: Vec<Value> = match &f.values {
            FieldValues::Time(vs) => vs
                .iter()
                .map(|opt| opt.map_or(Value::Null, |t| Value::Number(t.into())))
                .collect(),
            FieldValues::Number(vs) => vs
                .iter()
                .map(|opt| {
                    opt.and_then(serde_json::Number::from_f64)
                        .map_or(Value::Null, Value::Number)
                })
                .collect(),
            FieldValues::String(vs) => vs
                .iter()
                .map(|opt| {
                    opt.as_ref()
                        .map_or(Value::Null, |s| Value::String(s.clone()))
                })
                .collect(),
            FieldValues::Boolean(vs) => vs
                .iter()
                .map(|opt| opt.map_or(Value::Null, Value::Bool))
                .collect(),
        };
        values_cols.push(Value::Array(col_json));
    }

    let mut schema = serde_json::Map::new();
    if let Some(ref n) = df.name {
        schema.insert("name".to_owned(), Value::String(n.clone()));
    }
    if let Some(ref r) = df.ref_id {
        schema.insert("refId".to_owned(), Value::String(r.clone()));
    }
    if df.meta.executed_query.is_some() || !df.meta.notices.is_empty() {
        let mut meta = serde_json::Map::new();
        if let Some(ref q) = df.meta.executed_query {
            meta.insert("executedQueryString".to_owned(), Value::String(q.clone()));
        }
        schema.insert("meta".to_owned(), Value::Object(meta));
    }
    schema.insert("fields".to_owned(), Value::Array(schema_fields));

    json!({
        "schema": Value::Object(schema),
        "data": { "values": Value::Array(values_cols) }
    })
}

/// Serialize a `DataFrame` to clean RFC-4180 CSV (ISO-8601 UTC timestamps for `Time` columns),
/// suitable for Grafana's built-in `grafana-testdata-datasource` `csv_content` scenario.
#[must_use]
pub fn dataframe_to_csv(df: &DataFrame) -> String {
    let mut out = String::new();
    for (ci, f) in df.fields.iter().enumerate() {
        if ci > 0 {
            out.push(',');
        }
        push_csv_cell(&mut out, &f.name);
    }
    out.push('\n');

    let rows = df.row_count();
    for r in 0..rows {
        for (ci, f) in df.fields.iter().enumerate() {
            if ci > 0 {
                out.push(',');
            }
            match &f.values {
                FieldValues::Time(vs) => {
                    if let Some(Some(ms)) = vs.get(r) {
                        out.push_str(&UtcDateTime::from_epoch_ms(*ms).format_iso_seconds());
                    }
                }
                FieldValues::Number(vs) => {
                    if let Some(Some(v)) = vs.get(r)
                        && v.is_finite()
                    {
                        out.push_str(&format!("{v}"));
                    }
                }
                FieldValues::String(vs) => {
                    if let Some(Some(s)) = vs.get(r) {
                        push_csv_cell(&mut out, s);
                    }
                }
                FieldValues::Boolean(vs) => {
                    if let Some(Some(b)) = vs.get(r) {
                        out.push_str(if *b { "true" } else { "false" });
                    }
                }
            }
        }
        out.push('\n');
    }
    out
}

fn push_csv_cell(out: &mut String, s: &str) {
    if s.contains([',', '"', '\n', '\r']) {
        out.push('"');
        for ch in s.chars() {
            if ch == '"' {
                out.push_str("\"\"");
            } else {
                out.push(ch);
            }
        }
        out.push('"');
    } else {
        out.push_str(s);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trips_grafana_ds_query_wire_format_with_gaps_and_labels() {
        let mut df = DataFrame::new("latency");
        df.ref_id = Some("A".to_owned());
        df.fields.push(Field::time(
            "Time",
            vec![Some(1_734_346_800_000), Some(1_734_346_860_000)],
        ));
        let mut labels = BTreeMap::new();
        labels.insert("service".to_owned(), "checkout".to_owned());
        df.fields
            .push(Field::number("checkout", vec![Some(42.5), None]).with_labels(labels));
        df.fields.push(Field::string(
            "state",
            vec![Some("OK".to_owned()), Some("WRN".to_owned())],
        ));
        df.fields
            .push(Field::boolean("healthy", vec![Some(true), Some(false)]));

        let encoded = encode_grafana_ds_query_response(&[df.clone()]);
        let decoded = parse_grafana_frames_any(&encoded).expect("decode ds/query");
        assert_eq!(decoded.len(), 1);
        assert_eq!(decoded[0], df);

        let csv = dataframe_to_csv(&df);
        assert!(csv.starts_with("Time,checkout,state,healthy\n"));
        assert!(csv.contains("2024-12-16T11:00:00Z,42.5,OK,true\n"));
        assert!(csv.contains("2024-12-16T11:01:00Z,,WRN,false\n"));
    }

    #[test]
    fn decodes_nested_sparkline_dataframe_cells() {
        let payload = json!({
            "results": {
                "A": {
                    "frames": [{
                        "schema": {
                            "name": "triage",
                            "fields": [
                                { "name": "Service", "type": "string" },
                                { "name": "Trend", "type": "other" }
                            ]
                        },
                        "data": {
                            "values": [
                                ["checkout", "search"],
                                [
                                    { "fields": [{ "name": "y", "type": "number", "values": [36.0, 287.0, 37.0] }] },
                                    [12.0, 14.0, 13.0]
                                ]
                            ]
                        }
                    }]
                }
            }
        });
        let frames = parse_grafana_frames_any(&payload).expect("decode sparkline frame");
        assert_eq!(frames.len(), 1);
        let trend = frames[0].fields.get(1).expect("Trend field");
        assert_eq!(trend.as_str(0), Some("36,287,37"));
        assert_eq!(trend.as_str(1), Some("12,14,13"));
    }
}
