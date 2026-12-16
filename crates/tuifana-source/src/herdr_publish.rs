//! Opt-in `herdr` pane metadata publisher (`pane.report_metadata`, protocol 22).
//!
//! Safety & privacy contract:
//! - **Off by default** (`enabled: false`). When disabled, zero I/O is performed and
//!   the herdr socket is never opened.
//! - This module is the **only** write path to `herdr` in the entire TUIFANA workspace.
//! - Writes only a few short summary tokens per pane (e.g. `err_5xx = "4.8%"`,
//!   `p99 = "142ms"`), tagged with a `source` name, a `ttl_ms` so stale values vanish
//!   automatically, and a per-pane rate limit (`min_interval_ms`).
//! - Never writes pane commands, prompts, or secrets.

use crate::herdr::default_herdr_socket_path;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use std::collections::{BTreeMap, HashMap};
use std::path::PathBuf;
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use thiserror::Error;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
#[cfg(unix)]
use tokio::net::UnixStream;

/// Protocol 22 maximum token count per `pane.report_metadata` call.
pub const PROTOCOL_MAX_TOKENS: usize = 16;
/// Protocol 22 maximum TTL in milliseconds (24 hours).
pub const PROTOCOL_MAX_TTL_MS: u64 = 86_400_000;
/// Protocol 22 maximum token key length.
pub const PROTOCOL_MAX_KEY_LEN: usize = 32;

#[derive(Debug, Error)]
pub enum HerdrPublishError {
    #[error("invalid publisher config: {0}")]
    InvalidConfig(String),
    #[error("invalid pane_id: must be non-empty")]
    EmptyPaneId,
    #[error("invalid token key '{0}': must match ^[A-Za-z0-9_-]{{1,32}}$")]
    InvalidTokenKey(String),
    #[error("too many tokens: got {got}, limit is {max}")]
    TooManyTokens { max: usize, got: usize },
    #[error("herdr socket not found at {0}")]
    SocketNotFound(String),
    #[error("timed out communicating with herdr after {0} ms")]
    Timeout(u64),
    #[error("io error communicating with herdr: {0}")]
    Io(#[from] std::io::Error),
    #[error("invalid herdr JSON response: {0}")]
    Json(#[from] serde_json::Error),
    #[error("herdr rejected pane.report_metadata ({code}): {message}")]
    Remote { code: String, message: String },
    #[error("herdr Unix sockets are only supported on Unix platforms")]
    UnsupportedPlatform,
}

/// Configuration for the opt-in herdr `pane.report_metadata` publisher.
///
/// Defaults to `enabled: false` so TUIFANA never writes to herdr unless explicitly enabled.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HerdrPublisherConfig {
    /// Must be explicitly set to `true` to enable writes to herdr. Default: `false`.
    pub enabled: bool,
    /// Path to the herdr Unix socket.
    pub socket_path: PathBuf,
    /// Source identifier reported in `pane.report_metadata.params.source`.
    pub source: String,
    /// Time-to-live in milliseconds so stale metadata vanishes automatically (`1..=86_400_000`).
    pub ttl_ms: u64,
    /// Minimum milliseconds between publishes to the same pane (rate limit).
    pub min_interval_ms: u64,
    /// Maximum tokens allowed per publish call (capped at protocol limit 16).
    pub max_tokens: usize,
    /// Maximum characters kept per token value.
    pub max_value_len: usize,
    /// Socket connect/read/write timeout in milliseconds.
    pub timeout_ms: u64,
}

impl Default for HerdrPublisherConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            socket_path: default_herdr_socket_path(),
            source: "tuifana".to_owned(),
            ttl_ms: 30_000,
            min_interval_ms: 2_000,
            max_tokens: 4,
            max_value_len: 24,
            timeout_ms: 500,
        }
    }
}

impl HerdrPublisherConfig {
    /// Validate configuration bounds against herdr protocol 22 limits.
    pub fn validate(&self) -> Result<(), HerdrPublishError> {
        if self.source.trim().is_empty() || self.source.len() > PROTOCOL_MAX_KEY_LEN {
            return Err(HerdrPublishError::InvalidConfig(format!(
                "source must be 1..={PROTOCOL_MAX_KEY_LEN} non-empty characters"
            )));
        }
        if self.ttl_ms == 0 || self.ttl_ms > PROTOCOL_MAX_TTL_MS {
            return Err(HerdrPublishError::InvalidConfig(format!(
                "ttl_ms must be in 1..={PROTOCOL_MAX_TTL_MS}, got {}",
                self.ttl_ms
            )));
        }
        if self.max_tokens == 0 || self.max_tokens > PROTOCOL_MAX_TOKENS {
            return Err(HerdrPublishError::InvalidConfig(format!(
                "max_tokens must be in 1..={PROTOCOL_MAX_TOKENS}, got {}",
                self.max_tokens
            )));
        }
        if self.max_value_len == 0 || self.max_value_len > 64 {
            return Err(HerdrPublishError::InvalidConfig(format!(
                "max_value_len must be in 1..=64, got {}",
                self.max_value_len
            )));
        }
        if self.timeout_ms == 0 {
            return Err(HerdrPublishError::InvalidConfig(
                "timeout_ms must be > 0".to_owned(),
            ));
        }
        Ok(())
    }
}

/// Result of attempting to publish metadata for a herdr pane.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PublishOutcome {
    /// Publisher is disabled (default); no I/O occurred.
    Disabled,
    /// Per-pane rate limit suppressed this publish.
    RateLimited { retry_after_ms: u64 },
    /// Payload was accepted by herdr.
    Sent { seq: u64, token_count: usize },
}

/// Opt-in, rate-limited `pane.report_metadata` publisher for `herdr`.
#[derive(Debug)]
pub struct HerdrMetadataPublisher {
    config: HerdrPublisherConfig,
    seq: u64,
    last_sent_ms: HashMap<String, u64>,
    sent_count: u64,
    rate_limited_count: u64,
}

impl HerdrMetadataPublisher {
    /// Create a new publisher after validating its configuration.
    pub fn new(config: HerdrPublisherConfig) -> Result<Self, HerdrPublishError> {
        config.validate()?;
        Ok(Self {
            config,
            seq: 0,
            last_sent_ms: HashMap::new(),
            sent_count: 0,
            rate_limited_count: 0,
        })
    }

    #[must_use]
    pub fn config(&self) -> &HerdrPublisherConfig {
        &self.config
    }

    #[must_use]
    pub fn is_enabled(&self) -> bool {
        self.config.enabled
    }

    #[must_use]
    pub fn sent_count(&self) -> u64 {
        self.sent_count
    }

    #[must_use]
    pub fn rate_limited_count(&self) -> u64 {
        self.rate_limited_count
    }

    /// Format a compact set of service health tokens (e.g. 5xx error rate and p99 latency)
    /// suitable for displaying on a herdr pane.
    #[must_use]
    pub fn format_service_tokens(
        service: Option<&str>,
        err_5xx_pct: Option<f64>,
        p99_ms: Option<f64>,
    ) -> BTreeMap<String, Option<String>> {
        let mut tokens = BTreeMap::new();
        if let Some(svc) = service
            && !svc.trim().is_empty()
        {
            tokens.insert("svc".to_owned(), Some(svc.trim().to_owned()));
        }
        if let Some(pct) = err_5xx_pct
            && pct.is_finite()
        {
            let formatted = if pct >= 10.0 {
                format!("{pct:.0}%")
            } else if pct >= 0.1 || pct == 0.0 {
                format!("{pct:.1}%")
            } else {
                format!("{pct:.2}%")
            };
            tokens.insert("err_5xx".to_owned(), Some(formatted));
        }
        if let Some(ms) = p99_ms
            && ms.is_finite()
        {
            let formatted = if ms >= 1_000.0 {
                format!("{:.2}s", ms / 1_000.0)
            } else {
                format!("{ms:.0}ms")
            };
            tokens.insert("p99".to_owned(), Some(formatted));
        }
        tokens
    }

    /// Publish short key/value tokens to a herdr pane using the current wall-clock time.
    ///
    /// Returns `PublishOutcome::Disabled` without performing any I/O when `config.enabled` is false.
    pub async fn publish(
        &mut self,
        pane_id: &str,
        tokens: &BTreeMap<String, Option<String>>,
    ) -> Result<PublishOutcome, HerdrPublishError> {
        let now_ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_millis() as u64)
            .unwrap_or(0);
        self.publish_at(pane_id, tokens, now_ms).await
    }

    /// Publish short key/value tokens to a herdr pane using an explicit timestamp (ms),
    /// enabling deterministic rate-limit testing.
    pub async fn publish_at(
        &mut self,
        pane_id: &str,
        tokens: &BTreeMap<String, Option<String>>,
        now_ms: u64,
    ) -> Result<PublishOutcome, HerdrPublishError> {
        if !self.config.enabled {
            return Ok(PublishOutcome::Disabled);
        }

        let pane = pane_id.trim();
        if pane.is_empty() {
            return Err(HerdrPublishError::EmptyPaneId);
        }
        if tokens.len() > self.config.max_tokens {
            return Err(HerdrPublishError::TooManyTokens {
                max: self.config.max_tokens,
                got: tokens.len(),
            });
        }

        let mut clean_tokens = Map::with_capacity(tokens.len());
        for (key, val) in tokens {
            if !is_valid_token_key(key) {
                return Err(HerdrPublishError::InvalidTokenKey(key.clone()));
            }
            let json_val = match val {
                Some(raw) => Value::String(sanitize_token_value(raw, self.config.max_value_len)),
                None => Value::Null,
            };
            clean_tokens.insert(key.clone(), json_val);
        }

        if self.config.min_interval_ms > 0
            && let Some(&prev_ms) = self.last_sent_ms.get(pane)
        {
            let elapsed = now_ms.saturating_sub(prev_ms);
            if elapsed < self.config.min_interval_ms {
                self.rate_limited_count += 1;
                return Ok(PublishOutcome::RateLimited {
                    retry_after_ms: self.config.min_interval_ms - elapsed,
                });
            }
        }

        let next_seq = self.seq.saturating_add(1);
        let payload = json!({
            "id": format!("tuifana-pub-{next_seq}"),
            "method": "pane.report_metadata",
            "params": {
                "pane_id": pane,
                "source": self.config.source,
                "ttl_ms": self.config.ttl_ms,
                "seq": next_seq,
                "tokens": Value::Object(clean_tokens),
            }
        });

        self.send_request(&payload).await?;

        self.seq = next_seq;
        self.last_sent_ms.insert(pane.to_owned(), now_ms);
        self.sent_count += 1;
        Ok(PublishOutcome::Sent {
            seq: next_seq,
            token_count: tokens.len(),
        })
    }

    #[cfg(unix)]
    async fn send_request(&self, payload: &Value) -> Result<(), HerdrPublishError> {
        if !self.config.socket_path.exists() {
            return Err(HerdrPublishError::SocketNotFound(
                self.config.socket_path.display().to_string(),
            ));
        }

        let timeout = Duration::from_millis(self.config.timeout_ms);
        let socket_path = self.config.socket_path.clone();
        let mut line = serde_json::to_string(payload)?;
        line.push('\n');

        let fut = async move {
            let stream = UnixStream::connect(&socket_path).await?;
            let (reader, mut writer) = stream.into_split();
            writer.write_all(line.as_bytes()).await?;
            writer.flush().await?;

            let mut buf_reader = BufReader::new(reader);
            let mut resp_line = String::new();
            let n = buf_reader.read_line(&mut resp_line).await?;
            if n == 0 {
                return Err(HerdrPublishError::Remote {
                    code: "eof".to_owned(),
                    message: "herdr closed socket before responding".to_owned(),
                });
            }
            let resp: Value = serde_json::from_str(resp_line.trim())?;
            if let Some(err) = resp.get("error") {
                let code = err
                    .get("code")
                    .and_then(Value::as_str)
                    .unwrap_or("unknown")
                    .to_owned();
                let message = err
                    .get("message")
                    .and_then(Value::as_str)
                    .unwrap_or("request rejected")
                    .to_owned();
                return Err(HerdrPublishError::Remote { code, message });
            }
            Ok(())
        };

        tokio::time::timeout(timeout, fut)
            .await
            .map_err(|_| HerdrPublishError::Timeout(self.config.timeout_ms))?
    }

    #[cfg(not(unix))]
    async fn send_request(&self, _payload: &Value) -> Result<(), HerdrPublishError> {
        Err(HerdrPublishError::UnsupportedPlatform)
    }
}

fn is_valid_token_key(key: &str) -> bool {
    !key.is_empty()
        && key.len() <= PROTOCOL_MAX_KEY_LEN
        && key
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

fn sanitize_token_value(raw: &str, max_len: usize) -> String {
    raw.trim()
        .chars()
        .filter(|c| !c.is_control())
        .take(max_len)
        .collect()
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use tokio::net::UnixListener;
    use tokio::sync::Mutex;

    fn temp_sock_path(label: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        std::env::temp_dir().join(format!(
            "tuifana-herdr-pub-{label}-{}-{nanos}.sock",
            std::process::id()
        ))
    }

    #[tokio::test]
    async fn disabled_by_default_performs_zero_io() {
        let sock = temp_sock_path("disabled");
        let _ = std::fs::remove_file(&sock);
        let listener = UnixListener::bind(&sock).expect("bind fake herdr");
        let connections = Arc::new(AtomicUsize::new(0));
        let conn_clone = Arc::clone(&connections);
        let server = tokio::spawn(async move {
            while let Ok((_stream, _)) = listener.accept().await {
                conn_clone.fetch_add(1, Ordering::SeqCst);
            }
        });

        let cfg = HerdrPublisherConfig {
            socket_path: sock.clone(),
            ..HerdrPublisherConfig::default()
        };
        assert!(!cfg.enabled, "publisher MUST be off by default");

        let mut pub_client = HerdrMetadataPublisher::new(cfg).expect("valid default cfg");
        let tokens =
            HerdrMetadataPublisher::format_service_tokens(Some("checkout"), Some(4.8), Some(142.0));
        let outcome = pub_client
            .publish_at("pane-1", &tokens, 1_000)
            .await
            .expect("disabled publish succeeds as no-op");
        assert_eq!(outcome, PublishOutcome::Disabled);
        assert_eq!(pub_client.sent_count(), 0);
        tokio::time::sleep(Duration::from_millis(20)).await;
        assert_eq!(
            connections.load(Ordering::SeqCst),
            0,
            "disabled publisher must never connect to herdr"
        );

        server.abort();
        let _ = std::fs::remove_file(&sock);
    }

    #[tokio::test]
    async fn enabled_publisher_sends_valid_protocol22_metadata_and_rate_limits() {
        let sock = temp_sock_path("enabled");
        let _ = std::fs::remove_file(&sock);
        let listener = UnixListener::bind(&sock).expect("bind fake herdr");
        let received: Arc<Mutex<Vec<Value>>> = Arc::new(Mutex::new(Vec::new()));
        let recv_clone = Arc::clone(&received);

        let server = tokio::spawn(async move {
            while let Ok((stream, _)) = listener.accept().await {
                let recv_inner = Arc::clone(&recv_clone);
                tokio::spawn(async move {
                    let (reader, mut writer) = stream.into_split();
                    let mut lines = BufReader::new(reader).lines();
                    if let Ok(Some(line)) = lines.next_line().await
                        && let Ok(val) = serde_json::from_str::<Value>(&line)
                    {
                        let id = val
                            .get("id")
                            .and_then(Value::as_str)
                            .unwrap_or("0")
                            .to_owned();
                        recv_inner.lock().await.push(val);
                        let resp = format!("{{\"id\":\"{id}\",\"result\":{{\"ok\":true}}}}\n");
                        let _ = writer.write_all(resp.as_bytes()).await;
                        let _ = writer.flush().await;
                    }
                });
            }
        });

        let cfg = HerdrPublisherConfig {
            enabled: true,
            socket_path: sock.clone(),
            source: "tuifana".to_owned(),
            ttl_ms: 15_000,
            min_interval_ms: 2_000,
            max_tokens: 4,
            max_value_len: 20,
            timeout_ms: 1_000,
        };
        let mut pub_client = HerdrMetadataPublisher::new(cfg).expect("valid cfg");

        let tokens = HerdrMetadataPublisher::format_service_tokens(
            Some("checkout"),
            Some(4.82),
            Some(142.4),
        );
        let out1 = pub_client
            .publish_at("pane-42", &tokens, 10_000)
            .await
            .expect("first publish");
        assert_eq!(
            out1,
            PublishOutcome::Sent {
                seq: 1,
                token_count: 3
            }
        );

        // Immediate second publish on same pane within min_interval_ms -> rate limited.
        let out2 = pub_client
            .publish_at("pane-42", &tokens, 10_500)
            .await
            .expect("rate limited publish");
        assert_eq!(
            out2,
            PublishOutcome::RateLimited {
                retry_after_ms: 1_500
            }
        );
        assert_eq!(pub_client.rate_limited_count(), 1);

        // Different pane is independent and succeeds immediately.
        let mut clear_tokens = BTreeMap::new();
        clear_tokens.insert("err_5xx".to_owned(), None);
        let out3 = pub_client
            .publish_at("pane-99", &clear_tokens, 10_500)
            .await
            .expect("second pane publish");
        assert_eq!(
            out3,
            PublishOutcome::Sent {
                seq: 2,
                token_count: 1
            }
        );

        // Same pane after min_interval_ms elapses -> succeeds with seq 3.
        let out4 = pub_client
            .publish_at("pane-42", &tokens, 12_000)
            .await
            .expect("post-cooldown publish");
        assert_eq!(
            out4,
            PublishOutcome::Sent {
                seq: 3,
                token_count: 3
            }
        );

        let msgs = received.lock().await;
        assert_eq!(msgs.len(), 3, "rate-limited call must not hit the socket");
        assert_eq!(msgs[0]["method"], "pane.report_metadata");
        assert_eq!(msgs[0]["params"]["pane_id"], "pane-42");
        assert_eq!(msgs[0]["params"]["source"], "tuifana");
        assert_eq!(msgs[0]["params"]["ttl_ms"], 15_000);
        assert_eq!(msgs[0]["params"]["seq"], 1);
        assert_eq!(msgs[0]["params"]["tokens"]["svc"], "checkout");
        assert_eq!(msgs[0]["params"]["tokens"]["err_5xx"], "4.8%");
        assert_eq!(msgs[0]["params"]["tokens"]["p99"], "142ms");
        assert!(msgs[1]["params"]["tokens"]["err_5xx"].is_null());
        assert_eq!(msgs[2]["params"]["seq"], 3);

        server.abort();
        let _ = std::fs::remove_file(&sock);
    }

    #[tokio::test]
    async fn rejects_invalid_token_keys_and_too_many_tokens() {
        let cfg = HerdrPublisherConfig {
            enabled: true,
            max_tokens: 2,
            ..HerdrPublisherConfig::default()
        };
        let mut pub_client = HerdrMetadataPublisher::new(cfg).expect("valid cfg");

        let mut bad_key = BTreeMap::new();
        bad_key.insert("bad key!".to_owned(), Some("1%".to_owned()));
        let err = pub_client
            .publish_at("pane-1", &bad_key, 1_000)
            .await
            .unwrap_err();
        assert!(matches!(err, HerdrPublishError::InvalidTokenKey(_)));

        let mut too_many = BTreeMap::new();
        too_many.insert("a".to_owned(), Some("1".to_owned()));
        too_many.insert("b".to_owned(), Some("2".to_owned()));
        too_many.insert("c".to_owned(), Some("3".to_owned()));
        let err2 = pub_client
            .publish_at("pane-1", &too_many, 1_000)
            .await
            .unwrap_err();
        assert!(matches!(
            err2,
            HerdrPublishError::TooManyTokens { max: 2, got: 3 }
        ));
    }
}
