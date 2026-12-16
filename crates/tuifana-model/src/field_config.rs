//! Grafana field configuration, overrides, thresholds, and value mappings.

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Top-level `fieldConfig` object on a panel.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct FieldConfigSource {
    #[serde(default)]
    pub defaults: FieldConfig,
    #[serde(default)]
    pub overrides: Vec<FieldOverride>,
}

/// Resolved field configuration for a single series or column.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FieldConfig {
    #[serde(default)]
    pub unit: Option<String>,
    #[serde(default)]
    pub decimals: Option<u8>,
    #[serde(default)]
    pub min: Option<f64>,
    #[serde(default)]
    pub max: Option<f64>,
    #[serde(default)]
    pub display_name: Option<String>,
    #[serde(default)]
    pub no_value: Option<String>,
    #[serde(default)]
    pub color: Option<FieldColor>,
    #[serde(default)]
    pub thresholds: ThresholdsConfig,
    #[serde(default)]
    pub mappings: Vec<ValueMapping>,
    #[serde(default)]
    pub custom: FieldCustomConfig,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FieldColor {
    pub mode: String,
    #[serde(default)]
    pub fixed_color: Option<String>,
    #[serde(default)]
    pub series_by: Option<String>,
}

/// Threshold definitions for a field.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ThresholdsConfig {
    #[serde(default)]
    pub mode: ThresholdMode,
    #[serde(default)]
    pub steps: Vec<ThresholdStep>,
}

impl Default for ThresholdsConfig {
    fn default() -> Self {
        Self {
            mode: ThresholdMode::Absolute,
            steps: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ThresholdMode {
    #[default]
    Absolute,
    Percentage,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ThresholdStep {
    /// `None` represents the base (`-inf`) threshold step in Grafana JSON (`"value": null`).
    #[serde(default)]
    pub value: Option<f64>,
    pub color: String,
}

/// Evaluated threshold state for a numeric value.
#[derive(Debug, Clone, PartialEq)]
pub struct ThresholdMatch {
    pub color: String,
    pub threshold_value: Option<f64>,
    pub severity: ThresholdSeverity,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ThresholdSeverity {
    Ok,
    Warn,
    Crit,
    Unknown,
}

impl ThresholdSeverity {
    /// Non-color glyph companion so state is never communicated by color alone.
    #[must_use]
    pub const fn glyph(self) -> &'static str {
        match self {
            Self::Ok => "●",
            Self::Warn => "▲",
            Self::Crit => "✖",
            Self::Unknown => "?",
        }
    }

    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Ok => "OK",
            Self::Warn => "WARN",
            Self::Crit => "CRIT",
            Self::Unknown => "UNKNOWN",
        }
    }
}

impl ThresholdsConfig {
    /// Evaluate which threshold step applies to `value` (given optional range for percentage mode).
    #[must_use]
    pub fn evaluate(&self, value: f64, range: Option<(f64, f64)>) -> Option<ThresholdMatch> {
        if !value.is_finite() || self.steps.is_empty() {
            return None;
        }
        let compare_val = match self.mode {
            ThresholdMode::Absolute => value,
            ThresholdMode::Percentage => {
                if let Some((min, max)) = range {
                    let span = max - min;
                    if span > 0.0 {
                        ((value - min) / span) * 100.0
                    } else {
                        0.0
                    }
                } else {
                    value
                }
            }
        };

        let mut active: Option<&ThresholdStep> = None;
        let mut active_val = f64::NEG_INFINITY;
        for step in &self.steps {
            let v = step.value.unwrap_or(f64::NEG_INFINITY);
            if compare_val >= v && (active.is_none() || v >= active_val) {
                active = Some(step);
                active_val = v;
            }
        }
        active.map(|step| ThresholdMatch {
            color: step.color.clone(),
            threshold_value: step.value,
            severity: classify_threshold_color(&step.color),
        })
    }
}

#[must_use]
pub fn classify_threshold_color(color: &str) -> ThresholdSeverity {
    let lower = color.trim().to_ascii_lowercase();
    if lower.contains("red") || lower.contains("crit") || lower == "#ff5470" {
        ThresholdSeverity::Crit
    } else if lower.contains("yellow")
        || lower.contains("orange")
        || lower.contains("warn")
        || lower == "#ffc857"
    {
        ThresholdSeverity::Warn
    } else if lower.contains("green") || lower.contains("ok") || lower == "#4ade9c" {
        ThresholdSeverity::Ok
    } else {
        ThresholdSeverity::Unknown
    }
}

/// Grafana value mapping entry (`value`, `range`, `regex`, `special`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "lowercase")]
pub enum ValueMapping {
    Value {
        options: std::collections::BTreeMap<String, MappingResult>,
    },
    Range {
        options: RangeMappingOptions,
    },
    Regex {
        options: RegexMappingOptions,
    },
    Special {
        options: SpecialMappingOptions,
    },
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct MappingResult {
    #[serde(default)]
    pub text: Option<String>,
    #[serde(default)]
    pub color: Option<String>,
    #[serde(default)]
    pub index: Option<i32>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RangeMappingOptions {
    #[serde(default)]
    pub from: Option<f64>,
    #[serde(default)]
    pub to: Option<f64>,
    pub result: MappingResult,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RegexMappingOptions {
    pub pattern: String,
    pub result: MappingResult,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SpecialMappingOptions {
    #[serde(rename = "match")]
    pub match_kind: String,
    pub result: MappingResult,
}

/// Apply value mappings to a numeric or missing value.
#[must_use]
pub fn apply_value_mappings(
    mappings: &[ValueMapping],
    numeric: Option<f64>,
    text: Option<&str>,
) -> Option<MappingResult> {
    for mapping in mappings {
        match mapping {
            ValueMapping::Special { options } => {
                let matched = match options.match_kind.as_str() {
                    "null" => numeric.is_none() && text.is_none(),
                    "nan" => numeric.is_some_and(f64::is_nan),
                    "null+nan" => {
                        (numeric.is_none() && text.is_none()) || numeric.is_some_and(f64::is_nan)
                    }
                    "true" => numeric == Some(1.0) || text == Some("true"),
                    "false" => numeric == Some(0.0) || text == Some("false"),
                    "empty" => text == Some(""),
                    _ => false,
                };
                if matched {
                    return Some(options.result.clone());
                }
            }
            ValueMapping::Value { options } => {
                if let Some(s) = text
                    && let Some(res) = options.get(s)
                {
                    return Some(res.clone());
                }
                if let Some(v) = numeric.filter(|v| v.is_finite()) {
                    let key = if (v - v.round()).abs() < 1e-9 {
                        format!("{:.0}", v.round())
                    } else {
                        v.to_string()
                    };
                    if let Some(res) = options.get(&key) {
                        return Some(res.clone());
                    }
                }
            }
            ValueMapping::Range { options } => {
                if let Some(v) = numeric.filter(|v| v.is_finite()) {
                    let lo = options.from.unwrap_or(f64::NEG_INFINITY);
                    let hi = options.to.unwrap_or(f64::INFINITY);
                    if v >= lo && v <= hi {
                        return Some(options.result.clone());
                    }
                }
            }
            ValueMapping::Regex { options } => {
                if let Some(s) = text
                    && simple_pattern_match(&options.pattern, s)
                {
                    return Some(options.result.clone());
                }
            }
        }
    }
    None
}

/// Visualization-specific custom field config (timeseries, table, bars, etc.).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FieldCustomConfig {
    #[serde(default)]
    pub draw_style: DrawStyle,
    #[serde(default)]
    pub line_interpolation: LineInterpolation,
    #[serde(default)]
    pub line_width: Option<u8>,
    #[serde(default)]
    pub fill_opacity: Option<u8>,
    #[serde(default)]
    pub gradient_mode: GradientMode,
    #[serde(default)]
    pub span_nulls: SpanNulls,
    #[serde(default)]
    pub show_points: ShowPoints,
    #[serde(default)]
    pub stacking: StackingConfig,
    #[serde(default)]
    pub axis_placement: AxisPlacement,
    #[serde(default)]
    pub axis_label: Option<String>,
    #[serde(default)]
    pub scale_distribution: ScaleDistribution,
    #[serde(default)]
    pub thresholds_style: ThresholdsStyleConfig,
    #[serde(default)]
    pub hide_from: HideFromConfig,
    #[serde(default)]
    pub cell_options: Option<Value>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DrawStyle {
    #[default]
    Line,
    Bars,
    Points,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum LineInterpolation {
    #[default]
    Linear,
    Smooth,
    StepBefore,
    StepAfter,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum GradientMode {
    #[default]
    None,
    Opacity,
    Hue,
    Scheme,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum SpanNulls {
    #[default]
    Never,
    Always,
    ThresholdMs(i64),
}

impl Serialize for SpanNulls {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            Self::Never => serializer.serialize_bool(false),
            Self::Always => serializer.serialize_bool(true),
            Self::ThresholdMs(ms) => serializer.serialize_i64(*ms),
        }
    }
}

impl<'de> Deserialize<'de> for SpanNulls {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let v = Value::deserialize(deserializer)?;
        match v {
            Value::Bool(true) => Ok(Self::Always),
            Value::Bool(false) | Value::Null => Ok(Self::Never),
            Value::Number(n) => Ok(n
                .as_i64()
                .map_or(Self::Never, |ms| Self::ThresholdMs(ms.max(0)))),
            _ => Ok(Self::Never),
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ShowPoints {
    #[default]
    Auto,
    Always,
    Never,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct StackingConfig {
    #[serde(default)]
    pub mode: StackingMode,
    #[serde(default)]
    pub group: Option<String>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum StackingMode {
    #[default]
    None,
    Normal,
    Percent,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AxisPlacement {
    #[default]
    Auto,
    Left,
    Right,
    Hidden,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScaleDistribution {
    #[serde(rename = "type", default)]
    pub kind: ScaleType,
    #[serde(default)]
    pub log: Option<u8>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ScaleType {
    #[default]
    Linear,
    Log,
    Symlog,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ThresholdsStyleConfig {
    #[serde(default)]
    pub mode: ThresholdsStyleMode,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ThresholdsStyleMode {
    #[default]
    Off,
    Line,
    Dashed,
    Area,
    #[serde(rename = "line+area")]
    LineAndArea,
    #[serde(rename = "dashed+area")]
    DashedAndArea,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct HideFromConfig {
    #[serde(default)]
    pub legend: bool,
    #[serde(default)]
    pub tooltip: bool,
    #[serde(default)]
    pub viz: bool,
}

/// Field override entry matching one or more fields and patching properties.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FieldOverride {
    pub matcher: MatcherConfig,
    #[serde(default)]
    pub properties: Vec<OverrideProperty>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MatcherConfig {
    pub id: String,
    #[serde(default)]
    pub options: Value,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OverrideProperty {
    pub id: String,
    #[serde(default)]
    pub value: Value,
}

/// Resolve the effective `FieldConfig` for a field by starting from panel
/// defaults, merging optional field-level config from the frame, and applying
/// every matching panel override in order.
#[must_use]
pub fn resolve_field_config(
    source: &FieldConfigSource,
    field_name: &str,
    field_type: &str,
    ref_id: Option<&str>,
    frame_config: Option<&FieldConfig>,
) -> FieldConfig {
    let mut cfg = source.defaults.clone();
    if let Some(fc) = frame_config {
        if fc.unit.is_some() {
            cfg.unit = fc.unit.clone();
        }
        if fc.decimals.is_some() {
            cfg.decimals = fc.decimals;
        }
        if fc.min.is_some() {
            cfg.min = fc.min;
        }
        if fc.max.is_some() {
            cfg.max = fc.max;
        }
        if fc.display_name.is_some() {
            cfg.display_name = fc.display_name.clone();
        }
        if fc.color.is_some() {
            cfg.color = fc.color.clone();
        }
        if !fc.thresholds.steps.is_empty() {
            cfg.thresholds = fc.thresholds.clone();
        }
        if !fc.mappings.is_empty() {
            cfg.mappings = fc.mappings.clone();
        }
    }

    for ov in &source.overrides {
        if matcher_matches(&ov.matcher, field_name, field_type, ref_id) {
            for prop in &ov.properties {
                apply_override_property(&mut cfg, prop);
            }
        }
    }

    cfg
}

fn matcher_matches(
    matcher: &MatcherConfig,
    field_name: &str,
    field_type: &str,
    ref_id: Option<&str>,
) -> bool {
    match matcher.id.as_str() {
        "byName" => matcher.options.as_str() == Some(field_name),
        "byNames" => matcher
            .options
            .get("names")
            .and_then(Value::as_array)
            .is_some_and(|arr| arr.iter().any(|v| v.as_str() == Some(field_name))),
        "byRegexp" => matcher
            .options
            .as_str()
            .is_some_and(|pat| simple_pattern_match(pat, field_name)),
        "byType" => matcher.options.as_str() == Some(field_type),
        "byFrameRefID" => matcher
            .options
            .as_str()
            .is_some_and(|id| ref_id == Some(id)),
        _ => false,
    }
}

/// Lightweight matcher for simple regex-like patterns (`^foo`, `bar$`, `a|b`, `/pat/`, substring).
fn simple_pattern_match(pattern: &str, text: &str) -> bool {
    let cleaned = pattern
        .strip_prefix('/')
        .and_then(|s| s.rsplit_once('/').map(|(p, _)| p))
        .unwrap_or(pattern);

    for branch in cleaned.split('|') {
        let anchored_start = branch.starts_with('^');
        let anchored_end = branch.ends_with('$');
        let core = branch
            .strip_prefix('^')
            .unwrap_or(branch)
            .strip_suffix('$')
            .unwrap_or(branch);
        let matched = match (anchored_start, anchored_end) {
            (true, true) => text == core,
            (true, false) => text.starts_with(core),
            (false, true) => text.ends_with(core),
            (false, false) => text.contains(core),
        };
        if matched {
            return true;
        }
    }
    false
}

fn apply_override_property(cfg: &mut FieldConfig, prop: &OverrideProperty) {
    match prop.id.as_str() {
        "unit" => {
            if let Some(s) = prop.value.as_str() {
                cfg.unit = Some(s.to_owned());
            }
        }
        "decimals" => {
            if let Some(n) = prop.value.as_u64() {
                cfg.decimals = u8::try_from(n).ok();
            }
        }
        "min" => cfg.min = prop.value.as_f64(),
        "max" => cfg.max = prop.value.as_f64(),
        "displayName" => {
            if let Some(s) = prop.value.as_str() {
                cfg.display_name = Some(s.to_owned());
            }
        }
        "noValue" => {
            if let Some(s) = prop.value.as_str() {
                cfg.no_value = Some(s.to_owned());
            }
        }
        "color" => {
            if let Ok(color) = serde_json::from_value::<FieldColor>(prop.value.clone()) {
                cfg.color = Some(color);
            }
        }
        "thresholds" => {
            if let Ok(th) = serde_json::from_value::<ThresholdsConfig>(prop.value.clone()) {
                cfg.thresholds = th;
            }
        }
        "mappings" => {
            if let Ok(m) = serde_json::from_value::<Vec<ValueMapping>>(prop.value.clone()) {
                cfg.mappings = m;
            }
        }
        "custom.axisPlacement" => {
            if let Ok(p) = serde_json::from_value::<AxisPlacement>(prop.value.clone()) {
                cfg.custom.axis_placement = p;
            }
        }
        "custom.axisLabel" => {
            if let Some(s) = prop.value.as_str() {
                cfg.custom.axis_label = Some(s.to_owned());
            }
        }
        "custom.drawStyle" => {
            if let Ok(d) = serde_json::from_value::<DrawStyle>(prop.value.clone()) {
                cfg.custom.draw_style = d;
            }
        }
        "custom.lineInterpolation" => {
            if let Ok(i) = serde_json::from_value::<LineInterpolation>(prop.value.clone()) {
                cfg.custom.line_interpolation = i;
            }
        }
        "custom.fillOpacity" => {
            if let Some(n) = prop.value.as_u64() {
                cfg.custom.fill_opacity = u8::try_from(n).ok();
            }
        }
        "custom.gradientMode" => {
            if let Ok(g) = serde_json::from_value::<GradientMode>(prop.value.clone()) {
                cfg.custom.gradient_mode = g;
            }
        }
        "custom.spanNulls" => {
            if let Ok(s) = serde_json::from_value::<SpanNulls>(prop.value.clone()) {
                cfg.custom.span_nulls = s;
            }
        }
        "custom.stacking" => {
            if let Ok(s) = serde_json::from_value::<StackingConfig>(prop.value.clone()) {
                cfg.custom.stacking = s;
            }
        }
        "custom.scaleDistribution" => {
            if let Ok(s) = serde_json::from_value::<ScaleDistribution>(prop.value.clone()) {
                cfg.custom.scale_distribution = s;
            }
        }
        "custom.thresholdsStyle" => {
            if let Ok(s) = serde_json::from_value::<ThresholdsStyleConfig>(prop.value.clone()) {
                cfg.custom.thresholds_style = s;
            }
        }
        "custom.hideFrom" => {
            if let Ok(h) = serde_json::from_value::<HideFromConfig>(prop.value.clone()) {
                cfg.custom.hide_from = h;
            }
        }
        "custom.cellOptions" => {
            cfg.custom.cell_options = Some(prop.value.clone());
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn resolves_overrides_in_order() {
        let source = FieldConfigSource {
            defaults: FieldConfig {
                unit: Some("ms".to_owned()),
                ..Default::default()
            },
            overrides: vec![FieldOverride {
                matcher: MatcherConfig {
                    id: "byName".to_owned(),
                    options: json!("errors"),
                },
                properties: vec![
                    OverrideProperty {
                        id: "unit".to_owned(),
                        value: json!("percent"),
                    },
                    OverrideProperty {
                        id: "custom.axisPlacement".to_owned(),
                        value: json!("right"),
                    },
                ],
            }],
        };

        let resolved = resolve_field_config(&source, "errors", "number", Some("A"), None);
        assert_eq!(resolved.unit.as_deref(), Some("percent"));
        assert_eq!(resolved.custom.axis_placement, AxisPlacement::Right);
    }

    #[test]
    fn evaluates_thresholds() {
        let th = ThresholdsConfig {
            mode: ThresholdMode::Absolute,
            steps: vec![
                ThresholdStep {
                    value: None,
                    color: "green".to_owned(),
                },
                ThresholdStep {
                    value: Some(70.0),
                    color: "yellow".to_owned(),
                },
                ThresholdStep {
                    value: Some(90.0),
                    color: "red".to_owned(),
                },
            ],
        };

        assert_eq!(
            th.evaluate(50.0, None).map(|m| m.severity),
            Some(ThresholdSeverity::Ok)
        );
        assert_eq!(
            th.evaluate(75.0, None).map(|m| m.severity),
            Some(ThresholdSeverity::Warn)
        );
        assert_eq!(
            th.evaluate(95.0, None).map(|m| m.severity),
            Some(ThresholdSeverity::Crit)
        );
    }
}
