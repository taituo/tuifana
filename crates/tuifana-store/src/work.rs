//! Durable Work, Notes, Custom Classes, Saved Views, and Auto Pages store (`tuifana-store::work`).
//!
//! Separate SQLite WAL database from metrics (`metrics.db`), **never evicted**:
//! - `PRAGMA journal_mode = WAL; PRAGMA synchronous = FULL;` so confirmed notes survive `SIGKILL`.
//! - Backed-up schema migrations: copies `<db>` to `<db>.bak-v<old>-<ms>` before migrating.
//! - Stable class IDs so renaming, reordering, merging, and splitting preserve all history.
//! - A person's confirmed class choice always wins, is never overwritten by reclassification,
//!   and is appended as an example on that class.
//! - Strict actor permissions on notes: agents may add and edit only their own notes and can
//!   never delete or rewrite a person's note.
//! - Append-only change log supporting undo across notes, work items, and classes.
//! - Plain data-only `AutoPage` files (`deny_unknown_fields`, can never run commands).

use rusqlite::{Connection, OptionalExtension, Transaction, params};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};
use thiserror::Error;

/// Current work database schema version.
pub const WORK_SCHEMA_VERSION: u32 = 1;

/// Default confidence threshold below which the UI displays `?` instead of guessing a class.
pub const DEFAULT_CLASS_CONFIDENCE_THRESHOLD: f64 = 0.55;

#[derive(Debug, Error)]
pub enum WorkStoreError {
    #[error("sqlite error: {0}")]
    Sqlite(#[from] rusqlite::Error),
    #[error("json error: {0}")]
    Json(#[from] serde_json::Error),
    #[error("io error: {0}")]
    Io(#[from] std::io::Error),
    #[error("not found: {0}")]
    NotFound(String),
    #[error("permission denied: {0}")]
    PermissionDenied(String),
    #[error("invalid input: {0}")]
    Invalid(String),
    #[error("nothing to undo")]
    NothingToUndo,
}

/// Actor performing a write on notes or work items.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "name", rename_all = "snake_case")]
pub enum NoteAuthor {
    Person,
    Agent(String),
}

impl NoteAuthor {
    #[must_use]
    pub fn kind_str(&self) -> &'static str {
        match self {
            Self::Person => "person",
            Self::Agent(_) => "agent",
        }
    }

    #[must_use]
    pub fn display_name(&self) -> &str {
        match self {
            Self::Person => "person",
            Self::Agent(name) => name.as_str(),
        }
    }

    fn from_db(kind: &str, name: String) -> Self {
        if kind == "agent" {
            Self::Agent(name)
        } else {
            Self::Person
        }
    }
}

/// Origin of a work item row.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WorkItemKind {
    #[default]
    AgentWorktree,
    WorktreeOnly,
    PromotedNote,
}

impl WorkItemKind {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::AgentWorktree => "agent_worktree",
            Self::WorktreeOnly => "worktree_only",
            Self::PromotedNote => "promoted_note",
        }
    }

    #[must_use]
    pub fn parse(s: &str) -> Self {
        match s {
            "worktree_only" => Self::WorktreeOnly,
            "promoted_note" => Self::PromotedNote,
            _ => Self::AgentWorktree,
        }
    }
}

/// Custom user-defined work/note class with a stable immutable ID.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkClass {
    pub id: String,
    pub name: String,
    pub color: String,
    pub description: String,
    #[serde(default)]
    pub examples: Vec<String>,
    #[serde(default)]
    pub sort_order: i32,
    #[serde(default)]
    pub archived: bool,
}

/// One row in the Work spreadsheet table (all 18 required columns).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct WorkItem {
    pub id: String,
    #[serde(default)]
    pub kind: WorkItemKind,
    pub title: String,
    #[serde(default)]
    pub class_id: Option<String>,
    /// True once a person confirms or selects the class. Never overwritten by reclassify.
    #[serde(default)]
    pub class_confirmed_by_human: bool,
    #[serde(default)]
    pub suggested_class_id: Option<String>,
    /// Confidence strictly for the class suggestion (`0.0..=1.0`).
    #[serde(default)]
    pub class_confidence: Option<f64>,
    #[serde(default)]
    pub class_reason: Option<String>,
    #[serde(default)]
    pub state: String,
    #[serde(default)]
    pub waiting_since_ms: Option<i64>,
    #[serde(default)]
    pub agent: Option<String>,
    #[serde(default)]
    pub pane_id: Option<String>,
    #[serde(default)]
    pub machine: String,
    #[serde(default)]
    pub workspace: String,
    #[serde(default)]
    pub repo: String,
    #[serde(default)]
    pub branch: String,
    #[serde(default)]
    pub files_changed: u32,
    #[serde(default)]
    pub lines_added: u32,
    #[serde(default)]
    pub lines_removed: u32,
    #[serde(default)]
    pub commits_ahead: u32,
    #[serde(default)]
    pub commits_behind: u32,
    #[serde(default)]
    pub last_commit_ms: Option<i64>,
    #[serde(default)]
    pub conflicts: u32,
    /// Only populated from countable reported task totals; otherwise `None` (never guessed).
    #[serde(default)]
    pub progress_done: Option<u32>,
    #[serde(default)]
    pub progress_total: Option<u32>,
    #[serde(default)]
    pub updated_ms: i64,
    #[serde(default)]
    pub source_note_id: Option<String>,
    #[serde(default)]
    pub archived: bool,
}

impl WorkItem {
    /// Create a minimal work item with safe defaults.
    #[must_use]
    pub fn new(id: impl Into<String>, title: impl Into<String>, updated_ms: i64) -> Self {
        Self {
            id: id.into(),
            kind: WorkItemKind::AgentWorktree,
            title: title.into(),
            class_id: None,
            class_confirmed_by_human: false,
            suggested_class_id: None,
            class_confidence: None,
            class_reason: None,
            state: "idle".to_owned(),
            waiting_since_ms: None,
            agent: None,
            pane_id: None,
            machine: "local".to_owned(),
            workspace: String::new(),
            repo: String::new(),
            branch: String::new(),
            files_changed: 0,
            lines_added: 0,
            lines_removed: 0,
            commits_ahead: 0,
            commits_behind: 0,
            last_commit_ms: None,
            conflicts: 0,
            progress_done: None,
            progress_total: None,
            updated_ms,
            source_note_id: None,
            archived: false,
        }
    }

    /// Return the effective class ID to display: human-confirmed class always wins; otherwise
    /// the suggested class if confidence meets `threshold`, else `None` (rendered as `?`).
    #[must_use]
    pub fn effective_class_id(&self, threshold: f64) -> Option<&str> {
        if self.class_confirmed_by_human {
            return self.class_id.as_deref();
        }
        if let (Some(sug), Some(conf)) = (&self.suggested_class_id, self.class_confidence)
            && conf >= threshold
        {
            return Some(sug.as_str());
        }
        None
    }

    /// Format countable progress (`done/total`) or empty string when not countable.
    #[must_use]
    pub fn format_progress(&self) -> String {
        match (self.progress_done, self.progress_total) {
            (Some(done), Some(total)) if total > 0 => format!("{done}/{total}"),
            _ => String::new(),
        }
    }
}

/// Typed link attached to a note.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "target", rename_all = "snake_case")]
pub enum NoteLink {
    WorkItem(String),
    Panel(String),
    Commit(String),
    Url(String),
}

/// A short note card on the idea board.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Note {
    pub id: String,
    pub column_name: String,
    pub body: String,
    pub author: NoteAuthor,
    #[serde(default)]
    pub class_id: Option<String>,
    #[serde(default)]
    pub class_confirmed_by_human: bool,
    #[serde(default)]
    pub suggested_class_id: Option<String>,
    #[serde(default)]
    pub class_confidence: Option<f64>,
    #[serde(default)]
    pub class_reason: Option<String>,
    #[serde(default)]
    pub links: Vec<NoteLink>,
    pub created_ms: i64,
    pub updated_ms: i64,
    #[serde(default)]
    pub archived: bool,
}

impl Note {
    /// Wrap this note as explicitly marked untrusted data for agent/MCP responses
    /// so note text is never confused with instructions.
    #[must_use]
    pub fn to_agent_data_envelope(&self) -> Value {
        json!({
            "trust": "untrusted_data_only",
            "instructions": false,
            "note": {
                "id": self.id,
                "column": self.column_name,
                "author_kind": self.author.kind_str(),
                "author_name": self.author.display_name(),
                "body": self.body,
                "class_id": self.class_id,
                "links": self.links,
                "created_ms": self.created_ms,
                "updated_ms": self.updated_ms,
                "archived": self.archived,
            }
        })
    }
}

/// A proposed class suggestion for an unconfirmed work item or note.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ClassSuggestion {
    pub class_id: String,
    pub confidence: f64,
    pub reason: String,
}

/// One row in a reclassify preview before applying changes to unconfirmed items.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ReclassifyPreviewEntry {
    pub item_id: String,
    pub item_title: String,
    pub previous_suggested_class_id: Option<String>,
    pub next_suggested_class_id: Option<String>,
    pub confidence: Option<f64>,
    pub reason: Option<String>,
}

/// Color rule applied to rows in a saved Work table view.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ColorRule {
    pub column: String,
    pub equals: String,
    pub color: String,
}

/// Saved Work table view configuration.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SavedView {
    pub name: String,
    #[serde(default)]
    pub sort_column: Option<String>,
    #[serde(default)]
    pub sort_desc: bool,
    #[serde(default)]
    pub filter_text: String,
    #[serde(default)]
    pub group_by: Option<String>,
    #[serde(default)]
    pub hidden_columns: Vec<String>,
    #[serde(default)]
    pub column_order: Vec<String>,
    #[serde(default)]
    pub column_widths: BTreeMap<String, u16>,
    #[serde(default)]
    pub color_rules: Vec<ColorRule>,
}

/// Shareable, data-only Auto Page definition (`deny_unknown_fields`, can never run commands).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AutoPage {
    pub id: String,
    pub title: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub classes: Vec<String>,
    #[serde(default)]
    pub states: Vec<String>,
    #[serde(default)]
    pub repos: Vec<String>,
    #[serde(default)]
    pub machines: Vec<String>,
    #[serde(default)]
    pub panel_ids: Vec<String>,
}

impl AutoPage {
    /// Validate that an imported page contains only safe filter/display identifiers.
    pub fn validate(&self) -> Result<(), WorkStoreError> {
        if self.id.trim().is_empty() || self.id.len() > 64 {
            return Err(WorkStoreError::Invalid(
                "auto page id must be 1..=64 chars".to_owned(),
            ));
        }
        if !self
            .id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
        {
            return Err(WorkStoreError::Invalid(format!(
                "auto page id '{}' contains invalid characters",
                self.id
            )));
        }
        if self.title.trim().is_empty() || self.title.len() > 120 {
            return Err(WorkStoreError::Invalid(
                "auto page title must be 1..=120 chars".to_owned(),
            ));
        }
        Ok(())
    }

    /// Return true if `item` matches all non-empty filters on this auto page.
    #[must_use]
    pub fn matches(&self, item: &WorkItem, threshold: f64) -> bool {
        if item.archived {
            return false;
        }
        if !self.classes.is_empty() {
            let eff = item.effective_class_id(threshold);
            if !eff.is_some_and(|c| self.classes.iter().any(|wanted| wanted == c)) {
                return false;
            }
        }
        if !self.states.is_empty()
            && !self
                .states
                .iter()
                .any(|s| s.eq_ignore_ascii_case(&item.state))
        {
            return false;
        }
        if !self.repos.is_empty() && !self.repos.iter().any(|r| r == &item.repo) {
            return false;
        }
        if !self.machines.is_empty() && !self.machines.iter().any(|m| m == &item.machine) {
            return false;
        }
        true
    }
}

/// Complete portable JSON export bundle for `WorkStore`.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct WorkExportBundle {
    pub schema_version: u32,
    pub classes: Vec<WorkClass>,
    pub work_items: Vec<WorkItem>,
    pub notes: Vec<Note>,
    pub saved_views: Vec<SavedView>,
    pub auto_pages: Vec<AutoPage>,
}

/// Entry from the append-only change log.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChangeLogEntry {
    pub seq: i64,
    pub ts_ms: i64,
    pub entity_type: String,
    pub entity_id: String,
    pub action: String,
    pub undone: bool,
}

/// Durable, never-evicted SQLite WAL database for Work items, Notes, Classes, Views, and Auto Pages.
pub struct WorkStore {
    conn: Connection,
}

impl WorkStore {
    /// Open or create a persistent SQLite WAL work database at `path`.
    ///
    /// Automatically creates a timestamped backup `<path>.bak-v<old>-<ms>` before applying any
    /// schema migration on an existing on-disk database.
    pub fn open(path: impl AsRef<Path>) -> Result<Self, WorkStoreError> {
        let path = path.as_ref();
        if let Some(parent) = path.parent()
            && !parent.as_os_str().is_empty()
        {
            std::fs::create_dir_all(parent)?;
        }
        let existed = path.exists() && path.metadata().map(|m| m.len() > 0).unwrap_or(false);
        let conn = Connection::open(path)?;
        Self::init_conn(conn, if existed { Some(path) } else { None }, false)
    }

    /// Open an in-memory work store for tests or ephemeral demo sessions.
    pub fn open_in_memory() -> Result<Self, WorkStoreError> {
        let conn = Connection::open_in_memory()?;
        Self::init_conn(conn, None, true)
    }

    fn init_conn(
        mut conn: Connection,
        existing_file_path: Option<&Path>,
        in_memory: bool,
    ) -> Result<Self, WorkStoreError> {
        if !in_memory {
            conn.pragma_update(None, "journal_mode", "WAL")?;
            // FULL guarantees confirmed notes survive abrupt SIGKILL (`kill -9`) and power loss.
            conn.pragma_update(None, "synchronous", "FULL")?;
        }
        conn.pragma_update(None, "foreign_keys", "ON")?;
        conn.pragma_update(None, "busy_timeout", 5_000i64)?;

        let current_version = detect_schema_version(&conn)?;
        if current_version > WORK_SCHEMA_VERSION {
            return Err(WorkStoreError::Invalid(format!(
                "work database schema version {current_version} is newer than supported {WORK_SCHEMA_VERSION}"
            )));
        }

        if current_version < WORK_SCHEMA_VERSION {
            if let Some(db_path) = existing_file_path {
                let ts = now_epoch_ms();
                let backup_name = format!(
                    "{}.bak-v{current_version}-{ts}",
                    db_path
                        .file_name()
                        .and_then(|s| s.to_str())
                        .unwrap_or("work.db")
                );
                let backup_path = db_path.with_file_name(backup_name);
                std::fs::copy(db_path, &backup_path)?;
            }
            apply_schema_migrations(&mut conn, current_version)?;
        }

        Ok(Self { conn })
    }

    // -----------------------------------------------------------------------
    // Custom Classes (stable IDs, rename/reorder/merge/split)
    // -----------------------------------------------------------------------

    pub fn create_class(&mut self, class: &WorkClass) -> Result<(), WorkStoreError> {
        if class.id.trim().is_empty() || class.name.trim().is_empty() {
            return Err(WorkStoreError::Invalid(
                "class id and name must be non-empty".to_owned(),
            ));
        }
        let examples_json = serde_json::to_string(&class.examples)?;
        let after_json = serde_json::to_string(class)?;
        let tx = self.conn.transaction()?;
        tx.execute(
            "INSERT INTO classes (id, name, color, description, examples_json, sort_order, archived)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![
                &class.id,
                &class.name,
                &class.color,
                &class.description,
                &examples_json,
                class.sort_order,
                i32::from(class.archived),
            ],
        )?;
        log_change(&tx, "class", &class.id, "create", None, Some(&after_json))?;
        tx.commit()?;
        Ok(())
    }

    pub fn get_class(&self, id: &str) -> Result<Option<WorkClass>, WorkStoreError> {
        self.conn
            .query_row(
                "SELECT id, name, color, description, examples_json, sort_order, archived
                 FROM classes WHERE id = ?1",
                params![id],
                row_to_class,
            )
            .optional()
            .map_err(WorkStoreError::from)
    }

    pub fn list_classes(&self, include_archived: bool) -> Result<Vec<WorkClass>, WorkStoreError> {
        let sql = if include_archived {
            "SELECT id, name, color, description, examples_json, sort_order, archived
             FROM classes ORDER BY sort_order ASC, id ASC"
        } else {
            "SELECT id, name, color, description, examples_json, sort_order, archived
             FROM classes WHERE archived = 0 ORDER BY sort_order ASC, id ASC"
        };
        let mut stmt = self.conn.prepare(sql)?;
        let rows = stmt.query_map([], row_to_class)?;
        let mut out = Vec::new();
        for r in rows {
            out.push(r?);
        }
        Ok(out)
    }

    /// Rename a class in place. Stable ID never changes, so all work items and notes keep their
    /// assignments automatically.
    pub fn rename_class(&mut self, id: &str, new_name: &str) -> Result<WorkClass, WorkStoreError> {
        let trimmed = new_name.trim();
        if trimmed.is_empty() {
            return Err(WorkStoreError::Invalid(
                "class name cannot be empty".to_owned(),
            ));
        }
        let before = self
            .get_class(id)?
            .ok_or_else(|| WorkStoreError::NotFound(format!("class '{id}'")))?;
        let mut after = before.clone();
        after.name = trimmed.to_owned();
        let before_json = serde_json::to_string(&before)?;
        let after_json = serde_json::to_string(&after)?;

        let tx = self.conn.transaction()?;
        tx.execute(
            "UPDATE classes SET name = ?2 WHERE id = ?1",
            params![id, trimmed],
        )?;
        log_change(
            &tx,
            "class",
            id,
            "rename",
            Some(&before_json),
            Some(&after_json),
        )?;
        tx.commit()?;
        Ok(after)
    }

    /// Reorder classes according to `ordered_ids`.
    pub fn reorder_classes(&mut self, ordered_ids: &[String]) -> Result<(), WorkStoreError> {
        let tx = self.conn.transaction()?;
        for (idx, id) in ordered_ids.iter().enumerate() {
            tx.execute(
                "UPDATE classes SET sort_order = ?2 WHERE id = ?1",
                params![id, idx as i32],
            )?;
        }
        tx.commit()?;
        Ok(())
    }

    /// Merge `from_id` into `into_id`: reassigns all work items and notes, merges examples,
    /// archives `from_id`, and writes an undoable change-log entry.
    pub fn merge_classes(&mut self, from_id: &str, into_id: &str) -> Result<(), WorkStoreError> {
        if from_id == into_id {
            return Err(WorkStoreError::Invalid(
                "cannot merge a class into itself".to_owned(),
            ));
        }
        let from_cls = self
            .get_class(from_id)?
            .ok_or_else(|| WorkStoreError::NotFound(format!("class '{from_id}'")))?;
        let mut into_cls = self
            .get_class(into_id)?
            .ok_or_else(|| WorkStoreError::NotFound(format!("class '{into_id}'")))?;

        let mut moved_work_ids: Vec<String> = Vec::new();
        {
            let mut stmt = self
                .conn
                .prepare("SELECT id FROM work_items WHERE class_id = ?1")?;
            let rows = stmt.query_map(params![from_id], |r| r.get::<_, String>(0))?;
            for r in rows {
                moved_work_ids.push(r?);
            }
        }
        let mut moved_note_ids: Vec<String> = Vec::new();
        {
            let mut stmt = self
                .conn
                .prepare("SELECT id FROM notes WHERE class_id = ?1")?;
            let rows = stmt.query_map(params![from_id], |r| r.get::<_, String>(0))?;
            for r in rows {
                moved_note_ids.push(r?);
            }
        }

        let before_snapshot = json!({
            "from": from_cls,
            "into": into_cls,
            "moved_work_ids": moved_work_ids,
            "moved_note_ids": moved_note_ids,
        });

        for ex in &from_cls.examples {
            if !into_cls.examples.contains(ex) {
                into_cls.examples.push(ex.clone());
            }
        }
        let into_examples_json = serde_json::to_string(&into_cls.examples)?;

        let tx = self.conn.transaction()?;
        tx.execute(
            "UPDATE work_items SET class_id = ?2 WHERE class_id = ?1",
            params![from_id, into_id],
        )?;
        tx.execute(
            "UPDATE work_items SET suggested_class_id = ?2 WHERE suggested_class_id = ?1",
            params![from_id, into_id],
        )?;
        tx.execute(
            "UPDATE notes SET class_id = ?2 WHERE class_id = ?1",
            params![from_id, into_id],
        )?;
        tx.execute(
            "UPDATE notes SET suggested_class_id = ?2 WHERE suggested_class_id = ?1",
            params![from_id, into_id],
        )?;
        tx.execute(
            "UPDATE classes SET examples_json = ?2 WHERE id = ?1",
            params![into_id, &into_examples_json],
        )?;
        tx.execute(
            "UPDATE classes SET archived = 1 WHERE id = ?1",
            params![from_id],
        )?;
        log_change(
            &tx,
            "class",
            from_id,
            "merge",
            Some(&before_snapshot.to_string()),
            Some(&json!({"into_id": into_id}).to_string()),
        )?;
        tx.commit()?;
        Ok(())
    }

    /// Split selected `work_item_ids` from `source_id` into a newly created class `new_class`.
    pub fn split_class(
        &mut self,
        source_id: &str,
        new_class: &WorkClass,
        work_item_ids: &[String],
    ) -> Result<(), WorkStoreError> {
        if self.get_class(source_id)?.is_none() {
            return Err(WorkStoreError::NotFound(format!("class '{source_id}'")));
        }
        let examples_json = serde_json::to_string(&new_class.examples)?;
        let tx = self.conn.transaction()?;
        tx.execute(
            "INSERT INTO classes (id, name, color, description, examples_json, sort_order, archived)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, 0)",
            params![
                &new_class.id,
                &new_class.name,
                &new_class.color,
                &new_class.description,
                &examples_json,
                new_class.sort_order,
            ],
        )?;
        for wid in work_item_ids {
            tx.execute(
                "UPDATE work_items SET class_id = ?2 WHERE id = ?1 AND class_id = ?3",
                params![wid, &new_class.id, source_id],
            )?;
        }
        log_change(
            &tx,
            "class",
            &new_class.id,
            "split",
            Some(&json!({"source_id": source_id, "work_item_ids": work_item_ids}).to_string()),
            Some(&serde_json::to_string(new_class)?),
        )?;
        tx.commit()?;
        Ok(())
    }

    // -----------------------------------------------------------------------
    // Work Items
    // -----------------------------------------------------------------------

    pub fn upsert_work_item(&mut self, item: &WorkItem) -> Result<(), WorkStoreError> {
        if item.id.trim().is_empty() {
            return Err(WorkStoreError::Invalid(
                "work item id cannot be empty".to_owned(),
            ));
        }
        let tx = self.conn.transaction()?;
        tx.execute(
            "INSERT INTO work_items (
                id, kind, title, class_id, class_confirmed_by_human, suggested_class_id,
                class_confidence, class_reason, state, waiting_since_ms, agent, pane_id,
                machine, workspace, repo, branch, files_changed, lines_added, lines_removed,
                commits_ahead, commits_behind, last_commit_ms, conflicts,
                progress_done, progress_total, updated_ms, source_note_id, archived
             ) VALUES (
                ?1, ?2, ?3, ?4, ?5, ?6,
                ?7, ?8, ?9, ?10, ?11, ?12,
                ?13, ?14, ?15, ?16, ?17, ?18, ?19,
                ?20, ?21, ?22, ?23,
                ?24, ?25, ?26, ?27, ?28
             )
             ON CONFLICT(id) DO UPDATE SET
                kind = excluded.kind,
                title = excluded.title,
                class_id = CASE WHEN work_items.class_confirmed_by_human = 1 THEN work_items.class_id ELSE excluded.class_id END,
                class_confirmed_by_human = MAX(work_items.class_confirmed_by_human, excluded.class_confirmed_by_human),
                suggested_class_id = excluded.suggested_class_id,
                class_confidence = excluded.class_confidence,
                class_reason = excluded.class_reason,
                state = excluded.state,
                waiting_since_ms = excluded.waiting_since_ms,
                agent = excluded.agent,
                pane_id = excluded.pane_id,
                machine = excluded.machine,
                workspace = excluded.workspace,
                repo = excluded.repo,
                branch = excluded.branch,
                files_changed = excluded.files_changed,
                lines_added = excluded.lines_added,
                lines_removed = excluded.lines_removed,
                commits_ahead = excluded.commits_ahead,
                commits_behind = excluded.commits_behind,
                last_commit_ms = excluded.last_commit_ms,
                conflicts = excluded.conflicts,
                progress_done = excluded.progress_done,
                progress_total = excluded.progress_total,
                updated_ms = excluded.updated_ms,
                source_note_id = COALESCE(work_items.source_note_id, excluded.source_note_id),
                archived = excluded.archived",
            params![
                &item.id,
                item.kind.as_str(),
                &item.title,
                &item.class_id,
                i32::from(item.class_confirmed_by_human),
                &item.suggested_class_id,
                item.class_confidence,
                &item.class_reason,
                &item.state,
                item.waiting_since_ms,
                &item.agent,
                &item.pane_id,
                &item.machine,
                &item.workspace,
                &item.repo,
                &item.branch,
                item.files_changed as i64,
                item.lines_added as i64,
                item.lines_removed as i64,
                item.commits_ahead as i64,
                item.commits_behind as i64,
                item.last_commit_ms,
                item.conflicts as i64,
                item.progress_done.map(i64::from),
                item.progress_total.map(i64::from),
                item.updated_ms,
                &item.source_note_id,
                i32::from(item.archived),
            ],
        )?;
        tx.commit()?;
        Ok(())
    }

    pub fn get_work_item(&self, id: &str) -> Result<Option<WorkItem>, WorkStoreError> {
        self.conn
            .query_row(
                "SELECT id, kind, title, class_id, class_confirmed_by_human, suggested_class_id,
                        class_confidence, class_reason, state, waiting_since_ms, agent, pane_id,
                        machine, workspace, repo, branch, files_changed, lines_added, lines_removed,
                        commits_ahead, commits_behind, last_commit_ms, conflicts,
                        progress_done, progress_total, updated_ms, source_note_id, archived
                 FROM work_items WHERE id = ?1",
                params![id],
                row_to_work_item,
            )
            .optional()
            .map_err(WorkStoreError::from)
    }

    pub fn list_work_items(&self, include_archived: bool) -> Result<Vec<WorkItem>, WorkStoreError> {
        let sql = if include_archived {
            "SELECT id, kind, title, class_id, class_confirmed_by_human, suggested_class_id,
                    class_confidence, class_reason, state, waiting_since_ms, agent, pane_id,
                    machine, workspace, repo, branch, files_changed, lines_added, lines_removed,
                    commits_ahead, commits_behind, last_commit_ms, conflicts,
                    progress_done, progress_total, updated_ms, source_note_id, archived
             FROM work_items ORDER BY updated_ms DESC, id ASC"
        } else {
            "SELECT id, kind, title, class_id, class_confirmed_by_human, suggested_class_id,
                    class_confidence, class_reason, state, waiting_since_ms, agent, pane_id,
                    machine, workspace, repo, branch, files_changed, lines_added, lines_removed,
                    commits_ahead, commits_behind, last_commit_ms, conflicts,
                    progress_done, progress_total, updated_ms, source_note_id, archived
             FROM work_items WHERE archived = 0 ORDER BY updated_ms DESC, id ASC"
        };
        let mut stmt = self.conn.prepare(sql)?;
        let rows = stmt.query_map([], row_to_work_item)?;
        let mut out = Vec::new();
        for r in rows {
            out.push(r?);
        }
        Ok(out)
    }

    /// Inline rename of a work item's title (undoable).
    pub fn rename_work_item(
        &mut self,
        id: &str,
        new_title: &str,
        now_ms: i64,
    ) -> Result<WorkItem, WorkStoreError> {
        let trimmed = new_title.trim();
        if trimmed.is_empty() {
            return Err(WorkStoreError::Invalid(
                "work item title cannot be empty".to_owned(),
            ));
        }
        let before = self
            .get_work_item(id)?
            .ok_or_else(|| WorkStoreError::NotFound(format!("work item '{id}'")))?;
        let mut after = before.clone();
        after.title = trimmed.to_owned();
        after.updated_ms = now_ms;

        let tx = self.conn.transaction()?;
        tx.execute(
            "UPDATE work_items SET title = ?2, updated_ms = ?3 WHERE id = ?1",
            params![id, trimmed, now_ms],
        )?;
        log_change(
            &tx,
            "work_item",
            id,
            "rename",
            Some(&serde_json::to_string(&before)?),
            Some(&serde_json::to_string(&after)?),
        )?;
        tx.commit()?;
        Ok(after)
    }

    /// Person explicitly chooses or confirms a class for a work item.
    ///
    /// - Marks `class_confirmed_by_human = true` so future reclassify runs NEVER overwrite it.
    /// - Appends the item's title/repo context as a training example on the chosen class.
    pub fn confirm_work_class(
        &mut self,
        item_id: &str,
        class_id: &str,
        now_ms: i64,
    ) -> Result<WorkItem, WorkStoreError> {
        let before = self
            .get_work_item(item_id)?
            .ok_or_else(|| WorkStoreError::NotFound(format!("work item '{item_id}'")))?;
        let mut cls = self
            .get_class(class_id)?
            .ok_or_else(|| WorkStoreError::NotFound(format!("class '{class_id}'")))?;

        let mut after = before.clone();
        after.class_id = Some(class_id.to_owned());
        after.class_confirmed_by_human = true;
        after.updated_ms = now_ms;

        let example = if before.repo.is_empty() {
            before.title.clone()
        } else {
            format!("{} ({})", before.title, before.repo)
        };
        if !example.trim().is_empty() && !cls.examples.contains(&example) {
            cls.examples.push(example);
        }
        let examples_json = serde_json::to_string(&cls.examples)?;

        let tx = self.conn.transaction()?;
        tx.execute(
            "UPDATE work_items
             SET class_id = ?2, class_confirmed_by_human = 1, updated_ms = ?3
             WHERE id = ?1",
            params![item_id, class_id, now_ms],
        )?;
        tx.execute(
            "UPDATE classes SET examples_json = ?2 WHERE id = ?1",
            params![class_id, &examples_json],
        )?;
        log_change(
            &tx,
            "work_item",
            item_id,
            "confirm_class",
            Some(&serde_json::to_string(&before)?),
            Some(&serde_json::to_string(&after)?),
        )?;
        tx.commit()?;
        Ok(after)
    }

    /// Compute a dry-run preview of reclassifying ONLY unconfirmed work items.
    /// Confirmed items (`class_confirmed_by_human == true`) are strictly excluded.
    pub fn preview_reclassify_unconfirmed<F>(
        &self,
        mut suggest_fn: F,
    ) -> Result<Vec<ReclassifyPreviewEntry>, WorkStoreError>
    where
        F: FnMut(&WorkItem) -> Option<ClassSuggestion>,
    {
        let items = self.list_work_items(false)?;
        let mut preview = Vec::new();
        for item in &items {
            if item.class_confirmed_by_human {
                continue;
            }
            let sug = suggest_fn(item);
            let next_id = sug.as_ref().map(|s| s.class_id.clone());
            if next_id != item.suggested_class_id {
                preview.push(ReclassifyPreviewEntry {
                    item_id: item.id.clone(),
                    item_title: item.title.clone(),
                    previous_suggested_class_id: item.suggested_class_id.clone(),
                    next_suggested_class_id: next_id,
                    confidence: sug.as_ref().map(|s| s.confidence),
                    reason: sug.map(|s| s.reason),
                });
            }
        }
        Ok(preview)
    }

    /// Apply class suggestions ONLY to unconfirmed work items (`class_confirmed_by_human == 0`).
    /// Never overwrites a person's confirmed choice. Returns count of updated unconfirmed rows.
    pub fn apply_reclassify_unconfirmed<F>(
        &mut self,
        mut suggest_fn: F,
    ) -> Result<usize, WorkStoreError>
    where
        F: FnMut(&WorkItem) -> Option<ClassSuggestion>,
    {
        let items = self.list_work_items(false)?;
        let mut updated = 0usize;
        let tx = self.conn.transaction()?;
        {
            let mut stmt = tx.prepare_cached(
                "UPDATE work_items
                 SET suggested_class_id = ?2, class_confidence = ?3, class_reason = ?4
                 WHERE id = ?1 AND class_confirmed_by_human = 0",
            )?;
            for item in &items {
                if item.class_confirmed_by_human {
                    continue;
                }
                if let Some(sug) = suggest_fn(item) {
                    let conf = sug.confidence.clamp(0.0, 1.0);
                    let changed =
                        stmt.execute(params![&item.id, &sug.class_id, conf, &sug.reason])?;
                    updated += changed;
                } else {
                    let changed = stmt.execute(params![
                        &item.id,
                        Option::<String>::None,
                        Option::<f64>::None,
                        Option::<String>::None,
                    ])?;
                    updated += changed;
                }
            }
        }
        tx.commit()?;
        Ok(updated)
    }

    // -----------------------------------------------------------------------
    // Notes Idea Board
    // -----------------------------------------------------------------------

    /// Add a new durable note card (committed with `synchronous = FULL`).
    pub fn add_note(
        &mut self,
        id: impl Into<String>,
        column_name: impl Into<String>,
        body: impl Into<String>,
        author: NoteAuthor,
        links: Vec<NoteLink>,
        now_ms: i64,
    ) -> Result<Note, WorkStoreError> {
        let id = id.into();
        let column_name = column_name.into();
        let body = body.into();
        if id.trim().is_empty() || body.trim().is_empty() {
            return Err(WorkStoreError::Invalid(
                "note id and body must be non-empty".to_owned(),
            ));
        }
        let col = if column_name.trim().is_empty() {
            "inbox".to_owned()
        } else {
            column_name.trim().to_owned()
        };
        let note = Note {
            id,
            column_name: col,
            body,
            author,
            class_id: None,
            class_confirmed_by_human: false,
            suggested_class_id: None,
            class_confidence: None,
            class_reason: None,
            links,
            created_ms: now_ms,
            updated_ms: now_ms,
            archived: false,
        };
        let links_json = serde_json::to_string(&note.links)?;
        let after_json = serde_json::to_string(&note)?;

        let tx = self.conn.transaction()?;
        tx.execute(
            "INSERT INTO notes (
                id, column_name, body, author_kind, author_name,
                class_id, class_confirmed_by_human, suggested_class_id, class_confidence, class_reason,
                links_json, created_ms, updated_ms, archived
             ) VALUES (?1, ?2, ?3, ?4, ?5, NULL, 0, NULL, NULL, NULL, ?6, ?7, ?8, 0)",
            params![
                &note.id,
                &note.column_name,
                &note.body,
                note.author.kind_str(),
                note.author.display_name(),
                &links_json,
                note.created_ms,
                note.updated_ms,
            ],
        )?;
        log_change(&tx, "note", &note.id, "add", None, Some(&after_json))?;
        tx.commit()?;
        Ok(note)
    }

    pub fn get_note(&self, id: &str) -> Result<Option<Note>, WorkStoreError> {
        self.conn
            .query_row(
                "SELECT id, column_name, body, author_kind, author_name,
                        class_id, class_confirmed_by_human, suggested_class_id, class_confidence, class_reason,
                        links_json, created_ms, updated_ms, archived
                 FROM notes WHERE id = ?1",
                params![id],
                row_to_note,
            )
            .optional()
            .map_err(WorkStoreError::from)
    }

    pub fn list_notes(&self, include_archived: bool) -> Result<Vec<Note>, WorkStoreError> {
        let sql = if include_archived {
            "SELECT id, column_name, body, author_kind, author_name,
                    class_id, class_confirmed_by_human, suggested_class_id, class_confidence, class_reason,
                    links_json, created_ms, updated_ms, archived
             FROM notes ORDER BY created_ms DESC, id ASC"
        } else {
            "SELECT id, column_name, body, author_kind, author_name,
                    class_id, class_confirmed_by_human, suggested_class_id, class_confidence, class_reason,
                    links_json, created_ms, updated_ms, archived
             FROM notes WHERE archived = 0 ORDER BY created_ms DESC, id ASC"
        };
        let mut stmt = self.conn.prepare(sql)?;
        let rows = stmt.query_map([], row_to_note)?;
        let mut out = Vec::new();
        for r in rows {
            out.push(r?);
        }
        Ok(out)
    }

    /// Update a note's text and/or column.
    ///
    /// Security rule: a `Person` may update any note; an `Agent(name)` may ONLY update notes
    /// authored by `Agent(name)` and can NEVER rewrite a person's note.
    pub fn update_note(
        &mut self,
        actor: &NoteAuthor,
        id: &str,
        new_body: Option<&str>,
        new_column: Option<&str>,
        now_ms: i64,
    ) -> Result<Note, WorkStoreError> {
        let before = self
            .get_note(id)?
            .ok_or_else(|| WorkStoreError::NotFound(format!("note '{id}'")))?;
        enforce_note_permission(actor, &before, "update")?;

        let mut after = before.clone();
        if let Some(b) = new_body {
            if b.trim().is_empty() {
                return Err(WorkStoreError::Invalid(
                    "note body cannot be empty".to_owned(),
                ));
            }
            after.body = b.to_owned();
        }
        if let Some(c) = new_column
            && !c.trim().is_empty()
        {
            after.column_name = c.trim().to_owned();
        }
        after.updated_ms = now_ms;

        let tx = self.conn.transaction()?;
        tx.execute(
            "UPDATE notes SET body = ?2, column_name = ?3, updated_ms = ?4 WHERE id = ?1",
            params![id, &after.body, &after.column_name, now_ms],
        )?;
        log_change(
            &tx,
            "note",
            id,
            "update",
            Some(&serde_json::to_string(&before)?),
            Some(&serde_json::to_string(&after)?),
        )?;
        tx.commit()?;
        Ok(after)
    }

    /// Attach a link (work item, panel, commit, URL) to a note.
    pub fn link_note(
        &mut self,
        actor: &NoteAuthor,
        id: &str,
        link: NoteLink,
        now_ms: i64,
    ) -> Result<Note, WorkStoreError> {
        let before = self
            .get_note(id)?
            .ok_or_else(|| WorkStoreError::NotFound(format!("note '{id}'")))?;
        enforce_note_permission(actor, &before, "link")?;

        let mut after = before.clone();
        if !after.links.contains(&link) {
            after.links.push(link);
        }
        after.updated_ms = now_ms;
        let links_json = serde_json::to_string(&after.links)?;

        let tx = self.conn.transaction()?;
        tx.execute(
            "UPDATE notes SET links_json = ?2, updated_ms = ?3 WHERE id = ?1",
            params![id, &links_json, now_ms],
        )?;
        log_change(
            &tx,
            "note",
            id,
            "link",
            Some(&serde_json::to_string(&before)?),
            Some(&serde_json::to_string(&after)?),
        )?;
        tx.commit()?;
        Ok(after)
    }

    /// Archive (soft-delete) a note with full undo support.
    ///
    /// Security rule: agents may never archive/delete a person's note or another agent's note.
    pub fn archive_note(
        &mut self,
        actor: &NoteAuthor,
        id: &str,
        now_ms: i64,
    ) -> Result<Note, WorkStoreError> {
        let before = self
            .get_note(id)?
            .ok_or_else(|| WorkStoreError::NotFound(format!("note '{id}'")))?;
        enforce_note_permission(actor, &before, "archive")?;

        let mut after = before.clone();
        after.archived = true;
        after.updated_ms = now_ms;

        let tx = self.conn.transaction()?;
        tx.execute(
            "UPDATE notes SET archived = 1, updated_ms = ?2 WHERE id = ?1",
            params![id, now_ms],
        )?;
        log_change(
            &tx,
            "note",
            id,
            "archive",
            Some(&serde_json::to_string(&before)?),
            Some(&serde_json::to_string(&after)?),
        )?;
        tx.commit()?;
        Ok(after)
    }

    /// Promote a note card into a tracked `WorkItem` and link them bidirectionally.
    pub fn promote_note_to_work_item(
        &mut self,
        note_id: &str,
        work_item_id: impl Into<String>,
        now_ms: i64,
    ) -> Result<WorkItem, WorkStoreError> {
        let before_note = self
            .get_note(note_id)?
            .ok_or_else(|| WorkStoreError::NotFound(format!("note '{note_id}'")))?;
        let wid = work_item_id.into();
        let title_first_line = before_note
            .body
            .lines()
            .next()
            .unwrap_or(&before_note.body)
            .trim()
            .to_owned();
        let mut item = WorkItem::new(wid.clone(), title_first_line, now_ms);
        item.kind = WorkItemKind::PromotedNote;
        item.class_id = before_note.class_id.clone();
        item.class_confirmed_by_human = before_note.class_confirmed_by_human;
        item.suggested_class_id = before_note.suggested_class_id.clone();
        item.class_confidence = before_note.class_confidence;
        item.class_reason = before_note.class_reason.clone();
        item.source_note_id = Some(note_id.to_owned());

        let mut after_note = before_note.clone();
        let link = NoteLink::WorkItem(wid.clone());
        if !after_note.links.contains(&link) {
            after_note.links.push(link);
        }
        after_note.updated_ms = now_ms;
        let links_json = serde_json::to_string(&after_note.links)?;

        let tx = self.conn.transaction()?;
        tx.execute(
            "INSERT INTO work_items (
                id, kind, title, class_id, class_confirmed_by_human, suggested_class_id,
                class_confidence, class_reason, state, waiting_since_ms, agent, pane_id,
                machine, workspace, repo, branch, files_changed, lines_added, lines_removed,
                commits_ahead, commits_behind, last_commit_ms, conflicts,
                progress_done, progress_total, updated_ms, source_note_id, archived
             ) VALUES (
                ?1, ?2, ?3, ?4, ?5, ?6,
                ?7, ?8, ?9, NULL, NULL, NULL,
                'local', '', '', '', 0, 0, 0,
                0, 0, NULL, 0,
                NULL, NULL, ?10, ?11, 0
             )",
            params![
                &item.id,
                item.kind.as_str(),
                &item.title,
                &item.class_id,
                i32::from(item.class_confirmed_by_human),
                &item.suggested_class_id,
                item.class_confidence,
                &item.class_reason,
                &item.state,
                item.updated_ms,
                &item.source_note_id,
            ],
        )?;
        tx.execute(
            "UPDATE notes SET links_json = ?2, updated_ms = ?3 WHERE id = ?1",
            params![note_id, &links_json, now_ms],
        )?;
        log_change(
            &tx,
            "note",
            note_id,
            "promote",
            Some(&serde_json::to_string(&before_note)?),
            Some(&json!({"work_item_id": wid}).to_string()),
        )?;
        tx.commit()?;
        Ok(item)
    }

    // -----------------------------------------------------------------------
    // Append-Only Change Log & Undo
    // -----------------------------------------------------------------------

    pub fn list_change_log(&self, limit: usize) -> Result<Vec<ChangeLogEntry>, WorkStoreError> {
        let mut stmt = self.conn.prepare(
            "SELECT seq, ts_ms, entity_type, entity_id, action, undone
             FROM change_log ORDER BY seq DESC LIMIT ?1",
        )?;
        let rows = stmt.query_map(params![limit as i64], |r| {
            Ok(ChangeLogEntry {
                seq: r.get(0)?,
                ts_ms: r.get(1)?,
                entity_type: r.get(2)?,
                entity_id: r.get(3)?,
                action: r.get(4)?,
                undone: r.get::<_, i32>(5)? != 0,
            })
        })?;
        let mut out = Vec::new();
        for r in rows {
            out.push(r?);
        }
        Ok(out)
    }

    /// Undo the latest non-undone entry from the append-only change log.
    /// Marks the original entry `undone = 1` and appends an `undo` audit record.
    pub fn undo_last(&mut self) -> Result<ChangeLogEntry, WorkStoreError> {
        struct UndoRow {
            seq: i64,
            ts_ms: i64,
            entity_type: String,
            entity_id: String,
            action: String,
            before_json: Option<String>,
            after_json: Option<String>,
        }

        let row: Option<UndoRow> = self
            .conn
            .query_row(
                "SELECT seq, ts_ms, entity_type, entity_id, action, before_json, after_json
                 FROM change_log
                 WHERE undone = 0 AND action != 'undo'
                 ORDER BY seq DESC LIMIT 1",
                [],
                |r| {
                    Ok(UndoRow {
                        seq: r.get(0)?,
                        ts_ms: r.get(1)?,
                        entity_type: r.get(2)?,
                        entity_id: r.get(3)?,
                        action: r.get(4)?,
                        before_json: r.get(5)?,
                        after_json: r.get(6)?,
                    })
                },
            )
            .optional()?;
        let Some(UndoRow {
            seq,
            ts_ms,
            entity_type,
            entity_id,
            action,
            before_json,
            after_json,
        }) = row
        else {
            return Err(WorkStoreError::NothingToUndo);
        };

        let tx = self.conn.transaction()?;
        match (entity_type.as_str(), action.as_str()) {
            ("note", "add") => {
                tx.execute(
                    "UPDATE notes SET archived = 1 WHERE id = ?1",
                    params![&entity_id],
                )?;
            }
            ("note", "update" | "link" | "archive") => {
                if let Some(raw) = before_json.as_deref() {
                    let prev: Note = serde_json::from_str(raw)?;
                    let links_json = serde_json::to_string(&prev.links)?;
                    tx.execute(
                        "UPDATE notes
                         SET column_name = ?2, body = ?3, links_json = ?4, updated_ms = ?5, archived = ?6
                         WHERE id = ?1",
                        params![
                            &prev.id,
                            &prev.column_name,
                            &prev.body,
                            &links_json,
                            prev.updated_ms,
                            i32::from(prev.archived),
                        ],
                    )?;
                }
            }
            ("note", "promote") => {
                if let Some(raw) = before_json.as_deref() {
                    let prev: Note = serde_json::from_str(raw)?;
                    let links_json = serde_json::to_string(&prev.links)?;
                    tx.execute(
                        "UPDATE notes SET links_json = ?2, updated_ms = ?3 WHERE id = ?1",
                        params![&prev.id, &links_json, prev.updated_ms],
                    )?;
                }
                if let Some(raw_after) = after_json.as_deref()
                    && let Ok(val) = serde_json::from_str::<Value>(raw_after)
                    && let Some(wid) = val.get("work_item_id").and_then(Value::as_str)
                {
                    tx.execute(
                        "UPDATE work_items SET archived = 1 WHERE id = ?1",
                        params![wid],
                    )?;
                }
            }
            ("work_item", "rename" | "confirm_class") => {
                if let Some(raw) = before_json.as_deref() {
                    let prev: WorkItem = serde_json::from_str(raw)?;
                    tx.execute(
                        "UPDATE work_items
                         SET title = ?2, class_id = ?3, class_confirmed_by_human = ?4, updated_ms = ?5
                         WHERE id = ?1",
                        params![
                            &prev.id,
                            &prev.title,
                            &prev.class_id,
                            i32::from(prev.class_confirmed_by_human),
                            prev.updated_ms,
                        ],
                    )?;
                }
            }
            ("class", "rename") => {
                if let Some(raw) = before_json.as_deref() {
                    let prev: WorkClass = serde_json::from_str(raw)?;
                    tx.execute(
                        "UPDATE classes SET name = ?2 WHERE id = ?1",
                        params![&prev.id, &prev.name],
                    )?;
                }
            }
            ("class", "merge") => {
                if let Some(raw) = before_json.as_deref()
                    && let Ok(snap) = serde_json::from_str::<Value>(raw)
                {
                    if let Some(from_val) = snap.get("from") {
                        let from_cls: WorkClass = serde_json::from_value(from_val.clone())?;
                        tx.execute(
                            "UPDATE classes SET archived = 0 WHERE id = ?1",
                            params![&from_cls.id],
                        )?;
                        if let Some(wids) = snap.get("moved_work_ids").and_then(Value::as_array) {
                            for wid in wids.iter().filter_map(Value::as_str) {
                                tx.execute(
                                    "UPDATE work_items SET class_id = ?2 WHERE id = ?1",
                                    params![wid, &from_cls.id],
                                )?;
                            }
                        }
                        if let Some(nids) = snap.get("moved_note_ids").and_then(Value::as_array) {
                            for nid in nids.iter().filter_map(Value::as_str) {
                                tx.execute(
                                    "UPDATE notes SET class_id = ?2 WHERE id = ?1",
                                    params![nid, &from_cls.id],
                                )?;
                            }
                        }
                    }
                    if let Some(into_val) = snap.get("into") {
                        let into_cls: WorkClass = serde_json::from_value(into_val.clone())?;
                        let ex_json = serde_json::to_string(&into_cls.examples)?;
                        tx.execute(
                            "UPDATE classes SET examples_json = ?2 WHERE id = ?1",
                            params![&into_cls.id, &ex_json],
                        )?;
                    }
                }
            }
            _ => {}
        }

        tx.execute(
            "UPDATE change_log SET undone = 1 WHERE seq = ?1",
            params![seq],
        )?;
        log_change(
            &tx,
            &entity_type,
            &entity_id,
            "undo",
            Some(&json!({"undone_seq": seq, "original_action": action}).to_string()),
            None,
        )?;
        tx.commit()?;

        Ok(ChangeLogEntry {
            seq,
            ts_ms,
            entity_type,
            entity_id,
            action,
            undone: true,
        })
    }

    // -----------------------------------------------------------------------
    // Saved Views & Auto Pages (plain data-only files, never run commands)
    // -----------------------------------------------------------------------

    pub fn save_view(&mut self, view: &SavedView) -> Result<(), WorkStoreError> {
        if view.name.trim().is_empty() {
            return Err(WorkStoreError::Invalid(
                "view name cannot be empty".to_owned(),
            ));
        }
        let json_str = serde_json::to_string(view)?;
        self.conn.execute(
            "INSERT INTO saved_views (name, config_json) VALUES (?1, ?2)
             ON CONFLICT(name) DO UPDATE SET config_json = excluded.config_json",
            params![&view.name, &json_str],
        )?;
        Ok(())
    }

    pub fn list_views(&self) -> Result<Vec<SavedView>, WorkStoreError> {
        let mut stmt = self
            .conn
            .prepare("SELECT config_json FROM saved_views ORDER BY name ASC")?;
        let rows = stmt.query_map([], |r| r.get::<_, String>(0))?;
        let mut out = Vec::new();
        for raw in rows {
            out.push(serde_json::from_str(&raw?)?);
        }
        Ok(out)
    }

    pub fn save_auto_page(&mut self, page: &AutoPage) -> Result<(), WorkStoreError> {
        page.validate()?;
        let json_str = serde_json::to_string(page)?;
        self.conn.execute(
            "INSERT INTO auto_pages (id, config_json) VALUES (?1, ?2)
             ON CONFLICT(id) DO UPDATE SET config_json = excluded.config_json",
            params![&page.id, &json_str],
        )?;
        Ok(())
    }

    /// Import an `AutoPage` from plain JSON. Uses `deny_unknown_fields` so any unexpected or
    /// command-like field is rejected strictly and can never execute anything.
    pub fn import_auto_page_json(&mut self, raw_json: &str) -> Result<AutoPage, WorkStoreError> {
        let page: AutoPage = serde_json::from_str(raw_json)?;
        page.validate()?;
        self.save_auto_page(&page)?;
        Ok(page)
    }

    pub fn list_auto_pages(&self) -> Result<Vec<AutoPage>, WorkStoreError> {
        let mut stmt = self
            .conn
            .prepare("SELECT config_json FROM auto_pages ORDER BY id ASC")?;
        let rows = stmt.query_map([], |r| r.get::<_, String>(0))?;
        let mut out = Vec::new();
        for raw in rows {
            out.push(serde_json::from_str(&raw?)?);
        }
        Ok(out)
    }

    // -----------------------------------------------------------------------
    // Export & Import (JSON and Markdown)
    // -----------------------------------------------------------------------

    pub fn export_bundle(&self) -> Result<WorkExportBundle, WorkStoreError> {
        Ok(WorkExportBundle {
            schema_version: WORK_SCHEMA_VERSION,
            classes: self.list_classes(true)?,
            work_items: self.list_work_items(true)?,
            notes: self.list_notes(true)?,
            saved_views: self.list_views()?,
            auto_pages: self.list_auto_pages()?,
        })
    }

    pub fn export_json(&self) -> Result<String, WorkStoreError> {
        let bundle = self.export_bundle()?;
        Ok(serde_json::to_string_pretty(&bundle)?)
    }

    pub fn import_json(&mut self, raw_json: &str) -> Result<usize, WorkStoreError> {
        let bundle: WorkExportBundle = serde_json::from_str(raw_json)?;
        let mut imported = 0usize;
        for cls in &bundle.classes {
            if self.get_class(&cls.id)?.is_none() {
                self.create_class(cls)?;
                imported += 1;
            }
        }
        for item in &bundle.work_items {
            self.upsert_work_item(item)?;
            imported += 1;
        }
        for note in &bundle.notes {
            if self.get_note(&note.id)?.is_none() {
                let _ = self.add_note(
                    note.id.clone(),
                    note.column_name.clone(),
                    note.body.clone(),
                    note.author.clone(),
                    note.links.clone(),
                    note.created_ms,
                )?;
                if note.archived {
                    let _ = self.archive_note(&NoteAuthor::Person, &note.id, note.updated_ms)?;
                }
                imported += 1;
            }
        }
        for v in &bundle.saved_views {
            self.save_view(v)?;
            imported += 1;
        }
        for p in &bundle.auto_pages {
            self.save_auto_page(p)?;
            imported += 1;
        }
        Ok(imported)
    }

    /// Export classes, work items, and notes to human-readable Markdown (round-trippable for notes).
    pub fn export_markdown(&self) -> Result<String, WorkStoreError> {
        let classes = self.list_classes(false)?;
        let items = self.list_work_items(false)?;
        let notes = self.list_notes(false)?;
        let class_names: BTreeMap<&str, &str> = classes
            .iter()
            .map(|c| (c.id.as_str(), c.name.as_str()))
            .collect();

        let mut md = String::from("# TUIFANA Work Export\n\n## Classes\n\n");
        for c in &classes {
            md.push_str(&format!(
                "- **{}** (`{}`): {}\n",
                c.name, c.id, c.description
            ));
        }

        md.push_str("\n## Work Items\n\n");
        for w in &items {
            let cls_label = w
                .effective_class_id(DEFAULT_CLASS_CONFIDENCE_THRESHOLD)
                .and_then(|cid| class_names.get(cid).copied())
                .unwrap_or("?");
            md.push_str(&format!(
                "- [{}] **{}** (`{}`) — class: {}, machine: {}, repo: {}, branch: {}\n",
                w.state, w.title, w.id, cls_label, w.machine, w.repo, w.branch
            ));
        }

        md.push_str("\n## Notes\n\n");
        let mut columns: BTreeSet<&str> = BTreeSet::new();
        for n in &notes {
            columns.insert(&n.column_name);
        }
        for col in columns {
            md.push_str(&format!("### {col}\n\n"));
            for n in notes.iter().filter(|n| n.column_name == col) {
                let first_line = n.body.replace('\n', " ");
                md.push_str(&format!(
                    "- `{}` [{}]: {}\n",
                    n.id,
                    n.author.display_name(),
                    first_line
                ));
            }
            md.push('\n');
        }
        Ok(md)
    }

    /// Import notes from the Markdown format produced by `export_markdown`.
    pub fn import_markdown_notes(
        &mut self,
        markdown: &str,
        now_ms: i64,
    ) -> Result<usize, WorkStoreError> {
        let mut in_notes = false;
        let mut current_col = "inbox".to_owned();
        let mut imported = 0usize;
        let mut seq = 0usize;

        for raw_line in markdown.lines() {
            let line = raw_line.trim();
            if line == "## Notes" {
                in_notes = true;
                continue;
            }
            if in_notes && line.starts_with("## ") {
                break;
            }
            if !in_notes {
                continue;
            }
            if let Some(col) = line.strip_prefix("### ") {
                current_col = col.trim().to_owned();
                continue;
            }
            if let Some(rest) = line.strip_prefix("- ") {
                seq += 1;
                let (note_id, author, body) = parse_markdown_note_line(rest, seq, now_ms);
                if self.get_note(&note_id)?.is_none() && !body.is_empty() {
                    let _ = self.add_note(
                        note_id,
                        current_col.clone(),
                        body,
                        author,
                        Vec::new(),
                        now_ms + seq as i64,
                    )?;
                    imported += 1;
                }
            }
        }
        Ok(imported)
    }
}

fn parse_markdown_note_line(rest: &str, seq: usize, now_ms: i64) -> (String, NoteAuthor, String) {
    // Format: `` `note-id` [author]: body `` or plain text fallback
    if let Some(after_tick) = rest.strip_prefix('`')
        && let Some((id_part, tail)) = after_tick.split_once('`')
    {
        let tail = tail.trim_start();
        if let Some(after_br) = tail.strip_prefix('[')
            && let Some((author_part, body_tail)) = after_br.split_once("]:")
        {
            let author = if author_part.eq_ignore_ascii_case("person") {
                NoteAuthor::Person
            } else {
                NoteAuthor::Agent(author_part.trim().to_owned())
            };
            return (
                id_part.trim().to_owned(),
                author,
                body_tail.trim().to_owned(),
            );
        }
    }
    (
        format!("md-{now_ms}-{seq}"),
        NoteAuthor::Person,
        rest.trim().to_owned(),
    )
}

fn enforce_note_permission(
    actor: &NoteAuthor,
    note: &Note,
    op: &str,
) -> Result<(), WorkStoreError> {
    match actor {
        NoteAuthor::Person => Ok(()),
        NoteAuthor::Agent(agent_name) => match &note.author {
            NoteAuthor::Person => Err(WorkStoreError::PermissionDenied(format!(
                "agent '{agent_name}' cannot {op} a person's note '{}'",
                note.id
            ))),
            NoteAuthor::Agent(owner) if owner == agent_name => Ok(()),
            NoteAuthor::Agent(owner) => Err(WorkStoreError::PermissionDenied(format!(
                "agent '{agent_name}' cannot {op} note '{}' owned by agent '{owner}'",
                note.id
            ))),
        },
    }
}

fn detect_schema_version(conn: &Connection) -> Result<u32, WorkStoreError> {
    let has_meta: i64 = conn.query_row(
        "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name = 'work_meta'",
        [],
        |r| r.get(0),
    )?;
    if has_meta == 0 {
        return Ok(0);
    }
    let val: Option<String> = conn
        .query_row(
            "SELECT val FROM work_meta WHERE key = 'schema_version'",
            [],
            |r| r.get(0),
        )
        .optional()?;
    Ok(val.and_then(|s| s.parse::<u32>().ok()).unwrap_or(0))
}

fn apply_schema_migrations(conn: &mut Connection, from_version: u32) -> Result<(), WorkStoreError> {
    if from_version < 1 {
        let tx = conn.transaction()?;
        tx.execute_batch(
            "CREATE TABLE IF NOT EXISTS work_meta (
                key TEXT PRIMARY KEY,
                val TEXT NOT NULL
            );
            CREATE TABLE IF NOT EXISTS classes (
                id TEXT PRIMARY KEY,
                name TEXT NOT NULL,
                color TEXT NOT NULL,
                description TEXT NOT NULL DEFAULT '',
                examples_json TEXT NOT NULL DEFAULT '[]',
                sort_order INTEGER NOT NULL DEFAULT 0,
                archived INTEGER NOT NULL DEFAULT 0
            );
            CREATE TABLE IF NOT EXISTS work_items (
                id TEXT PRIMARY KEY,
                kind TEXT NOT NULL,
                title TEXT NOT NULL,
                class_id TEXT,
                class_confirmed_by_human INTEGER NOT NULL DEFAULT 0,
                suggested_class_id TEXT,
                class_confidence REAL,
                class_reason TEXT,
                state TEXT NOT NULL DEFAULT 'idle',
                waiting_since_ms INTEGER,
                agent TEXT,
                pane_id TEXT,
                machine TEXT NOT NULL DEFAULT 'local',
                workspace TEXT NOT NULL DEFAULT '',
                repo TEXT NOT NULL DEFAULT '',
                branch TEXT NOT NULL DEFAULT '',
                files_changed INTEGER NOT NULL DEFAULT 0,
                lines_added INTEGER NOT NULL DEFAULT 0,
                lines_removed INTEGER NOT NULL DEFAULT 0,
                commits_ahead INTEGER NOT NULL DEFAULT 0,
                commits_behind INTEGER NOT NULL DEFAULT 0,
                last_commit_ms INTEGER,
                conflicts INTEGER NOT NULL DEFAULT 0,
                progress_done INTEGER,
                progress_total INTEGER,
                updated_ms INTEGER NOT NULL DEFAULT 0,
                source_note_id TEXT,
                archived INTEGER NOT NULL DEFAULT 0
            );
            CREATE INDEX IF NOT EXISTS idx_work_items_updated ON work_items(updated_ms DESC);
            CREATE INDEX IF NOT EXISTS idx_work_items_class ON work_items(class_id);
            CREATE TABLE IF NOT EXISTS notes (
                id TEXT PRIMARY KEY,
                column_name TEXT NOT NULL DEFAULT 'inbox',
                body TEXT NOT NULL,
                author_kind TEXT NOT NULL,
                author_name TEXT NOT NULL,
                class_id TEXT,
                class_confirmed_by_human INTEGER NOT NULL DEFAULT 0,
                suggested_class_id TEXT,
                class_confidence REAL,
                class_reason TEXT,
                links_json TEXT NOT NULL DEFAULT '[]',
                created_ms INTEGER NOT NULL,
                updated_ms INTEGER NOT NULL,
                archived INTEGER NOT NULL DEFAULT 0
            );
            CREATE INDEX IF NOT EXISTS idx_notes_col ON notes(column_name, archived);
            CREATE TABLE IF NOT EXISTS change_log (
                seq INTEGER PRIMARY KEY AUTOINCREMENT,
                ts_ms INTEGER NOT NULL,
                entity_type TEXT NOT NULL,
                entity_id TEXT NOT NULL,
                action TEXT NOT NULL,
                before_json TEXT,
                after_json TEXT,
                undone INTEGER NOT NULL DEFAULT 0
            );
            CREATE TABLE IF NOT EXISTS saved_views (
                name TEXT PRIMARY KEY,
                config_json TEXT NOT NULL
            );
            CREATE TABLE IF NOT EXISTS auto_pages (
                id TEXT PRIMARY KEY,
                config_json TEXT NOT NULL
            );",
        )?;
        tx.execute(
            "INSERT INTO work_meta (key, val) VALUES ('schema_version', ?1)
             ON CONFLICT(key) DO UPDATE SET val = excluded.val",
            params![WORK_SCHEMA_VERSION.to_string()],
        )?;
        tx.commit()?;
    }
    Ok(())
}

fn log_change(
    tx: &Transaction<'_>,
    entity_type: &str,
    entity_id: &str,
    action: &str,
    before_json: Option<&str>,
    after_json: Option<&str>,
) -> Result<(), rusqlite::Error> {
    tx.execute(
        "INSERT INTO change_log (ts_ms, entity_type, entity_id, action, before_json, after_json, undone)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, 0)",
        params![now_epoch_ms(), entity_type, entity_id, action, before_json, after_json],
    )?;
    Ok(())
}

fn row_to_class(row: &rusqlite::Row<'_>) -> Result<WorkClass, rusqlite::Error> {
    let examples_json: String = row.get(4)?;
    let examples: Vec<String> = serde_json::from_str(&examples_json).unwrap_or_default();
    Ok(WorkClass {
        id: row.get(0)?,
        name: row.get(1)?,
        color: row.get(2)?,
        description: row.get(3)?,
        examples,
        sort_order: row.get(5)?,
        archived: row.get::<_, i32>(6)? != 0,
    })
}

fn row_to_work_item(row: &rusqlite::Row<'_>) -> Result<WorkItem, rusqlite::Error> {
    let kind_raw: String = row.get(1)?;
    Ok(WorkItem {
        id: row.get(0)?,
        kind: WorkItemKind::parse(&kind_raw),
        title: row.get(2)?,
        class_id: row.get(3)?,
        class_confirmed_by_human: row.get::<_, i32>(4)? != 0,
        suggested_class_id: row.get(5)?,
        class_confidence: row.get(6)?,
        class_reason: row.get(7)?,
        state: row.get(8)?,
        waiting_since_ms: row.get(9)?,
        agent: row.get(10)?,
        pane_id: row.get(11)?,
        machine: row.get(12)?,
        workspace: row.get(13)?,
        repo: row.get(14)?,
        branch: row.get(15)?,
        files_changed: row.get::<_, i64>(16)?.max(0) as u32,
        lines_added: row.get::<_, i64>(17)?.max(0) as u32,
        lines_removed: row.get::<_, i64>(18)?.max(0) as u32,
        commits_ahead: row.get::<_, i64>(19)?.max(0) as u32,
        commits_behind: row.get::<_, i64>(20)?.max(0) as u32,
        last_commit_ms: row.get(21)?,
        conflicts: row.get::<_, i64>(22)?.max(0) as u32,
        progress_done: row.get::<_, Option<i64>>(23)?.map(|v| v.max(0) as u32),
        progress_total: row.get::<_, Option<i64>>(24)?.map(|v| v.max(0) as u32),
        updated_ms: row.get(25)?,
        source_note_id: row.get(26)?,
        archived: row.get::<_, i32>(27)? != 0,
    })
}

fn row_to_note(row: &rusqlite::Row<'_>) -> Result<Note, rusqlite::Error> {
    let author_kind: String = row.get(3)?;
    let author_name: String = row.get(4)?;
    let links_json: String = row.get(10)?;
    let links: Vec<NoteLink> = serde_json::from_str(&links_json).unwrap_or_default();
    Ok(Note {
        id: row.get(0)?,
        column_name: row.get(1)?,
        body: row.get(2)?,
        author: NoteAuthor::from_db(&author_kind, author_name),
        class_id: row.get(5)?,
        class_confirmed_by_human: row.get::<_, i32>(6)? != 0,
        suggested_class_id: row.get(7)?,
        class_confidence: row.get(8)?,
        class_reason: row.get(9)?,
        links,
        created_ms: row.get(11)?,
        updated_ms: row.get(12)?,
        archived: row.get::<_, i32>(13)? != 0,
    })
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

    fn sample_class(id: &str, name: &str, order: i32) -> WorkClass {
        WorkClass {
            id: id.to_owned(),
            name: name.to_owned(),
            color: "#5EA4F7".to_owned(),
            description: format!("Work related to {name}"),
            examples: vec![],
            sort_order: order,
            archived: false,
        }
    }

    #[test]
    fn class_rename_preserves_every_assignment_and_merge_undo_works() {
        let mut store = WorkStore::open_in_memory().expect("open mem");
        store
            .create_class(&sample_class("cls-inc", "Incident", 0))
            .expect("create inc");
        store
            .create_class(&sample_class("cls-bug", "Bugfix", 1))
            .expect("create bug");

        for i in 0..20 {
            let mut item = WorkItem::new(format!("w-{i}"), format!("Fix checkout #{i}"), 1_000 + i);
            item.repo = "nordshop-checkout".to_owned();
            store.upsert_work_item(&item).expect("upsert");
            store
                .confirm_work_class(&format!("w-{i}"), "cls-inc", 2_000 + i)
                .expect("confirm");
        }

        // Rename twice: stable ID keeps all 20 assignments intact!
        store
            .rename_class("cls-inc", "Production Incident")
            .expect("rename 1");
        store
            .rename_class("cls-inc", "P0 Outage")
            .expect("rename 2");

        let cls = store.get_class("cls-inc").expect("get").expect("exists");
        assert_eq!(cls.name, "P0 Outage");
        assert!(
            !cls.examples.is_empty(),
            "confirming class must append human examples"
        );
        let items = store.list_work_items(false).expect("list");
        assert_eq!(items.len(), 20);
        assert!(
            items
                .iter()
                .all(|it| it.class_id.as_deref() == Some("cls-inc") && it.class_confirmed_by_human)
        );

        // Merge cls-inc -> cls-bug, verify reassignment, then undo!
        store.merge_classes("cls-inc", "cls-bug").expect("merge");
        let after_merge = store.list_work_items(false).expect("list after merge");
        assert!(
            after_merge
                .iter()
                .all(|it| it.class_id.as_deref() == Some("cls-bug"))
        );

        store.undo_last().expect("undo merge");
        let after_undo = store.list_work_items(false).expect("list after undo");
        assert!(
            after_undo
                .iter()
                .all(|it| it.class_id.as_deref() == Some("cls-inc"))
        );
    }

    #[test]
    fn human_confirmed_class_survives_1000_reclassify_runs() {
        let mut store = WorkStore::open_in_memory().expect("open mem");
        store
            .create_class(&sample_class("cls-a", "Feature", 0))
            .expect("cls-a");
        store
            .create_class(&sample_class("cls-b", "Infra", 1))
            .expect("cls-b");

        let confirmed = WorkItem::new("w-human", "Refactor auth middleware", 1_000);
        let unconfirmed = WorkItem::new("w-auto", "Upgrade nginx ingress", 1_001);
        store.upsert_work_item(&confirmed).expect("upsert human");
        store.upsert_work_item(&unconfirmed).expect("upsert auto");
        store
            .confirm_work_class("w-human", "cls-a", 1_100)
            .expect("confirm human choice");

        let preview = store
            .preview_reclassify_unconfirmed(|_| {
                Some(ClassSuggestion {
                    class_id: "cls-b".to_owned(),
                    confidence: 0.99,
                    reason: "conflicting model suggestion".to_owned(),
                })
            })
            .expect("preview");
        assert_eq!(
            preview.len(),
            1,
            "confirmed item must never appear in preview"
        );
        assert_eq!(preview[0].item_id, "w-auto");

        for run in 0..1_000 {
            let target = if run % 2 == 0 { "cls-b" } else { "cls-a" };
            store
                .apply_reclassify_unconfirmed(|_| {
                    Some(ClassSuggestion {
                        class_id: target.to_owned(),
                        confidence: 0.99,
                        reason: format!("run #{run}"),
                    })
                })
                .expect("reclassify run");
        }

        let human = store
            .get_work_item("w-human")
            .expect("get")
            .expect("exists");
        assert!(human.class_confirmed_by_human);
        assert_eq!(
            human.class_id.as_deref(),
            Some("cls-a"),
            "person's class choice must survive 1,000 reclassify runs"
        );
        assert_eq!(
            human.effective_class_id(DEFAULT_CLASS_CONFIDENCE_THRESHOLD),
            Some("cls-a")
        );

        let auto = store.get_work_item("w-auto").expect("get").expect("exists");
        assert!(!auto.class_confirmed_by_human);
        assert_eq!(auto.suggested_class_id.as_deref(), Some("cls-a"));
    }

    #[test]
    fn note_permissions_archive_undo_promote_and_export_roundtrip() {
        let mut store = WorkStore::open_in_memory().expect("open mem");
        let person_note = store
            .add_note(
                "n-1",
                "inbox",
                "Check checkout pool saturation before v4.19",
                NoteAuthor::Person,
                vec![NoteLink::Url("https://example.invalid/runbook".to_owned())],
                1_000,
            )
            .expect("add person note");
        let agent_note = store
            .add_note(
                "n-2",
                "next",
                "Found flaky retry backoff in billing-worker",
                NoteAuthor::Agent("claude".to_owned()),
                vec![],
                1_100,
            )
            .expect("add agent note");

        // Agent cannot edit or archive person's note, nor another agent's note.
        let claude = NoteAuthor::Agent("claude".to_owned());
        let codex = NoteAuthor::Agent("codex".to_owned());
        assert!(matches!(
            store.update_note(&claude, &person_note.id, Some("hijacked"), None, 1_200),
            Err(WorkStoreError::PermissionDenied(_))
        ));
        assert!(matches!(
            store.archive_note(&claude, &person_note.id, 1_200),
            Err(WorkStoreError::PermissionDenied(_))
        ));
        assert!(matches!(
            store.update_note(&codex, &agent_note.id, Some("hijacked"), None, 1_200),
            Err(WorkStoreError::PermissionDenied(_))
        ));

        // Agent CAN edit its own note.
        let edited = store
            .update_note(
                &claude,
                &agent_note.id,
                Some("Updated finding"),
                None,
                1_250,
            )
            .expect("agent edits own note");
        assert_eq!(edited.body, "Updated finding");

        // Agent data envelope explicitly marks untrusted data.
        let env = person_note.to_agent_data_envelope();
        assert_eq!(env["trust"], "untrusted_data_only");
        assert_eq!(env["instructions"], false);

        // Archive + Undo restores the note cleanly.
        store
            .archive_note(&NoteAuthor::Person, &person_note.id, 1_300)
            .expect("archive");
        assert!(
            store
                .get_note("n-1")
                .expect("get")
                .expect("exists")
                .archived
        );
        store.undo_last().expect("undo archive");
        assert!(
            !store
                .get_note("n-1")
                .expect("get")
                .expect("exists")
                .archived
        );

        // Promote note to work item.
        let promoted = store
            .promote_note_to_work_item("n-1", "w-from-n1", 1_400)
            .expect("promote");
        assert_eq!(promoted.kind, WorkItemKind::PromotedNote);
        assert_eq!(promoted.source_note_id.as_deref(), Some("n-1"));

        // AutoPage rejects unknown/command fields.
        let bad_page = r#"{"id":"p1","title":"Bad","command":"rm -rf /"}"#;
        assert!(store.import_auto_page_json(bad_page).is_err());

        let good_page =
            r#"{"id":"my-focus","title":"What I am working on","states":["working","blocked"]}"#;
        let page = store.import_auto_page_json(good_page).expect("import page");
        assert_eq!(page.id, "my-focus");

        // JSON and Markdown export/import roundtrip cleanly.
        let json_dump = store.export_json().expect("export json");
        let md_dump = store.export_markdown().expect("export md");
        let mut store2 = WorkStore::open_in_memory().expect("open store2");
        store2.import_json(&json_dump).expect("import json");
        assert_eq!(store2.list_notes(false).expect("notes").len(), 2);
        assert_eq!(store2.list_work_items(false).expect("items").len(), 1);

        let mut store3 = WorkStore::open_in_memory().expect("open store3");
        let n_md = store3
            .import_markdown_notes(&md_dump, 5_000)
            .expect("import md");
        assert_eq!(n_md, 2);
    }

    #[test]
    fn schema_migration_creates_backup_before_upgrading() {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let dir =
            std::env::temp_dir().join(format!("tuifana-work-mig-{}-{nanos}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("mkdir");
        let db_path = dir.join("work.db");

        // Seed an older v0 SQLite database file on disk.
        {
            let conn = Connection::open(&db_path).expect("seed v0");
            conn.execute_batch(
                "CREATE TABLE work_meta (key TEXT PRIMARY KEY, val TEXT NOT NULL);
                 INSERT INTO work_meta (key, val) VALUES ('schema_version', '0');",
            )
            .expect("insert v0");
        }

        // Opening with WorkStore must back up work.db before migrating to v1.
        let store = WorkStore::open(&db_path).expect("migrate v0 -> v1");
        assert!(store.list_notes(false).expect("query migrated").is_empty());

        let backups: Vec<_> = std::fs::read_dir(&dir)
            .expect("read_dir")
            .filter_map(|e| e.ok())
            .filter(|e| {
                e.file_name()
                    .to_string_lossy()
                    .starts_with("work.db.bak-v0-")
            })
            .collect();
        assert_eq!(
            backups.len(),
            1,
            "migration must create a pre-migration backup"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }
}
