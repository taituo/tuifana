//! Read-only adapter for `wadachi` (`github.com/taituo/wadachi`) session records and separate
//! annotation layers (`tuifana-agent::wadachi`).
//!
//! Contract:
//! - TUIFANA does **not** duplicate wadachi's session format or agent converters.
//! - Reads wadachi normalised session records and existing annotation layers as-is (read-only).
//! - Follows wadachi's rules: never invent facts, every annotation points to its source event,
//!   and all interpretations live in separate annotation layers tagged `computed`, `human`, or
//!   `model-written`.
//! - Writes TUIFANA's own live sidetrack / handover annotations **strictly** as a separate
//!   wadachi annotation layer file — NEVER mutating source session files.

use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::path::Path;
use thiserror::Error;
use tuifana_classify::redact_secrets;

/// Current wadachi annotation layer schema tag emitted by TUIFANA.
pub const TUIFANA_ANNOTATION_LAYER_SCHEMA: &str = "wadachi.annotation_layer.v1";

#[derive(Debug, Error)]
pub enum WadachiError {
    #[error("io error reading/writing wadachi file: {0}")]
    Io(#[from] std::io::Error),
    #[error("invalid wadachi JSON: {0}")]
    Json(#[from] serde_json::Error),
    #[error("refused to overwrite source session file: {0}")]
    RefusedSessionMutation(String),
    #[error("invalid wadachi annotation: {0}")]
    Invalid(String),
}

/// Provenance tag required by wadachi on every annotation layer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum AnnotationProvenance {
    Computed,
    Human,
    ModelWritten,
}

/// Source pointer linking a wadachi event or annotation back to its originating record.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SourcePointer {
    pub file: String,
    #[serde(default)]
    pub line: Option<u64>,
    #[serde(default)]
    pub event_id: Option<String>,
}

/// Read-only view of one normalised event inside a wadachi session record.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct WadachiEvent {
    pub event_id: String,
    pub ts_ms: i64,
    #[serde(default)]
    pub role: String,
    #[serde(default)]
    pub kind: String,
    #[serde(default)]
    pub summary: String,
    pub source: SourcePointer,
}

/// Read-only view of a normalised wadachi session file.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct WadachiSession {
    pub session_id: String,
    pub agent: String,
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub events: Vec<WadachiEvent>,
}

/// One interpretation entry living inside a separate wadachi annotation layer.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct WadachiAnnotation {
    pub annotation_id: String,
    pub ts_ms: i64,
    pub target_event_id: String,
    pub source: SourcePointer,
    pub kind: String,
    pub confidence: f64,
    pub reason: String,
    #[serde(default)]
    pub payload: Value,
}

/// Separate wadachi annotation layer (never embedded inside or mutating the session file).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct WadachiAnnotationLayer {
    pub schema: String,
    pub layer_name: String,
    pub session_id: String,
    pub producer: String,
    pub provenance: AnnotationProvenance,
    pub generated_ms: i64,
    pub annotations: Vec<WadachiAnnotation>,
}

impl WadachiAnnotationLayer {
    /// Validate wadachi's strict annotation rules before writing:
    /// every annotation must point to a non-empty `target_event_id`, non-empty `source.file`,
    /// finite confidence in `0.0..=1.0`, and non-empty plain `reason`.
    pub fn validate(&self) -> Result<(), WadachiError> {
        if self.session_id.trim().is_empty() {
            return Err(WadachiError::Invalid(
                "annotation layer session_id must be non-empty".to_owned(),
            ));
        }
        for ann in &self.annotations {
            if ann.target_event_id.trim().is_empty() {
                return Err(WadachiError::Invalid(format!(
                    "annotation '{}' missing target_event_id",
                    ann.annotation_id
                )));
            }
            if ann.source.file.trim().is_empty() {
                return Err(WadachiError::Invalid(format!(
                    "annotation '{}' missing source pointer file",
                    ann.annotation_id
                )));
            }
            if !ann.confidence.is_finite() || !(0.0..=1.0).contains(&ann.confidence) {
                return Err(WadachiError::Invalid(format!(
                    "annotation '{}' confidence {} out of [0.0, 1.0]",
                    ann.annotation_id, ann.confidence
                )));
            }
            if ann.reason.trim().is_empty() {
                return Err(WadachiError::Invalid(format!(
                    "annotation '{}' missing plain reason",
                    ann.annotation_id
                )));
            }
        }
        Ok(())
    }
}

/// Human-reviewed handover summary drafted from wadachi session + annotation layers.
/// Never edits, deletes, or stops a session automatically.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HandoverSummaryDraft {
    pub session_id: String,
    pub goal: String,
    pub requires_human_review: bool,
    pub open_threads: Vec<String>,
    pub decisions: Vec<String>,
    pub health_flags: Vec<String>,
    pub evidence_event_ids: Vec<String>,
}

/// Read a wadachi session file (JSON or JSONL) strictly read-only.
pub fn read_wadachi_session(path: &Path) -> Result<WadachiSession, WadachiError> {
    let raw = std::fs::read_to_string(path)?;
    let trimmed = raw.trim();
    if trimmed.starts_with('{') && trimmed.ends_with('}') && !trimmed.contains('\n') {
        return Ok(serde_json::from_str(trimmed)?);
    }
    // Try single multi-line JSON document first; fall back to JSONL event stream.
    if let Ok(doc) = serde_json::from_str::<WadachiSession>(trimmed) {
        return Ok(doc);
    }
    let mut events = Vec::new();
    for line in trimmed.lines() {
        let l = line.trim();
        if l.is_empty() {
            continue;
        }
        let ev: WadachiEvent = serde_json::from_str(l)?;
        events.push(ev);
    }
    let session_id = path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("session")
        .to_owned();
    Ok(WadachiSession {
        session_id,
        agent: "unknown".to_owned(),
        title: None,
        events,
    })
}

/// Read an existing wadachi annotation layer file read-only.
pub fn read_wadachi_annotation_layer(path: &Path) -> Result<WadachiAnnotationLayer, WadachiError> {
    let raw = std::fs::read_to_string(path)?;
    let layer: WadachiAnnotationLayer = serde_json::from_str(&raw)?;
    layer.validate()?;
    Ok(layer)
}

/// Write TUIFANA's results strictly as a separate wadachi annotation layer file.
/// Refuses if `layer_path` points to `session_path` (session files are strictly immutable).
pub fn write_tuifana_annotation_layer(
    session_path: &Path,
    layer_path: &Path,
    layer: &WadachiAnnotationLayer,
) -> Result<(), WadachiError> {
    if session_path == layer_path {
        return Err(WadachiError::RefusedSessionMutation(
            layer_path.display().to_string(),
        ));
    }
    layer.validate()?;
    if let Some(parent) = layer_path.parent()
        && !parent.as_os_str().is_empty()
    {
        std::fs::create_dir_all(parent)?;
    }
    let body = serde_json::to_string_pretty(layer)?;
    std::fs::write(layer_path, body)?;
    Ok(())
}

/// Build a redacted, human-reviewed handover summary from a wadachi session and its annotation layers.
#[must_use]
pub fn build_handover_summary(
    session: &WadachiSession,
    goal: &str,
    layers: &[WadachiAnnotationLayer],
) -> HandoverSummaryDraft {
    let mut open_threads = Vec::new();
    let mut decisions = Vec::new();
    let mut health_flags = Vec::new();
    let mut evidence_event_ids = Vec::new();

    for layer in layers {
        for ann in &layer.annotations {
            let reason = redact_secrets(&ann.reason);
            match ann.kind.as_str() {
                "thread_open" | "open_question" => {
                    open_threads.push(format!("{reason} (ref: {})", ann.target_event_id));
                    evidence_event_ids.push(ann.target_event_id.clone());
                }
                "decision" => {
                    decisions.push(format!("{reason} (ref: {})", ann.target_event_id));
                    evidence_event_ids.push(ann.target_event_id.clone());
                }
                "health_flag" | "sidetrack" | "loop" | "context_poisoning" | "contradiction" => {
                    health_flags.push(format!(
                        "[{} {:.0}%] {} (ref: {})",
                        ann.kind,
                        ann.confidence * 100.0,
                        reason,
                        ann.target_event_id
                    ));
                    evidence_event_ids.push(ann.target_event_id.clone());
                }
                _ => {}
            }
        }
    }

    HandoverSummaryDraft {
        session_id: session.session_id.clone(),
        goal: redact_secrets(goal),
        requires_human_review: true,
        open_threads,
        decisions,
        health_flags,
        evidence_event_ids,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    #[test]
    fn writes_only_separate_annotation_layer_and_never_mutates_session_file() {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let dir =
            std::env::temp_dir().join(format!("tuifana-wadachi-{}-{nanos}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("mkdir");
        let session_path = dir.join("sess-01.wadachi.json");
        let layer_path = dir.join("sess-01.tuifana-sidetrack.layer.json");

        let session = WadachiSession {
            session_id: "sess-01".to_owned(),
            agent: "claude".to_owned(),
            title: Some("Fix checkout pool exhaustion".to_owned()),
            events: vec![WadachiEvent {
                event_id: "ev-1".to_owned(),
                ts_ms: 1_000,
                role: "assistant".to_owned(),
                kind: "tool_call".to_owned(),
                summary: "inspect checkout pool config".to_owned(),
                source: SourcePointer {
                    file: session_path.display().to_string(),
                    line: Some(1),
                    event_id: Some("ev-1".to_owned()),
                },
            }],
        };
        let original_bytes = serde_json::to_string_pretty(&session).expect("serialize");
        std::fs::write(&session_path, &original_bytes).expect("write session");

        let layer = WadachiAnnotationLayer {
            schema: TUIFANA_ANNOTATION_LAYER_SCHEMA.to_owned(),
            layer_name: "tuifana.sidetrack".to_owned(),
            session_id: "sess-01".to_owned(),
            producer: "tuifana".to_owned(),
            provenance: AnnotationProvenance::Computed,
            generated_ms: 2_000,
            annotations: vec![WadachiAnnotation {
                annotation_id: "ann-1".to_owned(),
                ts_ms: 2_000,
                target_event_id: "ev-1".to_owned(),
                source: SourcePointer {
                    file: session_path.display().to_string(),
                    line: Some(1),
                    event_id: Some("ev-1".to_owned()),
                },
                kind: "health_flag".to_owned(),
                confidence: 0.85,
                reason: "repeated test failure loop".to_owned(),
                payload: serde_json::json!({"loop_count": 4}),
            }],
        };

        // Writing over the session file itself MUST be refused.
        assert!(matches!(
            write_tuifana_annotation_layer(&session_path, &session_path, &layer),
            Err(WadachiError::RefusedSessionMutation(_))
        ));

        // Writing to a separate layer file succeeds and preserves session file byte-for-byte.
        write_tuifana_annotation_layer(&session_path, &layer_path, &layer).expect("write layer");
        assert_eq!(
            std::fs::read_to_string(&session_path).expect("re-read session"),
            original_bytes,
            "wadachi session file must NEVER be mutated"
        );

        let loaded_sess = read_wadachi_session(&session_path).expect("read session");
        let loaded_layer = read_wadachi_annotation_layer(&layer_path).expect("read layer");
        let draft = build_handover_summary(&loaded_sess, "Fix checkout pool", &[loaded_layer]);
        assert!(draft.requires_human_review);
        assert_eq!(draft.health_flags.len(), 1);
        assert_eq!(draft.evidence_event_ids, vec!["ev-1".to_owned()]);

        let _ = std::fs::remove_dir_all(&dir);
    }
}
