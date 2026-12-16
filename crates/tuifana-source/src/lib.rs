//! `tuifana-source` — data source clients and deterministic demo generator.
//!
//! Rule: async, tokio.

pub mod demo;
pub mod git_facts;
pub mod herdr;
pub mod herdr_publish;
pub mod listener;
pub mod story;
pub mod work_remote;

use std::future::Future;
use std::pin::Pin;
use tuifana_frame::DataFrame;
use tuifana_model::{Dashboard, Panel, TimeRange};

/// Errors produced by data sources.
#[derive(Debug, thiserror::Error)]
pub enum SourceError {
    #[error("dashboard not found: {0}")]
    DashboardNotFound(String),
    #[error("query failed: {0}")]
    QueryFailed(String),
    #[error("parse error: {0}")]
    Parse(String),
}

/// Boxed future helper for object-safe async data source traits.
pub type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// Request parameters for executing a panel's queries.
#[derive(Debug, Clone)]
pub struct QueryRequest {
    pub panel: Panel,
    pub range: TimeRange,
    pub interval_ms: i64,
    pub max_data_points: usize,
}

/// Metadata summary for a dashboard in `dashboard.list`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DashboardSummary {
    pub uid: String,
    pub title: String,
    pub tags: Vec<String>,
}

/// Unified asynchronous data source abstraction (Demo, Grafana HTTP, Prometheus, Live).
pub trait DataSource: Send + Sync {
    fn name(&self) -> &str;

    fn list_dashboards(&self) -> BoxFuture<'_, Result<Vec<DashboardSummary>, SourceError>>;

    fn load_dashboard(&self, uid: &str) -> BoxFuture<'_, Result<Dashboard, SourceError>>;

    fn query_panel(&self, req: &QueryRequest)
    -> BoxFuture<'_, Result<Vec<DataFrame>, SourceError>>;
}

/// Deterministic in-process demo data source.
#[derive(Debug, Clone, Default)]
pub struct DemoSource {
    dashboard: Dashboard,
}

impl DemoSource {
    #[must_use]
    pub fn new() -> Self {
        Self {
            dashboard: demo::demo_dashboard(),
        }
    }

    #[must_use]
    pub fn dashboard(&self) -> &Dashboard {
        &self.dashboard
    }
}

impl DataSource for DemoSource {
    fn name(&self) -> &str {
        "demo"
    }

    fn list_dashboards(&self) -> BoxFuture<'_, Result<Vec<DashboardSummary>, SourceError>> {
        let summary = DashboardSummary {
            uid: self.dashboard.uid.clone(),
            title: self.dashboard.title.clone(),
            tags: self.dashboard.tags.clone(),
        };
        Box::pin(async move { Ok(vec![summary]) })
    }

    fn load_dashboard(&self, uid: &str) -> BoxFuture<'_, Result<Dashboard, SourceError>> {
        let matches = uid.is_empty() || uid == "demo" || uid == self.dashboard.uid;
        let dash = self.dashboard.clone();
        let uid_owned = uid.to_owned();
        Box::pin(async move {
            if matches {
                Ok(dash)
            } else {
                Err(SourceError::DashboardNotFound(uid_owned))
            }
        })
    }

    fn query_panel(
        &self,
        req: &QueryRequest,
    ) -> BoxFuture<'_, Result<Vec<DataFrame>, SourceError>> {
        let frames = demo::query_demo_panel(&req.panel, req.range);
        Box::pin(async move { Ok(frames) })
    }
}
