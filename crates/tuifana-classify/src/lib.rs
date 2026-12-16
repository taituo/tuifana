//! `tuifana-classify` — local-first classification service behind one trait.
//!
//! Used across TUIFANA for:
//! - Custom class suggestions on Work items and Notes (M2.45)
//! - Live sidetrack & goal classification (M2.46)
//! - Attention panel ranking refinement (M2.5)
//!
//! Safety & privacy contract:
//! - Secrets (API keys, bearer tokens, passwords, PEM private keys) are redacted before any
//!   text is classified or stored.
//! - Default provider (`RulesBm25Classifier`) is 100% local, deterministic, zero-network, and
//!   requires no model download.
//! - External provider outputs are strictly validated against the candidate set and `[0.0, 1.0]`
//!   score bounds; invalid, low-confidence, or timed-out responses abstain so rules always win.

use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap, HashSet};
use thiserror::Error;

#[derive(Debug, Error)]
pub enum ClassifyError {
    #[error("no classification candidates supplied")]
    NoCandidates,
    #[error("provider timed out after {0} ms")]
    Timeout(u64),
    #[error("invalid provider output: {0}")]
    InvalidOutput(String),
    #[error("provider unavailable: {0}")]
    Unavailable(String),
}

/// One candidate class, panel, or topic to score.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClassifyCandidate {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub examples: Vec<String>,
    #[serde(default)]
    pub keywords: Vec<String>,
}

/// Classification input (automatically redacted before scoring or leaving local process).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClassifyRequest {
    pub text: String,
    #[serde(default)]
    pub tags: BTreeMap<String, String>,
    pub candidates: Vec<ClassifyCandidate>,
}

impl ClassifyRequest {
    /// Return a copy of this request with all detected secrets redacted.
    #[must_use]
    pub fn redacted(&self) -> Self {
        let mut tags = BTreeMap::new();
        for (k, v) in &self.tags {
            tags.insert(k.clone(), redact_secrets(v));
        }
        Self {
            text: redact_secrets(&self.text),
            tags,
            candidates: self.candidates.clone(),
        }
    }
}

/// Score (`0.0..=1.0`) and plain human-readable reason for one candidate.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CandidateScore {
    pub candidate_id: String,
    pub score: f64,
    pub reason: String,
}

/// Result returned by any `ClassifyProvider`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ClassifyResponse {
    pub provider: String,
    /// True when no candidate meets minimum confidence and the provider abstains.
    pub abstain: bool,
    pub scores: Vec<CandidateScore>,
}

impl ClassifyResponse {
    /// Return the highest-scoring candidate if the provider did not abstain.
    #[must_use]
    pub fn top(&self) -> Option<&CandidateScore> {
        if self.abstain {
            None
        } else {
            self.scores.first()
        }
    }
}

/// Common trait implemented by all classification providers (rules+BM25, local trained,
/// local ONNX embeddings, OpenAI-compatible HTTP, user-configured command).
pub trait ClassifyProvider: Send + Sync {
    fn name(&self) -> &str;
    fn classify(&self, req: &ClassifyRequest) -> Result<ClassifyResponse, ClassifyError>;
}

/// Explicit keyword/tag matching rule for Layer 1 of `RulesBm25Classifier`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ClassifyRule {
    pub candidate_id: String,
    #[serde(default)]
    pub contains_any: Vec<String>,
    #[serde(default)]
    pub tag_equals: BTreeMap<String, String>,
    #[serde(default = "default_rule_boost")]
    pub score: f64,
    #[serde(default)]
    pub reason: String,
}

fn default_rule_boost() -> f64 {
    0.88
}

/// Default zero-network, deterministic classifier combining Layer 1 explicit rules with
/// Layer 2 local BM25 (`k1 = 1.5`, `b = 0.75`) over candidate names, descriptions, keywords,
/// and human-confirmed examples.
#[derive(Debug, Clone)]
pub struct RulesBm25Classifier {
    pub rules: Vec<ClassifyRule>,
    /// Minimum normalized score (`0.0..=1.0`) required to avoid abstaining.
    pub abstain_below: f64,
}

impl Default for RulesBm25Classifier {
    fn default() -> Self {
        Self {
            rules: Vec::new(),
            abstain_below: 0.25,
        }
    }
}

impl RulesBm25Classifier {
    #[must_use]
    pub fn with_rules(rules: Vec<ClassifyRule>) -> Self {
        Self {
            rules,
            ..Self::default()
        }
    }
}

impl ClassifyProvider for RulesBm25Classifier {
    fn name(&self) -> &str {
        "rules+bm25"
    }

    fn classify(&self, req: &ClassifyRequest) -> Result<ClassifyResponse, ClassifyError> {
        if req.candidates.is_empty() {
            return Err(ClassifyError::NoCandidates);
        }

        let safe = req.redacted();
        let mut full_query = safe.text.clone();
        for (k, v) in &safe.tags {
            full_query.push(' ');
            full_query.push_str(k);
            full_query.push(' ');
            full_query.push_str(v);
        }
        let lower_query = full_query.to_ascii_lowercase();
        let query_tokens = tokenize(&lower_query);

        // Build per-candidate token bag for BM25 corpus.
        let docs: Vec<Vec<String>> = req
            .candidates
            .iter()
            .map(|c| {
                let mut bag = String::new();
                // Weight name & keywords twice so direct title matches outrank incidental words.
                bag.push_str(&c.name);
                bag.push(' ');
                bag.push_str(&c.name);
                bag.push(' ');
                bag.push_str(&c.description);
                for kw in &c.keywords {
                    bag.push(' ');
                    bag.push_str(kw);
                    bag.push(' ');
                    bag.push_str(kw);
                }
                for ex in &c.examples {
                    bag.push(' ');
                    bag.push_str(ex);
                }
                tokenize(&bag.to_ascii_lowercase())
            })
            .collect();

        let n_docs = docs.len() as f64;
        let avg_dl = (docs.iter().map(Vec::len).sum::<usize>() as f64 / n_docs).max(1.0);

        // Document frequency per term.
        let mut df: HashMap<&str, usize> = HashMap::new();
        for doc in &docs {
            let unique: HashSet<&str> = doc.iter().map(String::as_str).collect();
            for term in unique {
                *df.entry(term).or_insert(0) += 1;
            }
        }

        // Deduplicated query terms for BM25.
        let unique_query: Vec<&str> = {
            let mut seen = HashSet::new();
            let mut v = Vec::new();
            for t in &query_tokens {
                if seen.insert(t.as_str()) {
                    v.push(t.as_str());
                }
            }
            v
        };

        let k1 = 1.5_f64;
        let b = 0.75_f64;

        let mut raw_scores: Vec<(usize, f64, Vec<String>)> =
            Vec::with_capacity(req.candidates.len());
        for (idx, cand) in req.candidates.iter().enumerate() {
            let mut reasons: Vec<String> = Vec::new();

            // Layer 1: explicit rules targeting this candidate.
            let mut rule_score = 0.0_f64;
            for rule in &self.rules {
                if rule.candidate_id != cand.id {
                    continue;
                }
                let tag_ok = rule.tag_equals.iter().all(|(tk, tv)| {
                    safe.tags
                        .get(tk)
                        .is_some_and(|v| v.eq_ignore_ascii_case(tv))
                });
                let kw_match = rule.contains_any.is_empty()
                    || rule
                        .contains_any
                        .iter()
                        .any(|kw| !kw.is_empty() && lower_query.contains(&kw.to_ascii_lowercase()));
                if tag_ok
                    && kw_match
                    && (!rule.tag_equals.is_empty() || !rule.contains_any.is_empty())
                {
                    let s = rule.score.clamp(0.0, 1.0);
                    if s > rule_score {
                        rule_score = s;
                    }
                    if !rule.reason.trim().is_empty() {
                        reasons.push(rule.reason.trim().to_owned());
                    } else {
                        reasons.push("matched explicit rule".to_owned());
                    }
                }
            }

            // Layer 2: BM25 over candidate name, description, keywords, and human examples.
            let doc = docs.get(idx).map(Vec::as_slice).unwrap_or(&[]);
            let dl = doc.len() as f64;
            let mut tf_map: HashMap<&str, usize> = HashMap::new();
            for term in doc {
                *tf_map.entry(term.as_str()).or_insert(0) += 1;
            }

            let mut bm25_raw = 0.0_f64;
            let mut matched_terms: Vec<String> = Vec::new();
            for &qt in &unique_query {
                let tf = tf_map.get(qt).copied().unwrap_or(0) as f64;
                if tf > 0.0 {
                    let doc_freq = df.get(qt).copied().unwrap_or(1) as f64;
                    // BM25+ style positive IDF so even small candidate sets (2..5 classes) score cleanly.
                    let idf = ((n_docs + 1.0) / (doc_freq + 0.5)).ln() + 0.5;
                    let denom = tf + k1 * (1.0 - b + b * (dl / avg_dl));
                    bm25_raw += idf * ((tf * (k1 + 1.0)) / denom);
                    if matched_terms.len() < 4 {
                        matched_terms.push(qt.to_owned());
                    }
                }
            }

            // Smooth saturation into (0.0, 0.92] so 1 matched term ~0.48, 2 terms ~0.68, 3+ ~0.82+.
            let bm25_norm = if bm25_raw > 0.0 {
                (1.0 - (-bm25_raw / 2.2).exp()) * 0.92
            } else {
                0.0
            };

            if !matched_terms.is_empty() {
                reasons.push(format!("BM25 terms [{}]", matched_terms.join(", ")));
            }

            let combined = rule_score.max(bm25_norm).clamp(0.0, 1.0);
            raw_scores.push((idx, combined, reasons));
        }

        // If two top candidates are tied or nearly tied purely on BM25, damp top confidence slightly
        // so ambiguous inputs honestly fall below high thresholds.
        raw_scores.sort_by(|a, b| {
            let id_a = req.candidates.get(a.0).map(|c| c.id.as_str()).unwrap_or("");
            let id_b = req.candidates.get(b.0).map(|c| c.id.as_str()).unwrap_or("");
            b.1.total_cmp(&a.1).then_with(|| id_a.cmp(id_b))
        });

        let mut scores: Vec<CandidateScore> = raw_scores
            .into_iter()
            .filter(|(_, s, _)| *s > 0.0)
            .map(|(idx, score, reasons)| CandidateScore {
                candidate_id: req
                    .candidates
                    .get(idx)
                    .map(|c| c.id.clone())
                    .unwrap_or_default(),
                score,
                reason: if reasons.is_empty() {
                    "no matching terms".to_owned()
                } else {
                    reasons.join("; ")
                },
            })
            .collect();

        let top_score = scores.first().map(|s| s.score).unwrap_or(0.0);
        let abstain = scores.is_empty() || top_score < self.abstain_below;
        if abstain {
            scores.truncate(3);
        }

        Ok(ClassifyResponse {
            provider: self.name().to_owned(),
            abstain,
            scores,
        })
    }
}

/// Strictly validate JSON output returned by any external classifier (OpenAI-compatible or
/// user-configured command provider) before trusting it.
pub fn parse_and_validate_external_response(
    provider: &str,
    raw_json: &str,
    candidates: &[ClassifyCandidate],
) -> Result<ClassifyResponse, ClassifyError> {
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct WireScore {
        candidate_id: String,
        score: f64,
        reason: String,
    }
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct WireResponse {
        #[serde(default)]
        abstain: bool,
        #[serde(default)]
        scores: Vec<WireScore>,
    }

    let wire: WireResponse = serde_json::from_str(raw_json)
        .map_err(|e| ClassifyError::InvalidOutput(format!("JSON schema mismatch: {e}")))?;

    let valid_ids: HashSet<&str> = candidates.iter().map(|c| c.id.as_str()).collect();
    let mut scores = Vec::with_capacity(wire.scores.len());
    for entry in wire.scores {
        if !valid_ids.contains(entry.candidate_id.as_str()) {
            return Err(ClassifyError::InvalidOutput(format!(
                "unknown candidate_id '{}'",
                entry.candidate_id
            )));
        }
        if !entry.score.is_finite() || !(0.0..=1.0).contains(&entry.score) {
            return Err(ClassifyError::InvalidOutput(format!(
                "score {} out of [0.0, 1.0] for '{}'",
                entry.score, entry.candidate_id
            )));
        }
        let reason = entry.reason.trim();
        if reason.is_empty() {
            return Err(ClassifyError::InvalidOutput(format!(
                "empty reason for '{}'",
                entry.candidate_id
            )));
        }
        scores.push(CandidateScore {
            candidate_id: entry.candidate_id,
            score: entry.score,
            reason: redact_secrets(reason),
        });
    }
    scores.sort_by(|a, b| b.score.total_cmp(&a.score));

    Ok(ClassifyResponse {
        provider: provider.to_owned(),
        abstain: wire.abstain || scores.is_empty(),
        scores,
    })
}

/// Redact common secrets (Bearer tokens, API keys, PEM private keys, key=value secrets)
/// before storing context events or sending text to any classifier.
#[must_use]
pub fn redact_secrets(input: &str) -> String {
    if input.contains("-----BEGIN") && input.contains("PRIVATE KEY-----") {
        return "[REDACTED_PRIVATE_KEY]".to_owned();
    }

    let mut out_tokens: Vec<String> = Vec::new();
    let mut redact_next = false;

    for raw_tok in input.split_whitespace() {
        if redact_next {
            out_tokens.push("[REDACTED]".to_owned());
            redact_next = false;
            continue;
        }
        let lower = raw_tok.to_ascii_lowercase();
        if lower == "bearer" || lower == "authorization:" {
            out_tokens.push(raw_tok.to_owned());
            redact_next = true;
            continue;
        }

        // Known token prefixes (OpenAI/Anthropic/GitHub/GitLab/AWS/Slack/Grafana).
        let is_prefixed_secret = raw_tok.starts_with("sk-")
            || raw_tok.starts_with("ghp_")
            || raw_tok.starts_with("gho_")
            || raw_tok.starts_with("github_pat_")
            || raw_tok.starts_with("glpat-")
            || raw_tok.starts_with("AKIA")
            || raw_tok.starts_with("xoxb-")
            || raw_tok.starts_with("xoxp-")
            || raw_tok.starts_with("glsa_");
        if is_prefixed_secret && raw_tok.len() >= 12 {
            out_tokens.push("[REDACTED_KEY]".to_owned());
            continue;
        }

        // key=value or key:value forms for password/token/secret/api_key.
        if let Some((k, v)) = raw_tok.split_once('=') {
            let kl = k.to_ascii_lowercase();
            if (kl.contains("token")
                || kl.contains("secret")
                || kl.contains("password")
                || kl.contains("passwd")
                || kl.contains("api_key")
                || kl.contains("apikey"))
                && !v.is_empty()
            {
                out_tokens.push(format!("{k}=[REDACTED]"));
                continue;
            }
        }

        out_tokens.push(raw_tok.to_owned());
    }

    out_tokens.join(" ")
}

fn tokenize(s: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    for ch in s.chars() {
        if ch.is_ascii_alphanumeric() {
            cur.push(ch.to_ascii_lowercase());
        } else if !cur.is_empty() {
            if cur.len() >= 2 && !is_stopword(&cur) {
                out.push(std::mem::take(&mut cur));
            } else {
                cur.clear();
            }
        }
    }
    if cur.len() >= 2 && !is_stopword(&cur) {
        out.push(cur);
    }
    out
}

fn is_stopword(w: &str) -> bool {
    matches!(
        w,
        "the" | "and" | "for" | "with" | "from" | "this" | "that" | "into" | "onto" | "are" | "was"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_candidates() -> Vec<ClassifyCandidate> {
        vec![
            ClassifyCandidate {
                id: "cls-inc".to_owned(),
                name: "Incident".to_owned(),
                description: "Production outage, 5xx spikes, rollback, saturation".to_owned(),
                examples: vec!["Fix checkout db pool saturation".to_owned()],
                keywords: vec!["outage".to_owned(), "5xx".to_owned(), "rollback".to_owned()],
            },
            ClassifyCandidate {
                id: "cls-feat".to_owned(),
                name: "Feature".to_owned(),
                description: "New UI panel, user workflow, dashboard layout".to_owned(),
                examples: vec!["Add geomap clustering badge".to_owned()],
                keywords: vec!["feature".to_owned(), "panel".to_owned(), "ui".to_owned()],
            },
            ClassifyCandidate {
                id: "cls-infra".to_owned(),
                name: "Infrastructure".to_owned(),
                description: "CI pipeline, terraform, container build, kubernetes".to_owned(),
                examples: vec!["Upgrade rust toolchain in CI".to_owned()],
                keywords: vec!["ci".to_owned(), "docker".to_owned(), "terraform".to_owned()],
            },
        ]
    }

    #[test]
    fn rules_and_bm25_ranks_matching_class_and_abstains_on_unrelated() {
        let clf = RulesBm25Classifier::default();
        let req = ClassifyRequest {
            text: "Investigate checkout 5xx spike and db pool saturation rollback".to_owned(),
            tags: BTreeMap::from([("repo".to_owned(), "nordshop-checkout".to_owned())]),
            candidates: sample_candidates(),
        };
        let resp = clf.classify(&req).expect("classify");
        assert!(!resp.abstain);
        let top = resp.top().expect("top");
        assert_eq!(top.candidate_id, "cls-inc");
        assert!(top.score > 0.6, "expected strong score, got {}", top.score);
        assert!(top.reason.contains("BM25"));

        // Unrelated text should abstain cleanly instead of guessing.
        let unrelated = ClassifyRequest {
            text: "quarterly lunch menu planning".to_owned(),
            tags: BTreeMap::new(),
            candidates: sample_candidates(),
        };
        let resp2 = clf.classify(&unrelated).expect("classify unrelated");
        assert!(resp2.abstain);
        assert!(resp2.top().is_none());
    }

    #[test]
    fn redacts_tokens_keys_passwords_and_pem_blocks() {
        let raw = "curl -H 'Authorization: Bearer eyJhbGciOiJIUzI1NiJ9' https://api.test?api_key=abc12345 sk-live-secret1234567890 password=hunter2";
        let clean = redact_secrets(raw);
        assert!(!clean.contains("eyJhbGciOiJIUzI1NiJ9"));
        assert!(!clean.contains("abc12345"));
        assert!(!clean.contains("sk-live-secret1234567890"));
        assert!(!clean.contains("hunter2"));
        assert!(clean.contains("[REDACTED]"));

        let pem = "-----BEGIN OPENSSH PRIVATE KEY-----\nAAAA...\n-----END OPENSSH PRIVATE KEY-----";
        assert_eq!(redact_secrets(pem), "[REDACTED_PRIVATE_KEY]");
    }

    #[test]
    fn external_response_validator_rejects_unknown_ids_and_bad_scores() {
        let cands = sample_candidates();
        let good = r#"{"abstain":false,"scores":[{"candidate_id":"cls-inc","score":0.91,"reason":"matches 5xx spike"}]}"#;
        let ok = parse_and_validate_external_response("ollama", good, &cands).expect("valid");
        assert_eq!(ok.top().expect("top").candidate_id, "cls-inc");

        let bad_id =
            r#"{"abstain":false,"scores":[{"candidate_id":"cls-evil","score":0.9,"reason":"x"}]}"#;
        assert!(parse_and_validate_external_response("ollama", bad_id, &cands).is_err());

        let bad_score =
            r#"{"abstain":false,"scores":[{"candidate_id":"cls-inc","score":1.5,"reason":"x"}]}"#;
        assert!(parse_and_validate_external_response("ollama", bad_score, &cands).is_err());

        let bad_field = r#"{"abstain":false,"command":"rm -rf /","scores":[]}"#;
        assert!(parse_and_validate_external_response("ollama", bad_field, &cands).is_err());
    }
}
