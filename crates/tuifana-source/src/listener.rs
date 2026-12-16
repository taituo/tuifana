//! Listener ingestion API (`tuifana listen` & `tuifana serve`).
//!
//! Accepts metrics from any local or forwarded emitter into the unified `tuifana-store`:
//! - **Unix domain socket (`0600`)**: JSON lines and Influx line protocol.
//! - **Optional HTTP strictly bound to `127.0.0.1` with bearer token**:
//!   - `POST /ingest/jsonl` — newline-delimited JSON
//!   - `POST /ingest/influx` or `POST /write` — InfluxDB line protocol
//!   - `POST /api/v1/write` — Prometheus remote write (Snappy + protobuf)
//!   - `POST /v1/metrics` — OTLP metrics over HTTP (JSON, optional `gzip`)
//!   - `GET /health`, `GET /stats` — health and exact accepted/dropped counters
//!
//! Enforces strict body size, series count, metric length, and label length limits with
//! explicit error responses and counted drops — never silent drops.

use flate2::read::GzDecoder;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::io::Read;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use thiserror::Error;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::TcpListener;
#[cfg(unix)]
use tokio::net::UnixListener;
use tokio::sync::mpsc;
use tuifana_store::{IngestSample, MetricsStore, SampleValue};

/// Strict ingestion limits guarding memory and cardinality.
#[derive(Debug, Clone, Copy)]
pub struct ListenerLimits {
    pub max_body_bytes: usize,
    pub max_series: usize,
    pub max_metric_len: usize,
    pub max_label_key_len: usize,
    pub max_label_val_len: usize,
    pub max_labels_per_sample: usize,
}

impl Default for ListenerLimits {
    fn default() -> Self {
        Self {
            max_body_bytes: 4 * 1024 * 1024,
            max_series: 50_000,
            max_metric_len: 256,
            max_label_key_len: 128,
            max_label_val_len: 512,
            max_labels_per_sample: 32,
        }
    }
}

/// Atomic ingestion counters — every accepted or dropped sample is explicitly counted.
#[derive(Debug, Default)]
pub struct ListenerStats {
    pub accepted_samples: AtomicU64,
    pub dropped_invalid: AtomicU64,
    pub dropped_body_too_large: AtomicU64,
    pub dropped_series_limit: AtomicU64,
    pub dropped_label_limit: AtomicU64,
    pub auth_rejected: AtomicU64,
    pub flush_batches: AtomicU64,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ListenerStatsSnapshot {
    pub accepted_samples: u64,
    pub dropped_invalid: u64,
    pub dropped_body_too_large: u64,
    pub dropped_series_limit: u64,
    pub dropped_label_limit: u64,
    pub auth_rejected: u64,
    pub flush_batches: u64,
}

impl ListenerStats {
    #[must_use]
    pub fn snapshot(&self) -> ListenerStatsSnapshot {
        ListenerStatsSnapshot {
            accepted_samples: self.accepted_samples.load(Ordering::Relaxed),
            dropped_invalid: self.dropped_invalid.load(Ordering::Relaxed),
            dropped_body_too_large: self.dropped_body_too_large.load(Ordering::Relaxed),
            dropped_series_limit: self.dropped_series_limit.load(Ordering::Relaxed),
            dropped_label_limit: self.dropped_label_limit.load(Ordering::Relaxed),
            auth_rejected: self.auth_rejected.load(Ordering::Relaxed),
            flush_batches: self.flush_batches.load(Ordering::Relaxed),
        }
    }
}

#[derive(Debug, Error)]
pub enum IngestError {
    #[error("payload exceeds maximum size of {max_bytes} bytes")]
    BodyTooLarge { max_bytes: usize },
    #[error("label limit exceeded: {0}")]
    LabelLimit(String),
    #[error("invalid payload: {0}")]
    Invalid(String),
    #[error("http bind address must be loopback (127.0.0.1), got {0}")]
    NonLoopbackBind(SocketAddr),
    #[error("http listener requires a non-empty bearer token")]
    MissingHttpToken,
    #[error("io error: {0}")]
    Io(#[from] std::io::Error),
}

/// Result of parsing a payload into validated `IngestSample`s plus explicit drop counts.
#[derive(Debug, Default)]
pub struct ParseOutcome {
    pub samples: Vec<IngestSample>,
    pub dropped_invalid: usize,
    pub dropped_label_limit: usize,
    pub first_error: Option<String>,
}

impl ParseOutcome {
    fn record_invalid(&mut self, msg: impl Into<String>) {
        self.dropped_invalid += 1;
        if self.first_error.is_none() {
            self.first_error = Some(msg.into());
        }
    }

    fn record_label_limit(&mut self, msg: impl Into<String>) {
        self.dropped_label_limit += 1;
        if self.first_error.is_none() {
            self.first_error = Some(msg.into());
        }
    }
}

fn validate_sample(
    source: &str,
    metric: &str,
    labels: &BTreeMap<String, String>,
    value: &SampleValue,
    limits: ListenerLimits,
) -> Result<(), IngestError> {
    if metric.is_empty() || metric.len() > limits.max_metric_len {
        return Err(IngestError::LabelLimit(format!(
            "metric length {} outside 1..={}",
            metric.len(),
            limits.max_metric_len
        )));
    }
    if source.len() > limits.max_label_val_len {
        return Err(IngestError::LabelLimit(format!(
            "source length {} exceeds {}",
            source.len(),
            limits.max_label_val_len
        )));
    }
    if labels.len() > limits.max_labels_per_sample {
        return Err(IngestError::LabelLimit(format!(
            "label count {} exceeds {}",
            labels.len(),
            limits.max_labels_per_sample
        )));
    }
    for (k, v) in labels {
        if k.is_empty() || k.len() > limits.max_label_key_len {
            return Err(IngestError::LabelLimit(format!(
                "label key length {} outside 1..={}",
                k.len(),
                limits.max_label_key_len
            )));
        }
        if v.len() > limits.max_label_val_len {
            return Err(IngestError::LabelLimit(format!(
                "label value length {} for '{k}' exceeds {}",
                v.len(),
                limits.max_label_val_len
            )));
        }
    }
    if let SampleValue::Number(v) = value
        && !v.is_finite()
    {
        return Err(IngestError::Invalid(format!(
            "non-finite numeric value for metric '{metric}'"
        )));
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// 1. JSON Lines parser
// ---------------------------------------------------------------------------

#[derive(Debug, Deserialize)]
struct JsonLineMetric {
    metric: String,
    #[serde(default)]
    value: Option<f64>,
    #[serde(default)]
    text: Option<String>,
    #[serde(default, alias = "timestamp_ms", alias = "time")]
    ts_ms: Option<i64>,
    #[serde(default)]
    source: Option<String>,
    #[serde(default)]
    labels: BTreeMap<String, String>,
}

/// Parse newline-delimited JSON metric records cleanly with strict limits and drop counts.
pub fn parse_jsonl_batch(
    bytes: &[u8],
    default_now_ms: i64,
    limits: ListenerLimits,
) -> Result<ParseOutcome, IngestError> {
    if bytes.len() > limits.max_body_bytes {
        return Err(IngestError::BodyTooLarge {
            max_bytes: limits.max_body_bytes,
        });
    }
    let text = std::str::from_utf8(bytes)
        .map_err(|e| IngestError::Invalid(format!("invalid UTF-8: {e}")))?;
    let mut out = ParseOutcome::default();

    for (line_no, raw_line) in text.lines().enumerate() {
        let line = raw_line.trim();
        if line.is_empty() {
            continue;
        }
        let parsed: JsonLineMetric = match serde_json::from_str(line) {
            Ok(v) => v,
            Err(e) => {
                out.record_invalid(format!("line {}: {e}", line_no + 1));
                continue;
            }
        };
        let sample_val = if let Some(v) = parsed.value {
            SampleValue::Number(v)
        } else if let Some(t) = parsed.text {
            SampleValue::Text(t)
        } else {
            out.record_invalid(format!(
                "line {}: missing 'value' or 'text' field",
                line_no + 1
            ));
            continue;
        };
        let source = parsed.source.unwrap_or_else(|| "listener".to_owned());
        let ts_ms = parsed.ts_ms.unwrap_or(default_now_ms);
        match validate_sample(&source, &parsed.metric, &parsed.labels, &sample_val, limits) {
            Ok(()) => out.samples.push(IngestSample {
                source,
                metric: parsed.metric,
                labels: parsed.labels,
                timestamp_ms: ts_ms,
                value: sample_val,
            }),
            Err(IngestError::LabelLimit(msg)) => {
                out.record_label_limit(format!("line {}: {msg}", line_no + 1));
            }
            Err(e) => {
                out.record_invalid(format!("line {}: {e}", line_no + 1));
            }
        }
    }
    Ok(out)
}

// ---------------------------------------------------------------------------
// 2. InfluxDB Line Protocol parser
// ---------------------------------------------------------------------------

/// Parse InfluxDB line protocol (`measurement,tag=val field=1.5 1734346800000000000`).
pub fn parse_influx_lp_batch(
    bytes: &[u8],
    default_now_ms: i64,
    limits: ListenerLimits,
) -> Result<ParseOutcome, IngestError> {
    if bytes.len() > limits.max_body_bytes {
        return Err(IngestError::BodyTooLarge {
            max_bytes: limits.max_body_bytes,
        });
    }
    let text = std::str::from_utf8(bytes)
        .map_err(|e| IngestError::Invalid(format!("invalid UTF-8: {e}")))?;
    let mut out = ParseOutcome::default();

    for (line_no, raw_line) in text.lines().enumerate() {
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let Some((meas_and_tags, rest)) = split_unescaped_space(line) else {
            out.record_invalid(format!("line {}: missing field set", line_no + 1));
            continue;
        };
        let (fields_str, ts_str) = match split_unescaped_space(rest.trim_start()) {
            Some((f, t)) => (f, Some(t.trim())),
            None => (rest.trim(), None),
        };

        let mut parts = split_unescaped_char(meas_and_tags, ',');
        let Some(measurement) = parts.first().map(|s| unescape_influx(s)) else {
            out.record_invalid(format!("line {}: empty measurement", line_no + 1));
            continue;
        };
        if measurement.is_empty() {
            out.record_invalid(format!("line {}: empty measurement", line_no + 1));
            continue;
        }
        let mut labels = BTreeMap::new();
        let mut bad_tag = false;
        for tag in parts.drain(1..) {
            let Some((k, v)) = split_first_unescaped(tag, '=') else {
                out.record_invalid(format!("line {}: invalid tag '{tag}'", line_no + 1));
                bad_tag = true;
                break;
            };
            labels.insert(unescape_influx(k), unescape_influx(v));
        }
        if bad_tag {
            continue;
        }

        let ts_ms = match ts_str {
            Some(ts_raw) if !ts_raw.is_empty() => match ts_raw.parse::<i64>() {
                Ok(n) => normalize_influx_timestamp_ms(n),
                Err(_) => {
                    out.record_invalid(format!(
                        "line {}: invalid timestamp '{ts_raw}'",
                        line_no + 1
                    ));
                    continue;
                }
            },
            _ => default_now_ms,
        };

        let field_items = split_influx_fields(fields_str);
        if field_items.is_empty() {
            out.record_invalid(format!("line {}: empty field set", line_no + 1));
            continue;
        }
        for item in field_items {
            let Some((fk_raw, fv_raw)) = split_first_unescaped(item, '=') else {
                out.record_invalid(format!("line {}: invalid field '{item}'", line_no + 1));
                continue;
            };
            let fk = unescape_influx(fk_raw);
            let metric = if fk == "value" {
                measurement.clone()
            } else {
                format!("{measurement}_{fk}")
            };
            let Some(val) = parse_influx_field_value(fv_raw) else {
                out.record_invalid(format!(
                    "line {}: invalid field value '{fv_raw}'",
                    line_no + 1
                ));
                continue;
            };
            match validate_sample("listener", &metric, &labels, &val, limits) {
                Ok(()) => out.samples.push(IngestSample {
                    source: "listener".to_owned(),
                    metric,
                    labels: labels.clone(),
                    timestamp_ms: ts_ms,
                    value: val,
                }),
                Err(IngestError::LabelLimit(msg)) => {
                    out.record_label_limit(format!("line {}: {msg}", line_no + 1));
                }
                Err(e) => out.record_invalid(format!("line {}: {e}", line_no + 1)),
            }
        }
    }

    Ok(out)
}

fn normalize_influx_timestamp_ms(raw: i64) -> i64 {
    let abs = raw.abs();
    if abs >= 100_000_000_000_000_000 {
        // Nanoseconds -> ms
        raw / 1_000_000
    } else if abs >= 100_000_000_000_000 {
        // Microseconds -> ms
        raw / 1_000
    } else if abs >= 100_000_000_000 {
        // Already milliseconds
        raw
    } else {
        // Seconds -> ms
        raw.saturating_mul(1_000)
    }
}

fn parse_influx_field_value(raw: &str) -> Option<SampleValue> {
    if raw.len() >= 2 && raw.starts_with('"') && raw.ends_with('"') {
        let inner = raw.get(1..raw.len() - 1)?;
        return Some(SampleValue::Text(inner.replace("\\\"", "\"")));
    }
    if let Some(int_str) = raw.strip_suffix('i') {
        return int_str
            .parse::<i64>()
            .ok()
            .map(|v| SampleValue::Number(v as f64));
    }
    if let Some(uint_str) = raw.strip_suffix('u') {
        return uint_str
            .parse::<u64>()
            .ok()
            .map(|v| SampleValue::Number(v as f64));
    }
    match raw {
        "t" | "T" | "true" | "TRUE" | "True" => return Some(SampleValue::Number(1.0)),
        "f" | "F" | "false" | "FALSE" | "False" => return Some(SampleValue::Number(0.0)),
        _ => {}
    }
    raw.parse::<f64>().ok().map(SampleValue::Number)
}

fn split_unescaped_space(s: &str) -> Option<(&str, &str)> {
    let mut escaped = false;
    let mut in_quotes = false;
    for (idx, ch) in s.char_indices() {
        if escaped {
            escaped = false;
            continue;
        }
        if ch == '\\' {
            escaped = true;
            continue;
        }
        if ch == '"' {
            in_quotes = !in_quotes;
            continue;
        }
        if !in_quotes && ch == ' ' {
            return Some((s.get(..idx)?, s.get(idx + 1..)?));
        }
    }
    None
}

fn split_unescaped_char(s: &str, delim: char) -> Vec<&str> {
    let mut out = Vec::new();
    let mut start = 0usize;
    let mut escaped = false;
    for (idx, ch) in s.char_indices() {
        if escaped {
            escaped = false;
            continue;
        }
        if ch == '\\' {
            escaped = true;
            continue;
        }
        if ch == delim {
            if let Some(part) = s.get(start..idx) {
                out.push(part);
            }
            start = idx + delim.len_utf8();
        }
    }
    if let Some(tail) = s.get(start..) {
        out.push(tail);
    }
    out
}

fn split_influx_fields(s: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut start = 0usize;
    let mut escaped = false;
    let mut in_quotes = false;
    for (idx, ch) in s.char_indices() {
        if escaped {
            escaped = false;
            continue;
        }
        if ch == '\\' {
            escaped = true;
            continue;
        }
        if ch == '"' {
            in_quotes = !in_quotes;
            continue;
        }
        if !in_quotes && ch == ',' {
            if let Some(part) = s.get(start..idx)
                && !part.is_empty()
            {
                out.push(part);
            }
            start = idx + 1;
        }
    }
    if let Some(tail) = s.get(start..)
        && !tail.is_empty()
    {
        out.push(tail);
    }
    out
}

fn split_first_unescaped(s: &str, delim: char) -> Option<(&str, &str)> {
    let mut escaped = false;
    for (idx, ch) in s.char_indices() {
        if escaped {
            escaped = false;
            continue;
        }
        if ch == '\\' {
            escaped = true;
            continue;
        }
        if ch == delim {
            return Some((s.get(..idx)?, s.get(idx + delim.len_utf8()..)?));
        }
    }
    None
}

fn unescape_influx(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars();
    while let Some(ch) = chars.next() {
        if ch == '\\'
            && let Some(next) = chars.next()
        {
            out.push(next);
            continue;
        }
        out.push(ch);
    }
    out
}

// ---------------------------------------------------------------------------
// 3. Prometheus Remote Write parser (pure zero-unsafe Snappy + protobuf)
// ---------------------------------------------------------------------------

/// Decode a Snappy-compressed Prometheus Remote Write `WriteRequest` protobuf payload.
pub fn parse_prom_remote_write(
    compressed: &[u8],
    limits: ListenerLimits,
) -> Result<ParseOutcome, IngestError> {
    if compressed.len() > limits.max_body_bytes {
        return Err(IngestError::BodyTooLarge {
            max_bytes: limits.max_body_bytes,
        });
    }
    let raw = snappy_decompress_block(compressed, limits.max_body_bytes.saturating_mul(4))?;
    parse_prom_write_request_proto(&raw, limits)
}

/// Pure, zero-unsafe Snappy raw-block decompressor with strict output-size cap.
pub fn snappy_decompress_block(src: &[u8], max_out: usize) -> Result<Vec<u8>, IngestError> {
    let mut pos = 0usize;
    let expected_len = read_varint_u64(src, &mut pos)? as usize;
    if expected_len > max_out {
        return Err(IngestError::BodyTooLarge { max_bytes: max_out });
    }
    let mut out = Vec::with_capacity(expected_len.min(65_536));

    while pos < src.len() {
        let tag = *src
            .get(pos)
            .ok_or_else(|| IngestError::Invalid("truncated snappy tag".to_owned()))?;
        pos += 1;
        let tag_type = tag & 0x03;
        match tag_type {
            0 => {
                // Literal
                let len_minus_1 = usize::from(tag >> 2);
                let lit_len = if len_minus_1 < 60 {
                    len_minus_1 + 1
                } else {
                    let extra_bytes = len_minus_1 - 59;
                    if pos + extra_bytes > src.len() {
                        return Err(IngestError::Invalid(
                            "truncated snappy literal length".to_owned(),
                        ));
                    }
                    let mut n = 0usize;
                    for shift in 0..extra_bytes {
                        let b = *src.get(pos + shift).ok_or_else(|| {
                            IngestError::Invalid("truncated snappy literal length".to_owned())
                        })?;
                        n |= usize::from(b) << (shift * 8);
                    }
                    pos += extra_bytes;
                    n + 1
                };
                if pos + lit_len > src.len() || out.len() + lit_len > expected_len {
                    return Err(IngestError::Invalid(
                        "snappy literal exceeds bounds".to_owned(),
                    ));
                }
                let slice = src
                    .get(pos..pos + lit_len)
                    .ok_or_else(|| IngestError::Invalid("snappy literal OOB".to_owned()))?;
                out.extend_from_slice(slice);
                pos += lit_len;
            }
            1 => {
                // Copy with 1-byte offset
                let len = usize::from((tag >> 2) & 0x07) + 4;
                let lo =
                    usize::from(*src.get(pos).ok_or_else(|| {
                        IngestError::Invalid("truncated snappy copy1".to_owned())
                    })?);
                pos += 1;
                let offset = (usize::from(tag & 0xE0) << 3) | lo;
                snappy_copy(&mut out, offset, len, expected_len)?;
            }
            2 => {
                // Copy with 2-byte offset
                let len = usize::from(tag >> 2) + 1;
                if pos + 2 > src.len() {
                    return Err(IngestError::Invalid("truncated snappy copy2".to_owned()));
                }
                let b0 =
                    usize::from(*src.get(pos).ok_or_else(|| {
                        IngestError::Invalid("truncated snappy copy2".to_owned())
                    })?);
                let b1 =
                    usize::from(*src.get(pos + 1).ok_or_else(|| {
                        IngestError::Invalid("truncated snappy copy2".to_owned())
                    })?);
                pos += 2;
                let offset = b0 | (b1 << 8);
                snappy_copy(&mut out, offset, len, expected_len)?;
            }
            _ => {
                // Copy with 4-byte offset
                let len = usize::from(tag >> 2) + 1;
                if pos + 4 > src.len() {
                    return Err(IngestError::Invalid("truncated snappy copy4".to_owned()));
                }
                let mut offset = 0usize;
                for shift in 0..4 {
                    let b = *src
                        .get(pos + shift)
                        .ok_or_else(|| IngestError::Invalid("truncated snappy copy4".to_owned()))?;
                    offset |= usize::from(b) << (shift * 8);
                }
                pos += 4;
                snappy_copy(&mut out, offset, len, expected_len)?;
            }
        }
    }

    if out.len() != expected_len {
        return Err(IngestError::Invalid(format!(
            "snappy length mismatch: expected {expected_len}, got {}",
            out.len()
        )));
    }
    Ok(out)
}

fn snappy_copy(
    out: &mut Vec<u8>,
    offset: usize,
    len: usize,
    expected_len: usize,
) -> Result<(), IngestError> {
    if offset == 0 || offset > out.len() || out.len() + len > expected_len {
        return Err(IngestError::Invalid(
            "invalid snappy back-reference".to_owned(),
        ));
    }
    for _ in 0..len {
        let idx = out.len() - offset;
        let b = *out
            .get(idx)
            .ok_or_else(|| IngestError::Invalid("snappy copy index error".to_owned()))?;
        out.push(b);
    }
    Ok(())
}

/// Minimal Snappy literal-only encoder (useful for tests and loopback remote-write producers).
#[must_use]
pub fn snappy_compress_literals(raw: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(raw.len() + 16);
    write_varint_u64(&mut out, raw.len() as u64);
    let mut pos = 0usize;
    while pos < raw.len() {
        let chunk_len = (raw.len() - pos).min(60);
        out.push(((chunk_len - 1) as u8) << 2);
        if let Some(chunk) = raw.get(pos..pos + chunk_len) {
            out.extend_from_slice(chunk);
        }
        pos += chunk_len;
    }
    out
}

fn write_varint_u64(out: &mut Vec<u8>, mut v: u64) {
    loop {
        let mut byte = (v & 0x7F) as u8;
        v >>= 7;
        if v != 0 {
            byte |= 0x80;
        }
        out.push(byte);
        if v == 0 {
            break;
        }
    }
}

fn read_varint_u64(buf: &[u8], pos: &mut usize) -> Result<u64, IngestError> {
    let mut result = 0u64;
    let mut shift = 0u32;
    loop {
        let b = *buf
            .get(*pos)
            .ok_or_else(|| IngestError::Invalid("truncated varint".to_owned()))?;
        *pos += 1;
        result |= u64::from(b & 0x7F) << shift;
        if (b & 0x80) == 0 {
            return Ok(result);
        }
        shift += 7;
        if shift >= 64 {
            return Err(IngestError::Invalid("varint overflow".to_owned()));
        }
    }
}

fn read_proto_bytes<'a>(buf: &'a [u8], pos: &mut usize) -> Result<&'a [u8], IngestError> {
    let len = read_varint_u64(buf, pos)? as usize;
    let end = pos
        .checked_add(len)
        .ok_or_else(|| IngestError::Invalid("protobuf length overflow".to_owned()))?;
    let slice = buf
        .get(*pos..end)
        .ok_or_else(|| IngestError::Invalid("truncated protobuf bytes".to_owned()))?;
    *pos = end;
    Ok(slice)
}

fn skip_proto_field(buf: &[u8], pos: &mut usize, wire_type: u64) -> Result<(), IngestError> {
    match wire_type {
        0 => {
            let _ = read_varint_u64(buf, pos)?;
            Ok(())
        }
        1 => {
            *pos = pos
                .checked_add(8)
                .filter(|&e| e <= buf.len())
                .ok_or_else(|| IngestError::Invalid("truncated 64-bit field".to_owned()))?;
            Ok(())
        }
        2 => {
            let _ = read_proto_bytes(buf, pos)?;
            Ok(())
        }
        5 => {
            *pos = pos
                .checked_add(4)
                .filter(|&e| e <= buf.len())
                .ok_or_else(|| IngestError::Invalid("truncated 32-bit field".to_owned()))?;
            Ok(())
        }
        _ => Err(IngestError::Invalid(format!(
            "unsupported protobuf wire type {wire_type}"
        ))),
    }
}

fn parse_prom_write_request_proto(
    buf: &[u8],
    limits: ListenerLimits,
) -> Result<ParseOutcome, IngestError> {
    let mut out = ParseOutcome::default();
    let mut pos = 0usize;
    while pos < buf.len() {
        let key = read_varint_u64(buf, &mut pos)?;
        let field_num = key >> 3;
        let wire_type = key & 0x07;
        if field_num == 1 && wire_type == 2 {
            let ts_bytes = read_proto_bytes(buf, &mut pos)?;
            parse_prom_timeseries_proto(ts_bytes, limits, &mut out)?;
        } else {
            skip_proto_field(buf, &mut pos, wire_type)?;
        }
    }
    Ok(out)
}

fn parse_prom_timeseries_proto(
    buf: &[u8],
    limits: ListenerLimits,
    out: &mut ParseOutcome,
) -> Result<(), IngestError> {
    let mut labels = BTreeMap::new();
    let mut samples: Vec<(f64, i64)> = Vec::new();
    let mut pos = 0usize;

    while pos < buf.len() {
        let key = read_varint_u64(buf, &mut pos)?;
        let field_num = key >> 3;
        let wire_type = key & 0x07;
        match (field_num, wire_type) {
            (1, 2) => {
                // Label { name = 1, value = 2 }
                let lb = read_proto_bytes(buf, &mut pos)?;
                let mut lp = 0usize;
                let mut lname = String::new();
                let mut lval = String::new();
                while lp < lb.len() {
                    let lk = read_varint_u64(lb, &mut lp)?;
                    match (lk >> 3, lk & 0x07) {
                        (1, 2) => {
                            let s = read_proto_bytes(lb, &mut lp)?;
                            lname = std::str::from_utf8(s)
                                .map_err(|e| IngestError::Invalid(format!("label utf8: {e}")))?
                                .to_owned();
                        }
                        (2, 2) => {
                            let s = read_proto_bytes(lb, &mut lp)?;
                            lval = std::str::from_utf8(s)
                                .map_err(|e| IngestError::Invalid(format!("label utf8: {e}")))?
                                .to_owned();
                        }
                        (_, wt) => skip_proto_field(lb, &mut lp, wt)?,
                    }
                }
                if !lname.is_empty() {
                    labels.insert(lname, lval);
                }
            }
            (2, 2) => {
                // Sample { value = 1 (double / fixed64), timestamp = 2 (int64 varint ms) }
                let sb = read_proto_bytes(buf, &mut pos)?;
                let mut sp = 0usize;
                let mut val = 0.0_f64;
                let mut ts_ms = 0_i64;
                while sp < sb.len() {
                    let sk = read_varint_u64(sb, &mut sp)?;
                    match (sk >> 3, sk & 0x07) {
                        (1, 1) => {
                            let raw8 = sb.get(sp..sp + 8).ok_or_else(|| {
                                IngestError::Invalid("truncated sample double".to_owned())
                            })?;
                            sp += 8;
                            let mut arr = [0u8; 8];
                            arr.copy_from_slice(raw8);
                            val = f64::from_le_bytes(arr);
                        }
                        (2, 0) => {
                            ts_ms = read_varint_u64(sb, &mut sp)? as i64;
                        }
                        (_, wt) => skip_proto_field(sb, &mut sp, wt)?,
                    }
                }
                samples.push((val, ts_ms));
            }
            (_, wt) => skip_proto_field(buf, &mut pos, wt)?,
        }
    }

    let Some(metric) = labels.remove("__name__") else {
        for _ in samples {
            out.record_invalid("prometheus timeseries missing __name__ label");
        }
        return Ok(());
    };

    for (val, ts_ms) in samples {
        let sv = SampleValue::Number(val);
        match validate_sample("prom_remote_write", &metric, &labels, &sv, limits) {
            Ok(()) => out.samples.push(IngestSample {
                source: "prom_remote_write".to_owned(),
                metric: metric.clone(),
                labels: labels.clone(),
                timestamp_ms: ts_ms,
                value: sv,
            }),
            Err(IngestError::LabelLimit(msg)) => out.record_label_limit(msg),
            Err(e) => out.record_invalid(e.to_string()),
        }
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// 4. OTLP Metrics over HTTP (JSON + optional gzip)
// ---------------------------------------------------------------------------

/// Parse an OpenTelemetry `ExportMetricsServiceRequest` JSON payload (optionally gzipped).
pub fn parse_otlp_metrics_json(
    bytes: &[u8],
    is_gzip: bool,
    default_now_ms: i64,
    limits: ListenerLimits,
) -> Result<ParseOutcome, IngestError> {
    if bytes.len() > limits.max_body_bytes {
        return Err(IngestError::BodyTooLarge {
            max_bytes: limits.max_body_bytes,
        });
    }
    let decoded_buf: Vec<u8>;
    let json_bytes = if is_gzip {
        let mut decoder = GzDecoder::new(bytes);
        let max_unzip = limits.max_body_bytes.saturating_mul(4) as u64;
        let mut limited = (&mut decoder).take(max_unzip + 1);
        let mut buf = Vec::new();
        limited
            .read_to_end(&mut buf)
            .map_err(|e| IngestError::Invalid(format!("invalid gzip payload: {e}")))?;
        if buf.len() as u64 > max_unzip {
            return Err(IngestError::BodyTooLarge {
                max_bytes: max_unzip as usize,
            });
        }
        decoded_buf = buf;
        &decoded_buf
    } else {
        bytes
    };

    let root: serde_json::Value = serde_json::from_slice(json_bytes)
        .map_err(|e| IngestError::Invalid(format!("invalid OTLP JSON: {e}")))?;
    let mut out = ParseOutcome::default();

    let Some(res_metrics) = root
        .get("resourceMetrics")
        .and_then(serde_json::Value::as_array)
    else {
        return Err(IngestError::Invalid(
            "OTLP payload missing 'resourceMetrics' array".to_owned(),
        ));
    };

    for rm in res_metrics {
        let mut res_labels = BTreeMap::new();
        if let Some(attrs) = rm
            .get("resource")
            .and_then(|r| r.get("attributes"))
            .and_then(serde_json::Value::as_array)
        {
            extract_otlp_attrs(attrs, &mut res_labels);
        }
        let Some(scope_metrics) = rm.get("scopeMetrics").and_then(serde_json::Value::as_array)
        else {
            continue;
        };
        for sm in scope_metrics {
            let Some(metrics) = sm.get("metrics").and_then(serde_json::Value::as_array) else {
                continue;
            };
            for m in metrics {
                let Some(name) = m.get("name").and_then(serde_json::Value::as_str) else {
                    out.record_invalid("OTLP metric missing 'name'");
                    continue;
                };
                // Gauge or Sum
                for kind in ["gauge", "sum"] {
                    if let Some(dps) = m
                        .get(kind)
                        .and_then(|k| k.get("dataPoints"))
                        .and_then(serde_json::Value::as_array)
                    {
                        for dp in dps {
                            let mut labels = res_labels.clone();
                            if let Some(attrs) =
                                dp.get("attributes").and_then(serde_json::Value::as_array)
                            {
                                extract_otlp_attrs(attrs, &mut labels);
                            }
                            let ts_ms = parse_otlp_time_ms(dp).unwrap_or(default_now_ms);
                            let Some(val) = parse_otlp_number(dp) else {
                                out.record_invalid(format!(
                                    "OTLP {kind} datapoint for '{name}' missing numeric value"
                                ));
                                continue;
                            };
                            let sv = SampleValue::Number(val);
                            match validate_sample("otlp", name, &labels, &sv, limits) {
                                Ok(()) => out.samples.push(IngestSample {
                                    source: "otlp".to_owned(),
                                    metric: name.to_owned(),
                                    labels,
                                    timestamp_ms: ts_ms,
                                    value: sv,
                                }),
                                Err(IngestError::LabelLimit(msg)) => out.record_label_limit(msg),
                                Err(e) => out.record_invalid(e.to_string()),
                            }
                        }
                    }
                }
                // Histogram sum & count
                if let Some(dps) = m
                    .get("histogram")
                    .and_then(|k| k.get("dataPoints"))
                    .and_then(serde_json::Value::as_array)
                {
                    for dp in dps {
                        let mut labels = res_labels.clone();
                        if let Some(attrs) =
                            dp.get("attributes").and_then(serde_json::Value::as_array)
                        {
                            extract_otlp_attrs(attrs, &mut labels);
                        }
                        let ts_ms = parse_otlp_time_ms(dp).unwrap_or(default_now_ms);
                        for (suffix, field) in [("_sum", "sum"), ("_count", "count")] {
                            if let Some(v) = dp.get(field).and_then(json_value_as_f64) {
                                let mname = format!("{name}{suffix}");
                                let sv = SampleValue::Number(v);
                                match validate_sample("otlp", &mname, &labels, &sv, limits) {
                                    Ok(()) => out.samples.push(IngestSample {
                                        source: "otlp".to_owned(),
                                        metric: mname,
                                        labels: labels.clone(),
                                        timestamp_ms: ts_ms,
                                        value: sv,
                                    }),
                                    Err(IngestError::LabelLimit(msg)) => {
                                        out.record_label_limit(msg)
                                    }
                                    Err(e) => out.record_invalid(e.to_string()),
                                }
                            }
                        }
                    }
                }
            }
        }
    }

    Ok(out)
}

fn extract_otlp_attrs(attrs: &[serde_json::Value], out: &mut BTreeMap<String, String>) {
    for a in attrs {
        let Some(k) = a.get("key").and_then(serde_json::Value::as_str) else {
            continue;
        };
        let Some(vobj) = a.get("value") else {
            continue;
        };
        let val_str = vobj
            .get("stringValue")
            .and_then(serde_json::Value::as_str)
            .map(ToOwned::to_owned)
            .or_else(|| {
                vobj.get("intValue").and_then(|v| {
                    v.as_str()
                        .map(ToOwned::to_owned)
                        .or_else(|| v.as_i64().map(|n| n.to_string()))
                })
            })
            .or_else(|| {
                vobj.get("doubleValue")
                    .and_then(serde_json::Value::as_f64)
                    .map(|f| f.to_string())
            })
            .or_else(|| {
                vobj.get("boolValue")
                    .and_then(serde_json::Value::as_bool)
                    .map(|b| b.to_string())
            });
        if let Some(vs) = val_str {
            out.insert(k.to_owned(), vs);
        }
    }
}

fn parse_otlp_time_ms(dp: &serde_json::Value) -> Option<i64> {
    let raw = dp.get("timeUnixNano")?;
    let nanos = raw
        .as_i64()
        .or_else(|| raw.as_str().and_then(|s| s.parse::<i64>().ok()))?;
    Some(nanos / 1_000_000)
}

fn parse_otlp_number(dp: &serde_json::Value) -> Option<f64> {
    dp.get("asDouble")
        .and_then(json_value_as_f64)
        .or_else(|| dp.get("asInt").and_then(json_value_as_f64))
}

fn json_value_as_f64(v: &serde_json::Value) -> Option<f64> {
    v.as_f64()
        .or_else(|| v.as_i64().map(|n| n as f64))
        .or_else(|| v.as_u64().map(|n| n as f64))
        .or_else(|| v.as_str().and_then(|s| s.parse::<f64>().ok()))
}

// ---------------------------------------------------------------------------
// Async batched StoreWriter + Unix socket (0600) + 127.0.0.1 Token HTTP server
// ---------------------------------------------------------------------------

/// Configuration for running `ListenerServer` (`tuifana listen` / `tuifana serve`).
#[derive(Debug, Clone)]
pub struct ListenerConfig {
    pub unix_socket: Option<PathBuf>,
    pub http_bind: Option<SocketAddr>,
    pub http_token: Option<String>,
    pub limits: ListenerLimits,
    /// Maximum interval between SQLite WAL batch commits (default 250 ms so SIGKILL
    /// loses strictly less than the last second).
    pub flush_interval: Duration,
    pub max_batch_samples: usize,
}

impl Default for ListenerConfig {
    fn default() -> Self {
        Self {
            unix_socket: None,
            http_bind: None,
            http_token: None,
            limits: ListenerLimits::default(),
            flush_interval: Duration::from_millis(250),
            max_batch_samples: 10_000,
        }
    }
}

impl ListenerConfig {
    pub fn validate(&self) -> Result<(), IngestError> {
        if let Some(addr) = self.http_bind {
            if !addr.ip().is_loopback() {
                return Err(IngestError::NonLoopbackBind(addr));
            }
            if self
                .http_token
                .as_deref()
                .is_none_or(|t| t.trim().is_empty())
            {
                return Err(IngestError::MissingHttpToken);
            }
        }
        Ok(())
    }
}

/// Running listener server with bound addresses, live stats, and clean shutdown trigger.
pub struct RunningListener {
    pub stats: Arc<ListenerStats>,
    pub http_addr: Option<SocketAddr>,
    pub unix_path: Option<PathBuf>,
    shutdown: Arc<AtomicBool>,
    join_handles: Vec<tokio::task::JoinHandle<()>>,
    writer_handle: Option<std::thread::JoinHandle<()>>,
    tx: Option<mpsc::Sender<Vec<IngestSample>>>,
}

impl RunningListener {
    /// Spawn the single-writer SQLite WAL worker plus configured Unix socket and HTTP listeners.
    pub async fn start(
        mut store: MetricsStore,
        config: ListenerConfig,
    ) -> Result<Self, IngestError> {
        config.validate()?;
        let stats = Arc::new(ListenerStats::default());
        let shutdown = Arc::new(AtomicBool::new(false));
        let (tx, mut rx) = mpsc::channel::<Vec<IngestSample>>(256);

        // Single-writer blocking SQLite WAL thread committing batches every <= flush_interval.
        let writer_stats = Arc::clone(&stats);
        let flush_interval = config.flush_interval;
        let max_batch = config.max_batch_samples.max(1);
        let writer_handle = std::thread::spawn(move || {
            let mut pending: Vec<IngestSample> = Vec::with_capacity(max_batch.min(8_192));
            let mut last_flush = std::time::Instant::now();
            loop {
                match rx.try_recv() {
                    Ok(mut batch) => {
                        pending.append(&mut batch);
                        if pending.len() >= max_batch || last_flush.elapsed() >= flush_interval {
                            flush_pending(&mut store, &mut pending, &writer_stats);
                            last_flush = std::time::Instant::now();
                        }
                    }
                    Err(mpsc::error::TryRecvError::Empty) => {
                        if !pending.is_empty() && last_flush.elapsed() >= flush_interval {
                            flush_pending(&mut store, &mut pending, &writer_stats);
                            last_flush = std::time::Instant::now();
                        }
                        std::thread::sleep(Duration::from_millis(5));
                    }
                    Err(mpsc::error::TryRecvError::Disconnected) => {
                        if !pending.is_empty() {
                            flush_pending(&mut store, &mut pending, &writer_stats);
                        }
                        let _ = store.checkpoint();
                        break;
                    }
                }
            }
        });

        let mut join_handles = Vec::new();
        let mut unix_path = None;
        let mut http_addr = None;

        #[cfg(unix)]
        if let Some(ref sock_path) = config.unix_socket {
            if let Some(parent) = sock_path.parent()
                && !parent.as_os_str().is_empty()
            {
                std::fs::create_dir_all(parent)?;
            }
            if sock_path.exists() {
                let _ = std::fs::remove_file(sock_path);
            }
            let listener = UnixListener::bind(sock_path)?;
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(sock_path, std::fs::Permissions::from_mode(0o600))?;
            unix_path = Some(sock_path.clone());

            let tx_u = tx.clone();
            let stats_u = Arc::clone(&stats);
            let shut_u = Arc::clone(&shutdown);
            let limits = config.limits;
            join_handles.push(tokio::spawn(async move {
                loop {
                    if shut_u.load(Ordering::Relaxed) {
                        break;
                    }
                    match tokio::time::timeout(Duration::from_millis(100), listener.accept()).await
                    {
                        Ok(Ok((stream, _))) => {
                            let tx_c = tx_u.clone();
                            let stats_c = Arc::clone(&stats_u);
                            tokio::spawn(async move {
                                handle_unix_conn(stream, tx_c, stats_c, limits).await;
                            });
                        }
                        Ok(Err(_)) => break,
                        Err(_) => continue,
                    }
                }
            }));
        }

        if let Some(bind_addr) = config.http_bind {
            let listener = TcpListener::bind(bind_addr).await?;
            let local_addr = listener.local_addr()?;
            http_addr = Some(local_addr);
            let expected_token = config.http_token.clone().unwrap_or_default();
            let tx_h = tx.clone();
            let stats_h = Arc::clone(&stats);
            let shut_h = Arc::clone(&shutdown);
            let limits = config.limits;
            join_handles.push(tokio::spawn(async move {
                loop {
                    if shut_h.load(Ordering::Relaxed) {
                        break;
                    }
                    match tokio::time::timeout(Duration::from_millis(100), listener.accept()).await
                    {
                        Ok(Ok((stream, _))) => {
                            let tx_c = tx_h.clone();
                            let stats_c = Arc::clone(&stats_h);
                            let tok_c = expected_token.clone();
                            tokio::spawn(async move {
                                handle_http_conn(stream, tx_c, stats_c, tok_c, limits).await;
                            });
                        }
                        Ok(Err(_)) => break,
                        Err(_) => continue,
                    }
                }
            }));
        }

        Ok(Self {
            stats,
            http_addr,
            unix_path,
            shutdown,
            join_handles,
            writer_handle: Some(writer_handle),
            tx: Some(tx),
        })
    }

    /// Obtain a cloneable sender to push samples from other local sources (e.g., herdr)
    /// into the exact same single-writer `MetricsStore`.
    #[must_use]
    pub fn sender(&self) -> Option<mpsc::Sender<Vec<IngestSample>>> {
        self.tx.clone()
    }

    /// Gracefully stop listeners, flush all pending samples to SQLite WAL, and clean up socket.
    pub async fn stop(mut self) {
        self.shutdown.store(true, Ordering::Relaxed);
        for h in self.join_handles.drain(..) {
            let _ = h.await;
        }
        // Drop sender so writer thread flushes and exits cleanly.
        let _ = self.tx.take();
        if let Some(wh) = self.writer_handle.take() {
            let _ = wh.join();
        }
        if let Some(ref p) = self.unix_path {
            let _ = std::fs::remove_file(p);
        }
    }
}

fn flush_pending(store: &mut MetricsStore, pending: &mut Vec<IngestSample>, stats: &ListenerStats) {
    if pending.is_empty() {
        return;
    }
    match store.ingest_batch(pending) {
        Ok(bstats) => {
            let written = (bstats.written_numeric + bstats.written_text) as u64;
            stats.accepted_samples.fetch_add(written, Ordering::Relaxed);
            stats
                .dropped_series_limit
                .fetch_add(bstats.dropped_series_limit as u64, Ordering::Relaxed);
            stats
                .dropped_invalid
                .fetch_add(bstats.dropped_non_finite as u64, Ordering::Relaxed);
            stats.flush_batches.fetch_add(1, Ordering::Relaxed);
        }
        Err(_) => {
            stats
                .dropped_invalid
                .fetch_add(pending.len() as u64, Ordering::Relaxed);
        }
    }
    pending.clear();
}

fn now_epoch_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

#[cfg(unix)]
async fn handle_unix_conn(
    stream: tokio::net::UnixStream,
    tx: mpsc::Sender<Vec<IngestSample>>,
    stats: Arc<ListenerStats>,
    limits: ListenerLimits,
) {
    let (reader, mut writer) = stream.into_split();
    let mut lines = BufReader::new(reader).lines();

    while let Ok(Some(line)) = lines.next_line().await {
        if line.len() > limits.max_body_bytes {
            stats.dropped_body_too_large.fetch_add(1, Ordering::Relaxed);
            let _ = writer
                .write_all(b"{\"ok\":false,\"error\":\"line exceeds max_body_bytes\"}\n")
                .await;
            continue;
        }
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let now = now_epoch_ms();
        let res = if trimmed.starts_with('{') {
            parse_jsonl_batch(trimmed.as_bytes(), now, limits)
        } else {
            parse_influx_lp_batch(trimmed.as_bytes(), now, limits)
        };
        match res {
            Ok(outcome) => {
                stats
                    .dropped_invalid
                    .fetch_add(outcome.dropped_invalid as u64, Ordering::Relaxed);
                stats
                    .dropped_label_limit
                    .fetch_add(outcome.dropped_label_limit as u64, Ordering::Relaxed);
                let n = outcome.samples.len();
                let dropped = outcome.dropped_invalid + outcome.dropped_label_limit;
                if !outcome.samples.is_empty() {
                    let _ = tx.send(outcome.samples).await;
                }
                let resp = serde_json::json!({
                    "ok": dropped == 0,
                    "accepted": n,
                    "dropped": dropped,
                    "error": outcome.first_error,
                });
                let _ = writer.write_all(format!("{resp}\n").as_bytes()).await;
            }
            Err(e) => {
                stats.dropped_invalid.fetch_add(1, Ordering::Relaxed);
                let resp = serde_json::json!({"ok": false, "accepted": 0, "dropped": 1, "error": e.to_string()});
                let _ = writer.write_all(format!("{resp}\n").as_bytes()).await;
            }
        }
    }
}

async fn handle_http_conn(
    mut stream: tokio::net::TcpStream,
    tx: mpsc::Sender<Vec<IngestSample>>,
    stats: Arc<ListenerStats>,
    expected_token: String,
    limits: ListenerLimits,
) {
    // Read HTTP headers up to 16 KiB cleanly.
    let mut header_buf = Vec::with_capacity(1024);
    let mut tmp = [0u8; 1024];
    let header_end;
    loop {
        let Ok(n) = stream.read(&mut tmp).await else {
            return;
        };
        if n == 0 {
            return;
        }
        if let Some(chunk) = tmp.get(..n) {
            header_buf.extend_from_slice(chunk);
        }
        if let Some(pos) = find_header_end(&header_buf) {
            header_end = pos;
            break;
        }
        if header_buf.len() > 16 * 1024 {
            let _ = write_http_json(&mut stream, 431, "{\"error\":\"headers too large\"}").await;
            return;
        }
    }

    let head_str = match std::str::from_utf8(header_buf.get(..header_end).unwrap_or(&[])) {
        Ok(s) => s,
        Err(_) => {
            let _ = write_http_json(&mut stream, 400, "{\"error\":\"invalid http headers\"}").await;
            return;
        }
    };

    let mut lines = head_str.lines();
    let Some(req_line) = lines.next() else {
        return;
    };
    let mut req_parts = req_line.split_whitespace();
    let method = req_parts.next().unwrap_or("");
    let raw_path = req_parts.next().unwrap_or("/");
    let path = raw_path.split('?').next().unwrap_or(raw_path);

    let mut content_length: usize = 0;
    let mut auth_header: Option<String> = None;
    let mut content_encoding: Option<String> = None;
    for hline in lines {
        if let Some((k, v)) = hline.split_once(':') {
            let kl = k.trim().to_ascii_lowercase();
            let val = v.trim();
            if kl == "content-length" {
                content_length = val.parse::<usize>().unwrap_or(usize::MAX);
            } else if kl == "authorization" {
                auth_header = Some(val.to_owned());
            } else if kl == "content-encoding" {
                content_encoding = Some(val.to_ascii_lowercase());
            }
        }
    }

    if method == "GET" && path == "/health" {
        let _ = write_http_json(&mut stream, 200, "{\"ok\":true}").await;
        return;
    }

    // Constant-time bearer token check on every ingest & stats route.
    let provided = auth_header
        .as_deref()
        .and_then(|h| {
            h.strip_prefix("Bearer ")
                .or_else(|| h.strip_prefix("bearer "))
        })
        .unwrap_or("");
    if !constant_time_eq(provided.as_bytes(), expected_token.as_bytes()) {
        stats.auth_rejected.fetch_add(1, Ordering::Relaxed);
        let _ = write_http_json(&mut stream, 401, "{\"error\":\"unauthorized\"}").await;
        return;
    }

    if method == "GET" && path == "/stats" {
        let body = serde_json::to_string(&stats.snapshot()).unwrap_or_else(|_| "{}".to_owned());
        let _ = write_http_json(&mut stream, 200, &body).await;
        return;
    }

    if method != "POST" {
        let _ = write_http_json(&mut stream, 405, "{\"error\":\"method not allowed\"}").await;
        return;
    }

    if content_length > limits.max_body_bytes {
        stats.dropped_body_too_large.fetch_add(1, Ordering::Relaxed);
        let msg = serde_json::json!({
            "error": format!("body exceeds max_body_bytes ({})", limits.max_body_bytes)
        });
        let _ = write_http_json(&mut stream, 413, &msg.to_string()).await;
        return;
    }

    let mut body = Vec::with_capacity(content_length.min(65_536));
    if let Some(already) = header_buf.get(header_end + 4..) {
        body.extend_from_slice(already);
    }
    while body.len() < content_length {
        let need = (content_length - body.len()).min(tmp.len());
        let Some(slice) = tmp.get_mut(..need) else {
            break;
        };
        let Ok(n) = stream.read(slice).await else {
            return;
        };
        if n == 0 {
            break;
        }
        if let Some(got) = tmp.get(..n) {
            body.extend_from_slice(got);
        }
    }
    body.truncate(content_length);

    let now = now_epoch_ms();
    let is_gzip = content_encoding
        .as_deref()
        .is_some_and(|e| e.contains("gzip"));
    let parsed = match path {
        "/ingest/jsonl" => parse_jsonl_batch(&body, now, limits),
        "/ingest/influx" | "/write" => parse_influx_lp_batch(&body, now, limits),
        "/api/v1/write" => parse_prom_remote_write(&body, limits),
        "/v1/metrics" => parse_otlp_metrics_json(&body, is_gzip, now, limits),
        _ => {
            let _ = write_http_json(&mut stream, 404, "{\"error\":\"unknown ingest route\"}").await;
            return;
        }
    };

    match parsed {
        Ok(outcome) => {
            stats
                .dropped_invalid
                .fetch_add(outcome.dropped_invalid as u64, Ordering::Relaxed);
            stats
                .dropped_label_limit
                .fetch_add(outcome.dropped_label_limit as u64, Ordering::Relaxed);
            let accepted = outcome.samples.len();
            let dropped = outcome.dropped_invalid + outcome.dropped_label_limit;
            if !outcome.samples.is_empty() {
                let _ = tx.send(outcome.samples).await;
            }
            let status = if accepted == 0 && dropped > 0 {
                400
            } else {
                200
            };
            let resp = serde_json::json!({
                "ok": dropped == 0,
                "accepted": accepted,
                "dropped": dropped,
                "error": outcome.first_error,
            });
            let _ = write_http_json(&mut stream, status, &resp.to_string()).await;
        }
        Err(IngestError::BodyTooLarge { max_bytes }) => {
            stats.dropped_body_too_large.fetch_add(1, Ordering::Relaxed);
            let resp = serde_json::json!({"error": format!("body exceeds {max_bytes} bytes")});
            let _ = write_http_json(&mut stream, 413, &resp.to_string()).await;
        }
        Err(e) => {
            stats.dropped_invalid.fetch_add(1, Ordering::Relaxed);
            let resp = serde_json::json!({"error": e.to_string()});
            let _ = write_http_json(&mut stream, 400, &resp.to_string()).await;
        }
    }
}

fn find_header_end(buf: &[u8]) -> Option<usize> {
    buf.windows(4).position(|w| w == b"\r\n\r\n")
}

fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (&x, &y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

async fn write_http_json(
    stream: &mut tokio::net::TcpStream,
    status: u16,
    body: &str,
) -> std::io::Result<()> {
    let reason = match status {
        200 => "OK",
        400 => "Bad Request",
        401 => "Unauthorized",
        404 => "Not Found",
        405 => "Method Not Allowed",
        413 => "Payload Too Large",
        431 => "Request Header Fields Too Large",
        _ => "Error",
    };
    let head = format!(
        "HTTP/1.1 {status} {reason}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        body.len()
    );
    stream.write_all(head.as_bytes()).await?;
    stream.write_all(body.as_bytes()).await?;
    stream.flush().await
}

#[cfg(test)]
mod tests {
    use super::*;
    use flate2::Compression;
    use flate2::write::GzEncoder;
    use std::io::Write;
    use tuifana_store::StoreConfig;

    fn encode_prom_write_request(
        metric: &str,
        labels: &[(&str, &str)],
        val: f64,
        ts_ms: i64,
    ) -> Vec<u8> {
        let mut ts_msg = Vec::new();
        // Labels (field 1)
        let mut all_labels = vec![("__name__", metric)];
        all_labels.extend_from_slice(labels);
        for (k, v) in all_labels {
            let mut lmsg = Vec::new();
            lmsg.push((1 << 3) | 2);
            write_varint_u64(&mut lmsg, k.len() as u64);
            lmsg.extend_from_slice(k.as_bytes());
            lmsg.push((2 << 3) | 2);
            write_varint_u64(&mut lmsg, v.len() as u64);
            lmsg.extend_from_slice(v.as_bytes());
            ts_msg.push((1 << 3) | 2);
            write_varint_u64(&mut ts_msg, lmsg.len() as u64);
            ts_msg.extend_from_slice(&lmsg);
        }
        // Sample (field 2)
        let mut smsg = Vec::new();
        smsg.push((1 << 3) | 1);
        smsg.extend_from_slice(&val.to_le_bytes());
        smsg.push(2 << 3);
        write_varint_u64(&mut smsg, ts_ms as u64);
        ts_msg.push((2 << 3) | 2);
        write_varint_u64(&mut ts_msg, smsg.len() as u64);
        ts_msg.extend_from_slice(&smsg);

        let mut req = Vec::new();
        req.push((1 << 3) | 2);
        write_varint_u64(&mut req, ts_msg.len() as u64);
        req.extend_from_slice(&ts_msg);
        snappy_compress_literals(&req)
    }

    #[test]
    fn parses_all_four_wire_formats_and_enforces_limits() {
        let limits = ListenerLimits {
            max_body_bytes: 4096,
            max_label_val_len: 32,
            ..ListenerLimits::default()
        };
        let now = 1_734_346_800_000i64;

        // 1. JSON lines (valid + invalid + label-too-long)
        let jsonl = concat!(
            "{\"metric\":\"checkout_5xx\",\"value\":0.03,\"ts_ms\":1734346800000,\"labels\":{\"service\":\"checkout\"}}\n",
            "not-json\n",
            "{\"metric\":\"too_long\",\"value\":1.0,\"labels\":{\"k\":\"0123456789012345678901234567890123456789\"}}\n"
        );
        let r1 = parse_jsonl_batch(jsonl.as_bytes(), now, limits).expect("jsonl");
        assert_eq!(r1.samples.len(), 1);
        assert_eq!(r1.dropped_invalid, 1);
        assert_eq!(r1.dropped_label_limit, 1);

        // 2. Influx line protocol
        let lp = "http_req,service=checkout latency=42.5,errors=3i 1734346800000000000\n";
        let r2 = parse_influx_lp_batch(lp.as_bytes(), now, limits).expect("influx");
        assert_eq!(r2.samples.len(), 2);
        assert_eq!(r2.samples[0].metric, "http_req_latency");
        assert_eq!(r2.samples[0].timestamp_ms, 1_734_346_800_000);
        assert_eq!(r2.samples[1].metric, "http_req_errors");

        // 3. Prometheus remote write (Snappy + protobuf)
        let prom_body = encode_prom_write_request("cpu_usage", &[("host", "eu-1")], 78.5, now);
        let r3 = parse_prom_remote_write(&prom_body, limits).expect("prom rw");
        assert_eq!(r3.samples.len(), 1);
        assert_eq!(r3.samples[0].metric, "cpu_usage");
        assert_eq!(
            r3.samples[0].labels.get("host").map(String::as_str),
            Some("eu-1")
        );
        assert_eq!(r3.samples[0].value, SampleValue::Number(78.5));

        // 4. OTLP metrics JSON (gzipped)
        let otlp_json = serde_json::json!({
            "resourceMetrics": [{
                "resource": { "attributes": [{ "key": "service.name", "value": { "stringValue": "checkout" } }] },
                "scopeMetrics": [{
                    "metrics": [{
                        "name": "orders_per_min",
                        "gauge": {
                            "dataPoints": [{
                                "timeUnixNano": "1734346800000000000",
                                "asDouble": 412.5
                            }]
                        }
                    }]
                }]
            }]
        })
        .to_string();
        let mut gz = GzEncoder::new(Vec::new(), Compression::default());
        gz.write_all(otlp_json.as_bytes()).expect("gz write");
        let gz_bytes = gz.finish().expect("gz finish");
        let r4 = parse_otlp_metrics_json(&gz_bytes, true, now, limits).expect("otlp");
        assert_eq!(r4.samples.len(), 1);
        assert_eq!(r4.samples[0].metric, "orders_per_min");
        assert_eq!(r4.samples[0].value, SampleValue::Number(412.5));

        // Body limit enforced explicitly
        let big = vec![b'a'; 5000];
        assert!(matches!(
            parse_jsonl_batch(&big, now, limits),
            Err(IngestError::BodyTooLarge { .. })
        ));
    }

    #[tokio::test]
    async fn unix_socket_and_loopback_http_enforce_token_and_persist_to_store() {
        let dir =
            std::env::temp_dir().join(format!("tuifana-listener-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("mkdir");
        let db_path = dir.join("metrics.db");
        let sock_path = dir.join("ingest.sock");

        // Non-loopback bind must be rejected cleanly.
        let bad_cfg = ListenerConfig {
            http_bind: Some("0.0.0.0:0".parse().expect("addr")),
            http_token: Some("tok".to_owned()),
            ..ListenerConfig::default()
        };
        assert!(matches!(
            bad_cfg.validate(),
            Err(IngestError::NonLoopbackBind(_))
        ));

        let store = MetricsStore::open(&db_path, StoreConfig::default()).expect("open db");
        let cfg = ListenerConfig {
            unix_socket: Some(sock_path.clone()),
            http_bind: Some("127.0.0.1:0".parse().expect("addr")),
            http_token: Some("secret-token-42".to_owned()),
            flush_interval: Duration::from_millis(50),
            ..ListenerConfig::default()
        };
        let running = RunningListener::start(store, cfg)
            .await
            .expect("start listener");
        let http_addr = running.http_addr.expect("http addr");

        // Verify socket is strictly 0600 on Unix.
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&sock_path)
                .expect("stat sock")
                .permissions()
                .mode()
                & 0o777;
            assert_eq!(mode, 0o600);
        }

        // 1. Send Influx line over Unix socket
        #[cfg(unix)]
        {
            let mut u = tokio::net::UnixStream::connect(&sock_path)
                .await
                .expect("connect unix");
            u.write_all(b"sock_metric,env=prod value=12.5 1734346800000\n")
                .await
                .expect("write unix");
            let mut r = BufReader::new(u);
            let mut resp = String::new();
            r.read_line(&mut resp).await.expect("read resp");
            assert!(resp.contains("\"ok\":true"), "unexpected unix resp: {resp}");
        }

        // 2. Reject unauthenticated HTTP request (401)
        {
            let mut tcp = tokio::net::TcpStream::connect(http_addr)
                .await
                .expect("tcp");
            let req =
                "POST /ingest/jsonl HTTP/1.1\r\nHost: localhost\r\nContent-Length: 2\r\n\r\n{}";
            tcp.write_all(req.as_bytes()).await.expect("write");
            let mut resp = String::new();
            tcp.read_to_string(&mut resp).await.expect("read");
            assert!(resp.starts_with("HTTP/1.1 401"), "expected 401, got {resp}");
        }

        // 3. Accept authenticated HTTP Prometheus remote write (200)
        {
            let prom_body = encode_prom_write_request(
                "http_prom_metric",
                &[("svc", "api")],
                99.0,
                1_734_346_800_000,
            );
            let mut tcp = tokio::net::TcpStream::connect(http_addr)
                .await
                .expect("tcp");
            let head = format!(
                "POST /api/v1/write HTTP/1.1\r\nHost: localhost\r\nAuthorization: Bearer secret-token-42\r\nContent-Length: {}\r\n\r\n",
                prom_body.len()
            );
            tcp.write_all(head.as_bytes()).await.expect("write head");
            tcp.write_all(&prom_body).await.expect("write body");
            let mut resp = String::new();
            tcp.read_to_string(&mut resp).await.expect("read");
            assert!(resp.starts_with("HTTP/1.1 200"), "expected 200, got {resp}");
        }

        let snap = running.stats.snapshot();
        assert_eq!(snap.auth_rejected, 1);
        running.stop().await;

        // Reopen store offline and verify BOTH Unix-socket and HTTP-ingested series persisted!
        let reopened = MetricsStore::open(&db_path, StoreConfig::default()).expect("reopen");
        assert_eq!(reopened.total_numeric_samples().expect("count"), 2);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
