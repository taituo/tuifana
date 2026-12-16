//! Grafana data frame transformations.
//!
//! Principle 2: unsupported transformations are always reported explicitly, never ignored silently.

use crate::frame::{DataFrame, Field, FieldKind, FieldValues};
use serde_json::Value;
use tuifana_model::TransformationSpec;

/// Output of applying panel transformations along with explicit notices for any
/// unsupported transformation IDs.
#[derive(Debug, Clone)]
pub struct TransformOutput {
    pub frames: Vec<DataFrame>,
    pub unsupported: Vec<String>,
}

/// Apply Grafana panel transformations sequentially to a set of data frames.
#[must_use]
pub fn apply_transformations(
    frames: Vec<DataFrame>,
    specs: &[TransformationSpec],
) -> TransformOutput {
    let mut current = frames;
    let mut unsupported = Vec::new();

    for spec in specs {
        if spec.disabled {
            continue;
        }
        match spec.id.as_str() {
            "filterFieldsByName" => {
                current = transform_filter_fields_by_name(current, &spec.options);
            }
            "organize" => {
                current = transform_organize(current, &spec.options);
            }
            "sortBy" => {
                current = transform_sort_by(current, &spec.options);
            }
            "merge" => {
                current = transform_merge(current);
            }
            other => {
                unsupported.push(format!("unsupported transform: {other}"));
            }
        }
    }

    TransformOutput {
        frames: current,
        unsupported,
    }
}

fn transform_filter_fields_by_name(frames: Vec<DataFrame>, options: &Value) -> Vec<DataFrame> {
    let include_names: Vec<&str> = options
        .get("include")
        .and_then(|inc| inc.get("names"))
        .and_then(Value::as_array)
        .map(|arr| arr.iter().filter_map(Value::as_str).collect())
        .unwrap_or_default();
    if include_names.is_empty() {
        return frames;
    }
    frames
        .into_iter()
        .map(|mut f| {
            f.fields
                .retain(|fld| include_names.contains(&fld.name.as_str()));
            f
        })
        .collect()
}

fn transform_organize(frames: Vec<DataFrame>, options: &Value) -> Vec<DataFrame> {
    let exclude = options.get("excludeByName").and_then(Value::as_object);
    let rename = options.get("renameByName").and_then(Value::as_object);

    frames
        .into_iter()
        .map(|mut frame| {
            if let Some(ex) = exclude {
                frame
                    .fields
                    .retain(|fld| !ex.get(&fld.name).and_then(Value::as_bool).unwrap_or(false));
            }
            if let Some(ren) = rename {
                for fld in &mut frame.fields {
                    if let Some(new_name) = ren
                        .get(&fld.name)
                        .and_then(Value::as_str)
                        .filter(|s| !s.is_empty())
                    {
                        fld.name = new_name.to_owned();
                    }
                }
            }
            frame
        })
        .collect()
}

fn transform_sort_by(frames: Vec<DataFrame>, options: &Value) -> Vec<DataFrame> {
    let Some(sort_spec) = options
        .get("sort")
        .and_then(Value::as_array)
        .and_then(|arr| arr.first())
    else {
        return frames;
    };
    let Some(field_name) = sort_spec.get("field").and_then(Value::as_str) else {
        return frames;
    };
    let desc = sort_spec
        .get("desc")
        .and_then(Value::as_bool)
        .unwrap_or(false);

    frames
        .into_iter()
        .map(|frame| sort_single_frame(frame, field_name, desc))
        .collect()
}

fn sort_single_frame(mut frame: DataFrame, field_name: &str, desc: bool) -> DataFrame {
    let rows = frame.row_count();
    let Some(sort_col) = frame.fields.iter().find(|f| f.name == field_name) else {
        return frame;
    };
    let mut indices: Vec<usize> = (0..rows).collect();
    indices.sort_by(|&a, &b| {
        let ord = match sort_col.kind() {
            FieldKind::Number => sort_col
                .as_f64(a)
                .unwrap_or(f64::NEG_INFINITY)
                .total_cmp(&sort_col.as_f64(b).unwrap_or(f64::NEG_INFINITY)),
            FieldKind::Time => sort_col
                .as_time(a)
                .unwrap_or(i64::MIN)
                .cmp(&sort_col.as_time(b).unwrap_or(i64::MIN)),
            FieldKind::String => sort_col
                .as_str(a)
                .unwrap_or("")
                .cmp(sort_col.as_str(b).unwrap_or("")),
            FieldKind::Boolean => sort_col
                .as_f64(a)
                .unwrap_or(0.0)
                .total_cmp(&sort_col.as_f64(b).unwrap_or(0.0)),
        };
        if desc { ord.reverse() } else { ord }
    });

    for field in &mut frame.fields {
        field.values = permute_values(&field.values, &indices);
    }
    frame
}

fn permute_values(values: &FieldValues, indices: &[usize]) -> FieldValues {
    match values {
        FieldValues::Time(v) => FieldValues::Time(
            indices
                .iter()
                .map(|&i| v.get(i).copied().flatten())
                .collect(),
        ),
        FieldValues::Number(v) => FieldValues::Number(
            indices
                .iter()
                .map(|&i| v.get(i).copied().flatten())
                .collect(),
        ),
        FieldValues::String(v) => FieldValues::String(
            indices
                .iter()
                .map(|&i| v.get(i).cloned().flatten())
                .collect(),
        ),
        FieldValues::Boolean(v) => FieldValues::Boolean(
            indices
                .iter()
                .map(|&i| v.get(i).copied().flatten())
                .collect(),
        ),
    }
}

fn transform_merge(frames: Vec<DataFrame>) -> Vec<DataFrame> {
    if frames.len() <= 1 {
        return frames;
    }
    let mut merged = DataFrame::new("merged");
    for frame in frames {
        for field in frame.fields {
            let duplicate_time = field.kind() == FieldKind::Time
                && merged.fields.iter().any(|f| f.kind() == FieldKind::Time);
            if !duplicate_time {
                merged.fields.push(Field {
                    name: field.name,
                    labels: field.labels,
                    config: field.config,
                    values: field.values,
                });
            }
        }
    }
    vec![merged]
}
