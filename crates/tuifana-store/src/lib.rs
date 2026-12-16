//! `tuifana-store` — unified SQLite WAL metrics ring buffer and query cache.
//!
//! Rule: one writer.

pub mod metrics;
pub mod work;

pub use metrics::{
    BatchWriteStats, DEFAULT_MAX_BYTES, DEFAULT_RETENTION_MS, IngestSample, METRICS_SCHEMA_VERSION,
    MetricsStore, SampleValue, SeriesKey, SeriesMeta, StoreConfig, StoreError,
};
pub use work::{
    AutoPage, ChangeLogEntry, ClassSuggestion, ColorRule, DEFAULT_CLASS_CONFIDENCE_THRESHOLD, Note,
    NoteAuthor, NoteLink, ReclassifyPreviewEntry, SavedView, WORK_SCHEMA_VERSION, WorkClass,
    WorkExportBundle, WorkItem, WorkItemKind, WorkStore, WorkStoreError,
};

use std::collections::HashMap;
use tuifana_frame::DataFrame;
use tuifana_model::TimeRange;

/// Canonical cache key deduplicating identical `(datasource, query, interval)` queries.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct QueryCacheKey {
    pub datasource_uid: String,
    pub query: String,
    pub interval_ms: i64,
}

/// Stored cache entry with fetch timestamp and frame payload.
#[derive(Debug, Clone)]
pub struct CachedEntry {
    pub range: TimeRange,
    pub fetched_at_ms: i64,
    pub frames: Vec<DataFrame>,
}

/// In-memory ring-buffered query cache (`--no-store` mode and M0 foundation).
#[derive(Debug, Default)]
pub struct MemoryStore {
    entries: HashMap<QueryCacheKey, CachedEntry>,
    max_entries: usize,
}

impl MemoryStore {
    #[must_use]
    pub fn new(max_entries: usize) -> Self {
        Self {
            entries: HashMap::new(),
            max_entries: max_entries.max(1),
        }
    }

    pub fn put(&mut self, key: QueryCacheKey, entry: CachedEntry) {
        if self.entries.len() >= self.max_entries && !self.entries.contains_key(&key) {
            // Evict oldest entry by `fetched_at_ms`.
            if let Some(oldest_key) = self
                .entries
                .iter()
                .min_by_key(|(_, v)| v.fetched_at_ms)
                .map(|(k, _)| k.clone())
            {
                self.entries.remove(&oldest_key);
            }
        }
        self.entries.insert(key, entry);
    }

    #[must_use]
    pub fn get(&self, key: &QueryCacheKey) -> Option<&CachedEntry> {
        self.entries.get(key)
    }

    #[must_use]
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
}
