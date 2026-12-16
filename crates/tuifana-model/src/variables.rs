//! Grafana template variables and pure query/text interpolation.

use crate::time::{TimeRange, format_compact_duration_ms};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// A dashboard template variable definition and its currently selected values.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TemplateVariable {
    pub name: String,
    #[serde(default)]
    pub label: Option<String>,
    #[serde(rename = "type", default)]
    pub kind: VariableType,
    #[serde(default)]
    pub query: Option<String>,
    #[serde(default)]
    pub datasource: Option<String>,
    #[serde(default)]
    pub multi: bool,
    #[serde(default)]
    pub include_all: bool,
    #[serde(default)]
    pub all_value: Option<String>,
    #[serde(default)]
    pub hide: u8,
    #[serde(default)]
    pub options: Vec<VariableOption>,
    #[serde(default)]
    pub selected: Vec<String>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum VariableType {
    Query,
    #[default]
    Custom,
    Interval,
    Datasource,
    Textbox,
    Constant,
    Adhoc,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct VariableOption {
    pub text: String,
    pub value: String,
}

impl TemplateVariable {
    /// Active selected values, expanding `"$__all"` when All is selected.
    #[must_use]
    pub fn effective_values(&self) -> Vec<String> {
        if self.selected.is_empty() {
            return self
                .options
                .first()
                .map(|o| vec![o.value.clone()])
                .unwrap_or_default();
        }
        let is_all = self
            .selected
            .iter()
            .any(|v| v == "$__all" || v.eq_ignore_ascii_case("All"));
        if is_all {
            if let Some(custom_all) = &self.all_value
                && !custom_all.is_empty()
            {
                return vec![custom_all.clone()];
            }
            let vals: Vec<String> = self
                .options
                .iter()
                .filter(|o| o.value != "$__all")
                .map(|o| o.value.clone())
                .collect();
            if !vals.is_empty() {
                return vals;
            }
        }
        self.selected.clone()
    }

    #[must_use]
    pub fn display_value(&self) -> String {
        if self.selected.is_empty() {
            self.options
                .first()
                .map(|o| o.text.clone())
                .unwrap_or_default()
        } else if self
            .selected
            .iter()
            .any(|v| v == "$__all" || v.eq_ignore_ascii_case("All"))
        {
            "All".to_owned()
        } else {
            self.selected.join(", ")
        }
    }
}

/// Built-in and user variable context for interpolating queries, titles, and URLs.
#[derive(Debug, Clone)]
pub struct InterpolationContext {
    pub time_range: TimeRange,
    pub interval_ms: i64,
    pub rate_interval_ms: i64,
    pub variables: BTreeMap<String, Vec<String>>,
}

impl InterpolationContext {
    #[must_use]
    pub fn new(time_range: TimeRange, interval_ms: i64, vars: &[TemplateVariable]) -> Self {
        let mut map = BTreeMap::new();
        for v in vars {
            map.insert(v.name.clone(), v.effective_values());
        }
        let clamped_interval = interval_ms.max(1_000);
        let rate_interval = clamped_interval.saturating_mul(4).max(60_000);
        Self {
            time_range,
            interval_ms: clamped_interval,
            rate_interval_ms: rate_interval,
            variables: map,
        }
    }

    /// Compute query interval from panel width in braille columns (`2 * width`) and
    /// optional minimum interval.
    #[must_use]
    pub fn compute_interval_ms(
        time_range: TimeRange,
        braille_columns: usize,
        min_interval_ms: Option<i64>,
    ) -> i64 {
        let cols = (braille_columns.max(1)) as i64;
        let raw = (time_range.duration_ms() / cols).max(1_000);
        let min_i = min_interval_ms.unwrap_or(1_000).max(1_000);
        snap_nice_interval(raw.max(min_i))
    }
}

fn snap_nice_interval(ms: i64) -> i64 {
    const STEPS: &[i64] = &[
        1_000, 2_000, 5_000, 10_000, 15_000, 30_000, 60_000, 120_000, 300_000, 600_000, 900_000,
        1_800_000, 3_600_000, 10_800_000, 21_600_000, 43_200_000, 86_400_000,
    ];
    for &step in STEPS {
        if ms <= step {
            return step;
        }
    }
    ms
}

/// Interpolate Grafana variables: `$__interval`, `$__interval_ms`, `$__rate_interval`,
/// `$__range`, `$__range_s`, `$__range_ms`, `$__from`, `$__to`, `$var`, `${var}`,
/// `${var:fmt}`, and `[[var]]`.
#[must_use]
pub fn interpolate_string(input: &str, ctx: &InterpolationContext) -> String {
    let mut out = String::with_capacity(input.len());
    let bytes = input.as_bytes();
    let mut i = 0usize;

    while i < bytes.len() {
        let Some(&b) = bytes.get(i) else {
            break;
        };

        // Handle `[[var]]` or `[[var:fmt]]`
        if b == b'['
            && bytes.get(i + 1) == Some(&b'[')
            && let Some(end_rel) = input.get(i + 2..).and_then(|s| s.find("]]"))
            && let Some(inner) = input.get(i + 2..i + 2 + end_rel)
        {
            if let Some(val) = resolve_token(inner, ctx) {
                out.push_str(&val);
                i = i + 2 + end_rel + 2;
                continue;
            }
        }

        // Handle `${var}` / `${var:fmt}`
        if b == b'$'
            && bytes.get(i + 1) == Some(&b'{')
            && let Some(end_rel) = input.get(i + 2..).and_then(|s| s.find('}'))
            && let Some(inner) = input.get(i + 2..i + 2 + end_rel)
        {
            if let Some(val) = resolve_token(inner, ctx) {
                out.push_str(&val);
                i = i + 2 + end_rel + 1;
                continue;
            }
        }

        // Handle `$var`
        if b == b'$' {
            let start = i + 1;
            let mut end = start;
            while let Some(&c) = bytes.get(end) {
                if c.is_ascii_alphanumeric() || c == b'_' {
                    end += 1;
                } else {
                    break;
                }
            }
            if end > start
                && let Some(name) = input.get(start..end)
                && let Some(val) = resolve_token(name, ctx)
            {
                out.push_str(&val);
                i = end;
                continue;
            }
        }

        // Copy UTF-8 character safely
        if let Some(ch) = input.get(i..).and_then(|s| s.chars().next()) {
            out.push(ch);
            i += ch.len_utf8();
        } else {
            break;
        }
    }

    out
}

fn resolve_token(spec: &str, ctx: &InterpolationContext) -> Option<String> {
    let (name, fmt) = match spec.split_once(':') {
        Some((n, f)) => (n, Some(f)),
        None => (spec, None),
    };

    let builtin = match name {
        "__interval" => Some(format_compact_duration_ms(ctx.interval_ms)),
        "__interval_ms" => Some(ctx.interval_ms.to_string()),
        "__rate_interval" => Some(format_compact_duration_ms(ctx.rate_interval_ms)),
        "__range" => Some(format_compact_duration_ms(ctx.time_range.duration_ms())),
        "__range_s" => Some((ctx.time_range.duration_ms() / 1_000).to_string()),
        "__range_ms" => Some(ctx.time_range.duration_ms().to_string()),
        "__from" => Some(ctx.time_range.from_ms.to_string()),
        "__to" => Some(ctx.time_range.to_ms.to_string()),
        _ => None,
    };
    if let Some(b) = builtin {
        return Some(b);
    }

    let values = ctx.variables.get(name)?;
    Some(format_variable_values(values, fmt))
}

fn format_variable_values(values: &[String], fmt: Option<&str>) -> String {
    match fmt.unwrap_or("default") {
        "csv" => values.join(","),
        "pipe" => values.join("|"),
        "regex" => {
            let escaped: Vec<String> = values.iter().map(|v| escape_regex(v)).collect();
            if escaped.len() > 1 {
                format!("({})", escaped.join("|"))
            } else {
                escaped.into_iter().next().unwrap_or_default()
            }
        }
        "glob" => {
            if values.len() > 1 {
                format!("{{{}}}", values.join(","))
            } else {
                values.first().cloned().unwrap_or_default()
            }
        }
        "singlequote" => values
            .iter()
            .map(|v| format!("'{}'", v.replace('\'', "\\'")))
            .collect::<Vec<_>>()
            .join(","),
        "doublequote" => values
            .iter()
            .map(|v| format!("\"{}\"", v.replace('"', "\\\"")))
            .collect::<Vec<_>>()
            .join(","),
        "sqlstring" => values
            .iter()
            .map(|v| format!("'{}'", v.replace('\'', "''")))
            .collect::<Vec<_>>()
            .join(","),
        "json" => serde_json::to_string(values).unwrap_or_else(|_| "[]".to_owned()),
        "percentencode" => percent_encode(&values.join(",")),
        "raw" | "text" => values.join(" + "),
        _ => {
            if values.len() <= 1 {
                values.first().cloned().unwrap_or_default()
            } else {
                format!("{{{}}}", values.join(","))
            }
        }
    }
}

fn escape_regex(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        if matches!(
            c,
            '.' | '+' | '*' | '?' | '^' | '$' | '(' | ')' | '[' | ']' | '{' | '}' | '|' | '\\'
        ) {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

fn percent_encode(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(char::from(b));
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn interpolates_builtin_and_formatted_variables() {
        let vars = vec![TemplateVariable {
            name: "env".to_owned(),
            label: Some("Env".to_owned()),
            kind: VariableType::Custom,
            query: None,
            datasource: None,
            multi: true,
            include_all: true,
            all_value: None,
            hide: 0,
            options: vec![
                VariableOption {
                    text: "prod-1".to_owned(),
                    value: "prod.1".to_owned(),
                },
                VariableOption {
                    text: "prod-2".to_owned(),
                    value: "prod.2".to_owned(),
                },
            ],
            selected: vec!["prod.1".to_owned(), "prod.2".to_owned()],
        }];
        let ctx = InterpolationContext::new(TimeRange::new(0, 3_600_000), 15_000, &vars);
        let q = "rate(http_requests{env=~\"${env:regex}\"}[$__rate_interval]) # $env [[env:csv]] $__interval_ms";
        assert_eq!(
            interpolate_string(q, &ctx),
            "rate(http_requests{env=~\"(prod\\.1|prod\\.2)\"}[1m]) # {prod.1,prod.2} prod.1,prod.2 15000"
        );
    }
}
