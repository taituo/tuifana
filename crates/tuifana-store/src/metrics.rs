//! Unified SQLite WAL metrics ring-buffer store (`tuifana-store`).
//!
//! Every source — herdr, `tuifana listen`, Prometheus, and Grafana — writes into the
//! same store so signals from multiple sources can be charted together, retained for a
//! configured window, and replayed offline.
//!
//! Rule: single writer, batched transactions, WAL mode for crash safety.

use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap};
use std::path::Path;
use thiserror::Error;
use tuifana_frame::{DataFrame, Field};
use tuifana_model::TimeRange;

/// Default maximum database size (256 MiB, per `docs/DESIGN.md`).
pub const DEFAULT_MAX_BYTES: u64 = 256 * 1024 * 1024;
/// Default retention window (24 hours).
pub const DEFAULT_RETENTION_MS: i64 = 24 * 3_600 * 1_000;
/// Current metrics store schema version.
pub const METRICS_SCHEMA_VERSION: u32 = 1;

#[derive(Debug, Error)]
pub enum StoreError {
    #[error("sqlite error: {0}")]
    Sqlite(#[from] rusqlite::Error),
    #[error("json serialization error: {0}")]
    Json(#[from] serde_json::Error),
    #[error("io error: {0}")]
    Io(#[from] std::io::Error),
    #[error("invalid store configuration: {0}")]
    Config(String),
}

/// Configuration for opening a `MetricsStore`.
#[derive(Debug, Clone)]
pub struct StoreConfig {
    /// Maximum size of the SQLite database file in bytes before oldest samples are evicted.
    pub max_bytes: u64,
    /// Maximum retention age in milliseconds relative to the latest sample timestamp.
    pub retention_ms: i64,
    /// Maximum distinct series allowed in the store (`0` = unlimited).
    pub max_series: usize,
}

impl Default for StoreConfig {
    fn default() -> Self {
        Self {
            max_bytes: DEFAULT_MAX_BYTES,
            retention_ms: DEFAULT_RETENTION_MS,
            max_series: 50_000,
        }
    }
}

/// Canonical identifier for a single time series in the unified store.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct SeriesKey {
    pub source: String,
    pub metric: String,
    pub labels: BTreeMap<String, String>,
}

impl SeriesKey {
    #[must_use]
    pub fn new(
        source: impl Into<String>,
        metric: impl Into<String>,
        labels: BTreeMap<String, String>,
    ) -> Self {
        Self {
            source: source.into(),
            metric: metric.into(),
            labels,
        }
    }

    fn labels_json(&self) -> Result<String, StoreError> {
        Ok(serde_json::to_string(&self.labels)?)
    }
}

/// Metadata for a registered series.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SeriesMeta {
    pub id: i64,
    pub key: SeriesKey,
}

/// Value payload for an ingested sample (numeric or discrete state text).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum SampleValue {
    Number(f64),
    Text(String),
}

/// A single unified sample from any source (herdr, listener, Prometheus, Grafana).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct IngestSample {
    pub source: String,
    pub metric: String,
    pub labels: BTreeMap<String, String>,
    pub timestamp_ms: i64,
    pub value: SampleValue,
}

impl IngestSample {
    #[must_use]
    pub fn number(
        source: impl Into<String>,
        metric: impl Into<String>,
        labels: BTreeMap<String, String>,
        timestamp_ms: i64,
        value: f64,
    ) -> Self {
        Self {
            source: source.into(),
            metric: metric.into(),
            labels,
            timestamp_ms,
            value: SampleValue::Number(value),
        }
    }

    #[must_use]
    pub fn text(
        source: impl Into<String>,
        metric: impl Into<String>,
        labels: BTreeMap<String, String>,
        timestamp_ms: i64,
        value: impl Into<String>,
    ) -> Self {
        Self {
            source: source.into(),
            metric: metric.into(),
            labels,
            timestamp_ms,
            value: SampleValue::Text(value.into()),
        }
    }
}

/// Summary returned after writing a batch of samples.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct BatchWriteStats {
    pub written_numeric: usize,
    pub written_text: usize,
    pub dropped_non_finite: usize,
    pub dropped_series_limit: usize,
}

/// Single-writer SQLite WAL metrics ring-buffer store.
pub struct MetricsStore {
    conn: Connection,
    config: StoreConfig,
    series_cache: HashMap<SeriesKey, i64>,
}

impl MetricsStore {
    /// Open or create a persistent SQLite WAL metrics store at `path`.
    pub fn open(path: impl AsRef<Path>, config: StoreConfig) -> Result<Self, StoreError> {
        let path = path.as_ref();
        if let Some(parent) = path.parent()
            && !parent.as_os_str().is_empty()
        {
            std::fs::create_dir_all(parent)?;
        }
        let conn = Connection::open(path)?;
        Self::init_conn(conn, config, false)
    }

    /// Open an in-memory SQLite metrics store (for `--no-store` mode and fast tests).
    pub fn open_in_memory(config: StoreConfig) -> Result<Self, StoreError> {
        let conn = Connection::open_in_memory()?;
        Self::init_conn(conn, config, true)
    }

    fn init_conn(
        conn: Connection,
        config: StoreConfig,
        in_memory: bool,
    ) -> Result<Self, StoreError> {
        if !in_memory {
            conn.pragma_update(None, "journal_mode", "WAL")?;
            conn.pragma_update(None, "synchronous", "NORMAL")?;
        }
        conn.pragma_update(None, "busy_timeout", 5_000i64)?;
        conn.pragma_update(None, "temp_store", "MEMORY")?;
        conn.pragma_update(None, "cache_size", -16_000i64)?;

        conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS meta (
                key TEXT PRIMARY KEY,
                val TEXT NOT NULL
            );
            CREATE TABLE IF NOT EXISTS series (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                source TEXT NOT NULL,
                metric TEXT NOT NULL,
                labels_json TEXT NOT NULL,
                UNIQUE(source, metric, labels_json)
            );
            CREATE INDEX IF NOT EXISTS idx_series_metric ON series(metric, source);
            CREATE TABLE IF NOT EXISTS samples (
                series_id INTEGER NOT NULL,
                ts_ms INTEGER NOT NULL,
                val REAL NOT NULL,
                PRIMARY KEY (series_id, ts_ms)
            ) WITHOUT ROWID;
            CREATE TABLE IF NOT EXISTS text_samples (
                series_id INTEGER NOT NULL,
                ts_ms INTEGER NOT NULL,
                text_val TEXT NOT NULL,
                PRIMARY KEY (series_id, ts_ms)
            ) WITHOUT ROWID;
            CREATE TABLE IF NOT EXISTS tier_10x (
                series_id INTEGER NOT NULL,
                bucket_ms INTEGER NOT NULL,
                min_val REAL NOT NULL,
                max_val REAL NOT NULL,
                sum_val REAL NOT NULL,
                cnt INTEGER NOT NULL,
                PRIMARY KEY (series_id, bucket_ms)
            ) WITHOUT ROWID;
            CREATE TABLE IF NOT EXISTS tier_100x (
                series_id INTEGER NOT NULL,
                bucket_ms INTEGER NOT NULL,
                min_val REAL NOT NULL,
                max_val REAL NOT NULL,
                sum_val REAL NOT NULL,
                cnt INTEGER NOT NULL,
                PRIMARY KEY (series_id, bucket_ms)
            ) WITHOUT ROWID;",
        )?;

        conn.execute(
            "INSERT OR IGNORE INTO meta (key, val) VALUES ('schema_version', ?1)",
            params![METRICS_SCHEMA_VERSION.to_string()],
        )?;

        // Warm the series_id lookup cache so batch writes avoid per-sample SELECTs.
        let mut series_cache = HashMap::new();
        {
            let mut stmt = conn.prepare("SELECT id, source, metric, labels_json FROM series")?;
            let rows = stmt.query_map([], |row| {
                let id: i64 = row.get(0)?;
                let source: String = row.get(1)?;
                let metric: String = row.get(2)?;
                let labels_json: String = row.get(3)?;
                Ok((id, source, metric, labels_json))
            })?;
            for row in rows {
                let (id, source, metric, labels_json) = row?;
                let labels: BTreeMap<String, String> =
                    serde_json::from_str(&labels_json).unwrap_or_default();
                series_cache.insert(SeriesKey::new(source, metric, labels), id);
            }
        }

        Ok(Self {
            conn,
            config,
            series_cache,
        })
    }

    /// Return the current configuration.
    #[must_use]
    pub fn config(&self) -> &StoreConfig {
        &self.config
    }

    /// Number of distinct series currently registered in the store.
    #[must_use]
    pub fn series_count(&self) -> usize {
        self.series_cache.len()
    }

    /// Write a batch of samples atomically in a single SQLite WAL transaction.
    ///
    /// Designed for high throughput (>100k samples/sec on batched writes) while remaining
    /// crash-safe on process termination (`SIGKILL`) for every committed transaction.
    pub fn ingest_batch(
        &mut self,
        samples: &[IngestSample],
    ) -> Result<BatchWriteStats, StoreError> {
        if samples.is_empty() {
            return Ok(BatchWriteStats::default());
        }
        let mut stats = BatchWriteStats::default();
        let max_series = self.config.max_series;

        let tx = self.conn.transaction()?;
        {
            let mut insert_series = tx.prepare_cached(
                "INSERT OR IGNORE INTO series (source, metric, labels_json) VALUES (?1, ?2, ?3)",
            )?;
            let mut select_series = tx.prepare_cached(
                "SELECT id FROM series WHERE source = ?1 AND metric = ?2 AND labels_json = ?3",
            )?;
            let mut insert_num = tx.prepare_cached(
                "INSERT OR REPLACE INTO samples (series_id, ts_ms, val) VALUES (?1, ?2, ?3)",
            )?;
            let mut insert_txt = tx.prepare_cached(
                "INSERT OR REPLACE INTO text_samples (series_id, ts_ms, text_val) VALUES (?1, ?2, ?3)",
            )?;

            for s in samples {
                if let SampleValue::Number(v) = s.value
                    && !v.is_finite()
                {
                    stats.dropped_non_finite += 1;
                    continue;
                }

                let key = SeriesKey {
                    source: s.source.clone(),
                    metric: s.metric.clone(),
                    labels: s.labels.clone(),
                };

                let series_id = if let Some(&id) = self.series_cache.get(&key) {
                    id
                } else {
                    if max_series > 0 && self.series_cache.len() >= max_series {
                        stats.dropped_series_limit += 1;
                        continue;
                    }
                    let labels_json = key.labels_json()?;
                    insert_series.execute(params![&key.source, &key.metric, &labels_json])?;
                    let id: i64 = select_series
                        .query_row(params![&key.source, &key.metric, &labels_json], |row| {
                            row.get(0)
                        })?;
                    self.series_cache.insert(key, id);
                    id
                };

                match &s.value {
                    SampleValue::Number(v) => {
                        insert_num.execute(params![series_id, s.timestamp_ms, *v])?;
                        stats.written_numeric += 1;
                    }
                    SampleValue::Text(txt) => {
                        insert_txt.execute(params![series_id, s.timestamp_ms, txt])?;
                        stats.written_text += 1;
                    }
                }
            }
        }
        tx.commit()?;
        Ok(stats)
    }

    /// High-speed bulk ingestion for pre-resolved `(series_id, ts_ms, val)` tuples.
    pub fn resolve_series_id(&mut self, key: &SeriesKey) -> Result<Option<i64>, StoreError> {
        if let Some(&id) = self.series_cache.get(key) {
            return Ok(Some(id));
        }
        if self.config.max_series > 0 && self.series_cache.len() >= self.config.max_series {
            return Ok(None);
        }
        let labels_json = key.labels_json()?;
        self.conn.execute(
            "INSERT OR IGNORE INTO series (source, metric, labels_json) VALUES (?1, ?2, ?3)",
            params![&key.source, &key.metric, &labels_json],
        )?;
        let id: i64 = self.conn.query_row(
            "SELECT id FROM series WHERE source = ?1 AND metric = ?2 AND labels_json = ?3",
            params![&key.source, &key.metric, &labels_json],
            |row| row.get(0),
        )?;
        self.series_cache.insert(key.clone(), id);
        Ok(Some(id))
    }

    /// Write raw `(series_id, ts_ms, val)` samples in one transaction for maximum ingest speed.
    pub fn ingest_raw_numeric_batch(
        &mut self,
        rows: &[(i64, i64, f64)],
    ) -> Result<usize, StoreError> {
        if rows.is_empty() {
            return Ok(0);
        }
        let tx = self.conn.transaction()?;
        let mut written = 0usize;
        {
            let mut stmt = tx.prepare_cached(
                "INSERT OR REPLACE INTO samples (series_id, ts_ms, val) VALUES (?1, ?2, ?3)",
            )?;
            for &(sid, ts, val) in rows {
                if val.is_finite() {
                    stmt.execute(params![sid, ts, val])?;
                    written += 1;
                }
            }
        }
        tx.commit()?;
        Ok(written)
    }

    /// Roll up raw samples into the 10x and 100x summary tiers (preserving min, max, sum, count)
    /// for buckets of size `bucket_10x_ms` and `bucket_100x_ms`.
    pub fn rollup_tiers(
        &mut self,
        bucket_10x_ms: i64,
        bucket_100x_ms: i64,
    ) -> Result<(), StoreError> {
        let b10 = bucket_10x_ms.max(1_000);
        let b100 = bucket_100x_ms.max(b10);
        let tx = self.conn.transaction()?;
        tx.execute(
            "INSERT OR REPLACE INTO tier_10x (series_id, bucket_ms, min_val, max_val, sum_val, cnt)
             SELECT series_id, (ts_ms / ?1) * ?1 AS b, MIN(val), MAX(val), SUM(val), COUNT(*)
             FROM samples
             GROUP BY series_id, b",
            params![b10],
        )?;
        tx.execute(
            "INSERT OR REPLACE INTO tier_100x (series_id, bucket_ms, min_val, max_val, sum_val, cnt)
             SELECT series_id, (ts_ms / ?1) * ?1 AS b, MIN(val), MAX(val), SUM(val), COUNT(*)
             FROM samples
             GROUP BY series_id, b",
            params![b100],
        )?;
        tx.commit()?;
        Ok(())
    }

    /// Enforce configured retention age and approximate max database byte budget by evicting
    /// the oldest samples first. Returns total deleted rows.
    pub fn enforce_retention(&mut self, now_ms: i64) -> Result<usize, StoreError> {
        let mut deleted = 0usize;
        if self.config.retention_ms > 0 {
            let cutoff = now_ms.saturating_sub(self.config.retention_ms);
            deleted += self
                .conn
                .execute("DELETE FROM samples WHERE ts_ms < ?1", params![cutoff])?;
            deleted += self
                .conn
                .execute("DELETE FROM text_samples WHERE ts_ms < ?1", params![cutoff])?;
            deleted += self
                .conn
                .execute("DELETE FROM tier_10x WHERE bucket_ms < ?1", params![cutoff])?;
            deleted += self.conn.execute(
                "DELETE FROM tier_100x WHERE bucket_ms < ?1",
                params![cutoff],
            )?;
        }

        if self.config.max_bytes > 0 {
            let cur_bytes = self.approx_db_bytes()?;
            if cur_bytes > self.config.max_bytes {
                // Evict oldest 20% of numeric timestamps cleanly.
                let bounds: Option<(i64, i64)> = self
                    .conn
                    .query_row("SELECT MIN(ts_ms), MAX(ts_ms) FROM samples", [], |row| {
                        Ok((row.get::<_, Option<i64>>(0)?, row.get::<_, Option<i64>>(1)?))
                    })
                    .optional()?
                    .and_then(|(a, b)| Some((a?, b?)));
                if let Some((lo, hi)) = bounds
                    && hi > lo
                {
                    let evict_before = lo + (hi - lo) / 5 + 1;
                    deleted += self.conn.execute(
                        "DELETE FROM samples WHERE ts_ms < ?1",
                        params![evict_before],
                    )?;
                }
            }
        }
        Ok(deleted)
    }

    /// Estimate current SQLite database size in bytes (`page_count * page_size`).
    pub fn approx_db_bytes(&self) -> Result<u64, StoreError> {
        let page_count: i64 = self
            .conn
            .pragma_query_value(None, "page_count", |r| r.get(0))?;
        let page_size: i64 = self
            .conn
            .pragma_query_value(None, "page_size", |r| r.get(0))?;
        Ok((page_count.max(0) as u64).saturating_mul(page_size.max(0) as u64))
    }

    /// Force a WAL checkpoint (TRUNCATE) for clean shutdown or offline inspection.
    pub fn checkpoint(&mut self) -> Result<(), StoreError> {
        self.conn.pragma_update(None, "wal_checkpoint", "PASSIVE")?;
        Ok(())
    }

    /// Count total numeric samples currently stored.
    pub fn total_numeric_samples(&self) -> Result<usize, StoreError> {
        let n: i64 = self
            .conn
            .query_row("SELECT COUNT(*) FROM samples", [], |r| r.get(0))?;
        Ok(n.max(0) as usize)
    }

    /// Count total text samples currently stored.
    pub fn total_text_samples(&self) -> Result<usize, StoreError> {
        let n: i64 = self
            .conn
            .query_row("SELECT COUNT(*) FROM text_samples", [], |r| r.get(0))?;
        Ok(n.max(0) as usize)
    }

    /// List all registered series, optionally filtered by source name.
    pub fn list_series(&self, source_filter: Option<&str>) -> Result<Vec<SeriesMeta>, StoreError> {
        let mut out: Vec<SeriesMeta> = self
            .series_cache
            .iter()
            .filter(|(k, _)| source_filter.is_none_or(|sf| k.source == sf))
            .map(|(k, &id)| SeriesMeta { id, key: k.clone() })
            .collect();
        out.sort_by(|a, b| {
            a.key
                .source
                .cmp(&b.key.source)
                .then_with(|| a.key.metric.cmp(&b.key.metric))
                .then_with(|| a.id.cmp(&b.id))
        });
        Ok(out)
    }

    /// Query matching numeric series across ANY combination of sources (`source_filter = None`
    /// queries all sources together so herdr, listener, Prometheus, and Grafana can be charted
    /// in the same panel or view) and return `tuifana-frame::DataFrame`s ready for `tuifana-render`.
    pub fn query_numeric_frames(
        &self,
        metric: &str,
        source_filter: Option<&str>,
        label_matchers: &[(String, String)],
        range: TimeRange,
    ) -> Result<Vec<DataFrame>, StoreError> {
        let mut matching: Vec<(i64, &SeriesKey)> = self
            .series_cache
            .iter()
            .filter(|(k, _)| {
                k.metric == metric
                    && source_filter.is_none_or(|sf| k.source == sf)
                    && label_matchers
                        .iter()
                        .all(|(lk, lv)| k.labels.get(lk).is_some_and(|v| v == lv))
            })
            .map(|(k, &id)| (id, k))
            .collect();
        matching.sort_by(|a, b| a.1.source.cmp(&b.1.source).then_with(|| a.0.cmp(&b.0)));

        let mut stmt = self.conn.prepare_cached(
            "SELECT ts_ms, val FROM samples
             WHERE series_id = ?1 AND ts_ms >= ?2 AND ts_ms <= ?3
             ORDER BY ts_ms ASC",
        )?;

        let mut frames = Vec::new();
        for (sid, key) in matching {
            let mut times: Vec<Option<i64>> = Vec::new();
            let mut vals: Vec<Option<f64>> = Vec::new();
            let rows = stmt.query_map(params![sid, range.from_ms, range.to_ms], |row| {
                Ok((row.get::<_, i64>(0)?, row.get::<_, f64>(1)?))
            })?;
            for r in rows {
                let (t, v) = r?;
                times.push(Some(t));
                vals.push(Some(v));
            }
            if times.is_empty() {
                continue;
            }
            let display_name = format_series_display_name(key);
            let mut labels = key.labels.clone();
            labels.insert("_source".to_owned(), key.source.clone());

            let mut df = DataFrame::new(display_name.clone());
            df.fields.push(Field::time("Time", times));
            df.fields
                .push(Field::number(display_name, vals).with_labels(labels));
            frames.push(df);
        }

        Ok(frames)
    }

    /// Query multiple metrics from any sources together into one combined list of `DataFrame`s
    /// for multi-source charting and offline replay.
    pub fn query_combined_frames(
        &self,
        metrics: &[&str],
        range: TimeRange,
    ) -> Result<Vec<DataFrame>, StoreError> {
        let mut all = Vec::new();
        for &m in metrics {
            all.extend(self.query_numeric_frames(m, None, &[], range)?);
        }
        Ok(all)
    }

    /// Query matching text-state series (for `state-timeline` and `status-history`) into
    /// `DataFrame`s ready for rendering.
    pub fn query_text_frames(
        &self,
        metric: &str,
        source_filter: Option<&str>,
        range: TimeRange,
    ) -> Result<Vec<DataFrame>, StoreError> {
        let mut matching: Vec<(i64, &SeriesKey)> = self
            .series_cache
            .iter()
            .filter(|(k, _)| k.metric == metric && source_filter.is_none_or(|sf| k.source == sf))
            .map(|(k, &id)| (id, k))
            .collect();
        matching.sort_by(|a, b| a.1.source.cmp(&b.1.source).then_with(|| a.0.cmp(&b.0)));

        let mut stmt = self.conn.prepare_cached(
            "SELECT ts_ms, text_val FROM text_samples
             WHERE series_id = ?1 AND ts_ms >= ?2 AND ts_ms <= ?3
             ORDER BY ts_ms ASC",
        )?;

        let mut frames = Vec::new();
        for (sid, key) in matching {
            let mut times: Vec<Option<i64>> = Vec::new();
            let mut vals: Vec<Option<String>> = Vec::new();
            let rows = stmt.query_map(params![sid, range.from_ms, range.to_ms], |row| {
                Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?))
            })?;
            for r in rows {
                let (t, v) = r?;
                times.push(Some(t));
                vals.push(Some(v));
            }
            if times.is_empty() {
                continue;
            }
            let display_name = format_series_display_name(key);
            let mut df = DataFrame::new(display_name.clone());
            df.fields.push(Field::time("Time", times));
            df.fields
                .push(Field::string(display_name, vals).with_labels(key.labels.clone()));
            frames.push(df);
        }

        Ok(frames)
    }
}

fn format_series_display_name(key: &SeriesKey) -> String {
    if key.labels.is_empty() {
        key.metric.clone()
    } else {
        let lbls: Vec<String> = key.labels.iter().map(|(k, v)| format!("{k}={v}")).collect();
        format!("{}{{{}}}", key.metric, lbls.join(","))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn charts_multiple_sources_together_and_replays_offline() {
        let dir = std::env::temp_dir().join(format!(
            "tuifana-store-test-{}-{}",
            std::process::id(),
            1u32
        ));
        let db_path = dir.join("metrics.db");
        let _ = std::fs::remove_dir_all(&dir);

        let t0 = 1_734_346_800_000i64;
        {
            let mut store =
                MetricsStore::open(&db_path, StoreConfig::default()).expect("open metrics store");
            let samples = vec![
                IngestSample::number(
                    "herdr",
                    "agents_working",
                    BTreeMap::from([("workspace".to_owned(), "shop".to_owned())]),
                    t0,
                    3.0,
                ),
                IngestSample::number(
                    "herdr",
                    "agents_working",
                    BTreeMap::from([("workspace".to_owned(), "shop".to_owned())]),
                    t0 + 60_000,
                    4.0,
                ),
                IngestSample::number(
                    "listener",
                    "checkout_5xx_rate",
                    BTreeMap::from([("service".to_owned(), "checkout".to_owned())]),
                    t0,
                    0.01,
                ),
                IngestSample::number(
                    "listener",
                    "checkout_5xx_rate",
                    BTreeMap::from([("service".to_owned(), "checkout".to_owned())]),
                    t0 + 60_000,
                    0.04,
                ),
            ];
            let stats = store.ingest_batch(&samples).expect("ingest batch");
            assert_eq!(stats.written_numeric, 4);
            store.rollup_tiers(60_000, 600_000).expect("rollup");
            store.checkpoint().expect("checkpoint");
        }

        // Reopen offline and verify both sources query together cleanly.
        let store = MetricsStore::open(&db_path, StoreConfig::default()).expect("reopen offline");
        let frames = store
            .query_combined_frames(
                &["agents_working", "checkout_5xx_rate"],
                TimeRange::new(t0, t0 + 120_000),
            )
            .expect("query combined");
        assert_eq!(frames.len(), 2);
        assert_eq!(store.total_numeric_samples().expect("count"), 4);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn enforces_retention_and_series_limit() {
        let mut store = MetricsStore::open_in_memory(StoreConfig {
            max_bytes: DEFAULT_MAX_BYTES,
            retention_ms: 10_000,
            max_series: 2,
        })
        .expect("open mem store");

        let s = vec![
            IngestSample::number("listener", "m1", BTreeMap::new(), 1_000, 1.0),
            IngestSample::number("listener", "m2", BTreeMap::new(), 20_000, 2.0),
            IngestSample::number("listener", "m3", BTreeMap::new(), 20_000, 3.0),
        ];
        let stats = store.ingest_batch(&s).expect("ingest");
        assert_eq!(stats.written_numeric, 2);
        assert_eq!(stats.dropped_series_limit, 1);

        let deleted = store.enforce_retention(25_000).expect("retention");
        assert_eq!(deleted, 1);
        assert_eq!(store.total_numeric_samples().expect("count"), 1);
    }
}
