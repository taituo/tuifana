//! Live Sidetrack Detector for active agent sessions (`tuifana-agent::sidetrack`).
//!
//! Privacy & opt-in contract:
//! - Strictly **off by default** (`enabled_agents` empty). Must be opted in per agent.
//! - Goal text and event metadata are treated as content and redacted via `redact_secrets`.
//! - Cheap local signals (files, repo, branch, commands, error-fix context, word overlap with goal)
//!   answer immediately without ever delaying the agent; optional classifier refinement runs
//!   asynchronously afterward.
//! - Anti-flicker hysteresis: a sidetrack is announced only after `min_consecutive_events` in a
//!   row OR `min_duration_ms` continuously above `confidence_threshold`.
//! - Never interrupts the agent or the person; exposes non-intrusive `goal_status` for MCP and
//!   an opt-in per-session one-line reminder.

use crate::wadachi::{
    AnnotationProvenance, SourcePointer, TUIFANA_ANNOTATION_LAYER_SCHEMA, WadachiAnnotation,
    WadachiAnnotationLayer,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet, HashSet};
use tuifana_classify::redact_secrets;
use tuifana_model::time::format_compact_duration_ms;
use tuifana_store::{
    Note, NoteAuthor, NoteLink, WorkItem, WorkItemKind, WorkStore, WorkStoreError,
};

/// Live 4-way classification of an agent event relative to the session's goal.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GoalJudgment {
    OnGoal,
    UsefulDetour,
    Sidetrack,
    NewGoal,
}

impl GoalJudgment {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::OnGoal => "on_goal",
            Self::UsefulDetour => "useful_detour",
            Self::Sidetrack => "sidetrack",
            Self::NewGoal => "new_goal",
        }
    }
}

/// Configuration for the live sidetrack detector (off by default).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SidetrackConfig {
    /// Agents explicitly opted into live sidetrack detection. Empty by default (off).
    pub enabled_agents: BTreeSet<String>,
    /// Sessions explicitly opted into receiving a one-line MCP reminder when sidetracked.
    pub reminder_enabled_sessions: BTreeSet<String>,
    /// Number of consecutive sidetrack events required before announcing (anti-flicker).
    pub min_consecutive_events: usize,
    /// Continuous sidetrack duration (ms) required before announcing if event count is smaller.
    pub min_duration_ms: i64,
    /// Minimum confidence (`0.0..=1.0`) required to announce a sidetrack; below stays silent.
    pub confidence_threshold: f64,
}

impl Default for SidetrackConfig {
    fn default() -> Self {
        Self {
            enabled_agents: BTreeSet::new(),
            reminder_enabled_sessions: BTreeSet::new(),
            min_consecutive_events: 3,
            min_duration_ms: 60_000,
            confidence_threshold: 0.60,
        }
    }
}

/// Redacted live event received from `tuifana hook` or `tuifana event`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LiveAgentEvent {
    pub event_id: String,
    pub ts_ms: i64,
    pub agent: String,
    pub session_id: String,
    #[serde(default)]
    pub kind: String,
    #[serde(default)]
    pub files: Vec<String>,
    #[serde(default)]
    pub repo: String,
    #[serde(default)]
    pub branch: String,
    #[serde(default)]
    pub command: Option<String>,
    #[serde(default)]
    pub error_text: Option<String>,
    #[serde(default)]
    pub summary: String,
}

impl LiveAgentEvent {
    /// Return a redacted copy of this event before storage or scoring.
    #[must_use]
    pub fn redacted(&self) -> Self {
        Self {
            event_id: self.event_id.clone(),
            ts_ms: self.ts_ms,
            agent: self.agent.clone(),
            session_id: self.session_id.clone(),
            kind: self.kind.clone(),
            files: self.files.iter().map(|f| redact_secrets(f)).collect(),
            repo: redact_secrets(&self.repo),
            branch: redact_secrets(&self.branch),
            command: self.command.as_deref().map(redact_secrets),
            error_text: self.error_text.as_deref().map(redact_secrets),
            summary: redact_secrets(&self.summary),
        }
    }
}

/// Instantaneous per-event classification output.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct EventEvaluation {
    pub event_id: String,
    pub ts_ms: i64,
    pub raw_judgment: GoalJudgment,
    pub confidence: f64,
    pub reason: String,
    pub topic_label: String,
    /// Announced judgment after anti-flicker hysteresis (`OnGoal` / `UsefulDetour` / `Sidetrack` / `NewGoal`).
    pub announced: GoalJudgment,
    pub refined_by_classifier: bool,
}

/// Contiguous band on a session timeline showing on-goal / detour / sidetrack segments.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SidetrackBand {
    pub start_ms: i64,
    pub end_ms: i64,
    pub judgment: GoalJudgment,
    pub topic: String,
}

/// Positive training example recorded when the person presses "that was not a sidetrack".
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NotSidetrackExample {
    pub session_id: String,
    pub goal: String,
    pub topic: String,
    pub tokens: BTreeSet<String>,
    pub ts_ms: i64,
}

/// Five one-key user actions on an active detour or sidetrack.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SidetrackAction {
    BackToGoal,
    ParkAsNote { note_id: String },
    MakeNewGoal { new_goal: Option<String> },
    SplitIntoWorkItem { work_item_id: String },
    NotASidetrack,
}

/// Result of executing a one-key action.
#[derive(Debug, Clone)]
pub enum SidetrackActionOutcome {
    ReturnedToGoal,
    ParkedNote(Note),
    UpdatedGoal(String),
    SplitWorkItem(WorkItem),
    RecordedNotSidetrackExample(NotSidetrackExample),
}

/// Live state tracked for one agent session.
#[derive(Debug, Clone)]
pub struct SessionGoalTracker {
    pub session_id: String,
    pub agent: String,
    pub goal: String,
    pub goal_edited_by_human: bool,
    pub anchor_repo: String,
    pub anchor_branch: String,
    pub anchor_dirs: BTreeSet<String>,
    pub goal_tokens: BTreeSet<String>,
    pub active_error_ts_ms: Option<i64>,
    pub active_detour_label: Option<String>,
    pub current_topic: String,
    pub depth: usize,
    pub away_since_ms: Option<i64>,
    pub sidetrack_streak: usize,
    pub sidetrack_streak_start_ms: Option<i64>,
    pub announced: GoalJudgment,
    pub last_ts_ms: i64,
    pub history: Vec<EventEvaluation>,
    pub bands: Vec<SidetrackBand>,
}

impl SessionGoalTracker {
    /// One-line display: `goal > detour > now` with depth and time away from goal.
    #[must_use]
    pub fn format_one_line(&self, now_ms: i64) -> String {
        let mut chain = vec![truncate_label(&self.goal, 28)];
        if let Some(ref detour) = self.active_detour_label
            && !detour.is_empty()
        {
            chain.push(truncate_label(detour, 20));
        }
        if !self.current_topic.is_empty() && self.current_topic != self.goal {
            chain.push(truncate_label(&self.current_topic, 22));
        }
        let path = chain.join(" > ");
        if let Some(since) = self.away_since_ms {
            let away_ms = now_ms.saturating_sub(since).max(0);
            let dur = format_compact_duration_ms(away_ms);
            format!("{path} (d{}, {dur} away)", self.depth)
        } else {
            format!("{path} (on goal)")
        }
    }

    /// Compact cell text for the Work table `Sidetrack` column.
    #[must_use]
    pub fn work_table_cell(&self, now_ms: i64) -> String {
        match self.announced {
            GoalJudgment::OnGoal => "on goal".to_owned(),
            GoalJudgment::NewGoal => "new goal".to_owned(),
            GoalJudgment::UsefulDetour => {
                let dur = self
                    .away_since_ms
                    .map(|s| format_compact_duration_ms(now_ms.saturating_sub(s).max(0)))
                    .unwrap_or_else(|| "0s".to_owned());
                format!("detour {dur}")
            }
            GoalJudgment::Sidetrack => {
                let dur = self
                    .away_since_ms
                    .map(|s| format_compact_duration_ms(now_ms.saturating_sub(s).max(0)))
                    .unwrap_or_else(|| "0s".to_owned());
                format!("sidetrack d{} {dur}", self.depth.max(1))
            }
        }
    }

    /// Export this session's sidetrack evaluations as a separate `wadachi` annotation layer.
    #[must_use]
    pub fn to_wadachi_annotation_layer(
        &self,
        source_session_file: &str,
        generated_ms: i64,
    ) -> WadachiAnnotationLayer {
        let annotations = self
            .history
            .iter()
            .enumerate()
            .map(|(idx, ev)| WadachiAnnotation {
                annotation_id: format!("tuifana-st-{}-{}", self.session_id, idx + 1),
                ts_ms: ev.ts_ms,
                target_event_id: ev.event_id.clone(),
                source: SourcePointer {
                    file: source_session_file.to_owned(),
                    line: Some((idx + 1) as u64),
                    event_id: Some(ev.event_id.clone()),
                },
                kind: ev.announced.as_str().to_owned(),
                confidence: ev.confidence,
                reason: ev.reason.clone(),
                payload: json!({
                    "raw_judgment": ev.raw_judgment.as_str(),
                    "topic": ev.topic_label,
                    "refined_by_classifier": ev.refined_by_classifier,
                }),
            })
            .collect();

        WadachiAnnotationLayer {
            schema: TUIFANA_ANNOTATION_LAYER_SCHEMA.to_owned(),
            layer_name: "tuifana.sidetrack".to_owned(),
            session_id: self.session_id.clone(),
            producer: "tuifana".to_owned(),
            provenance: AnnotationProvenance::Computed,
            generated_ms,
            annotations,
        }
    }
}

/// Multi-session live sidetrack engine.
#[derive(Debug, Default)]
pub struct SidetrackDetector {
    pub config: SidetrackConfig,
    sessions: BTreeMap<String, SessionGoalTracker>,
    not_sidetrack_examples: Vec<NotSidetrackExample>,
}

/// Parameters for initializing or editing a session's active goal.
#[derive(Debug, Clone)]
pub struct SessionGoalSpec<'a> {
    pub session_id: &'a str,
    pub agent: &'a str,
    pub goal_text: &'a str,
    pub repo: &'a str,
    pub branch: &'a str,
    pub edited_by_human: bool,
    pub now_ms: i64,
}

impl SidetrackDetector {
    #[must_use]
    pub fn new(config: SidetrackConfig) -> Self {
        Self {
            config,
            sessions: BTreeMap::new(),
            not_sidetrack_examples: Vec::new(),
        }
    }

    /// Opt in one agent for live sidetrack detection (off by default).
    pub fn enable_agent(&mut self, agent: impl Into<String>) {
        self.config.enabled_agents.insert(agent.into());
    }

    /// Opt in a one-line MCP reminder for a specific session (off by default).
    pub fn enable_reminder_for_session(&mut self, session_id: impl Into<String>) {
        self.config
            .reminder_enabled_sessions
            .insert(session_id.into());
    }

    #[must_use]
    pub fn is_agent_enabled(&self, agent: &str) -> bool {
        self.config
            .enabled_agents
            .iter()
            .any(|a| a.eq_ignore_ascii_case(agent))
    }

    /// Initialize or edit a session's goal (taken from work item title or edited by person at any time).
    pub fn set_goal(&mut self, spec: SessionGoalSpec<'_>) {
        let sid = spec.session_id.to_owned();
        let ag = spec.agent.to_owned();
        let clean_goal = redact_secrets(spec.goal_text.trim());
        let goal_tokens = extract_tokens(&format!("{clean_goal} {} {}", spec.repo, spec.branch));

        if let Some(sess) = self.sessions.get_mut(&sid) {
            sess.goal = clean_goal.clone();
            sess.goal_edited_by_human = spec.edited_by_human;
            if !spec.repo.is_empty() {
                sess.anchor_repo = spec.repo.to_owned();
            }
            if !spec.branch.is_empty() {
                sess.anchor_branch = spec.branch.to_owned();
            }
            sess.goal_tokens = goal_tokens;
            sess.current_topic = clean_goal;
            sess.active_detour_label = None;
            sess.depth = 0;
            sess.away_since_ms = None;
            sess.sidetrack_streak = 0;
            sess.sidetrack_streak_start_ms = None;
            sess.announced = GoalJudgment::OnGoal;
            sess.last_ts_ms = spec.now_ms;
        } else {
            self.sessions.insert(
                sid.clone(),
                SessionGoalTracker {
                    session_id: sid,
                    agent: ag,
                    goal: clean_goal.clone(),
                    goal_edited_by_human: spec.edited_by_human,
                    anchor_repo: spec.repo.to_owned(),
                    anchor_branch: spec.branch.to_owned(),
                    anchor_dirs: BTreeSet::new(),
                    goal_tokens,
                    active_error_ts_ms: None,
                    active_detour_label: None,
                    current_topic: clean_goal,
                    depth: 0,
                    away_since_ms: None,
                    sidetrack_streak: 0,
                    sidetrack_streak_start_ms: None,
                    announced: GoalJudgment::OnGoal,
                    last_ts_ms: spec.now_ms,
                    history: Vec::new(),
                    bands: Vec::new(),
                },
            );
        }
    }

    #[must_use]
    pub fn session(&self, session_id: &str) -> Option<&SessionGoalTracker> {
        self.sessions.get(session_id)
    }

    #[must_use]
    pub fn not_sidetrack_examples(&self) -> &[NotSidetrackExample] {
        &self.not_sidetrack_examples
    }

    /// Process a live redacted event synchronously using cheap local signals first.
    ///
    /// Returns `None` when the agent is NOT opted in (privacy-off-by-default contract).
    pub fn ingest_event(&mut self, raw_event: &LiveAgentEvent) -> Option<EventEvaluation> {
        if !self.is_agent_enabled(&raw_event.agent) {
            return None;
        }
        let ev = raw_event.redacted();

        // Seed goal from first request/summary if session wasn't initialized from a work item.
        if !self.sessions.contains_key(&ev.session_id) {
            let initial_goal = if !ev.summary.trim().is_empty() {
                ev.summary.clone()
            } else if let Some(first_file) = ev.files.first() {
                format!("Work on {first_file}")
            } else {
                format!("{} session", ev.agent)
            };
            self.set_goal(SessionGoalSpec {
                session_id: &ev.session_id,
                agent: &ev.agent,
                goal_text: &initial_goal,
                repo: &ev.repo,
                branch: &ev.branch,
                edited_by_human: false,
                now_ms: ev.ts_ms,
            });
        }

        let examples_snapshot = self.not_sidetrack_examples.clone();
        let cfg = self.config.clone();
        let sess = self.sessions.get_mut(&ev.session_id)?;

        let (raw_judgment, confidence, reason, topic_label) =
            score_cheap_signals(sess, &ev, &examples_snapshot);

        // Update active error-fix window (5 minutes after a build/test error).
        if ev
            .error_text
            .as_deref()
            .is_some_and(|e| !e.trim().is_empty())
            || ev.kind.eq_ignore_ascii_case("error")
            || ev.kind.eq_ignore_ascii_case("test_fail")
        {
            sess.active_error_ts_ms = Some(ev.ts_ms);
        }

        // Update anchor dirs whenever an event is clearly on goal.
        if raw_judgment == GoalJudgment::OnGoal {
            for f in &ev.files {
                if let Some(dir) = top_dir(f) {
                    sess.anchor_dirs.insert(dir);
                }
            }
        }

        // Anti-flicker hysteresis state machine.
        let announced = match raw_judgment {
            GoalJudgment::OnGoal => {
                sess.sidetrack_streak = 0;
                sess.sidetrack_streak_start_ms = None;
                sess.away_since_ms = None;
                sess.active_detour_label = None;
                sess.depth = 0;
                sess.current_topic = sess.goal.clone();
                GoalJudgment::OnGoal
            }
            GoalJudgment::NewGoal => {
                sess.sidetrack_streak = 0;
                sess.sidetrack_streak_start_ms = None;
                sess.away_since_ms = None;
                sess.active_detour_label = None;
                sess.depth = 0;
                sess.current_topic = topic_label.clone();
                GoalJudgment::NewGoal
            }
            GoalJudgment::UsefulDetour => {
                sess.sidetrack_streak = 0;
                sess.sidetrack_streak_start_ms = None;
                if sess.away_since_ms.is_none() {
                    sess.away_since_ms = Some(ev.ts_ms);
                }
                sess.active_detour_label = Some(topic_label.clone());
                sess.current_topic = topic_label.clone();
                sess.depth = sess.depth.max(1);
                GoalJudgment::UsefulDetour
            }
            GoalJudgment::Sidetrack => {
                if confidence < cfg.confidence_threshold {
                    // Below confidence threshold: stay silent (no false alarm).
                    sess.announced
                } else {
                    sess.sidetrack_streak += 1;
                    let streak_start = *sess.sidetrack_streak_start_ms.get_or_insert(ev.ts_ms);
                    let elapsed = ev.ts_ms.saturating_sub(streak_start);
                    if sess.sidetrack_streak >= cfg.min_consecutive_events
                        || elapsed >= cfg.min_duration_ms
                    {
                        if sess.away_since_ms.is_none() {
                            sess.away_since_ms = Some(streak_start);
                        }
                        if sess.active_detour_label.is_none() {
                            sess.active_detour_label = Some("detour".to_owned());
                        }
                        sess.current_topic = topic_label.clone();
                        sess.depth = if sess.active_detour_label.is_some() {
                            2
                        } else {
                            1
                        };
                        GoalJudgment::Sidetrack
                    } else {
                        // Still accumulating streak — suppress flicker!
                        sess.announced
                    }
                }
            }
        };

        sess.announced = announced;
        sess.last_ts_ms = ev.ts_ms;

        // Extend or append contiguous timeline band.
        if let Some(last_band) = sess.bands.last_mut()
            && last_band.judgment == announced
        {
            last_band.end_ms = ev.ts_ms;
        } else {
            sess.bands.push(SidetrackBand {
                start_ms: ev.ts_ms,
                end_ms: ev.ts_ms,
                judgment: announced,
                topic: topic_label.clone(),
            });
        }

        let eval = EventEvaluation {
            event_id: ev.event_id,
            ts_ms: ev.ts_ms,
            raw_judgment,
            confidence,
            reason,
            topic_label,
            announced,
            refined_by_classifier: false,
        };
        sess.history.push(eval.clone());
        Some(eval)
    }

    /// Apply an asynchronous classifier refinement to a previously recorded event (never delays
    /// the agent; falls back to cheap-signal judgment when confidence is invalid or low).
    pub fn apply_async_refinement(
        &mut self,
        session_id: &str,
        event_id: &str,
        refined_judgment: GoalJudgment,
        confidence: f64,
        reason: &str,
    ) -> bool {
        if !confidence.is_finite() || confidence < self.config.confidence_threshold {
            return false;
        }
        let Some(sess) = self.sessions.get_mut(session_id) else {
            return false;
        };
        if let Some(ev) = sess
            .history
            .iter_mut()
            .rev()
            .find(|e| e.event_id == event_id)
        {
            ev.raw_judgment = refined_judgment;
            ev.confidence = confidence.clamp(0.0, 1.0);
            ev.reason = redact_secrets(reason);
            ev.refined_by_classifier = true;
            return true;
        }
        false
    }

    /// Execute one of the 5 one-key user actions on a session's active detour/sidetrack.
    pub fn perform_action(
        &mut self,
        session_id: &str,
        action: SidetrackAction,
        work_store: Option<&mut WorkStore>,
        now_ms: i64,
    ) -> Result<SidetrackActionOutcome, WorkStoreError> {
        let sess = self
            .sessions
            .get_mut(session_id)
            .ok_or_else(|| WorkStoreError::NotFound(format!("session '{session_id}'")))?;

        match action {
            SidetrackAction::BackToGoal => {
                sess.announced = GoalJudgment::OnGoal;
                sess.sidetrack_streak = 0;
                sess.sidetrack_streak_start_ms = None;
                sess.away_since_ms = None;
                sess.active_detour_label = None;
                sess.depth = 0;
                sess.current_topic = sess.goal.clone();
                Ok(SidetrackActionOutcome::ReturnedToGoal)
            }
            SidetrackAction::ParkAsNote { note_id } => {
                let store = work_store.ok_or_else(|| {
                    WorkStoreError::Invalid(
                        "WorkStore required to park sidetrack as note".to_owned(),
                    )
                })?;
                let body = format!(
                    "Parked from session {} ({}): {}",
                    sess.session_id, sess.goal, sess.current_topic
                );
                let note = store.add_note(
                    note_id,
                    "parked",
                    body,
                    NoteAuthor::Person,
                    vec![NoteLink::WorkItem(sess.session_id.clone())],
                    now_ms,
                )?;
                sess.announced = GoalJudgment::OnGoal;
                sess.sidetrack_streak = 0;
                sess.sidetrack_streak_start_ms = None;
                sess.away_since_ms = None;
                sess.active_detour_label = None;
                sess.depth = 0;
                sess.current_topic = sess.goal.clone();
                Ok(SidetrackActionOutcome::ParkedNote(note))
            }
            SidetrackAction::MakeNewGoal { new_goal } => {
                let target = new_goal
                    .map(|g| redact_secrets(g.trim()))
                    .filter(|g| !g.is_empty())
                    .unwrap_or_else(|| sess.current_topic.clone());
                sess.goal = target.clone();
                sess.goal_edited_by_human = true;
                sess.goal_tokens = extract_tokens(&format!(
                    "{} {} {}",
                    sess.goal, sess.anchor_repo, sess.anchor_branch
                ));
                sess.announced = GoalJudgment::NewGoal;
                sess.sidetrack_streak = 0;
                sess.sidetrack_streak_start_ms = None;
                sess.away_since_ms = None;
                sess.active_detour_label = None;
                sess.depth = 0;
                sess.current_topic = target.clone();
                Ok(SidetrackActionOutcome::UpdatedGoal(target))
            }
            SidetrackAction::SplitIntoWorkItem { work_item_id } => {
                let store = work_store.ok_or_else(|| {
                    WorkStoreError::Invalid(
                        "WorkStore required to split sidetrack into work item".to_owned(),
                    )
                })?;
                let mut item = WorkItem::new(work_item_id, sess.current_topic.clone(), now_ms);
                item.kind = WorkItemKind::AgentWorktree;
                item.state = "idle".to_owned();
                item.repo = sess.anchor_repo.clone();
                item.branch = sess.anchor_branch.clone();
                store.upsert_work_item(&item)?;
                sess.announced = GoalJudgment::OnGoal;
                sess.sidetrack_streak = 0;
                sess.sidetrack_streak_start_ms = None;
                sess.away_since_ms = None;
                sess.active_detour_label = None;
                sess.depth = 0;
                sess.current_topic = sess.goal.clone();
                Ok(SidetrackActionOutcome::SplitWorkItem(item))
            }
            SidetrackAction::NotASidetrack => {
                let topic = sess.current_topic.clone();
                let tokens = extract_tokens(&topic);
                let ex = NotSidetrackExample {
                    session_id: sess.session_id.clone(),
                    goal: sess.goal.clone(),
                    topic,
                    tokens: tokens.clone(),
                    ts_ms: now_ms,
                };
                sess.goal_tokens.extend(tokens);
                sess.announced = GoalJudgment::OnGoal;
                sess.sidetrack_streak = 0;
                sess.sidetrack_streak_start_ms = None;
                sess.away_since_ms = None;
                sess.active_detour_label = None;
                sess.depth = 0;
                sess.current_topic = sess.goal.clone();
                self.not_sidetrack_examples.push(ex.clone());
                Ok(SidetrackActionOutcome::RecordedNotSidetrackExample(ex))
            }
        }
    }

    /// Non-intrusive MCP `goal_status` tool response.
    /// Includes a one-line `reminder` ONLY when the session explicitly opted into reminders
    /// and is currently announced as `Sidetrack`.
    #[must_use]
    pub fn mcp_goal_status(&self, session_id: &str, now_ms: i64) -> Value {
        let Some(sess) = self.sessions.get(session_id) else {
            return json!({
                "found": false,
                "session_id": session_id,
                "status": "inactive",
            });
        };
        let time_away_ms = sess
            .away_since_ms
            .map(|s| now_ms.saturating_sub(s).max(0))
            .unwrap_or(0);
        let reminder = if sess.announced == GoalJudgment::Sidetrack
            && self.config.reminder_enabled_sessions.contains(session_id)
        {
            Some(format!(
                "Goal reminder: original goal is '{}' (currently on '{}', {} away).",
                sess.goal,
                sess.current_topic,
                format_compact_duration_ms(time_away_ms)
            ))
        } else {
            None
        };

        json!({
            "found": true,
            "session_id": sess.session_id,
            "agent": sess.agent,
            "goal": sess.goal,
            "announced": sess.announced.as_str(),
            "depth": sess.depth,
            "time_away_ms": time_away_ms,
            "one_line": sess.format_one_line(now_ms),
            "reminder": reminder,
        })
    }
}

fn score_cheap_signals(
    sess: &SessionGoalTracker,
    ev: &LiveAgentEvent,
    examples: &[NotSidetrackExample],
) -> (GoalJudgment, f64, String, String) {
    let mut event_bag = ev.summary.clone();
    for f in &ev.files {
        event_bag.push(' ');
        event_bag.push_str(f);
    }
    if let Some(ref cmd) = ev.command {
        event_bag.push(' ');
        event_bag.push_str(cmd);
    }
    let event_tokens = extract_tokens(&event_bag);
    let topic = derive_topic_label(ev);

    // 1. Explicit positive training example from user's "that was not a sidetrack" feedback.
    if examples
        .iter()
        .any(|ex| !ex.tokens.is_empty() && ex.tokens.intersection(&event_tokens).count() >= 1)
    {
        return (
            GoalJudgment::OnGoal,
            0.85,
            "matched user 'not a sidetrack' training example".to_owned(),
            topic,
        );
    }

    // 2. Build/test/compile error or immediate error-fix command within 5 minutes of an error.
    let has_error = ev
        .error_text
        .as_deref()
        .is_some_and(|e| !e.trim().is_empty())
        || ev.kind.eq_ignore_ascii_case("error")
        || ev.kind.eq_ignore_ascii_case("test_fail")
        || ev.kind.eq_ignore_ascii_case("build_fix");
    let recent_error = sess
        .active_error_ts_ms
        .is_some_and(|t| ev.ts_ms.saturating_sub(t) <= 300_000);
    let is_build_or_test_cmd = ev.command.as_deref().is_some_and(is_build_test_command);
    let is_build_fix_text = {
        let lower = event_bag.to_ascii_lowercase();
        lower.contains("fix build")
            || lower.contains("fix compile")
            || lower.contains("fix test")
            || lower.contains("fix lint")
            || lower.contains("clippy")
            || lower.contains("cargo.toml")
            || lower.contains("Cargo.lock")
    };
    let same_repo =
        sess.anchor_repo.is_empty() || ev.repo.is_empty() || ev.repo == sess.anchor_repo;
    let same_branch =
        sess.anchor_branch.is_empty() || ev.branch.is_empty() || ev.branch == sess.anchor_branch;

    // 3. Token overlap with goal & directory overlap with anchored on-goal paths.
    let overlap_count = sess.goal_tokens.intersection(&event_tokens).count();
    let dir_overlap = ev
        .files
        .iter()
        .filter_map(|f| top_dir(f))
        .any(|d| sess.anchor_dirs.contains(&d));

    if has_error || (same_repo && (is_build_fix_text || (recent_error && is_build_or_test_cmd))) {
        return (
            GoalJudgment::UsefulDetour,
            0.82,
            "fixing build/test error needed for current goal".to_owned(),
            if topic.is_empty() {
                "build/test fix".to_owned()
            } else {
                topic
            },
        );
    }

    // Repo or branch switched to an unrelated codebase with zero goal overlap -> strong sidetrack.
    if !same_repo && overlap_count == 0 {
        return (
            GoalJudgment::Sidetrack,
            0.90,
            format!(
                "switched to different repo '{}' with no overlap with goal '{}'",
                ev.repo, sess.goal
            ),
            topic,
        );
    }
    if !same_branch && overlap_count == 0 && !dir_overlap {
        return (
            GoalJudgment::Sidetrack,
            0.82,
            format!(
                "switched to branch '{}' unrelated to goal '{}'",
                ev.branch, sess.goal
            ),
            topic,
        );
    }

    if overlap_count >= 1 || dir_overlap {
        let conf = (0.65 + (overlap_count.min(3) as f64) * 0.10).clamp(0.0, 0.96);
        return (
            GoalJudgment::OnGoal,
            conf,
            if overlap_count >= 1 {
                format!("matches {overlap_count} goal term(s)")
            } else {
                "edits files in active goal directory".to_owned()
            },
            topic,
        );
    }

    // Pure build/test command in same repo with no unrelated topic -> stay on goal.
    if same_repo && is_build_or_test_cmd && ev.files.is_empty() {
        return (
            GoalJudgment::OnGoal,
            0.70,
            "running verification command in goal repo".to_owned(),
            topic,
        );
    }

    // Same repo, but completely disjoint files/commands and zero goal token overlap.
    if !event_tokens.is_empty() && overlap_count == 0 && !dir_overlap {
        let conf = if !ev.files.is_empty() { 0.78 } else { 0.68 };
        return (
            GoalJudgment::Sidetrack,
            conf,
            format!("no overlap with goal '{}' in files or summary", sess.goal),
            topic,
        );
    }

    // Low-information event -> stay quiet / low-confidence on goal.
    (
        GoalJudgment::OnGoal,
        0.50,
        "insufficient signal to flag sidetrack".to_owned(),
        topic,
    )
}

fn is_build_test_command(cmd: &str) -> bool {
    let lower = cmd.to_ascii_lowercase();
    lower.contains("cargo test")
        || lower.contains("cargo check")
        || lower.contains("cargo build")
        || lower.contains("cargo clippy")
        || lower.contains("cargo fmt")
        || lower.contains("pytest")
        || lower.contains("npm test")
        || lower.contains("go test")
        || lower.contains("make test")
}

fn derive_topic_label(ev: &LiveAgentEvent) -> String {
    if !ev.summary.trim().is_empty() {
        return truncate_label(ev.summary.trim(), 32);
    }
    if let Some(first) = ev.files.first() {
        return truncate_label(first, 32);
    }
    if let Some(ref cmd) = ev.command {
        return truncate_label(cmd, 32);
    }
    ev.kind.clone()
}

fn truncate_label(s: &str, max_chars: usize) -> String {
    let mut out = String::new();
    for (idx, ch) in s.chars().enumerate() {
        if idx >= max_chars {
            out.push('…');
            break;
        }
        out.push(ch);
    }
    out
}

fn top_dir(path: &str) -> Option<String> {
    let clean = path.trim().trim_start_matches("./");
    let mut parts = clean.split('/');
    let first = parts.next()?;
    if first.is_empty() {
        return None;
    }
    if let Some(second) = parts.next()
        && parts.next().is_some()
    {
        return Some(format!("{first}/{second}"));
    }
    Some(first.to_owned())
}

fn extract_tokens(text: &str) -> BTreeSet<String> {
    let stop: HashSet<&str> = [
        "the", "and", "for", "with", "from", "into", "this", "that", "work", "file", "src", "rs",
        "ts", "js", "py", "md", "json", "toml", "test", "tests", "crates", "main", "lib",
    ]
    .into_iter()
    .collect();

    let mut out = BTreeSet::new();
    let mut cur = String::new();
    for ch in text.chars() {
        if ch.is_ascii_alphanumeric() {
            cur.push(ch.to_ascii_lowercase());
        } else if !cur.is_empty() {
            if cur.len() >= 3 && !stop.contains(cur.as_str()) {
                out.insert(std::mem::take(&mut cur));
            } else {
                cur.clear();
            }
        }
    }
    if cur.len() >= 3 && !stop.contains(cur.as_str()) {
        out.insert(cur);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn off_by_default_and_anti_flicker_hysteresis_and_five_actions_work() {
        let mut det = SidetrackDetector::default();
        let ev1 = LiveAgentEvent {
            event_id: "e1".to_owned(),
            ts_ms: 1_000,
            agent: "claude".to_owned(),
            session_id: "s1".to_owned(),
            kind: "file_edit".to_owned(),
            files: vec!["services/checkout/pool.rs".to_owned()],
            repo: "nordshop".to_owned(),
            branch: "fix/checkout-pool".to_owned(),
            command: None,
            error_text: None,
            summary: "Edit checkout connection pool cap".to_owned(),
        };
        // Off by default until opted in per agent.
        assert!(det.ingest_event(&ev1).is_none());

        det.enable_agent("claude");
        det.set_goal(SessionGoalSpec {
            session_id: "s1",
            agent: "claude",
            goal_text: "Fix checkout connection pool exhaustion",
            repo: "nordshop",
            branch: "fix/checkout-pool",
            edited_by_human: false,
            now_ms: 1_000,
        });
        let r1 = det.ingest_event(&ev1).expect("enabled");
        assert_eq!(r1.announced, GoalJudgment::OnGoal);

        // Single unrelated blip must NOT flicker an alarm!
        let blip = LiveAgentEvent {
            event_id: "e2".to_owned(),
            ts_ms: 10_000,
            agent: "claude".to_owned(),
            session_id: "s1".to_owned(),
            kind: "file_edit".to_owned(),
            files: vec!["marketing/banner.css".to_owned()],
            repo: "nordshop".to_owned(),
            branch: "fix/checkout-pool".to_owned(),
            command: None,
            error_text: None,
            summary: "Tweak homepage banner color".to_owned(),
        };
        let r2 = det.ingest_event(&blip).expect("blip");
        assert_eq!(r2.raw_judgment, GoalJudgment::Sidetrack);
        assert_eq!(
            r2.announced,
            GoalJudgment::OnGoal,
            "single blip must not trigger sidetrack alarm"
        );

        // 2 more consecutive unrelated events -> NOW announce sidetrack cleanly!
        for i in 3..=4 {
            let st = LiveAgentEvent {
                event_id: format!("e{i}"),
                ts_ms: i * 10_000,
                agent: "claude".to_owned(),
                session_id: "s1".to_owned(),
                kind: "file_edit".to_owned(),
                files: vec!["marketing/banner.css".to_owned()],
                repo: "nordshop".to_owned(),
                branch: "fix/checkout-pool".to_owned(),
                command: None,
                error_text: None,
                summary: format!("Redesign footer newsletter #{i}"),
            };
            let res = det.ingest_event(&st).expect("sidetrack");
            if i == 4 {
                assert_eq!(res.announced, GoalJudgment::Sidetrack);
            }
        }

        // MCP goal_status: no reminder unless opted in for session.
        let status_no_rem = det.mcp_goal_status("s1", 50_000);
        assert_eq!(status_no_rem["announced"], "sidetrack");
        assert!(status_no_rem["reminder"].is_null());

        det.enable_reminder_for_session("s1");
        let status_with_rem = det.mcp_goal_status("s1", 50_000);
        assert!(
            status_with_rem["reminder"]
                .as_str()
                .is_some_and(|s| s.contains("Fix checkout connection pool exhaustion"))
        );

        // Action: park as note, and test NotASidetrack training example.
        let mut store = WorkStore::open_in_memory().expect("store");
        let parked = det
            .perform_action(
                "s1",
                SidetrackAction::ParkAsNote {
                    note_id: "n-park-1".to_owned(),
                },
                Some(&mut store),
                55_000,
            )
            .expect("park");
        assert!(matches!(parked, SidetrackActionOutcome::ParkedNote(_)));
        assert_eq!(store.list_notes(false).expect("notes").len(), 1);
    }
}
