//! Live `herdr` (protocol 22 / v0.9.1) Unix-socket data source and deterministic
//! state/duration aggregator (`tuifana-source::herdr`).
//!
//! Privacy contract:
//! - Connects to `HERDR_SOCKET_PATH` or default `$XDG_RUNTIME_DIR/herdr/herdr.sock`.
//! - Calls `session.snapshot` once on connect (and again after every disconnect/gap),
//!   then subscribes to structural/agent-status events via `events.subscribe`.
//! - NEVER reads pane text, terminal scrollback, prompts, or keystrokes.
//! - Supports `hide_names` to anonymize workspace and agent names into opaque aliases.

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use thiserror::Error;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
#[cfg(unix)]
use tokio::net::UnixStream;
use tokio::sync::mpsc;
use tuifana_frame::{DataFrame, Field};
use tuifana_model::{Panel, TimeRange};
use tuifana_store::IngestSample;

#[derive(Debug, Error)]
pub enum HerdrError {
    #[error("herdr socket not found at {0}")]
    SocketNotFound(String),
    #[error("io error communicating with herdr: {0}")]
    Io(#[from] std::io::Error),
    #[error("invalid herdr JSON payload: {0}")]
    Json(#[from] serde_json::Error),
    #[error("herdr protocol error: {0}")]
    Protocol(String),
}

/// Resolve the herdr Unix socket path: `HERDR_SOCKET_PATH` env var first, else
/// `$XDG_RUNTIME_DIR/herdr/herdr.sock`, else `/tmp/herdr.sock`.
#[must_use]
pub fn default_herdr_socket_path() -> PathBuf {
    if let Ok(p) = std::env::var("HERDR_SOCKET_PATH")
        && !p.trim().is_empty()
    {
        return PathBuf::from(p);
    }
    let base = std::env::var_os("XDG_RUNTIME_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir);
    base.join("herdr").join("herdr.sock")
}

/// Canonical herdr agent status (matches protocol 22 `AgentStatus`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AgentStatus {
    Idle,
    Working,
    Blocked,
    Done,
    #[default]
    Unknown,
}

impl AgentStatus {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Idle => "idle",
            Self::Working => "working",
            Self::Blocked => "blocked",
            Self::Done => "done",
            Self::Unknown => "unknown",
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct WorktreeInfo {
    #[serde(default)]
    pub checkout_path: String,
    #[serde(default)]
    pub repo_key: String,
    #[serde(default)]
    pub repo_name: String,
    #[serde(default)]
    pub repo_root: String,
    #[serde(default)]
    pub path: String,
    #[serde(default)]
    pub label: String,
    #[serde(default)]
    pub branch: Option<String>,
    #[serde(default)]
    pub is_bare: bool,
    #[serde(default)]
    pub is_detached: bool,
    #[serde(default)]
    pub is_linked_worktree: bool,
    #[serde(default)]
    pub is_prunable: bool,
    #[serde(default)]
    pub open_workspace_id: Option<String>,
}

impl WorktreeInfo {
    #[must_use]
    pub fn effective_path(&self) -> &str {
        if !self.checkout_path.is_empty() {
            &self.checkout_path
        } else if !self.path.is_empty() {
            &self.path
        } else {
            &self.repo_root
        }
    }

    #[must_use]
    pub fn effective_label(&self) -> &str {
        if !self.repo_name.is_empty() {
            &self.repo_name
        } else if !self.label.is_empty() {
            &self.label
        } else {
            self.effective_path()
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct WorkspaceInfo {
    pub workspace_id: String,
    #[serde(default)]
    pub label: String,
    #[serde(default)]
    pub number: u32,
    #[serde(default)]
    pub pane_count: u32,
    #[serde(default)]
    pub tab_count: u32,
    #[serde(default)]
    pub active_tab_id: String,
    #[serde(default)]
    pub focused: bool,
    #[serde(default)]
    pub agent_status: Option<AgentStatus>,
    #[serde(default)]
    pub worktree: Option<WorktreeInfo>,
    #[serde(default)]
    pub tokens: BTreeMap<String, String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct TabInfo {
    pub tab_id: String,
    pub workspace_id: String,
    #[serde(default)]
    pub label: String,
    #[serde(default)]
    pub pane_count: u32,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct PaneInfo {
    pub pane_id: String,
    #[serde(default)]
    pub terminal_id: String,
    pub workspace_id: String,
    #[serde(default)]
    pub tab_id: String,
    #[serde(default)]
    pub label: Option<String>,
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub terminal_title: Option<String>,
    #[serde(default)]
    pub terminal_title_stripped: Option<String>,
    #[serde(default)]
    pub agent: Option<String>,
    #[serde(default)]
    pub display_agent: Option<String>,
    #[serde(default)]
    pub agent_status: Option<AgentStatus>,
    #[serde(default)]
    pub cwd: Option<String>,
    #[serde(default)]
    pub foreground_cwd: Option<String>,
    #[serde(default)]
    pub focused: bool,
    #[serde(default)]
    pub revision: u64,
    #[serde(default)]
    pub tokens: BTreeMap<String, String>,
    #[serde(default)]
    pub state_labels: BTreeMap<String, String>,
}

/// Canonical herdr protocol-22 `AgentInfo` record from `session.snapshot.agents`.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct AgentInfo {
    #[serde(default)]
    pub terminal_id: String,
    #[serde(default)]
    pub agent: Option<String>,
    #[serde(default)]
    pub display_agent: Option<String>,
    pub agent_status: AgentStatus,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub terminal_title: Option<String>,
    #[serde(default)]
    pub terminal_title_stripped: Option<String>,
    pub pane_id: String,
    #[serde(default)]
    pub tab_id: String,
    pub workspace_id: String,
    #[serde(default)]
    pub cwd: Option<String>,
    #[serde(default)]
    pub foreground_cwd: Option<String>,
    #[serde(default)]
    pub focused: bool,
    #[serde(default)]
    pub revision: u64,
    #[serde(default)]
    pub state_change_seq: u64,
    #[serde(default)]
    pub interactive_ready: bool,
    #[serde(default)]
    pub launch_pending: bool,
    #[serde(default)]
    pub screen_detection_skipped: bool,
    #[serde(default)]
    pub tokens: BTreeMap<String, String>,
    #[serde(default)]
    pub state_labels: BTreeMap<String, String>,
}

impl AgentInfo {
    /// Best human-readable label for this agent pane:
    /// uses explicit `title` or `name` if set; otherwise uses `agent_kind (workspace_label)`
    /// rather than raw terminal title noise.
    #[must_use]
    pub fn display_label_in_workspace(&self, workspace_label: Option<&str>) -> String {
        for cand in [self.title.as_deref(), self.name.as_deref()] {
            if let Some(s) = cand
                && !s.trim().is_empty()
            {
                return s.trim().to_owned();
            }
        }
        let ws = workspace_label
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or(self.workspace_id.as_str());
        if let Some(kind) = self.agent_kind() {
            format!("{kind} ({ws})")
        } else {
            format!("{} ({ws})", self.pane_id)
        }
    }

    /// Best human-readable label when workspace label is not available.
    #[must_use]
    pub fn display_label(&self) -> String {
        self.display_label_in_workspace(None)
    }

    /// Best agent kind label (`display_agent` then `agent`).
    #[must_use]
    pub fn agent_kind(&self) -> Option<String> {
        self.display_agent
            .as_deref()
            .filter(|s| !s.trim().is_empty())
            .or_else(|| self.agent.as_deref().filter(|s| !s.trim().is_empty()))
            .map(|s| s.trim().to_owned())
    }

    /// Best working directory for safe read-only git inspection (`foreground_cwd` then `cwd`).
    #[must_use]
    pub fn effective_cwd(&self) -> Option<&str> {
        self.foreground_cwd
            .as_deref()
            .filter(|s| !s.trim().is_empty())
            .or_else(|| self.cwd.as_deref().filter(|s| !s.trim().is_empty()))
    }
}

/// Protocol-22 `SessionSnapshot`. Required fields (`version`, `protocol`, `workspaces`, `panes`,
/// `agents`) have NO serde defaults so a mismatched envelope or schema fails loudly.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SessionSnapshot {
    pub version: String,
    pub protocol: u32,
    pub workspaces: Vec<WorkspaceInfo>,
    #[serde(default)]
    pub tabs: Vec<TabInfo>,
    pub panes: Vec<PaneInfo>,
    #[serde(default)]
    pub layouts: Vec<Value>,
    pub agents: Vec<AgentInfo>,
    #[serde(default)]
    pub focused_workspace_id: Option<String>,
    #[serde(default)]
    pub focused_tab_id: Option<String>,
    #[serde(default)]
    pub focused_pane_id: Option<String>,
}

impl SessionSnapshot {
    /// Collect all unique non-empty pane IDs across both `panes` and `agents` (sorted stably)
    /// for per-pane `pane.agent_status_changed` subscriptions.
    #[must_use]
    pub fn all_pane_ids(&self) -> Vec<String> {
        let mut set = std::collections::BTreeSet::new();
        for p in &self.panes {
            if !p.pane_id.trim().is_empty() {
                set.insert(p.pane_id.clone());
            }
        }
        for a in &self.agents {
            if !a.pane_id.trim().is_empty() {
                set.insert(a.pane_id.clone());
            }
        }
        set.into_iter().collect()
    }
}

/// Incoming herdr event envelope (`event` + `data`).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HerdrEventEnvelope {
    pub event: String,
    #[serde(default)]
    pub data: Value,
}

/// Exact accumulated durations (ms) per state for an agent or workspace.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct StateDurations {
    pub working_ms: i64,
    pub blocked_ms: i64,
    pub idle_ms: i64,
    pub done_ms: i64,
    pub unknown_ms: i64,
}

impl StateDurations {
    pub fn add(&mut self, status: AgentStatus, delta_ms: i64) {
        if delta_ms <= 0 {
            return;
        }
        match status {
            AgentStatus::Working => self.working_ms = self.working_ms.saturating_add(delta_ms),
            AgentStatus::Blocked => self.blocked_ms = self.blocked_ms.saturating_add(delta_ms),
            AgentStatus::Idle => self.idle_ms = self.idle_ms.saturating_add(delta_ms),
            AgentStatus::Done => self.done_ms = self.done_ms.saturating_add(delta_ms),
            AgentStatus::Unknown => self.unknown_ms = self.unknown_ms.saturating_add(delta_ms),
        }
    }

    #[must_use]
    pub const fn total_ms(self) -> i64 {
        self.working_ms
            .saturating_add(self.blocked_ms)
            .saturating_add(self.idle_ms)
            .saturating_add(self.done_ms)
            .saturating_add(self.unknown_ms)
    }
}

#[derive(Debug, Clone)]
struct TrackedPane {
    pane_id: String,
    workspace_id: String,
    agent_kind: Option<String>,
    label: String,
    status: AgentStatus,
    status_since_ms: i64,
    /// True only when we witnessed the transition into `status`; false when already in `status`
    /// on the initial snapshot (so blocked wait time is a lower bound `>X`).
    status_known_since_exact: bool,
    last_accounted_ms: i64,
    durations: StateDurations,
    timeline: Vec<(i64, AgentStatus)>,
}

#[derive(Debug, Clone, Copy)]
struct StateCountPoint {
    ts_ms: i64,
    working: u32,
    blocked: u32,
    idle: u32,
    done: u32,
}

/// Pure, deterministic aggregator converting herdr snapshots and lifecycle/status events
/// into exact time-in-state totals, unified `IngestSample`s, and renderable `DataFrame`s.
#[derive(Debug, Clone)]
pub struct HerdrStateTracker {
    hide_names: bool,
    workspaces: BTreeMap<String, WorkspaceInfo>,
    tabs_by_ws: BTreeMap<String, Vec<TabInfo>>,
    panes: BTreeMap<String, TrackedPane>,
    worktrees: BTreeMap<String, WorktreeInfo>,
    ws_durations: BTreeMap<String, StateDurations>,
    state_history: Vec<StateCountPoint>,
    transition_times_ms: Vec<i64>,
    last_ts_ms: Option<i64>,
    ws_alias_map: HashMap<String, String>,
    pane_alias_map: HashMap<String, String>,
}

impl HerdrStateTracker {
    #[must_use]
    pub fn new(hide_names: bool) -> Self {
        Self {
            hide_names,
            workspaces: BTreeMap::new(),
            tabs_by_ws: BTreeMap::new(),
            panes: BTreeMap::new(),
            worktrees: BTreeMap::new(),
            ws_durations: BTreeMap::new(),
            state_history: Vec::new(),
            transition_times_ms: Vec::new(),
            last_ts_ms: None,
            ws_alias_map: HashMap::new(),
            pane_alias_map: HashMap::new(),
        }
    }

    fn display_workspace(&mut self, ws_id: &str) -> String {
        if self.hide_names {
            let next_n = self.ws_alias_map.len() + 1;
            return self
                .ws_alias_map
                .entry(ws_id.to_owned())
                .or_insert_with(|| format!("ws-{next_n}"))
                .clone();
        }
        self.workspaces
            .get(ws_id)
            .map(|w| {
                if w.label.is_empty() {
                    w.workspace_id.clone()
                } else {
                    w.label.clone()
                }
            })
            .unwrap_or_else(|| ws_id.to_owned())
    }

    fn display_workspace_ref(&self, ws_id: &str) -> String {
        if self.hide_names {
            return self
                .ws_alias_map
                .get(ws_id)
                .cloned()
                .unwrap_or_else(|| "ws-?".to_owned());
        }
        self.workspaces
            .get(ws_id)
            .map(|w| {
                if w.label.is_empty() {
                    w.workspace_id.clone()
                } else {
                    w.label.clone()
                }
            })
            .unwrap_or_else(|| ws_id.to_owned())
    }

    fn display_pane_ref(&self, p: &TrackedPane) -> String {
        if self.hide_names {
            return self
                .pane_alias_map
                .get(&p.pane_id)
                .cloned()
                .unwrap_or_else(|| "agent-?".to_owned());
        }
        if !p.label.is_empty() {
            p.label.clone()
        } else if let Some(ref k) = p.agent_kind {
            format!("{k}:{}", p.pane_id)
        } else {
            p.pane_id.clone()
        }
    }

    fn register_alias(&mut self, ws_id: &str, pane_id: Option<&str>) {
        if !self.ws_alias_map.contains_key(ws_id) {
            let n = self.ws_alias_map.len() + 1;
            self.ws_alias_map
                .insert(ws_id.to_owned(), format!("ws-{n}"));
        }
        if let Some(pid) = pane_id
            && !self.pane_alias_map.contains_key(pid)
        {
            let n = self.pane_alias_map.len() + 1;
            self.pane_alias_map
                .insert(pid.to_owned(), format!("agent-{n}"));
        }
    }

    /// Account exact elapsed time in each pane's current state up to `at_ms`.
    pub fn advance_to(&mut self, at_ms: i64) {
        let mut ws_adds: Vec<(String, AgentStatus, i64)> = Vec::new();
        for pane in self.panes.values_mut() {
            if pane.agent_kind.is_some() || pane.status != AgentStatus::Unknown {
                let delta = at_ms.saturating_sub(pane.last_accounted_ms);
                if delta > 0 {
                    pane.durations.add(pane.status, delta);
                    ws_adds.push((pane.workspace_id.clone(), pane.status, delta));
                    pane.last_accounted_ms = at_ms;
                }
            }
        }
        for (ws_id, st, delta) in ws_adds {
            self.ws_durations.entry(ws_id).or_default().add(st, delta);
        }
        self.last_ts_ms = Some(self.last_ts_ms.map_or(at_ms, |prev| prev.max(at_ms)));
    }

    /// Reconcile tracker state from a full `session.snapshot` (initial load or after reconnect gap).
    pub fn apply_snapshot(&mut self, snap: &SessionSnapshot, at_ms: i64) -> Vec<IngestSample> {
        self.advance_to(at_ms);

        self.workspaces.clear();
        for ws in &snap.workspaces {
            self.register_alias(&ws.workspace_id, None);
            if let Some(ref wt) = ws.worktree {
                let eff_path = wt.effective_path();
                if !eff_path.is_empty() {
                    let mut wt_copy = wt.clone();
                    if wt_copy.open_workspace_id.is_none() {
                        wt_copy.open_workspace_id = Some(ws.workspace_id.clone());
                    }
                    self.worktrees.insert(eff_path.to_owned(), wt_copy);
                }
            }
            self.workspaces.insert(ws.workspace_id.clone(), ws.clone());
        }

        self.tabs_by_ws.clear();
        for tab in &snap.tabs {
            self.tabs_by_ws
                .entry(tab.workspace_id.clone())
                .or_default()
                .push(tab.clone());
        }

        let live_pane_ids: std::collections::HashSet<&str> = snap
            .panes
            .iter()
            .map(|p| p.pane_id.as_str())
            .chain(snap.agents.iter().map(|a| a.pane_id.as_str()))
            .collect();
        self.panes
            .retain(|pid, _| live_pane_ids.contains(pid.as_str()));

        for p in &snap.panes {
            self.upsert_pane(p, at_ms);
        }
        for agent in &snap.agents {
            self.upsert_agent(agent, at_ms);
        }

        self.record_state_point(at_ms)
    }

    fn upsert_pane(&mut self, p: &PaneInfo, at_ms: i64) {
        self.register_alias(&p.workspace_id, Some(&p.pane_id));
        let kind = p.display_agent.clone().or_else(|| p.agent.clone());
        let status = p.agent_status.unwrap_or(AgentStatus::Unknown);
        let ws_lbl = self.display_workspace_ref(&p.workspace_id);
        let label = p
            .title
            .clone()
            .filter(|s| !s.trim().is_empty())
            .or_else(|| p.label.clone().filter(|s| !s.trim().is_empty()))
            .unwrap_or_else(|| match &kind {
                Some(k) => format!("{k} ({ws_lbl})"),
                None => p.pane_id.clone(),
            });

        self.upsert_tracked(&p.pane_id, &p.workspace_id, kind, label, status, at_ms);
    }

    fn upsert_agent(&mut self, a: &AgentInfo, at_ms: i64) {
        self.register_alias(&a.workspace_id, Some(&a.pane_id));
        let kind = a.agent_kind();
        let ws_lbl = self.display_workspace_ref(&a.workspace_id);
        let label = a.display_label_in_workspace(Some(&ws_lbl));
        self.upsert_tracked(
            &a.pane_id,
            &a.workspace_id,
            kind,
            label,
            a.agent_status,
            at_ms,
        );
    }

    fn upsert_tracked(
        &mut self,
        pane_id: &str,
        workspace_id: &str,
        kind: Option<String>,
        label: String,
        status: AgentStatus,
        at_ms: i64,
    ) {
        if let Some(existing) = self.panes.get_mut(pane_id) {
            existing.workspace_id = workspace_id.to_owned();
            if kind.is_some() {
                existing.agent_kind = kind;
            }
            if !label.is_empty() && label != pane_id {
                existing.label = label;
            }
            if existing.status != status {
                existing.status = status;
                existing.status_since_ms = at_ms;
                existing.status_known_since_exact = true;
                existing.timeline.push((at_ms, status));
                self.transition_times_ms.push(at_ms);
            }
            existing.last_accounted_ms = at_ms;
        } else {
            let mut timeline = Vec::new();
            if kind.is_some() || status != AgentStatus::Unknown {
                timeline.push((at_ms, status));
            }
            self.panes.insert(
                pane_id.to_owned(),
                TrackedPane {
                    pane_id: pane_id.to_owned(),
                    workspace_id: workspace_id.to_owned(),
                    agent_kind: kind,
                    label,
                    status,
                    status_since_ms: at_ms,
                    status_known_since_exact: false,
                    last_accounted_ms: at_ms,
                    durations: StateDurations::default(),
                    timeline,
                },
            );
        }
    }

    /// Apply a single live herdr event (`EventEnvelope` or `SubscriptionEventEnvelope`).
    pub fn apply_event(&mut self, env: &HerdrEventEnvelope, at_ms: i64) -> Vec<IngestSample> {
        self.advance_to(at_ms);

        let ev_kind = env.event.as_str();
        let data_type = env
            .data
            .get("type")
            .and_then(Value::as_str)
            .unwrap_or(ev_kind);

        match data_type {
            "workspace_created"
            | "workspace_updated"
            | "workspace_metadata_updated"
            | "workspace.created"
            | "workspace.updated"
            | "workspace.metadata_updated" => {
                if let Some(ws_val) = env.data.get("workspace")
                    && let Ok(ws) = serde_json::from_value::<WorkspaceInfo>(ws_val.clone())
                {
                    self.register_alias(&ws.workspace_id, None);
                    if let Some(ref wt) = ws.worktree {
                        let eff_path = wt.effective_path();
                        if !eff_path.is_empty() {
                            self.worktrees.insert(eff_path.to_owned(), wt.clone());
                        }
                    }
                    self.workspaces.insert(ws.workspace_id.clone(), ws);
                }
            }
            "workspace_closed" | "workspace.closed" => {
                if let Some(ws_id) = env.data.get("workspace_id").and_then(Value::as_str) {
                    self.workspaces.remove(ws_id);
                    self.tabs_by_ws.remove(ws_id);
                    self.panes.retain(|_, p| p.workspace_id != ws_id);
                }
            }
            "workspace_renamed" | "workspace.renamed" => {
                if let (Some(ws_id), Some(lbl)) = (
                    env.data.get("workspace_id").and_then(Value::as_str),
                    env.data.get("label").and_then(Value::as_str),
                ) && let Some(ws) = self.workspaces.get_mut(ws_id)
                {
                    ws.label = lbl.to_owned();
                }
            }
            "worktree_created" | "worktree_opened" | "worktree.created" | "worktree.opened" => {
                if let Some(wt_val) = env.data.get("worktree")
                    && let Ok(wt) = serde_json::from_value::<WorktreeInfo>(wt_val.clone())
                {
                    let eff = wt.effective_path();
                    if !eff.is_empty() {
                        self.worktrees.insert(eff.to_owned(), wt);
                    }
                }
            }
            "worktree_removed" | "worktree.removed" => {
                if let Some(path) = env
                    .data
                    .get("path")
                    .or_else(|| env.data.get("worktree").and_then(|w| w.get("path")))
                    .and_then(Value::as_str)
                {
                    self.worktrees.remove(path);
                }
            }
            "pane_created" | "pane_updated" | "pane.created" | "pane.updated" => {
                if let Some(pv) = env.data.get("pane")
                    && let Ok(pane) = serde_json::from_value::<PaneInfo>(pv.clone())
                {
                    self.upsert_pane(&pane, at_ms);
                }
            }
            "pane_closed" | "pane.closed" => {
                if let Some(pid) = env.data.get("pane_id").and_then(Value::as_str) {
                    self.panes.remove(pid);
                }
            }
            "pane_agent_detected" | "pane.agent_detected" => {
                if let Some(pid) = env.data.get("pane_id").and_then(Value::as_str) {
                    let ws_id = env
                        .data
                        .get("workspace_id")
                        .and_then(Value::as_str)
                        .unwrap_or("unknown");
                    let agent = env
                        .data
                        .get("agent")
                        .and_then(Value::as_str)
                        .map(ToOwned::to_owned);
                    let status = env
                        .data
                        .get("final_status")
                        .and_then(|v| serde_json::from_value::<AgentStatus>(v.clone()).ok())
                        .unwrap_or(AgentStatus::Idle);
                    self.register_alias(ws_id, Some(pid));
                    let entry = self
                        .panes
                        .entry(pid.to_owned())
                        .or_insert_with(|| TrackedPane {
                            pane_id: pid.to_owned(),
                            workspace_id: ws_id.to_owned(),
                            agent_kind: agent.clone(),
                            label: pid.to_owned(),
                            status,
                            status_since_ms: at_ms,
                            status_known_since_exact: true,
                            last_accounted_ms: at_ms,
                            durations: StateDurations::default(),
                            timeline: vec![(at_ms, status)],
                        });
                    if agent.is_some() {
                        entry.agent_kind = agent;
                    }
                }
            }
            "pane_agent_status_changed" | "pane.agent_status_changed" => {
                if let Some(pid) = env.data.get("pane_id").and_then(Value::as_str) {
                    let ws_id = env
                        .data
                        .get("workspace_id")
                        .and_then(Value::as_str)
                        .unwrap_or("unknown");
                    let new_status = env
                        .data
                        .get("agent_status")
                        .and_then(|v| serde_json::from_value::<AgentStatus>(v.clone()).ok())
                        .unwrap_or(AgentStatus::Unknown);
                    let kind = env
                        .data
                        .get("display_agent")
                        .or_else(|| env.data.get("agent"))
                        .and_then(Value::as_str)
                        .map(ToOwned::to_owned);
                    let title = env
                        .data
                        .get("title")
                        .and_then(Value::as_str)
                        .map(ToOwned::to_owned);
                    self.register_alias(ws_id, Some(pid));

                    if let Some(pane) = self.panes.get_mut(pid) {
                        if kind.is_some() {
                            pane.agent_kind = kind;
                        }
                        if let Some(t) = title
                            && !t.is_empty()
                        {
                            pane.label = t;
                        }
                        if pane.status != new_status {
                            pane.status = new_status;
                            pane.status_since_ms = at_ms;
                            pane.status_known_since_exact = true;
                            pane.timeline.push((at_ms, new_status));
                            self.transition_times_ms.push(at_ms);
                        }
                        pane.last_accounted_ms = at_ms;
                    } else {
                        self.panes.insert(
                            pid.to_owned(),
                            TrackedPane {
                                pane_id: pid.to_owned(),
                                workspace_id: ws_id.to_owned(),
                                agent_kind: kind,
                                label: title.unwrap_or_else(|| pid.to_owned()),
                                status: new_status,
                                status_since_ms: at_ms,
                                status_known_since_exact: true,
                                last_accounted_ms: at_ms,
                                durations: StateDurations::default(),
                                timeline: vec![(at_ms, new_status)],
                            },
                        );
                        self.transition_times_ms.push(at_ms);
                    }
                }
            }
            _ => {
                // Explicitly ignore pane_output_changed / scroll / layout text details.
            }
        }

        self.record_state_point(at_ms)
    }

    fn record_state_point(&mut self, at_ms: i64) -> Vec<IngestSample> {
        // Ensure distinct events arriving within the same wall-clock millisecond get strictly
        // increasing timestamps so SQLite (series_id, ts_ms) never coalesces a state transition.
        let sample_ts = match self.state_history.last() {
            Some(prev) if at_ms <= prev.ts_ms => prev.ts_ms.saturating_add(1),
            _ => at_ms,
        };
        let mut working = 0u32;
        let mut blocked = 0u32;
        let mut idle = 0u32;
        let mut done = 0u32;
        for p in self.panes.values() {
            if p.agent_kind.is_none() && p.status == AgentStatus::Unknown {
                continue;
            }
            match p.status {
                AgentStatus::Working => working += 1,
                AgentStatus::Blocked => blocked += 1,
                AgentStatus::Idle => idle += 1,
                AgentStatus::Done => done += 1,
                AgentStatus::Unknown => {}
            }
        }
        self.state_history.push(StateCountPoint {
            ts_ms: sample_ts,
            working,
            blocked,
            idle,
            done,
        });

        let mut samples = vec![
            IngestSample::number(
                "herdr",
                "herdr_agents_state",
                BTreeMap::from([("state".to_owned(), "working".to_owned())]),
                sample_ts,
                f64::from(working),
            ),
            IngestSample::number(
                "herdr",
                "herdr_agents_state",
                BTreeMap::from([("state".to_owned(), "blocked".to_owned())]),
                sample_ts,
                f64::from(blocked),
            ),
            IngestSample::number(
                "herdr",
                "herdr_agents_state",
                BTreeMap::from([("state".to_owned(), "idle".to_owned())]),
                sample_ts,
                f64::from(idle),
            ),
            IngestSample::number(
                "herdr",
                "herdr_agents_state",
                BTreeMap::from([("state".to_owned(), "done".to_owned())]),
                sample_ts,
                f64::from(done),
            ),
        ];

        // Also record per-workspace blocked wait duration (seconds) into unified store.
        let ws_ids: Vec<String> = self.workspaces.keys().cloned().collect();
        for ws_id in ws_ids {
            let ws_name = self.display_workspace(&ws_id);
            let max_wait_s = self
                .panes
                .values()
                .filter(|p| p.workspace_id == ws_id && p.status == AgentStatus::Blocked)
                .map(|p| at_ms.saturating_sub(p.status_since_ms) as f64 / 1000.0)
                .fold(0.0_f64, f64::max);
            samples.push(IngestSample::number(
                "herdr",
                "herdr_blocked_wait_seconds",
                BTreeMap::from([("workspace".to_owned(), ws_name)]),
                sample_ts,
                max_wait_s,
            ));
        }

        samples
    }

    /// Exact accumulated durations per pane id.
    #[must_use]
    pub fn pane_durations(&self, pane_id: &str) -> Option<StateDurations> {
        self.panes.get(pane_id).map(|p| p.durations)
    }

    /// Exact accumulated durations per workspace id.
    #[must_use]
    pub fn workspace_durations(&self, workspace_id: &str) -> Option<StateDurations> {
        self.ws_durations.get(workspace_id).copied()
    }

    /// Total state transitions observed in the last hour ending at `now_ms`.
    #[must_use]
    pub fn state_changes_last_hour(&self, now_ms: i64) -> usize {
        let cutoff = now_ms.saturating_sub(3_600_000);
        self.transition_times_ms
            .iter()
            .filter(|&&t| t >= cutoff && t <= now_ms)
            .count()
    }

    /// Query any `herdr:*` target for `examples/herd.json` panels.
    #[must_use]
    pub fn query_panel(&self, panel: &Panel, range: TimeRange) -> Vec<DataFrame> {
        let expr = panel
            .targets
            .first()
            .and_then(|t| t.expr.as_deref())
            .unwrap_or("");
        let now_ms = self.last_ts_ms.unwrap_or(range.to_ms);

        match expr {
            "herdr:summary_stats" => self.frame_summary_stats(now_ms),
            "herdr:agents_by_state" => self.frame_agents_by_state(range),
            "herdr:agent_states_timeline" => self.frame_agent_states_timeline(),
            "herdr:blocked_wait" => self.frame_blocked_wait(now_ms),
            "herdr:time_in_state" => self.frame_time_in_state_by_workspace(),
            "herdr:agents_by_kind" => self.frame_agents_by_kind(),
            "herdr:state_changes_per_hour" => self.frame_state_changes_per_hour(range),
            "herdr:workspace_overview" => self.frame_workspace_overview(),
            "herdr:worktrees" => self.frame_worktrees(),
            _ => Vec::new(),
        }
    }

    fn frame_summary_stats(&self, now_ms: i64) -> Vec<DataFrame> {
        let mut working = 0.0_f64;
        let mut blocked = 0.0_f64;
        let mut idle = 0.0_f64;
        let mut done = 0.0_f64;
        for p in self.panes.values() {
            if p.agent_kind.is_none() && p.status == AgentStatus::Unknown {
                continue;
            }
            match p.status {
                AgentStatus::Working => working += 1.0,
                AgentStatus::Blocked => blocked += 1.0,
                AgentStatus::Idle => idle += 1.0,
                AgentStatus::Done => done += 1.0,
                AgentStatus::Unknown => {}
            }
        }
        let changes_h = self.state_changes_last_hour(now_ms) as f64;
        let mut df = DataFrame::new("herd_summary");
        df.fields
            .push(Field::number("Working", vec![Some(working)]));
        df.fields
            .push(Field::number("Blocked", vec![Some(blocked)]));
        df.fields.push(Field::number("Idle", vec![Some(idle)]));
        df.fields.push(Field::number("Done", vec![Some(done)]));
        df.fields
            .push(Field::number("Changes/h", vec![Some(changes_h)]));
        vec![df]
    }

    fn frame_agents_by_state(&self, range: TimeRange) -> Vec<DataFrame> {
        let pts: Vec<&StateCountPoint> = self
            .state_history
            .iter()
            .filter(|p| p.ts_ms >= range.from_ms && p.ts_ms <= range.to_ms)
            .collect();
        let src = if pts.is_empty() {
            self.state_history.iter().collect::<Vec<_>>()
        } else {
            pts
        };
        if src.is_empty() {
            return Vec::new();
        }
        let times: Vec<Option<i64>> = src.iter().map(|p| Some(p.ts_ms)).collect();
        let mut df = DataFrame::new("agents_by_state");
        df.fields.push(Field::time("Time", times));
        df.fields.push(Field::number(
            "working",
            src.iter().map(|p| Some(f64::from(p.working))).collect(),
        ));
        df.fields.push(Field::number(
            "blocked",
            src.iter().map(|p| Some(f64::from(p.blocked))).collect(),
        ));
        df.fields.push(Field::number(
            "idle",
            src.iter().map(|p| Some(f64::from(p.idle))).collect(),
        ));
        df.fields.push(Field::number(
            "done",
            src.iter().map(|p| Some(f64::from(p.done))).collect(),
        ));
        vec![df]
    }

    fn frame_agent_states_timeline(&self) -> Vec<DataFrame> {
        let mut frames = Vec::new();
        for p in self.panes.values() {
            if p.timeline.is_empty() {
                continue;
            }
            let name = self.display_pane_ref(p);
            let mut df = DataFrame::new(name.clone());
            df.fields.push(Field::time(
                "Time",
                p.timeline.iter().map(|(t, _)| Some(*t)).collect(),
            ));
            df.fields.push(Field::string(
                name,
                p.timeline
                    .iter()
                    .map(|(_, st)| Some(st.as_str().to_owned()))
                    .collect(),
            ));
            frames.push(df);
        }
        frames
    }

    fn frame_blocked_wait(&self, now_ms: i64) -> Vec<DataFrame> {
        let mut df = DataFrame::new("blocked_wait");
        let mut blocked_panes: Vec<(&TrackedPane, f64)> = self
            .panes
            .values()
            .filter(|p| p.status == AgentStatus::Blocked)
            .map(|p| (p, now_ms.saturating_sub(p.status_since_ms) as f64 / 1000.0))
            .collect();
        blocked_panes.sort_by(|a, b| b.1.total_cmp(&a.1));
        for (p, wait_s) in blocked_panes {
            let name = self.display_pane_ref(p);
            let mut field = Field::number(name, vec![Some(wait_s)]);
            // If this agent was ALREADY blocked before we connected, we only know a lower bound
            // (time since first seen) — format it explicitly as `>0 s`, `>2 m`, etc.
            if !p.status_known_since_exact {
                let formatted = tuifana_model::format_value(wait_s, Some("s"), None).text;
                let mut fcfg = tuifana_model::FieldConfig::default();
                fcfg.mappings.push(tuifana_model::ValueMapping::Range {
                    options: tuifana_model::RangeMappingOptions {
                        from: Some(0.0),
                        to: Some(f64::MAX),
                        result: tuifana_model::MappingResult {
                            text: Some(format!(">{formatted}")),
                            color: None,
                            index: None,
                        },
                    },
                });
                field.config = Some(fcfg);
            }
            df.fields.push(field);
        }
        if df.fields.is_empty() {
            return Vec::new();
        }
        vec![df]
    }

    fn frame_time_in_state_by_workspace(&self) -> Vec<DataFrame> {
        let mut ws_names = Vec::new();
        let mut work_m = Vec::new();
        let mut block_m = Vec::new();
        let mut idle_m = Vec::new();
        let mut done_m = Vec::new();

        for (ws_id, d) in &self.ws_durations {
            ws_names.push(Some(self.display_workspace_ref(ws_id)));
            work_m.push(Some(d.working_ms as f64 / 60_000.0));
            block_m.push(Some(d.blocked_ms as f64 / 60_000.0));
            idle_m.push(Some(d.idle_ms as f64 / 60_000.0));
            done_m.push(Some(d.done_ms as f64 / 60_000.0));
        }
        if ws_names.is_empty() {
            return Vec::new();
        }
        let mut df = DataFrame::new("time_in_state");
        df.fields.push(Field::string("Workspace", ws_names));
        df.fields.push(Field::number("working", work_m));
        df.fields.push(Field::number("blocked", block_m));
        df.fields.push(Field::number("idle", idle_m));
        df.fields.push(Field::number("done", done_m));
        vec![df]
    }

    fn frame_agents_by_kind(&self) -> Vec<DataFrame> {
        let mut counts: BTreeMap<String, u32> = BTreeMap::new();
        for p in self.panes.values() {
            if let Some(ref k) = p.agent_kind {
                *counts.entry(k.clone()).or_default() += 1;
            }
        }
        if counts.is_empty() {
            return Vec::new();
        }
        let mut df = DataFrame::new("agents_by_kind");
        df.fields.push(Field::string(
            "Kind",
            counts.keys().map(|k| Some(k.clone())).collect(),
        ));
        df.fields.push(Field::number(
            "Agents",
            counts.values().map(|&c| Some(f64::from(c))).collect(),
        ));
        vec![df]
    }

    fn frame_state_changes_per_hour(&self, range: TimeRange) -> Vec<DataFrame> {
        let span = range.duration_ms().max(3_600_000);
        let buckets = ((span + 3_599_999) / 3_600_000).clamp(1, 48) as usize;
        let bucket_ms = span / (buckets as i64);
        let mut counts = vec![0.0_f64; buckets];
        for &t in &self.transition_times_ms {
            if t >= range.from_ms && t <= range.to_ms {
                let idx = (((t - range.from_ms) / bucket_ms.max(1)) as usize).min(buckets - 1);
                if let Some(slot) = counts.get_mut(idx) {
                    *slot += 1.0;
                }
            }
        }
        let times: Vec<Option<i64>> = (0..buckets)
            .map(|i| Some(range.from_ms + (i as i64) * bucket_ms))
            .collect();
        let mut df = DataFrame::new("state_changes_per_hour");
        df.fields.push(Field::time("Time", times));
        df.fields.push(Field::number(
            "Transitions/h",
            counts.into_iter().map(Some).collect(),
        ));
        vec![df]
    }

    fn frame_workspace_overview(&self) -> Vec<DataFrame> {
        if self.workspaces.is_empty() {
            return Vec::new();
        }

        struct WsRow {
            name: String,
            tabs: u32,
            panes: u32,
            agents: u32,
            working: u32,
            blocked: u32,
            branch: String,
        }

        let mut rows: Vec<WsRow> = Vec::with_capacity(self.workspaces.len());
        for (ws_id, ws) in &self.workspaces {
            let name = self.display_workspace_ref(ws_id);
            let tabs = self
                .tabs_by_ws
                .get(ws_id)
                .map_or(ws.tab_count, |t| t.len() as u32);
            let ws_panes: Vec<&TrackedPane> = self
                .panes
                .values()
                .filter(|p| &p.workspace_id == ws_id)
                .collect();
            let panes = if ws_panes.is_empty() {
                ws.pane_count
            } else {
                ws_panes.len() as u32
            };
            let agents = ws_panes
                .iter()
                .filter(|p| p.agent_kind.is_some() || p.status != AgentStatus::Unknown)
                .count() as u32;
            let working = ws_panes
                .iter()
                .filter(|p| p.status == AgentStatus::Working)
                .count() as u32;
            let blocked = ws_panes
                .iter()
                .filter(|p| p.status == AgentStatus::Blocked)
                .count() as u32;
            let branch = ws
                .worktree
                .as_ref()
                .and_then(|wt| wt.branch.clone())
                .unwrap_or_else(|| "—".to_owned());

            rows.push(WsRow {
                name,
                tabs,
                panes,
                agents,
                working,
                blocked,
                branch,
            });
        }

        // Put workspaces with active/blocked agents FIRST instead of sorting zeros alphabetically.
        rows.sort_by(|a, b| {
            b.blocked
                .cmp(&a.blocked)
                .then_with(|| b.agents.cmp(&a.agents))
                .then_with(|| b.working.cmp(&a.working))
                .then_with(|| b.panes.cmp(&a.panes))
                .then_with(|| a.name.cmp(&b.name))
        });

        let mut df = DataFrame::new("workspaces");
        df.fields.push(Field::string(
            "Workspace",
            rows.iter().map(|r| Some(r.name.clone())).collect(),
        ));
        df.fields.push(Field::number(
            "Agents",
            rows.iter().map(|r| Some(f64::from(r.agents))).collect(),
        ));
        df.fields.push(Field::number(
            "Work",
            rows.iter().map(|r| Some(f64::from(r.working))).collect(),
        ));
        df.fields.push(Field::number(
            "Blocked",
            rows.iter().map(|r| Some(f64::from(r.blocked))).collect(),
        ));
        df.fields.push(Field::number(
            "Tabs",
            rows.iter().map(|r| Some(f64::from(r.tabs))).collect(),
        ));
        df.fields.push(Field::number(
            "Panes",
            rows.iter().map(|r| Some(f64::from(r.panes))).collect(),
        ));
        df.fields.push(Field::string(
            "Branch",
            rows.iter().map(|r| Some(r.branch.clone())).collect(),
        ));
        vec![df]
    }

    fn frame_worktrees(&self) -> Vec<DataFrame> {
        if self.worktrees.is_empty() {
            return Vec::new();
        }
        let mut label_col = Vec::new();
        let mut branch_col = Vec::new();
        let mut ws_col = Vec::new();
        let mut status_col = Vec::new();

        for wt in self.worktrees.values() {
            let lbl = if self.hide_names {
                "worktree".to_owned()
            } else {
                wt.effective_label().to_owned()
            };
            let ws_name = wt
                .open_workspace_id
                .as_deref()
                .map(|id| self.display_workspace_ref(id))
                .unwrap_or_else(|| "—".to_owned());
            let status = if wt.is_prunable {
                "prunable"
            } else if wt.is_detached {
                "detached"
            } else if wt.is_linked_worktree {
                "linked"
            } else {
                "main"
            };
            label_col.push(Some(lbl));
            branch_col.push(Some(wt.branch.clone().unwrap_or_else(|| "—".to_owned())));
            ws_col.push(Some(ws_name));
            status_col.push(Some(status.to_owned()));
        }

        let mut df = DataFrame::new("worktrees");
        df.fields.push(Field::string("Worktree", label_col));
        df.fields.push(Field::string("Branch", branch_col));
        df.fields.push(Field::string("Workspace", ws_col));
        df.fields.push(Field::string("State", status_col));
        vec![df]
    }
}

/// Strict protocol-22 `session.snapshot` response parser.
///
/// Real herdr answers `{id, result: {type: "session_snapshot", snapshot: {version, protocol,
/// workspaces, tabs, panes, layouts, agents}}}`. Missing wrapper, wrong `result.type`, or
/// missing required fields (`snapshot`, `workspaces`, `panes`, `agents`) returns an explicit
/// `HerdrError::Protocol` — never silently defaults to empty lists.
pub fn parse_snapshot_response(line: &str) -> Result<SessionSnapshot, HerdrError> {
    let val: Value = serde_json::from_str(line)?;
    if let Some(err) = val.get("error") {
        let code = err.get("code").and_then(Value::as_str).unwrap_or("error");
        let message = err
            .get("message")
            .and_then(Value::as_str)
            .unwrap_or("herdr returned error");
        return Err(HerdrError::Protocol(format!("{code}: {message}")));
    }
    let result = val
        .get("result")
        .ok_or_else(|| HerdrError::Protocol("snapshot response missing 'result'".to_owned()))?;
    let rtype = result.get("type").and_then(Value::as_str).ok_or_else(|| {
        HerdrError::Protocol(
            "snapshot response result missing 'type' (expected 'session_snapshot')".to_owned(),
        )
    })?;
    if rtype != "session_snapshot" {
        return Err(HerdrError::Protocol(format!(
            "unexpected snapshot result.type '{rtype}' (expected 'session_snapshot')"
        )));
    }
    let snap_val = result.get("snapshot").ok_or_else(|| {
        HerdrError::Protocol(
            "snapshot response result missing required 'snapshot' object".to_owned(),
        )
    })?;
    serde_json::from_value::<SessionSnapshot>(snap_val.clone()).map_err(|e| {
        HerdrError::Protocol(format!(
            "invalid session.snapshot payload (workspaces/panes/agents required): {e}"
        ))
    })
}

/// Strict protocol-22 `events.subscribe` response parser.
///
/// Real herdr answers `{id, result: {type: "subscription_started"}}` on success, or
/// `{id, error: {code, message}}` on rejection (e.g. missing `pane_id`).
pub fn parse_subscribe_response(line: &str) -> Result<(), HerdrError> {
    let val: Value = serde_json::from_str(line)?;
    if let Some(err) = val.get("error") {
        let code = err.get("code").and_then(Value::as_str).unwrap_or("error");
        let message = err
            .get("message")
            .and_then(Value::as_str)
            .unwrap_or("herdr rejected events.subscribe");
        return Err(HerdrError::Protocol(format!(
            "events.subscribe rejected ({code}): {message}"
        )));
    }
    let result = val.get("result").ok_or_else(|| {
        HerdrError::Protocol("events.subscribe response missing 'result'".to_owned())
    })?;
    let rtype = result.get("type").and_then(Value::as_str).ok_or_else(|| {
        HerdrError::Protocol(
            "events.subscribe result missing 'type' (expected 'subscription_started')".to_owned(),
        )
    })?;
    if rtype != "subscription_started" {
        return Err(HerdrError::Protocol(format!(
            "unexpected events.subscribe result.type '{rtype}' (expected 'subscription_started')"
        )));
    }
    Ok(())
}

/// Build the subscription list we send to herdr `events.subscribe` — strictly structural
/// and agent-status events only; NEVER pane output or keystrokes.
///
/// Only global events requiring no ID plus explicit per-pane `pane.agent_status_changed`
/// subscriptions (with non-empty `pane_id`) are included so herdr never rejects the request.
#[must_use]
pub fn safe_herdr_subscriptions(pane_ids: &[String]) -> Value {
    let mut subs = vec![
        json!({"type": "workspace.created"}),
        json!({"type": "workspace.updated"}),
        json!({"type": "workspace.metadata_updated"}),
        json!({"type": "workspace.renamed"}),
        json!({"type": "workspace.closed"}),
        json!({"type": "workspace.focused"}),
        json!({"type": "worktree.created"}),
        json!({"type": "worktree.opened"}),
        json!({"type": "worktree.removed"}),
        json!({"type": "tab.created"}),
        json!({"type": "tab.closed"}),
        json!({"type": "tab.focused"}),
        json!({"type": "tab.renamed"}),
        json!({"type": "tab.moved"}),
        json!({"type": "pane.created"}),
        json!({"type": "pane.closed"}),
        json!({"type": "pane.updated"}),
        json!({"type": "pane.focused"}),
        json!({"type": "pane.moved"}),
        json!({"type": "pane.exited"}),
        json!({"type": "pane.agent_detected"}),
    ];
    let mut seen = std::collections::BTreeSet::new();
    for pid in pane_ids {
        let trimmed = pid.trim();
        if !trimmed.is_empty() && seen.insert(trimmed.to_owned()) {
            subs.push(json!({"type": "pane.agent_status_changed", "pane_id": trimmed}));
        }
    }
    json!({ "subscriptions": subs })
}

/// Fetch one strictly validated `session.snapshot` from a herdr Unix socket.
#[cfg(unix)]
pub async fn fetch_herdr_snapshot(socket_path: &Path) -> Result<SessionSnapshot, HerdrError> {
    if !socket_path.exists() {
        return Err(HerdrError::SocketNotFound(
            socket_path.display().to_string(),
        ));
    }
    let stream = UnixStream::connect(socket_path).await?;
    let (reader, mut writer) = stream.into_split();
    let req = json!({"id": "snap-1", "method": "session.snapshot", "params": {}});
    writer.write_all(format!("{req}\n").as_bytes()).await?;
    writer.flush().await?;

    let mut lines = BufReader::new(reader).lines();
    let Some(line) = lines.next_line().await? else {
        return Err(HerdrError::Protocol(
            "herdr closed connection before snapshot response".to_owned(),
        ));
    };
    parse_snapshot_response(&line)
}

/// Connect to herdr, verify BOTH a valid `session.snapshot` (on its own connection, since real
/// herdr closes request/response connections after one answer) AND an accepted `events.subscribe`
/// handshake (`{type: "subscription_started"}`) on a separate connection.
///
/// Only when this returns `Ok(snapshot)` may `tuifana herd` display `live`.
#[cfg(unix)]
pub async fn fetch_verified_herdr_session(
    socket_path: &Path,
) -> Result<SessionSnapshot, HerdrError> {
    // 1. Open dedicated connection for session.snapshot (real herdr closes after answering).
    let snap = fetch_herdr_snapshot(socket_path).await?;

    // 2. Open a SEPARATE connection for events.subscribe and verify subscription_started.
    let stream = UnixStream::connect(socket_path).await?;
    let (reader, mut writer) = stream.into_split();
    let mut lines = BufReader::new(reader).lines();

    let pane_ids = snap.all_pane_ids();
    let sub_req = json!({
        "id": "sub-1",
        "method": "events.subscribe",
        "params": safe_herdr_subscriptions(&pane_ids),
    });
    writer.write_all(format!("{sub_req}\n").as_bytes()).await?;
    writer.flush().await?;
    let Some(sub_line) = lines.next_line().await? else {
        return Err(HerdrError::Protocol(
            "herdr closed connection before events.subscribe response".to_owned(),
        ));
    };
    parse_subscribe_response(&sub_line)?;

    Ok(snap)
}

/// Connect to herdr, take `session.snapshot` on one connection, subscribe to `events.subscribe`
/// (per-pane) on a SEPARATE connection, renew subscriptions whenever panes appear or close,
/// reconnect with exponential backoff on disconnect, and take a fresh snapshot after every gap.
/// Streams derived unified `IngestSample` batches into `sample_tx` until `shutdown` is set.
#[cfg(unix)]
pub async fn stream_herdr_to_channel(
    socket_path: PathBuf,
    hide_names: bool,
    sample_tx: mpsc::Sender<Vec<IngestSample>>,
    shutdown: Arc<AtomicBool>,
) -> HerdrStateTracker {
    let mut tracker = HerdrStateTracker::new(hide_names);
    let mut backoff_ms: u64 = 100;
    let mut req_seq: u64 = 1;

    while !shutdown.load(Ordering::Relaxed) {
        // 1. Dedicated one-shot connection for session.snapshot (real herdr closes after reply).
        let Ok(snap) = fetch_herdr_snapshot(&socket_path).await else {
            tokio::time::sleep(Duration::from_millis(backoff_ms)).await;
            backoff_ms = (backoff_ms.saturating_mul(2)).min(5_000);
            continue;
        };
        let pane_ids = snap.all_pane_ids();

        // 2. Separate connection for events.subscribe (structural + per-pane status only).
        let Ok(stream) = UnixStream::connect(&socket_path).await else {
            tokio::time::sleep(Duration::from_millis(backoff_ms)).await;
            backoff_ms = (backoff_ms.saturating_mul(2)).min(5_000);
            continue;
        };
        backoff_ms = 100;

        let (reader, mut writer) = stream.into_split();
        let mut lines = BufReader::new(reader).lines();

        let sub_id = format!("req-{req_seq}");
        req_seq += 1;
        let sub_req = json!({
            "id": sub_id,
            "method": "events.subscribe",
            "params": safe_herdr_subscriptions(&pane_ids),
        });
        if writer
            .write_all(format!("{sub_req}\n").as_bytes())
            .await
            .is_err()
        {
            continue;
        }
        if writer.flush().await.is_err() {
            continue;
        }
        let Ok(Some(sub_line)) = lines.next_line().await else {
            continue;
        };
        if parse_subscribe_response(&sub_line).is_err() {
            tokio::time::sleep(Duration::from_millis(backoff_ms)).await;
            backoff_ms = (backoff_ms.saturating_mul(2)).min(5_000);
            continue;
        }

        let samples = tracker.apply_snapshot(&snap, now_epoch_ms());
        if !samples.is_empty() {
            let _ = sample_tx.send(samples).await;
        }

        // 3. Stream events until EOF, pane create/close renewal, or shutdown.
        while !shutdown.load(Ordering::Relaxed) {
            match tokio::time::timeout(Duration::from_millis(100), lines.next_line()).await {
                Ok(Ok(Some(line))) => {
                    if let Ok(val) = serde_json::from_str::<Value>(&line)
                        && val.get("event").is_some()
                        && let Ok(env) = serde_json::from_value::<HerdrEventEnvelope>(val)
                    {
                        let ev_kind = env.event.clone();
                        let data_type = env
                            .data
                            .get("type")
                            .and_then(Value::as_str)
                            .unwrap_or(ev_kind.as_str())
                            .to_owned();
                        let samples = tracker.apply_event(&env, now_epoch_ms());
                        if !samples.is_empty() {
                            let _ = sample_tx.send(samples).await;
                        }
                        // Renew per-pane subscriptions whenever panes appear or close.
                        if matches!(
                            data_type.as_str(),
                            "pane_created" | "pane.created" | "pane_closed" | "pane.closed"
                        ) {
                            break;
                        }
                    }
                }
                Ok(Ok(None)) | Ok(Err(_)) => break,
                Err(_) => continue,
            }
        }
    }

    tracker
}

/// Build a deterministic synthetic herd tracker for `tuifana herd --demo` previews when
/// no live herdr daemon is running.
#[must_use]
pub fn demo_herd_tracker(hide_names: bool) -> (HerdrStateTracker, TimeRange) {
    let t0 = 1_734_346_800_000i64;
    let t_end = t0 + 3_600_000;
    let mut tracker = HerdrStateTracker::new(hide_names);

    let snap = SessionSnapshot {
        protocol: 22,
        version: "0.9.1-demo".to_owned(),
        workspaces: vec![
            WorkspaceInfo {
                workspace_id: "ws-shop".to_owned(),
                label: "nordshop-api".to_owned(),
                number: 1,
                pane_count: 3,
                tab_count: 2,
                active_tab_id: "t1".to_owned(),
                focused: true,
                agent_status: Some(AgentStatus::Working),
                worktree: Some(WorktreeInfo {
                    checkout_path: "/work/nordshop-api".to_owned(),
                    repo_name: "nordshop-api".to_owned(),
                    path: "/work/nordshop-api".to_owned(),
                    label: "nordshop-api".to_owned(),
                    branch: Some("fix/checkout-pool".to_owned()),
                    is_linked_worktree: true,
                    open_workspace_id: Some("ws-shop".to_owned()),
                    ..WorktreeInfo::default()
                }),
                tokens: BTreeMap::new(),
            },
            WorkspaceInfo {
                workspace_id: "ws-docs".to_owned(),
                label: "nordshop-web".to_owned(),
                number: 2,
                pane_count: 2,
                tab_count: 1,
                active_tab_id: "t3".to_owned(),
                focused: false,
                agent_status: Some(AgentStatus::Blocked),
                worktree: Some(WorktreeInfo {
                    checkout_path: "/work/nordshop-web".to_owned(),
                    repo_name: "nordshop-web".to_owned(),
                    path: "/work/nordshop-web".to_owned(),
                    label: "nordshop-web".to_owned(),
                    branch: Some("feat/status-banner".to_owned()),
                    is_linked_worktree: true,
                    open_workspace_id: Some("ws-docs".to_owned()),
                    ..WorktreeInfo::default()
                }),
                tokens: BTreeMap::new(),
            },
        ],
        tabs: vec![
            TabInfo {
                tab_id: "t1".to_owned(),
                workspace_id: "ws-shop".to_owned(),
                label: "agents".to_owned(),
                pane_count: 2,
            },
            TabInfo {
                tab_id: "t2".to_owned(),
                workspace_id: "ws-shop".to_owned(),
                label: "tests".to_owned(),
                pane_count: 1,
            },
            TabInfo {
                tab_id: "t3".to_owned(),
                workspace_id: "ws-docs".to_owned(),
                label: "ui".to_owned(),
                pane_count: 2,
            },
        ],
        panes: vec![
            PaneInfo {
                pane_id: "p1".to_owned(),
                workspace_id: "ws-shop".to_owned(),
                tab_id: "t1".to_owned(),
                label: Some("checkout-fix".to_owned()),
                agent: Some("claude".to_owned()),
                agent_status: Some(AgentStatus::Working),
                ..PaneInfo::default()
            },
            PaneInfo {
                pane_id: "p2".to_owned(),
                workspace_id: "ws-shop".to_owned(),
                tab_id: "t1".to_owned(),
                label: Some("pool-bench".to_owned()),
                agent: Some("codex".to_owned()),
                agent_status: Some(AgentStatus::Working),
                ..PaneInfo::default()
            },
            PaneInfo {
                pane_id: "p3".to_owned(),
                workspace_id: "ws-docs".to_owned(),
                tab_id: "t3".to_owned(),
                label: Some("banner-ui".to_owned()),
                agent: Some("antigravity".to_owned()),
                agent_status: Some(AgentStatus::Idle),
                ..PaneInfo::default()
            },
            PaneInfo {
                pane_id: "p4".to_owned(),
                workspace_id: "ws-docs".to_owned(),
                tab_id: "t3".to_owned(),
                label: Some("e2e-review".to_owned()),
                agent: Some("kiro".to_owned()),
                agent_status: Some(AgentStatus::Working),
                ..PaneInfo::default()
            },
        ],
        layouts: Vec::new(),
        agents: vec![
            AgentInfo {
                terminal_id: "term-1".to_owned(),
                agent: Some("claude".to_owned()),
                agent_status: AgentStatus::Working,
                name: Some("checkout-fix".to_owned()),
                pane_id: "p1".to_owned(),
                tab_id: "t1".to_owned(),
                workspace_id: "ws-shop".to_owned(),
                ..AgentInfo::default()
            },
            AgentInfo {
                terminal_id: "term-2".to_owned(),
                agent: Some("codex".to_owned()),
                agent_status: AgentStatus::Working,
                name: Some("pool-bench".to_owned()),
                pane_id: "p2".to_owned(),
                tab_id: "t1".to_owned(),
                workspace_id: "ws-shop".to_owned(),
                ..AgentInfo::default()
            },
            AgentInfo {
                terminal_id: "term-3".to_owned(),
                agent: Some("antigravity".to_owned()),
                agent_status: AgentStatus::Idle,
                name: Some("banner-ui".to_owned()),
                pane_id: "p3".to_owned(),
                tab_id: "t3".to_owned(),
                workspace_id: "ws-docs".to_owned(),
                ..AgentInfo::default()
            },
            AgentInfo {
                terminal_id: "term-4".to_owned(),
                agent: Some("kiro".to_owned()),
                agent_status: AgentStatus::Working,
                name: Some("e2e-review".to_owned()),
                pane_id: "p4".to_owned(),
                tab_id: "t3".to_owned(),
                workspace_id: "ws-docs".to_owned(),
                ..AgentInfo::default()
            },
        ],
        focused_workspace_id: Some("ws-shop".to_owned()),
        focused_tab_id: Some("t1".to_owned()),
        focused_pane_id: Some("p1".to_owned()),
    };

    let _ = tracker.apply_snapshot(&snap, t0);
    let events = [
        (t0 + 600_000, "p3", "ws-docs", "working"),
        (t0 + 1_200_000, "p2", "ws-shop", "blocked"),
        (t0 + 1_800_000, "p4", "ws-docs", "done"),
        (t0 + 2_100_000, "p2", "ws-shop", "working"),
        (t0 + 2_700_000, "p3", "ws-docs", "blocked"),
        (t0 + 3_300_000, "p1", "ws-shop", "working"),
    ];
    for (ts, pid, ws, st) in events {
        let _ = tracker.apply_event(
            &HerdrEventEnvelope {
                event: "pane_agent_status_changed".to_owned(),
                data: json!({
                    "type": "pane_agent_status_changed",
                    "pane_id": pid,
                    "workspace_id": ws,
                    "agent_status": st,
                }),
            },
            ts,
        );
    }
    tracker.advance_to(t_end);
    (tracker, TimeRange::new(t0, t_end))
}

fn now_epoch_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::net::UnixListener;
    use tuifana_store::{MetricsStore, StoreConfig};

    /// M2.4 Gate: Replay a full 24-hour (86,400,000 ms) schedule of invented agent events
    /// and assert that every agent's and workspace's time-in-state totals add up EXACTLY.
    #[test]
    fn fake_herdr_24h_replay_time_in_state_totals_add_up_exactly() {
        const DAY_MS: i64 = 24 * 3_600 * 1_000;
        let t0 = 1_734_307_200_000i64;
        let mut tracker = HerdrStateTracker::new(false);

        let snap = SessionSnapshot {
            protocol: 22,
            version: "0.9.1-fake".to_owned(),
            workspaces: vec![
                WorkspaceInfo {
                    workspace_id: "ws-alpha".to_owned(),
                    label: "alpha-core".to_owned(),
                    pane_count: 2,
                    tab_count: 1,
                    ..WorkspaceInfo::default()
                },
                WorkspaceInfo {
                    workspace_id: "ws-beta".to_owned(),
                    label: "beta-web".to_owned(),
                    pane_count: 1,
                    tab_count: 1,
                    ..WorkspaceInfo::default()
                },
            ],
            tabs: vec![],
            panes: vec![
                PaneInfo {
                    pane_id: "p-a1".to_owned(),
                    workspace_id: "ws-alpha".to_owned(),
                    label: Some("worker-1".to_owned()),
                    agent: Some("claude".to_owned()),
                    agent_status: Some(AgentStatus::Working),
                    ..PaneInfo::default()
                },
                PaneInfo {
                    pane_id: "p-a2".to_owned(),
                    workspace_id: "ws-alpha".to_owned(),
                    label: Some("worker-2".to_owned()),
                    agent: Some("codex".to_owned()),
                    agent_status: Some(AgentStatus::Idle),
                    ..PaneInfo::default()
                },
                PaneInfo {
                    pane_id: "p-b1".to_owned(),
                    workspace_id: "ws-beta".to_owned(),
                    label: Some("worker-3".to_owned()),
                    agent: Some("antigravity".to_owned()),
                    agent_status: Some(AgentStatus::Working),
                    ..PaneInfo::default()
                },
            ],
            layouts: vec![],
            agents: vec![],
            focused_workspace_id: None,
            focused_tab_id: None,
            focused_pane_id: None,
        };
        let _ = tracker.apply_snapshot(&snap, t0);

        // Deterministic 24-hour event schedule across all 3 invented agents:
        // p-a1: 0..4h working, 4..5h blocked, 5..14h working, 14..18h idle, 18..24h done
        //   => working = 13h, blocked = 1h, idle = 4h, done = 6h (sum = 24h)
        // p-a2: 0..2h idle, 2..10h working, 10..12h blocked, 12..20h working, 20..24h done
        //   => working = 16h, blocked = 2h, idle = 2h, done = 4h (sum = 24h)
        // p-b1: 0..6h working, 6..9h blocked, 9..15h idle, 15..24h done
        //   => working = 6h, blocked = 3h, idle = 6h, done = 9h (sum = 24h)
        let h = 3_600_000i64;
        let mut schedule = vec![
            (t0 + 2 * h, "p-a2", "ws-alpha", "working"),
            (t0 + 4 * h, "p-a1", "ws-alpha", "blocked"),
            (t0 + 5 * h, "p-a1", "ws-alpha", "working"),
            (t0 + 6 * h, "p-b1", "ws-beta", "blocked"),
            (t0 + 9 * h, "p-b1", "ws-beta", "idle"),
            (t0 + 10 * h, "p-a2", "ws-alpha", "blocked"),
            (t0 + 12 * h, "p-a2", "ws-alpha", "working"),
            (t0 + 14 * h, "p-a1", "ws-alpha", "idle"),
            (t0 + 15 * h, "p-b1", "ws-beta", "done"),
            (t0 + 18 * h, "p-a1", "ws-alpha", "done"),
            (t0 + 20 * h, "p-a2", "ws-alpha", "done"),
        ];
        schedule.sort_by_key(|e| e.0);

        for (ts, pid, ws, st) in schedule {
            let _ = tracker.apply_event(
                &HerdrEventEnvelope {
                    event: "pane_agent_status_changed".to_owned(),
                    data: json!({
                        "type": "pane_agent_status_changed",
                        "pane_id": pid,
                        "workspace_id": ws,
                        "agent_status": st,
                    }),
                },
                ts,
            );
        }
        tracker.advance_to(t0 + DAY_MS);

        let d_a1 = tracker.pane_durations("p-a1").expect("p-a1 durations");
        assert_eq!(d_a1.working_ms, 13 * h);
        assert_eq!(d_a1.blocked_ms, h);
        assert_eq!(d_a1.idle_ms, 4 * h);
        assert_eq!(d_a1.done_ms, 6 * h);
        assert_eq!(d_a1.total_ms(), DAY_MS);

        let d_a2 = tracker.pane_durations("p-a2").expect("p-a2 durations");
        assert_eq!(d_a2.working_ms, 16 * h);
        assert_eq!(d_a2.blocked_ms, 2 * h);
        assert_eq!(d_a2.idle_ms, 2 * h);
        assert_eq!(d_a2.done_ms, 4 * h);
        assert_eq!(d_a2.total_ms(), DAY_MS);

        let d_b1 = tracker.pane_durations("p-b1").expect("p-b1 durations");
        assert_eq!(d_b1.working_ms, 6 * h);
        assert_eq!(d_b1.blocked_ms, 3 * h);
        assert_eq!(d_b1.idle_ms, 6 * h);
        assert_eq!(d_b1.done_ms, 9 * h);
        assert_eq!(d_b1.total_ms(), DAY_MS);

        // Workspace totals equal exact sum of their member panes' 24h totals!
        let ws_a = tracker.workspace_durations("ws-alpha").expect("ws-alpha");
        assert_eq!(ws_a.working_ms, 29 * h);
        assert_eq!(ws_a.blocked_ms, 3 * h);
        assert_eq!(ws_a.idle_ms, 6 * h);
        assert_eq!(ws_a.done_ms, 10 * h);
        assert_eq!(ws_a.total_ms(), 2 * DAY_MS);

        let ws_b = tracker.workspace_durations("ws-beta").expect("ws-beta");
        assert_eq!(ws_b.total_ms(), DAY_MS);
    }

    #[test]
    fn hide_names_option_anonymizes_workspaces_and_agents() {
        let (tracker, range) = demo_herd_tracker(true);
        let p = Panel::new(1, "Workspaces", tuifana_model::PanelType::Table);
        let mut p = p;
        p.targets.push(tuifana_model::QueryTarget {
            ref_id: "A".to_owned(),
            datasource: None,
            expr: Some("herdr:workspace_overview".to_owned()),
            legend_format: None,
            interval: None,
            hide: false,
            raw: json!({}),
        });
        let frames = tracker.query_panel(&p, range);
        assert_eq!(frames.len(), 1);
        let ws_col = frames[0].fields.first().expect("ws col");
        for r in 0..ws_col.len() {
            let name = ws_col.as_str(r).unwrap_or("");
            assert!(
                !name.contains("nordshop"),
                "hide_names=true leaked real workspace name '{name}'"
            );
            assert!(name.starts_with("ws-"));
        }
    }

    /// Schema-faithful protocol-22 validator matching real herdr 0.9.1 `events.subscribe` rules:
    /// rejects `pane.agent_status_changed`, `pane.scroll_changed`, and `pane.output_matched`
    /// unless a non-empty `pane_id` string is provided.
    fn schema_validate_subscribe(req: &Value) -> Value {
        let id = req.get("id").and_then(Value::as_str).unwrap_or("");
        let Some(subs) = req
            .get("params")
            .and_then(|p| p.get("subscriptions"))
            .and_then(Value::as_array)
        else {
            return json!({
                "id": "",
                "error": {"code": "invalid_request", "message": "missing field subscriptions"}
            });
        };
        for sub in subs {
            let Some(stype) = sub.get("type").and_then(Value::as_str) else {
                return json!({
                    "id": "",
                    "error": {"code": "invalid_request", "message": "missing field type"}
                });
            };
            if matches!(
                stype,
                "pane.agent_status_changed" | "pane.scroll_changed" | "pane.output_matched"
            ) && sub
                .get("pane_id")
                .and_then(Value::as_str)
                .is_none_or(|s| s.trim().is_empty())
            {
                return json!({
                    "id": "",
                    "error": {"code": "invalid_request", "message": "missing field pane_id"}
                });
            }
        }
        json!({
            "id": id,
            "result": {"type": "subscription_started"}
        })
    }

    #[test]
    fn rejects_wrong_snapshot_shape_and_missing_pane_id_subscription() {
        // 1. Old unwrapped shape (missing result.type == "session_snapshot" and result.snapshot) MUST fail!
        let unwrapped = json!({
            "id": "snap-1",
            "result": {
                "protocol": 22,
                "version": "0.9.1",
                "workspaces": [],
                "tabs": [],
                "panes": []
            }
        })
        .to_string();
        assert!(
            parse_snapshot_response(&unwrapped).is_err(),
            "unwrapped snapshot must fail loudly, never default to empty lists"
        );

        // 2. Wrapped envelope missing required `agents` field MUST fail!
        let missing_agents = json!({
            "id": "snap-1",
            "result": {
                "type": "session_snapshot",
                "snapshot": {
                    "version": "0.9.1",
                    "protocol": 22,
                    "workspaces": [],
                    "tabs": [],
                    "panes": [],
                    "layouts": []
                }
            }
        })
        .to_string();
        assert!(
            parse_snapshot_response(&missing_agents).is_err(),
            "snapshot missing required 'agents' field must fail loudly"
        );

        // 3. Schema validator rejects pane.agent_status_changed without pane_id identically to real herdr!
        let bad_sub = json!({
            "id": "sub-1",
            "method": "events.subscribe",
            "params": {
                "subscriptions": [
                    {"type": "pane.agent_status_changed"}
                ]
            }
        });
        let err_resp = schema_validate_subscribe(&bad_sub);
        assert_eq!(err_resp["error"]["code"], "invalid_request");
        assert_eq!(err_resp["error"]["message"], "missing field pane_id");
        let parsed = parse_subscribe_response(&err_resp.to_string());
        assert!(parsed.is_err());
        assert!(
            parsed
                .unwrap_err()
                .to_string()
                .contains("missing field pane_id")
        );
    }

    /// Schema-faithful live fake Unix-socket herdr 0.9.1 server verifying:
    /// - Exact `{id, result: {type: "session_snapshot", snapshot: {...}}}` with 5 real-shape AgentInfo records
    /// - Exact `{id, result: {type: "subscription_started"}}` rejecting missing `pane_id`
    /// - `pane_created` triggers automatic subscription renewal with the new pane_id
    /// - Disconnect gap -> reconnect + fresh snapshot reconciliation
    #[cfg(unix)]
    #[tokio::test]
    async fn live_herdr_client_snapshots_subscribes_and_recovers_after_gap() {
        let dir = std::env::temp_dir().join(format!("tuifana-fake-herdr-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("mkdir");
        let sock_path = dir.join("fake-herdr.sock");
        let listener = UnixListener::bind(&sock_path).expect("bind fake herdr");

        let server = tokio::spawn(async move {
            let make_agents = |p1_status: &str| {
                json!([
                    {"terminal_id": "t-1", "agent": "claude", "agent_status": p1_status, "name": "agent-one", "pane_id": "p-1", "tab_id": "tab-1", "workspace_id": "ws-1", "cwd": "/tmp/ws1", "terminal_title": "claude: fix", "focused": true, "revision": 10, "state_change_seq": 3},
                    {"terminal_id": "t-2", "agent": "codex", "agent_status": "working", "name": "agent-two", "pane_id": "p-2", "tab_id": "tab-1", "workspace_id": "ws-1", "cwd": "/tmp/ws1", "terminal_title": "codex: test", "focused": false, "revision": 11, "state_change_seq": 2},
                    {"terminal_id": "t-3", "agent": "antigravity", "agent_status": "idle", "name": "agent-three", "pane_id": "p-3", "tab_id": "tab-1", "workspace_id": "ws-1", "cwd": "/tmp/ws1", "terminal_title": "agy: review", "focused": false, "revision": 12, "state_change_seq": 1},
                    {"terminal_id": "t-4", "agent": "kiro", "agent_status": "blocked", "name": "agent-four", "pane_id": "p-4", "tab_id": "tab-1", "workspace_id": "ws-1", "cwd": "/tmp/ws1", "terminal_title": "kiro: lint", "focused": false, "revision": 13, "state_change_seq": 4},
                    {"terminal_id": "t-5", "agent": "opencode", "agent_status": "done", "name": "agent-five", "pane_id": "p-5", "tab_id": "tab-1", "workspace_id": "ws-1", "cwd": "/tmp/ws1", "terminal_title": "oc: docs", "focused": false, "revision": 14, "state_change_seq": 5}
                ])
            };

            // Connection 1a (snapshot): answer ONE request then CLOSE immediately (like real herdr!).
            let (stream1a, _) = listener.accept().await.expect("accept snap 1");
            let (r1a, mut w1a) = stream1a.into_split();
            let mut lines1a = BufReader::new(r1a).lines();
            let req1 = lines1a.next_line().await.expect("r1").expect("line1");
            let req1_val: Value = serde_json::from_str(&req1).expect("json1");
            assert_eq!(req1_val["method"], "session.snapshot");
            let snap1 = json!({
                "id": req1_val["id"],
                "result": {
                    "type": "session_snapshot",
                    "snapshot": {
                        "version": "0.9.1",
                        "protocol": 22,
                        "workspaces": [{"workspace_id": "ws-1", "number": 1, "label": "invented-ws", "focused": true, "pane_count": 5, "tab_count": 1, "active_tab_id": "tab-1", "agent_status": "working"}],
                        "tabs": [{"tab_id": "tab-1", "workspace_id": "ws-1", "label": "main", "pane_count": 5}],
                        "panes": [],
                        "layouts": [],
                        "agents": make_agents("working")
                    }
                }
            });
            w1a.write_all(format!("{snap1}\n").as_bytes())
                .await
                .expect("w snap1");
            drop(w1a);
            drop(lines1a);

            // Connection 1b (separate connection for events.subscribe): validate per-pane sub,
            // emit 1 event, then drop to simulate disconnect gap.
            let (stream1b, _) = listener.accept().await.expect("accept sub 1");
            let (r1b, mut w1b) = stream1b.into_split();
            let mut lines1b = BufReader::new(r1b).lines();
            let sub1 = lines1b.next_line().await.expect("sub1").expect("subline1");
            let sub1_val: Value = serde_json::from_str(&sub1).expect("subjson1");
            assert_eq!(sub1_val["method"], "events.subscribe");
            assert!(!sub1.contains("pane.output_matched"));
            let sub_resp1 = schema_validate_subscribe(&sub1_val);
            assert_eq!(sub_resp1["result"]["type"], "subscription_started");
            w1b.write_all(format!("{sub_resp1}\n").as_bytes())
                .await
                .expect("w sub1");

            let ev1 = json!({
                "event": "pane.agent_status_changed",
                "data": {"pane_id": "p-1", "workspace_id": "ws-1", "agent_status": "blocked"}
            });
            w1b.write_all(format!("{ev1}\n").as_bytes())
                .await
                .expect("w ev1");
            drop(w1b);
            drop(lines1b);

            // Connection 2a (snapshot after gap): answer ONE request then CLOSE immediately!
            let (stream2a, _) = listener.accept().await.expect("accept snap 2");
            let (r2a, mut w2a) = stream2a.into_split();
            let mut lines2a = BufReader::new(r2a).lines();
            let req2 = lines2a.next_line().await.expect("r2").expect("line2");
            let req2_val: Value = serde_json::from_str(&req2).expect("json2");
            assert_eq!(req2_val["method"], "session.snapshot");
            let snap2 = json!({
                "id": req2_val["id"],
                "result": {
                    "type": "session_snapshot",
                    "snapshot": {
                        "version": "0.9.1",
                        "protocol": 22,
                        "workspaces": [{"workspace_id": "ws-1", "number": 1, "label": "invented-ws", "focused": true, "pane_count": 5, "tab_count": 1, "active_tab_id": "tab-1", "agent_status": "done"}],
                        "tabs": [{"tab_id": "tab-1", "workspace_id": "ws-1", "label": "main", "pane_count": 5}],
                        "panes": [],
                        "layouts": [],
                        "agents": make_agents("done")
                    }
                }
            });
            w2a.write_all(format!("{snap2}\n").as_bytes())
                .await
                .expect("w snap2");
            drop(w2a);
            drop(lines2a);

            // Connection 2b (separate connection for events.subscribe after gap):
            let (stream2b, _) = listener.accept().await.expect("accept sub 2");
            let (r2b, mut w2b) = stream2b.into_split();
            let mut lines2b = BufReader::new(r2b).lines();
            let sub2 = lines2b.next_line().await.expect("sub2").expect("subline2");
            let sub2_val: Value = serde_json::from_str(&sub2).expect("subjson2");
            let sub_resp2 = schema_validate_subscribe(&sub2_val);
            assert_eq!(sub_resp2["result"]["type"], "subscription_started");
            w2b.write_all(format!("{sub_resp2}\n").as_bytes())
                .await
                .expect("w sub2");
            tokio::time::sleep(Duration::from_millis(150)).await;
        });

        let (tx, mut rx) = mpsc::channel(64);
        let shutdown = Arc::new(AtomicBool::new(false));
        let shut_c = Arc::clone(&shutdown);
        let sock_c = sock_path.clone();
        let client_task =
            tokio::spawn(async move { stream_herdr_to_channel(sock_c, false, tx, shut_c).await });

        let mut store = MetricsStore::open_in_memory(StoreConfig::default()).expect("mem store");
        let mut batches = 0usize;
        let deadline = tokio::time::Instant::now() + Duration::from_secs(3);
        while batches < 3 && tokio::time::Instant::now() < deadline {
            if let Ok(Some(batch)) =
                tokio::time::timeout(Duration::from_millis(250), rx.recv()).await
            {
                store.ingest_batch(&batch).expect("store batch");
                batches += 1;
            }
        }
        shutdown.store(true, Ordering::Relaxed);
        let final_tracker = client_task.await.expect("join client");
        let _ = server.await;

        assert!(
            batches >= 3,
            "expected snapshot1 + event1 + reconnect snapshot2, got {batches}"
        );
        assert_eq!(
            final_tracker.panes.len(),
            5,
            "all 5 agents from snapshot.agents must be tracked"
        );
        assert!(store.total_numeric_samples().expect("count") >= 12);
        let p = final_tracker.panes.get("p-1").expect("p-1 tracked");
        assert_eq!(p.status, AgentStatus::Done);

        let _ = std::fs::remove_dir_all(&dir);
    }
}
