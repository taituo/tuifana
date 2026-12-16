//! Columnar data frames representing Grafana query results.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use tuifana_model::FieldConfig;

/// Columnar data frame matching Grafana's data frame model.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct DataFrame {
    pub name: Option<String>,
    pub ref_id: Option<String>,
    pub fields: Vec<Field>,
    #[serde(default)]
    pub meta: FrameMeta,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct FrameMeta {
    #[serde(default)]
    pub executed_query: Option<String>,
    #[serde(default)]
    pub preferred_viz: Option<String>,
    #[serde(default)]
    pub notices: Vec<FrameNotice>,
    #[serde(default)]
    pub query_duration_ms: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FrameNotice {
    pub severity: String,
    pub text: String,
}

/// One typed column in a `DataFrame`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Field {
    pub name: String,
    #[serde(default)]
    pub labels: BTreeMap<String, String>,
    #[serde(default)]
    pub config: Option<FieldConfig>,
    pub values: FieldValues,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum FieldKind {
    Time,
    Number,
    String,
    Boolean,
}

impl FieldKind {
    #[must_use]
    pub const fn as_grafana_type(self) -> &'static str {
        match self {
            Self::Time => "time",
            Self::Number => "number",
            Self::String => "string",
            Self::Boolean => "boolean",
        }
    }
}

/// Typed nullable column vector.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum FieldValues {
    /// Epoch milliseconds.
    Time(Vec<Option<i64>>),
    /// IEEE-754 floating-point values (NaN allowed in input; treated honestly as missing where needed).
    Number(Vec<Option<f64>>),
    String(Vec<Option<String>>),
    Boolean(Vec<Option<bool>>),
}

impl FieldValues {
    #[must_use]
    pub fn len(&self) -> usize {
        match self {
            Self::Time(v) => v.len(),
            Self::Number(v) => v.len(),
            Self::String(v) => v.len(),
            Self::Boolean(v) => v.len(),
        }
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    #[must_use]
    pub const fn kind(&self) -> FieldKind {
        match self {
            Self::Time(_) => FieldKind::Time,
            Self::Number(_) => FieldKind::Number,
            Self::String(_) => FieldKind::String,
            Self::Boolean(_) => FieldKind::Boolean,
        }
    }
}

impl Field {
    #[must_use]
    pub fn time(name: impl Into<String>, values: Vec<Option<i64>>) -> Self {
        Self {
            name: name.into(),
            labels: BTreeMap::new(),
            config: None,
            values: FieldValues::Time(values),
        }
    }

    #[must_use]
    pub fn number(name: impl Into<String>, values: Vec<Option<f64>>) -> Self {
        Self {
            name: name.into(),
            labels: BTreeMap::new(),
            config: None,
            values: FieldValues::Number(values),
        }
    }

    #[must_use]
    pub fn string(name: impl Into<String>, values: Vec<Option<String>>) -> Self {
        Self {
            name: name.into(),
            labels: BTreeMap::new(),
            config: None,
            values: FieldValues::String(values),
        }
    }

    #[must_use]
    pub fn boolean(name: impl Into<String>, values: Vec<Option<bool>>) -> Self {
        Self {
            name: name.into(),
            labels: BTreeMap::new(),
            config: None,
            values: FieldValues::Boolean(values),
        }
    }

    #[must_use]
    pub fn with_labels(mut self, labels: BTreeMap<String, String>) -> Self {
        self.labels = labels;
        self
    }

    #[must_use]
    pub fn with_config(mut self, config: FieldConfig) -> Self {
        self.config = Some(config);
        self
    }

    #[must_use]
    pub fn len(&self) -> usize {
        self.values.len()
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.values.is_empty()
    }

    #[must_use]
    pub const fn kind(&self) -> FieldKind {
        self.values.kind()
    }

    #[must_use]
    pub fn as_time(&self, row: usize) -> Option<i64> {
        match &self.values {
            FieldValues::Time(v) => v.get(row).copied().flatten(),
            _ => None,
        }
    }

    #[must_use]
    pub fn as_f64(&self, row: usize) -> Option<f64> {
        match &self.values {
            FieldValues::Number(v) => v.get(row).copied().flatten(),
            FieldValues::Boolean(v) => v
                .get(row)
                .copied()
                .flatten()
                .map(|b| if b { 1.0 } else { 0.0 }),
            _ => None,
        }
    }

    #[must_use]
    pub fn as_str(&self, row: usize) -> Option<&str> {
        match &self.values {
            FieldValues::String(v) => v.get(row).and_then(Option::as_deref),
            _ => None,
        }
    }

    /// Compute a clean human display label for a field in a frame.
    #[must_use]
    pub fn display_name(&self, frame_name: Option<&str>) -> String {
        if let Some(dn) = self
            .config
            .as_ref()
            .and_then(|c| c.display_name.as_deref())
            .filter(|s| !s.is_empty())
        {
            return dn.to_owned();
        }
        if !self.labels.is_empty() {
            let lbls: Vec<String> = self
                .labels
                .iter()
                .map(|(k, v)| format!("{k}={v}"))
                .collect();
            if self.name == "Value" || self.name.is_empty() {
                return lbls.join(", ");
            }
            return format!("{} {{{}}}", self.name, lbls.join(", "));
        }
        if let Some(fname) = frame_name.filter(|s| !s.is_empty())
            && (self.name == "Value" || self.name.is_empty())
        {
            return fname.to_owned();
        }
        if !self.name.is_empty() {
            return self.name.clone();
        }
        frame_name.unwrap_or("series").to_owned()
    }
}

impl DataFrame {
    #[must_use]
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            name: Some(name.into()),
            ref_id: None,
            fields: Vec::new(),
            meta: FrameMeta::default(),
        }
    }

    #[must_use]
    pub fn row_count(&self) -> usize {
        self.fields.iter().map(Field::len).max().unwrap_or(0)
    }

    #[must_use]
    pub fn first_time_field(&self) -> Option<&Field> {
        self.fields.iter().find(|f| f.kind() == FieldKind::Time)
    }

    pub fn numeric_fields(&self) -> impl Iterator<Item = &Field> {
        self.fields.iter().filter(|f| f.kind() == FieldKind::Number)
    }
}

/// Extracted single time series view ready for calculations and rendering.
#[derive(Debug, Clone)]
pub struct ExtractedSeries<'a> {
    pub name: String,
    pub ref_id: Option<&'a str>,
    pub labels: &'a BTreeMap<String, String>,
    pub field_config: Option<&'a FieldConfig>,
    pub times: Vec<i64>,
    pub values: Vec<Option<f64>>,
}

/// Extract all numeric time series from a slice of data frames.
#[must_use]
pub fn extract_time_series(frames: &[DataFrame]) -> Vec<ExtractedSeries<'_>> {
    let mut result = Vec::new();
    for frame in frames {
        let Some(time_field) = frame.first_time_field() else {
            continue;
        };
        let len = time_field.len();
        for field in frame.numeric_fields() {
            let n = len.min(field.len());
            let mut times = Vec::with_capacity(n);
            let mut values = Vec::with_capacity(n);
            for i in 0..n {
                if let Some(t) = time_field.as_time(i) {
                    times.push(t);
                    values.push(field.as_f64(i));
                }
            }
            result.push(ExtractedSeries {
                name: field.display_name(frame.name.as_deref()),
                ref_id: frame.ref_id.as_deref(),
                labels: &field.labels,
                field_config: field.config.as_ref(),
                times,
                values,
            });
        }
    }
    result
}
