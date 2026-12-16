//! `tuifana-model` — pure data models for Grafana dashboards, fields, units,
//! thresholds, mappings, time ranges, variables, and terminal text sanitization.
//!
//! Rule: no IO, no clock reads.

pub mod color;
pub mod dashboard;
pub mod field_config;
pub mod sanitize;
pub mod time;
pub mod units;
pub mod variables;

pub use color::{ColorSpec, Rgb, parse_color_spec};
pub use dashboard::{
    Annotation, Dashboard, DataLink, DatasourceRef, GridPos, LegendDisplayMode, LegendOptions,
    LegendPlacement, ModelError, Panel, PanelType, QueryTarget, TransformationSpec,
    UnsupportedNotice, parse_dashboard_json, parse_dashboard_value,
};
pub use field_config::{
    AxisPlacement, DrawStyle, FieldColor, FieldConfig, FieldConfigSource, FieldCustomConfig,
    FieldOverride, GradientMode, HideFromConfig, LineInterpolation, MappingResult, MatcherConfig,
    OverrideProperty, RangeMappingOptions, RegexMappingOptions, ScaleDistribution, ScaleType,
    ShowPoints, SpanNulls, SpecialMappingOptions, StackingConfig, StackingMode, ThresholdMatch,
    ThresholdMode, ThresholdSeverity, ThresholdStep, ThresholdsConfig, ThresholdsStyleConfig,
    ThresholdsStyleMode, ValueMapping, apply_value_mappings, classify_threshold_color,
    resolve_field_config,
};
pub use sanitize::{sanitize_multiline_text, sanitize_terminal_text};
pub use time::{
    RawTimeRange, TimeRange, UtcDateTime, format_age_ms, format_compact_duration_ms,
    parse_duration_ms, parse_iso8601_utc, parse_time_expr,
};
pub use units::{
    FormattedValue, UnitKind, classify_unit, format_axis_tick, format_axis_ticks_consistent,
    format_value, format_values_auto, is_known_unit, unit_badge,
};
pub use variables::{
    InterpolationContext, TemplateVariable, VariableOption, VariableType, interpolate_string,
};
