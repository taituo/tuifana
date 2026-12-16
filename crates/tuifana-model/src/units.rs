//! Grafana unit catalog and deterministic human-readable number formatting.

use crate::time::UtcDateTime;

/// Formatted representation of a numeric value with optional unit suffix/prefix.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FormattedValue {
    pub text: String,
    pub prefix: String,
    pub number: String,
    pub suffix: String,
    pub unknown_unit: Option<String>,
}

/// Result of classifying a Grafana unit identifier.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UnitKind {
    None,
    Short,
    Percent,
    PercentUnit,
    Bool,
    BoolYesNo,
    BoolOnOff,
    BytesIec,
    BytesSi,
    BitsIec,
    BitsSi,
    KBytes,
    MBytes,
    GBytes,
    BytesPerSecIec,
    BytesPerSecSi,
    BitsPerSecSi,
    Ns,
    Us,
    Ms,
    Sec,
    Min,
    Hour,
    Day,
    DurationMs,
    DurationSec,
    DateTimeIso,
    Currency(&'static str),
    FixedSuffix(&'static str),
    /// Rate/count SI scaling rendered as `5.4K req/s` (prefix attached to number, space before base unit).
    RateSiSuffix(&'static str),
    /// Physical SI unit rendered as `2.4 MHz` (prefix attached to physical symbol).
    SiSuffix(&'static str),
    CustomSuffix(String),
    Unknown(String),
}

/// Classify a Grafana unit ID into a `UnitKind`.
#[must_use]
pub fn classify_unit(unit: Option<&str>) -> UnitKind {
    let Some(raw) = unit.map(str::trim).filter(|s| !s.is_empty()) else {
        return UnitKind::None;
    };

    if let Some(custom) = raw.strip_prefix("suffix:") {
        return UnitKind::CustomSuffix(custom.to_owned());
    }

    match raw {
        "none" | "string" | "locale" => UnitKind::None,
        "short" => UnitKind::Short,
        "percent" => UnitKind::Percent,
        "percentunit" => UnitKind::PercentUnit,
        "bool" => UnitKind::Bool,
        "bool_yes_no" => UnitKind::BoolYesNo,
        "bool_on_off" => UnitKind::BoolOnOff,
        "bytes" => UnitKind::BytesIec,
        "decbytes" => UnitKind::BytesSi,
        "bits" => UnitKind::BitsIec,
        "decbits" => UnitKind::BitsSi,
        "kbytes" => UnitKind::KBytes,
        "mbytes" => UnitKind::MBytes,
        "gbytes" => UnitKind::GBytes,
        "binBps" => UnitKind::BytesPerSecIec,
        "Bps" => UnitKind::BytesPerSecSi,
        "bps" => UnitKind::BitsPerSecSi,
        "KBs" => UnitKind::FixedSuffix(" KB/s"),
        "MBs" => UnitKind::FixedSuffix(" MB/s"),
        "GBs" => UnitKind::FixedSuffix(" GB/s"),
        "ns" => UnitKind::Ns,
        "µs" | "us" => UnitKind::Us,
        "ms" => UnitKind::Ms,
        "s" => UnitKind::Sec,
        "m" => UnitKind::Min,
        "h" => UnitKind::Hour,
        "d" => UnitKind::Day,
        "dtdurationms" => UnitKind::DurationMs,
        "dtdurations" => UnitKind::DurationSec,
        "dateTimeAsIso" | "dateTimeAsUS" | "dateTimeFromNow" => UnitKind::DateTimeIso,
        "currencyUSD" => UnitKind::Currency("$"),
        "currencyEUR" => UnitKind::Currency("€"),
        "currencyGBP" => UnitKind::Currency("£"),
        "currencyJPY" => UnitKind::Currency("¥"),
        "celsius" => UnitKind::FixedSuffix(" °C"),
        "fahrenheit" => UnitKind::FixedSuffix(" °F"),
        "kelvin" => UnitKind::FixedSuffix(" K"),
        "reqps" => UnitKind::RateSiSuffix("req/s"),
        "ops" => UnitKind::RateSiSuffix("ops/s"),
        "rps" => UnitKind::RateSiSuffix("r/s"),
        "wps" => UnitKind::RateSiSuffix("w/s"),
        "iops" => UnitKind::RateSiSuffix("IOPS"),
        "pps" => UnitKind::RateSiSuffix("p/s"),
        "cpm" => UnitKind::RateSiSuffix("c/m"),
        "hertz" | "rotrpm" => UnitKind::SiSuffix("Hz"),
        "watt" => UnitKind::SiSuffix("W"),
        "kwatt" => UnitKind::FixedSuffix(" kW"),
        "volt" => UnitKind::SiSuffix("V"),
        "amp" => UnitKind::SiSuffix("A"),
        "ohm" => UnitKind::SiSuffix("Ω"),
        "dB" => UnitKind::FixedSuffix(" dB"),
        "ppm" => UnitKind::FixedSuffix(" ppm"),
        other => UnitKind::Unknown(other.to_owned()),
    }
}

/// Check if a unit ID is recognized by TUIFANA (for Principle 2 reporting).
#[must_use]
pub fn is_known_unit(unit: &str) -> bool {
    !matches!(classify_unit(Some(unit)), UnitKind::Unknown(_))
}

/// Short human-readable unit badge for panel title rails.
#[must_use]
pub fn unit_badge(unit: Option<&str>) -> Option<String> {
    match classify_unit(unit) {
        UnitKind::None | UnitKind::Short => None,
        UnitKind::Percent | UnitKind::PercentUnit => Some("%".to_owned()),
        UnitKind::Bool | UnitKind::BoolYesNo | UnitKind::BoolOnOff => None,
        UnitKind::BytesIec | UnitKind::BytesSi => Some("B".to_owned()),
        UnitKind::BitsIec | UnitKind::BitsSi => Some("b".to_owned()),
        UnitKind::KBytes => Some("KB".to_owned()),
        UnitKind::MBytes => Some("MB".to_owned()),
        UnitKind::GBytes => Some("GB".to_owned()),
        UnitKind::BytesPerSecIec | UnitKind::BytesPerSecSi => Some("B/s".to_owned()),
        UnitKind::BitsPerSecSi => Some("b/s".to_owned()),
        UnitKind::Ns => Some("ns".to_owned()),
        UnitKind::Us => Some("µs".to_owned()),
        UnitKind::Ms | UnitKind::DurationMs => Some("ms".to_owned()),
        UnitKind::Sec | UnitKind::DurationSec => Some("s".to_owned()),
        UnitKind::Min => Some("min".to_owned()),
        UnitKind::Hour => Some("h".to_owned()),
        UnitKind::Day => Some("d".to_owned()),
        UnitKind::DateTimeIso => Some("UTC".to_owned()),
        UnitKind::Currency(sym) => Some(sym.to_owned()),
        UnitKind::FixedSuffix(s) => Some(s.trim().to_owned()),
        UnitKind::RateSiSuffix(s) | UnitKind::SiSuffix(s) => Some(s.to_owned()),
        UnitKind::CustomSuffix(s) => Some(s.trim().to_owned()),
        UnitKind::Unknown(u) => Some(format!("?{u}")),
    }
}

/// Format a numeric value according to Grafana unit rules and optional decimal places.
#[must_use]
pub fn format_value(value: f64, unit: Option<&str>, decimals: Option<u8>) -> FormattedValue {
    format_value_with_precision(value, unit, decimals, 3)
}

/// Format a batch of related values (e.g. pie slices, legend entries, bar labels) so that
/// neighboring distinct values remain distinguishable when `decimals` is `None`.
///
/// Starts at 3 significant digits and automatically increases significant figures (up to 6)
/// only if distinct neighboring values would otherwise round to identical strings.
#[must_use]
pub fn format_values_auto(
    values: &[f64],
    unit: Option<&str>,
    decimals: Option<u8>,
) -> Vec<FormattedValue> {
    if decimals.is_some() || values.len() <= 1 {
        return values
            .iter()
            .map(|&v| format_value(v, unit, decimals))
            .collect();
    }

    for sig_figs in 3_u8..=6 {
        let formatted: Vec<FormattedValue> = values
            .iter()
            .map(|&v| format_value_with_precision(v, unit, None, sig_figs))
            .collect();
        if !has_neighbor_collision(values, &formatted) || sig_figs == 6 {
            return formatted;
        }
    }

    values
        .iter()
        .map(|&v| format_value_with_precision(v, unit, None, 6))
        .collect()
}

fn has_neighbor_collision(values: &[f64], formatted: &[FormattedValue]) -> bool {
    let mut pairs: Vec<(f64, &str)> = values
        .iter()
        .zip(formatted.iter())
        .filter(|(v, _)| v.is_finite())
        .map(|(&v, f)| (v, f.text.as_str()))
        .collect();
    pairs.sort_by(|a, b| a.0.total_cmp(&b.0));
    for w in pairs.windows(2) {
        if let (Some(&(v0, t0)), Some(&(v1, t1))) = (w.first(), w.get(1)) {
            let eps = 1e-9 * v0.abs().max(v1.abs()).max(1.0);
            if (v1 - v0).abs() > eps && t0 == t1 {
                return true;
            }
        }
    }
    false
}

fn format_value_with_precision(
    value: f64,
    unit: Option<&str>,
    decimals: Option<u8>,
    sig_figs: u8,
) -> FormattedValue {
    if !value.is_finite() {
        let label = if value.is_nan() {
            "NaN"
        } else if value.is_sign_positive() {
            "+Inf"
        } else {
            "-Inf"
        };
        return FormattedValue {
            text: label.to_owned(),
            prefix: String::new(),
            number: label.to_owned(),
            suffix: String::new(),
            unknown_unit: None,
        };
    }

    match classify_unit(unit) {
        UnitKind::None => format_plain(value, decimals, sig_figs),
        UnitKind::Short => format_si(value, "", false, decimals, sig_figs),
        UnitKind::Percent => format_with_suffix(value, "%", decimals, sig_figs),
        UnitKind::PercentUnit => format_with_suffix(value * 100.0, "%", decimals, sig_figs),
        UnitKind::Bool => simple_text(if value != 0.0 { "true" } else { "false" }),
        UnitKind::BoolYesNo => simple_text(if value != 0.0 { "Yes" } else { "No" }),
        UnitKind::BoolOnOff => simple_text(if value != 0.0 { "On" } else { "Off" }),
        UnitKind::BytesIec => format_scaled(
            value,
            1024.0,
            &[" B", " KiB", " MiB", " GiB", " TiB", " PiB", " EiB"],
            decimals,
            sig_figs,
        ),
        UnitKind::BytesSi => format_scaled(
            value,
            1000.0,
            &[" B", " KB", " MB", " GB", " TB", " PB", " EB"],
            decimals,
            sig_figs,
        ),
        UnitKind::BitsIec => format_scaled(
            value,
            1024.0,
            &[" b", " Kib", " Mib", " Gib", " Tib", " Pib"],
            decimals,
            sig_figs,
        ),
        UnitKind::BitsSi => format_scaled(
            value,
            1000.0,
            &[" b", " kb", " Mb", " Gb", " Tb", " Pb"],
            decimals,
            sig_figs,
        ),
        UnitKind::KBytes => format_scaled(
            value * 1000.0,
            1000.0,
            &[" B", " KB", " MB", " GB", " TB", " PB"],
            decimals,
            sig_figs,
        ),
        UnitKind::MBytes => format_scaled(
            value * 1_000_000.0,
            1000.0,
            &[" B", " KB", " MB", " GB", " TB", " PB"],
            decimals,
            sig_figs,
        ),
        UnitKind::GBytes => format_scaled(
            value * 1_000_000_000.0,
            1000.0,
            &[" B", " KB", " MB", " GB", " TB", " PB"],
            decimals,
            sig_figs,
        ),
        UnitKind::BytesPerSecIec => format_scaled(
            value,
            1024.0,
            &[" B/s", " KiB/s", " MiB/s", " GiB/s", " TiB/s"],
            decimals,
            sig_figs,
        ),
        UnitKind::BytesPerSecSi => format_scaled(
            value,
            1000.0,
            &[" B/s", " KB/s", " MB/s", " GB/s", " TB/s"],
            decimals,
            sig_figs,
        ),
        UnitKind::BitsPerSecSi => format_scaled(
            value,
            1000.0,
            &[" b/s", " kb/s", " Mb/s", " Gb/s", " Tb/s"],
            decimals,
            sig_figs,
        ),
        UnitKind::Ns => format_time_seconds(value * 1e-9, " ns", decimals, sig_figs),
        UnitKind::Us => format_time_seconds(value * 1e-6, " µs", decimals, sig_figs),
        UnitKind::Ms | UnitKind::DurationMs => {
            format_time_seconds(value * 1e-3, " ms", decimals, sig_figs)
        }
        UnitKind::Sec | UnitKind::DurationSec => {
            format_time_seconds(value, " s", decimals, sig_figs)
        }
        UnitKind::Min => format_time_seconds(value * 60.0, " m", decimals, sig_figs),
        UnitKind::Hour => format_time_seconds(value * 3600.0, " h", decimals, sig_figs),
        UnitKind::Day => format_time_seconds(value * 86400.0, " d", decimals, sig_figs),
        UnitKind::DateTimeIso => {
            let dt = UtcDateTime::from_epoch_ms(value.round() as i64);
            simple_text(&dt.format_iso_seconds())
        }
        UnitKind::Currency(sym) => {
            let f = format_si(value, "", false, decimals.or(Some(2)), sig_figs);
            let text = if let Some(rest) = f.number.strip_prefix('-') {
                format!("-{sym}{rest}{}", f.suffix)
            } else {
                format!("{sym}{}{}", f.number, f.suffix)
            };
            FormattedValue {
                text,
                prefix: sym.to_owned(),
                number: f.number,
                suffix: f.suffix,
                unknown_unit: None,
            }
        }
        UnitKind::FixedSuffix(suffix) => format_with_suffix(value, suffix, decimals, sig_figs),
        UnitKind::RateSiSuffix(base) => format_si(value, base, true, decimals, sig_figs),
        UnitKind::SiSuffix(base) => format_si(value, base, false, decimals, sig_figs),
        UnitKind::CustomSuffix(suffix) => {
            let spaced = if suffix.starts_with(' ') || suffix.starts_with('%') {
                suffix
            } else {
                format!(" {suffix}")
            };
            format_with_suffix(value, &spaced, decimals, sig_figs)
        }
        UnitKind::Unknown(unknown) => {
            let mut f = format_plain(value, decimals, sig_figs);
            f.unknown_unit = Some(unknown);
            f
        }
    }
}

/// Format an axis tick concisely so Y-axis columns stay narrow and aligned.
#[must_use]
pub fn format_axis_tick(value: f64, unit: Option<&str>, step: f64) -> String {
    let abs_v = value.abs();
    // Avoid "-0" on ticks.
    let v = if abs_v < 1e-12 { 0.0 } else { value };
    let decimals = infer_tick_decimals(step, abs_v);
    format_value(v, unit, decimals).text
}

/// Format an entire set of axis ticks using ONE shared scale and unit suffix,
/// determined by the axis's peak magnitude. Guarantees ticks on one axis never
/// mix units (e.g. `150 ms` down to `0 ms`, or `2 s` down to `0 s`, never `150 ms` and `0 s`).
#[must_use]
pub fn format_axis_ticks_consistent(values: &[f64], unit: Option<&str>, step: f64) -> Vec<String> {
    let max_abs = values
        .iter()
        .copied()
        .filter(|v| v.is_finite())
        .map(f64::abs)
        .fold(0.0_f64, f64::max);

    let kind = classify_unit(unit);
    let has_si_magnitude_prefix = matches!(
        kind,
        UnitKind::RateSiSuffix(_)
            | UnitKind::SiSuffix(_)
            | UnitKind::Short
            | UnitKind::Currency(_)
            | UnitKind::None
            | UnitKind::Unknown(_)
    );
    let (scale_mul, prefix, suffix) = axis_scale_for_unit(kind, max_abs);
    let scaled_step = (step * scale_mul).abs();
    let decimals = infer_scaled_tick_decimals(scaled_step);

    values
        .iter()
        .map(|&raw| {
            if !raw.is_finite() {
                return format_value(raw, unit, None).text;
            }
            let scaled = raw * scale_mul;
            let clean = if scaled.abs() < 1e-12 { 0.0 } else { scaled };
            // Never write nonsensical SI-prefixed zeroes like "0K req/s"; write plain "0".
            if clean == 0.0 && has_si_magnitude_prefix && (scale_mul - 1.0).abs() > 1e-9 {
                return "0".to_owned();
            }
            let num = format_tick_number(clean, decimals);
            if prefix.is_empty() {
                format!("{num}{suffix}")
            } else if let Some(rest) = num.strip_prefix('-') {
                format!("-{prefix}{rest}{suffix}")
            } else {
                format!("{prefix}{num}{suffix}")
            }
        })
        .collect()
}

fn axis_scale_for_unit(kind: UnitKind, max_abs: f64) -> (f64, String, String) {
    match kind {
        UnitKind::None | UnitKind::Unknown(_) => {
            if max_abs >= 1e9 {
                pick_si_scale(max_abs, "", false)
            } else {
                (1.0, String::new(), String::new())
            }
        }
        UnitKind::Short => pick_si_scale(max_abs, "", false),
        UnitKind::Percent => {
            if max_abs >= 1e6 {
                let (m, _, s) = pick_si_scale(max_abs, "", false);
                (m, String::new(), format!("{s}%"))
            } else {
                (1.0, String::new(), "%".to_owned())
            }
        }
        UnitKind::PercentUnit => (100.0, String::new(), "%".to_owned()),
        UnitKind::Bool | UnitKind::BoolYesNo | UnitKind::BoolOnOff => {
            (1.0, String::new(), String::new())
        }
        UnitKind::BytesIec => pick_base_scale(
            max_abs,
            1024.0,
            &[" B", " KiB", " MiB", " GiB", " TiB", " PiB", " EiB"],
        ),
        UnitKind::BytesSi => pick_base_scale(
            max_abs,
            1000.0,
            &[" B", " KB", " MB", " GB", " TB", " PB", " EB"],
        ),
        UnitKind::BitsIec => pick_base_scale(
            max_abs,
            1024.0,
            &[" b", " Kib", " Mib", " Gib", " Tib", " Pib"],
        ),
        UnitKind::BitsSi => {
            pick_base_scale(max_abs, 1000.0, &[" b", " kb", " Mb", " Gb", " Tb", " Pb"])
        }
        UnitKind::KBytes => {
            let (m, p, s) = pick_base_scale(
                max_abs * 1000.0,
                1000.0,
                &[" B", " KB", " MB", " GB", " TB", " PB"],
            );
            (m * 1000.0, p, s)
        }
        UnitKind::MBytes => {
            let (m, p, s) = pick_base_scale(
                max_abs * 1_000_000.0,
                1000.0,
                &[" B", " KB", " MB", " GB", " TB", " PB"],
            );
            (m * 1_000_000.0, p, s)
        }
        UnitKind::GBytes => {
            let (m, p, s) = pick_base_scale(
                max_abs * 1_000_000_000.0,
                1000.0,
                &[" B", " KB", " MB", " GB", " TB", " PB"],
            );
            (m * 1_000_000_000.0, p, s)
        }
        UnitKind::BytesPerSecIec => pick_base_scale(
            max_abs,
            1024.0,
            &[" B/s", " KiB/s", " MiB/s", " GiB/s", " TiB/s"],
        ),
        UnitKind::BytesPerSecSi => pick_base_scale(
            max_abs,
            1000.0,
            &[" B/s", " KB/s", " MB/s", " GB/s", " TB/s"],
        ),
        UnitKind::BitsPerSecSi => pick_base_scale(
            max_abs,
            1000.0,
            &[" b/s", " kb/s", " Mb/s", " Gb/s", " Tb/s"],
        ),
        UnitKind::Ns => pick_time_scale(max_abs * 1e-9, 1e-9, " ns"),
        UnitKind::Us => pick_time_scale(max_abs * 1e-6, 1e-6, " µs"),
        UnitKind::Ms | UnitKind::DurationMs => pick_time_scale(max_abs * 1e-3, 1e-3, " ms"),
        UnitKind::Sec | UnitKind::DurationSec => pick_time_scale(max_abs, 1.0, " s"),
        UnitKind::Min => pick_time_scale(max_abs * 60.0, 60.0, " m"),
        UnitKind::Hour => pick_time_scale(max_abs * 3600.0, 3600.0, " h"),
        UnitKind::Day => pick_time_scale(max_abs * 86400.0, 86400.0, " d"),
        UnitKind::DateTimeIso => (1.0, String::new(), String::new()),
        UnitKind::Currency(sym) => {
            let (m, _, s) = pick_si_scale(max_abs, "", false);
            (m, sym.to_owned(), s)
        }
        UnitKind::FixedSuffix(suffix) => (1.0, String::new(), suffix.to_owned()),
        UnitKind::RateSiSuffix(base) => pick_si_scale(max_abs, base, true),
        UnitKind::SiSuffix(base) => pick_si_scale(max_abs, base, false),
        UnitKind::CustomSuffix(suffix) => {
            let spaced = if suffix.starts_with(' ') || suffix.starts_with('%') {
                suffix
            } else {
                format!(" {suffix}")
            };
            (1.0, String::new(), spaced)
        }
    }
}

fn pick_si_scale(
    max_abs: f64,
    base_unit: &str,
    attach_prefix_to_number: bool,
) -> (f64, String, String) {
    const PREFIXES: &[&str] = &["", "K", "M", "G", "T", "P", "E"];
    let mut scaled = max_abs;
    let mut divisor = 1.0_f64;
    let mut idx = 0usize;
    while scaled >= 1000.0 && idx + 1 < PREFIXES.len() {
        scaled /= 1000.0;
        divisor *= 1000.0;
        idx += 1;
    }
    let p = PREFIXES.get(idx).copied().unwrap_or("");
    let suffix = match (p.is_empty(), base_unit.is_empty()) {
        (true, true) => String::new(),
        (false, true) => format!(" {p}"),
        (true, false) => format!(" {base_unit}"),
        (false, false) if attach_prefix_to_number => format!("{p} {base_unit}"),
        (false, false) => format!(" {p}{base_unit}"),
    };
    (1.0 / divisor, String::new(), suffix)
}

fn pick_base_scale(max_abs: f64, base: f64, units: &[&str]) -> (f64, String, String) {
    let mut scaled = max_abs;
    let mut divisor = 1.0_f64;
    let mut idx = 0usize;
    while scaled >= base && idx + 1 < units.len() {
        scaled /= base;
        divisor *= base;
        idx += 1;
    }
    let suffix = units.get(idx).copied().unwrap_or("");
    (1.0 / divisor, String::new(), suffix.to_owned())
}

fn pick_time_scale(max_seconds: f64, to_seconds: f64, zero_suffix: &str) -> (f64, String, String) {
    if max_seconds == 0.0 {
        return (1.0, String::new(), zero_suffix.to_owned());
    }
    const YEAR_S: f64 = 365.0 * 86_400.0;
    let (sec_mul, suffix) = if max_seconds < 1e-6 {
        (1e9, " ns")
    } else if max_seconds < 1e-3 {
        (1e6, " µs")
    } else if max_seconds < 1.0 {
        (1e3, " ms")
    } else if max_seconds < 60.0 {
        (1.0, " s")
    } else if max_seconds < 3_600.0 {
        (1.0 / 60.0, " m")
    } else if max_seconds < 86_400.0 {
        (1.0 / 3_600.0, " h")
    } else if max_seconds < YEAR_S {
        (1.0 / 86_400.0, " d")
    } else if max_seconds < YEAR_S * 1_000.0 {
        (1.0 / YEAR_S, " y")
    } else if max_seconds < YEAR_S * 1_000_000.0 {
        (1.0 / (YEAR_S * 1_000.0), " Ky")
    } else {
        (1.0 / (YEAR_S * 1_000_000.0), " My")
    };
    (to_seconds * sec_mul, String::new(), suffix.to_owned())
}

fn infer_scaled_tick_decimals(scaled_step: f64) -> Option<u8> {
    if !scaled_step.is_finite() || scaled_step <= 0.0 {
        return None;
    }
    if scaled_step >= 1.0 && (scaled_step - scaled_step.round()).abs() < 1e-6 {
        Some(0)
    } else if scaled_step >= 0.1 {
        Some(1)
    } else if scaled_step >= 0.01 {
        Some(2)
    } else {
        Some(3)
    }
}

fn format_tick_number(value: f64, decimals: Option<u8>) -> String {
    if value.abs() >= 1e9 {
        return format!("{value:.2e}");
    }
    if (value - value.round()).abs() < 1e-9 && value.abs() < 1e6 {
        return format!("{:.0}", value.round());
    }
    let raw = format_number(value, decimals, 3);
    trim_trailing_zeros(&raw)
}

fn infer_tick_decimals(step: f64, abs_v: f64) -> Option<u8> {
    if !step.is_finite() || step <= 0.0 {
        return None;
    }
    if abs_v >= 1_000.0 || abs_v == 0.0 {
        return None;
    }
    if step >= 1.0 && (step - step.round()).abs() < 1e-6 {
        Some(0)
    } else if step >= 0.1 {
        Some(1)
    } else if step >= 0.01 {
        Some(2)
    } else {
        Some(3)
    }
}

fn simple_text(s: &str) -> FormattedValue {
    FormattedValue {
        text: s.to_owned(),
        prefix: String::new(),
        number: s.to_owned(),
        suffix: String::new(),
        unknown_unit: None,
    }
}

fn format_plain(value: f64, decimals: Option<u8>, sig_figs: u8) -> FormattedValue {
    let abs = value.abs();
    if abs >= 1e9 || (abs > 0.0 && abs < 1e-4) {
        return format_si(value, "", false, decimals, sig_figs);
    }
    let number = format_number(value, decimals, sig_figs);
    FormattedValue {
        text: number.clone(),
        prefix: String::new(),
        number,
        suffix: String::new(),
        unknown_unit: None,
    }
}

fn format_with_suffix(
    value: f64,
    suffix: &str,
    decimals: Option<u8>,
    sig_figs: u8,
) -> FormattedValue {
    let abs = value.abs();
    if abs >= 1e6 {
        let scaled = format_si(value, "", false, decimals, sig_figs);
        let combined_suffix = format!("{}{suffix}", scaled.suffix);
        return FormattedValue {
            text: format!("{}{combined_suffix}", scaled.number),
            prefix: String::new(),
            number: scaled.number,
            suffix: combined_suffix,
            unknown_unit: None,
        };
    }
    let number = format_number(value, decimals, sig_figs);
    FormattedValue {
        text: format!("{number}{suffix}"),
        prefix: String::new(),
        number,
        suffix: suffix.to_owned(),
        unknown_unit: None,
    }
}

fn format_si(
    value: f64,
    base_unit: &str,
    attach_prefix_to_number: bool,
    decimals: Option<u8>,
    sig_figs: u8,
) -> FormattedValue {
    const PREFIXES: &[&str] = &["", "K", "M", "G", "T", "P", "E"];
    let abs = value.abs();
    if abs >= 1e21 {
        let number = format!("{value:.2e}");
        let suffix = if base_unit.is_empty() {
            String::new()
        } else {
            format!(" {base_unit}")
        };
        return FormattedValue {
            text: format!("{number}{suffix}"),
            prefix: String::new(),
            number,
            suffix,
            unknown_unit: None,
        };
    }
    let mut scaled = value;
    let mut idx = 0usize;
    while scaled.abs() >= 1000.0 && idx + 1 < PREFIXES.len() {
        scaled /= 1000.0;
        idx += 1;
    }
    let p = PREFIXES.get(idx).copied().unwrap_or("");
    let suffix = match (p.is_empty(), base_unit.is_empty()) {
        (true, true) => String::new(),
        (false, true) => format!(" {p}"),
        (true, false) => format!(" {base_unit}"),
        (false, false) if attach_prefix_to_number => format!("{p} {base_unit}"),
        (false, false) => format!(" {p}{base_unit}"),
    };
    let number = format_number(scaled, decimals, sig_figs);
    FormattedValue {
        text: format!("{number}{suffix}"),
        prefix: String::new(),
        number,
        suffix,
        unknown_unit: None,
    }
}

fn format_scaled(
    value: f64,
    base: f64,
    units: &[&str],
    decimals: Option<u8>,
    sig_figs: u8,
) -> FormattedValue {
    let mut scaled = value;
    let mut idx = 0usize;
    while scaled.abs() >= base && idx + 1 < units.len() {
        scaled /= base;
        idx += 1;
    }
    let suffix = units.get(idx).copied().unwrap_or("");
    let number = if scaled.abs() >= 1e9 {
        format!("{scaled:.2e}")
    } else {
        format_number(scaled, decimals, sig_figs)
    };
    FormattedValue {
        text: format!("{number}{suffix}"),
        prefix: String::new(),
        number,
        suffix: suffix.to_owned(),
        unknown_unit: None,
    }
}

fn format_time_seconds(
    seconds: f64,
    zero_suffix: &str,
    decimals: Option<u8>,
    sig_figs: u8,
) -> FormattedValue {
    const YEAR_S: f64 = 365.0 * 86_400.0;
    let abs = seconds.abs();
    let (val, suffix) = if abs == 0.0 {
        (0.0, zero_suffix)
    } else if abs < 1e-6 {
        (seconds * 1e9, " ns")
    } else if abs < 1e-3 {
        (seconds * 1e6, " µs")
    } else if abs < 1.0 {
        (seconds * 1e3, " ms")
    } else if abs < 60.0 {
        (seconds, " s")
    } else if abs < 3_600.0 {
        (seconds / 60.0, " m")
    } else if abs < 86_400.0 {
        (seconds / 3_600.0, " h")
    } else if abs < YEAR_S {
        (seconds / 86_400.0, " d")
    } else if abs < YEAR_S * 1_000.0 {
        (seconds / YEAR_S, " y")
    } else if abs < YEAR_S * 1_000_000.0 {
        (seconds / (YEAR_S * 1_000.0), " Ky")
    } else {
        (seconds / (YEAR_S * 1_000_000.0), " My")
    };
    let number = format_number(val, decimals, sig_figs);
    FormattedValue {
        text: format!("{number}{suffix}"),
        prefix: String::new(),
        number,
        suffix: suffix.to_owned(),
        unknown_unit: None,
    }
}

fn format_number(value: f64, decimals: Option<u8>, sig_figs: u8) -> String {
    let v = if value.abs() < 1e-12 { 0.0 } else { value };
    if let Some(d) = decimals {
        let d = usize::from(d.min(6));
        return format!("{v:.d$}");
    }
    let abs = v.abs();
    if abs == 0.0 {
        return "0".to_owned();
    }
    if (v - v.round()).abs() < 1e-9 && abs < 1e6 {
        return format!("{:.0}", v.round());
    }
    let digits_before = abs.log10().floor() as i32 + 1;
    let target_sig = i32::from(sig_figs.clamp(1, 6));
    let d = (target_sig - digits_before).clamp(0, 6) as usize;
    let raw = format!("{v:.d$}");
    trim_trailing_zeros(&raw)
}

fn trim_trailing_zeros(s: &str) -> String {
    if !s.contains('.') {
        return s.to_owned();
    }
    let trimmed = s.trim_end_matches('0').trim_end_matches('.');
    if trimmed == "-0" {
        "0".to_owned()
    } else {
        trimmed.to_owned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_common_grafana_units() {
        assert_eq!(format_value(42.5, Some("percent"), Some(1)).text, "42.5%");
        assert_eq!(
            format_value(0.825, Some("percentunit"), Some(1)).text,
            "82.5%"
        );
        assert_eq!(format_value(1536.0, Some("bytes"), Some(1)).text, "1.5 KiB");
        assert_eq!(
            format_value(1500.0, Some("decbytes"), Some(1)).text,
            "1.5 KB"
        );
        assert_eq!(format_value(250.0, Some("ms"), Some(0)).text, "250 ms");
        assert_eq!(format_value(1500.0, Some("ms"), Some(2)).text, "1.50 s");
        assert_eq!(
            format_value(1_250_000.0, Some("reqps"), Some(2)).text,
            "1.25M req/s"
        );
        assert_eq!(
            format_value(5_400.0, Some("reqps"), None).text,
            "5.4K req/s"
        );
        assert_eq!(format_value(1e18, Some("short"), Some(1)).text, "1.0 E");
        assert_eq!(format_value(f64::NAN, Some("ms"), None).text, "NaN");
    }

    #[test]
    fn auto_precision_keeps_neighboring_values_distinguishable() {
        let regions = format_values_auto(
            &[4820.0, 3940.0, 2180.0, 1460.0, 600.0],
            Some("reqps"),
            None,
        );
        let texts: Vec<&str> = regions.iter().map(|f| f.text.as_str()).collect();
        assert_eq!(
            texts,
            vec![
                "4.82K req/s",
                "3.94K req/s",
                "2.18K req/s",
                "1.46K req/s",
                "600 req/s",
            ]
        );

        // Close neighbors that would collide at 3 sig figs automatically step up to 4 sig figs.
        let tight = format_values_auto(&[5411.0, 5414.0], Some("reqps"), None);
        assert_eq!(tight[0].text, "5.411K req/s");
        assert_eq!(tight[1].text, "5.414K req/s");
        assert_ne!(tight[0].text, tight[1].text);

        let close_ms = format_values_auto(&[100.2, 100.4], Some("ms"), None);
        assert_eq!(close_ms[0].text, "100.2 ms");
        assert_eq!(close_ms[1].text, "100.4 ms");

        // Axis ticks for reqps write plain "0" instead of "0K req/s" and never "Kreq/s".
        let rate_ticks = format_axis_ticks_consistent(&[0.0, 500.0, 1000.0], Some("reqps"), 500.0);
        assert_eq!(rate_ticks, vec!["0", "0.5K req/s", "1K req/s"]);
    }

    #[test]
    fn reports_unknown_units() {
        let f = format_value(10.0, Some("widgets_per_fortnight"), None);
        assert_eq!(f.unknown_unit.as_deref(), Some("widgets_per_fortnight"));
        assert!(!is_known_unit("widgets_per_fortnight"));
    }

    #[test]
    fn axis_ticks_share_one_consistent_unit() {
        let ms_ticks =
            format_axis_ticks_consistent(&[0.0, 30.0, 60.0, 90.0, 120.0, 150.0], Some("ms"), 30.0);
        assert_eq!(
            ms_ticks,
            vec!["0 ms", "30 ms", "60 ms", "90 ms", "120 ms", "150 ms"]
        );

        let sec_ticks =
            format_axis_ticks_consistent(&[0.0, 500.0, 1000.0, 1500.0, 2000.0], Some("ms"), 500.0);
        assert_eq!(sec_ticks, vec!["0 s", "0.5 s", "1 s", "1.5 s", "2 s"]);

        let byte_ticks =
            format_axis_ticks_consistent(&[0.0, 1024.0, 2048.0, 4096.0], Some("bytes"), 1024.0);
        assert_eq!(byte_ticks, vec!["0 KiB", "1 KiB", "2 KiB", "4 KiB"]);
    }
}
