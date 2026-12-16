//! Pure, virtualized Work spreadsheet table and Notes idea board renderer (`tuifana-render::work_board`).
//!
//! Rule: pure, zero IO, zero clock reads. Virtualizes viewport slicing so 5,000+ rows render
//! well within a 16 ms frame budget.

use crate::output::{HitKind, HitRegion};
use crate::text::truncate_to_width;
use crate::theme::Theme;
use ratatui::buffer::Buffer;
use ratatui::layout::{Rect, Size};
use ratatui::style::{Color, Modifier, Style};
use std::collections::{BTreeMap, BTreeSet};
use tuifana_model::time::format_age_ms as format_data_age;

/// All spreadsheet columns required for `tuifana work`, ordered by display priority.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum WorkColumn {
    Class,
    ClassConfidence,
    Title,
    Agent,
    State,
    WaitingTime,
    Diff,
    Branch,
    Machine,
    Repo,
    Workspace,
    FilesChanged,
    CommitsAhead,
    CommitsBehind,
    LastCommitAge,
    Conflicts,
    Progress,
    Sidetrack,
    Updated,
}

impl WorkColumn {
    pub const ALL: [Self; 19] = [
        Self::Class,
        Self::ClassConfidence,
        Self::Title,
        Self::Agent,
        Self::State,
        Self::WaitingTime,
        Self::Diff,
        Self::Branch,
        Self::Machine,
        Self::Repo,
        Self::Workspace,
        Self::FilesChanged,
        Self::CommitsAhead,
        Self::CommitsBehind,
        Self::LastCommitAge,
        Self::Conflicts,
        Self::Progress,
        Self::Sidetrack,
        Self::Updated,
    ];

    #[must_use]
    pub const fn id(self) -> &'static str {
        match self {
            Self::Class => "class",
            Self::ClassConfidence => "class_confidence",
            Self::Title => "title",
            Self::Agent => "agent",
            Self::State => "state",
            Self::WaitingTime => "waiting_time",
            Self::Diff => "diff",
            Self::Branch => "branch",
            Self::Machine => "machine",
            Self::Repo => "repo",
            Self::Workspace => "workspace",
            Self::FilesChanged => "files_changed",
            Self::CommitsAhead => "commits_ahead",
            Self::CommitsBehind => "commits_behind",
            Self::LastCommitAge => "last_commit_age",
            Self::Conflicts => "conflicts",
            Self::Progress => "progress",
            Self::Sidetrack => "sidetrack",
            Self::Updated => "updated",
        }
    }

    #[must_use]
    pub fn parse(id: &str) -> Option<Self> {
        if id.eq_ignore_ascii_case("lines_added") || id.eq_ignore_ascii_case("lines_removed") {
            return Some(Self::Diff);
        }
        Self::ALL
            .iter()
            .copied()
            .find(|c| c.id().eq_ignore_ascii_case(id))
    }

    /// Header label. Note: `ClassConfidence` explicitly states it belongs to class suggestion.
    #[must_use]
    pub const fn header(self) -> &'static str {
        match self {
            Self::Class => "Class",
            Self::ClassConfidence => "ClsConf",
            Self::Title => "Title",
            Self::Agent => "Agent",
            Self::State => "State",
            Self::WaitingTime => "Wait",
            Self::Diff => "Diff",
            Self::Branch => "Branch",
            Self::Machine => "Machine",
            Self::Repo => "Repo",
            Self::Workspace => "Workspace",
            Self::FilesChanged => "Files",
            Self::CommitsAhead => "Ahead",
            Self::CommitsBehind => "Behind",
            Self::LastCommitAge => "Commit",
            Self::Conflicts => "Cnfl",
            Self::Progress => "Prog",
            Self::Sidetrack => "Sidetrack",
            Self::Updated => "Updated",
        }
    }

    #[must_use]
    pub const fn default_width(self) -> u16 {
        match self {
            Self::Class => 10,
            Self::ClassConfidence => 7,
            Self::Title => 22,
            Self::Agent => 10,
            Self::State => 8,
            Self::WaitingTime => 6,
            Self::Diff => 9,
            Self::Branch => 14,
            Self::Machine => 10,
            Self::Repo => 12,
            Self::Workspace => 10,
            Self::FilesChanged => 5,
            Self::CommitsAhead => 5,
            Self::CommitsBehind => 6,
            Self::LastCommitAge => 7,
            Self::Conflicts => 4,
            Self::Progress => 6,
            Self::Sidetrack => 11,
            Self::Updated => 7,
        }
    }

    #[must_use]
    pub const fn right_align(self) -> bool {
        matches!(
            self,
            Self::ClassConfidence
                | Self::WaitingTime
                | Self::Diff
                | Self::FilesChanged
                | Self::CommitsAhead
                | Self::CommitsBehind
                | Self::LastCommitAge
                | Self::Conflicts
                | Self::Progress
                | Self::Updated
        )
    }

    /// True if this column may be dropped automatically when empty across all visible rows.
    #[must_use]
    pub const fn droppable_when_empty(self) -> bool {
        !matches!(self, Self::Title | Self::Class | Self::State)
    }
}

/// Pure render view-model for one work row.
#[derive(Debug, Clone)]
pub struct WorkRowView {
    pub id: String,
    pub title: String,
    pub class_id: Option<String>,
    pub class_name: String,
    pub class_color: Option<Color>,
    pub class_confirmed: bool,
    pub class_confidence: Option<f64>,
    pub state: String,
    pub waiting_ms: Option<i64>,
    pub agent: String,
    pub pane_id: Option<String>,
    pub machine: String,
    pub machine_stale: bool,
    pub workspace: String,
    pub repo: String,
    pub branch: String,
    pub files_changed: u32,
    pub lines_added: u32,
    pub lines_removed: u32,
    pub commits_ahead: u32,
    pub commits_behind: u32,
    pub last_commit_age_ms: Option<i64>,
    pub conflicts: u32,
    /// Strictly countable `done/total` or empty string (never guessed).
    pub progress_text: String,
    /// Optional live sidetrack status or wadachi health summary (`""` when off).
    pub sidetrack_text: String,
    pub updated_age_ms: i64,
}

impl WorkRowView {
    #[must_use]
    pub fn cell_text(&self, col: WorkColumn) -> String {
        match col {
            WorkColumn::Title => self.title.clone(),
            WorkColumn::Class => self.class_name.clone(),
            WorkColumn::ClassConfidence => {
                if self.class_confirmed {
                    "human".to_owned()
                } else if let Some(conf) = self.class_confidence {
                    format!("{:.0}%", (conf * 100.0).clamp(0.0, 100.0))
                } else {
                    String::new()
                }
            }
            WorkColumn::State => self.state.clone(),
            WorkColumn::WaitingTime => self
                .waiting_ms
                .filter(|&w| w > 0)
                .map(format_data_age)
                .unwrap_or_default(),
            WorkColumn::Agent => self.agent.clone(),
            WorkColumn::Machine => {
                if self.machine_stale {
                    format!("{} [stale]", self.machine)
                } else {
                    self.machine.clone()
                }
            }
            WorkColumn::Workspace => self.workspace.clone(),
            WorkColumn::Repo => self.repo.clone(),
            WorkColumn::Branch => self.branch.clone(),
            WorkColumn::FilesChanged => {
                if self.files_changed > 0 {
                    self.files_changed.to_string()
                } else {
                    String::new()
                }
            }
            WorkColumn::Diff => match (self.lines_added, self.lines_removed) {
                (0, 0) => String::new(),
                (a, 0) => format!("+{a}"),
                (0, r) => format!("-{r}"),
                (a, r) => format!("+{a}/-{r}"),
            },
            WorkColumn::CommitsAhead => {
                if self.commits_ahead > 0 {
                    format!("+{}", self.commits_ahead)
                } else {
                    String::new()
                }
            }
            WorkColumn::CommitsBehind => {
                if self.commits_behind > 0 {
                    format!("-{}", self.commits_behind)
                } else {
                    String::new()
                }
            }
            WorkColumn::LastCommitAge => self
                .last_commit_age_ms
                .map(format_data_age)
                .unwrap_or_default(),
            WorkColumn::Conflicts => {
                if self.conflicts > 0 {
                    format!("!{}", self.conflicts)
                } else {
                    String::new()
                }
            }
            WorkColumn::Progress => self.progress_text.clone(),
            WorkColumn::Sidetrack => self.sidetrack_text.clone(),
            WorkColumn::Updated => format_data_age(self.updated_age_ms.max(0)),
        }
    }
}

/// Interactive state for the Work spreadsheet table.
#[derive(Debug, Clone)]
pub struct WorkTableViewState {
    pub sort_col: WorkColumn,
    pub sort_desc: bool,
    pub filter_text: String,
    pub group_by: Option<WorkColumn>,
    pub hidden_cols: BTreeSet<WorkColumn>,
    pub col_order: Vec<WorkColumn>,
    pub col_widths: BTreeMap<WorkColumn, u16>,
    pub scroll_y: usize,
    pub selected_row: usize,
    pub color_rules: Vec<(WorkColumn, String, Color)>,
}

impl Default for WorkTableViewState {
    fn default() -> Self {
        Self {
            sort_col: WorkColumn::Updated,
            sort_desc: false,
            filter_text: String::new(),
            group_by: None,
            hidden_cols: BTreeSet::new(),
            col_order: WorkColumn::ALL.to_vec(),
            col_widths: BTreeMap::new(),
            scroll_y: 0,
            selected_row: 0,
            color_rules: Vec::new(),
        }
    }
}

impl WorkTableViewState {
    #[must_use]
    pub fn visible_columns(&self) -> Vec<WorkColumn> {
        self.col_order
            .iter()
            .copied()
            .filter(|c| !self.hidden_cols.contains(c))
            .collect()
    }

    #[must_use]
    pub fn col_width(&self, col: WorkColumn) -> u16 {
        self.col_widths
            .get(&col)
            .copied()
            .unwrap_or_else(|| col.default_width())
            .max(4)
    }
}

/// Flattened display entry in the virtualized Work table (either a group header or an index into `rows`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WorkDisplayEntry {
    GroupHeader { label: String, count: usize },
    Row(usize),
}

/// Filter, sort, and optionally group `rows` into virtualized display entries without cloning `WorkRowView`s.
#[must_use]
pub fn build_work_display_entries(
    rows: &[WorkRowView],
    state: &WorkTableViewState,
) -> Vec<WorkDisplayEntry> {
    let filter_lower = state.filter_text.trim().to_ascii_lowercase();
    let mut indices: Vec<usize> = rows
        .iter()
        .enumerate()
        .filter(|(_, r)| {
            if filter_lower.is_empty() {
                return true;
            }
            r.title.to_ascii_lowercase().contains(&filter_lower)
                || r.class_name.to_ascii_lowercase().contains(&filter_lower)
                || r.state.to_ascii_lowercase().contains(&filter_lower)
                || r.agent.to_ascii_lowercase().contains(&filter_lower)
                || r.machine.to_ascii_lowercase().contains(&filter_lower)
                || r.workspace.to_ascii_lowercase().contains(&filter_lower)
                || r.repo.to_ascii_lowercase().contains(&filter_lower)
                || r.branch.to_ascii_lowercase().contains(&filter_lower)
        })
        .map(|(i, _)| i)
        .collect();

    indices.sort_by(|&a, &b| {
        let Some(ra) = rows.get(a) else {
            return std::cmp::Ordering::Equal;
        };
        let Some(rb) = rows.get(b) else {
            return std::cmp::Ordering::Equal;
        };
        let ord = compare_rows(ra, rb, state.sort_col).then_with(|| ra.id.cmp(&rb.id));
        if state.sort_desc { ord.reverse() } else { ord }
    });

    let Some(group_col) = state.group_by else {
        return indices.into_iter().map(WorkDisplayEntry::Row).collect();
    };

    let mut groups: BTreeMap<String, Vec<usize>> = BTreeMap::new();
    for idx in indices {
        if let Some(r) = rows.get(idx) {
            let key = r.cell_text(group_col);
            let label = if key.is_empty() {
                "(none)".to_owned()
            } else {
                key
            };
            groups.entry(label).or_default().push(idx);
        }
    }

    let mut out = Vec::with_capacity(rows.len() + groups.len());
    for (label, members) in groups {
        out.push(WorkDisplayEntry::GroupHeader {
            label,
            count: members.len(),
        });
        for idx in members {
            out.push(WorkDisplayEntry::Row(idx));
        }
    }
    out
}

fn compare_rows(a: &WorkRowView, b: &WorkRowView, col: WorkColumn) -> std::cmp::Ordering {
    match col {
        WorkColumn::Title => a.title.cmp(&b.title),
        WorkColumn::Class => a.class_name.cmp(&b.class_name),
        WorkColumn::ClassConfidence => {
            let va = if a.class_confirmed {
                2.0
            } else {
                a.class_confidence.unwrap_or(-1.0)
            };
            let vb = if b.class_confirmed {
                2.0
            } else {
                b.class_confidence.unwrap_or(-1.0)
            };
            va.total_cmp(&vb)
        }
        WorkColumn::State => a.state.cmp(&b.state),
        WorkColumn::WaitingTime => a.waiting_ms.unwrap_or(0).cmp(&b.waiting_ms.unwrap_or(0)),
        WorkColumn::Agent => a.agent.cmp(&b.agent),
        WorkColumn::Machine => a.machine.cmp(&b.machine),
        WorkColumn::Workspace => a.workspace.cmp(&b.workspace),
        WorkColumn::Repo => a.repo.cmp(&b.repo),
        WorkColumn::Branch => a.branch.cmp(&b.branch),
        WorkColumn::FilesChanged => a.files_changed.cmp(&b.files_changed),
        WorkColumn::Diff => {
            (a.lines_added + a.lines_removed).cmp(&(b.lines_added + b.lines_removed))
        }
        WorkColumn::CommitsAhead => a.commits_ahead.cmp(&b.commits_ahead),
        WorkColumn::CommitsBehind => a.commits_behind.cmp(&b.commits_behind),
        WorkColumn::LastCommitAge => a
            .last_commit_age_ms
            .unwrap_or(i64::MAX)
            .cmp(&b.last_commit_age_ms.unwrap_or(i64::MAX)),
        WorkColumn::Conflicts => a.conflicts.cmp(&b.conflicts),
        WorkColumn::Progress => a.progress_text.cmp(&b.progress_text),
        WorkColumn::Sidetrack => a.sidetrack_text.cmp(&b.sidetrack_text),
        WorkColumn::Updated => a.updated_age_ms.cmp(&b.updated_age_ms),
    }
}

/// Pure virtualized renderer for the Work spreadsheet table.
///
/// Only renders rows inside `state.scroll_y .. state.scroll_y + visible_height`, guaranteeing
/// sub-millisecond rendering even with 5,000+ rows.
#[must_use]
pub fn render_work_table(
    title: &str,
    rows: &[WorkRowView],
    entries: &[WorkDisplayEntry],
    state: &WorkTableViewState,
    theme: &Theme,
    size: Size,
) -> (Buffer, Vec<HitRegion>) {
    let area = Rect::new(0, 0, size.width.max(1), size.height.max(1));
    let mut buf = Buffer::empty(area);
    let mut hits = Vec::new();
    let base_style = Style::default().fg(theme.snow()).bg(theme.ice());
    buf.set_style(area, base_style);

    if size.width < 12 || size.height < 3 {
        let short = truncate_to_width(
            &format!("{title} ({} items)", rows.len()),
            usize::from(size.width),
        );
        buf.set_string(0, 0, &short, base_style);
        return (buf, hits);
    }

    // Row 0: title bar + counts + stale indicator
    let stale_machines: BTreeSet<&str> = rows
        .iter()
        .filter(|r| r.machine_stale)
        .map(|r| r.machine.as_str())
        .collect();
    let stale_suffix = if stale_machines.is_empty() {
        String::new()
    } else {
        format!(
            "  ⚠ stale: {}",
            stale_machines.into_iter().collect::<Vec<_>>().join(",")
        )
    };
    let header_bar = format!(" {title}  ({} rows){stale_suffix}", entries.len());
    let header_bar_trunc = truncate_to_width(&header_bar, usize::from(size.width));
    buf.set_string(
        0,
        0,
        &header_bar_trunc,
        Style::default()
            .fg(theme.snow())
            .bg(theme.night())
            .add_modifier(Modifier::BOLD),
    );

    // Compute fitting columns within width: drop empty columns FIRST before hiding any
    // populated column behind `+Nc`.
    let all_vis = state.visible_columns();
    let populated_vis: Vec<WorkColumn> = if rows.is_empty() {
        all_vis.clone()
    } else {
        all_vis
            .iter()
            .copied()
            .filter(|&col| {
                !col.droppable_when_empty()
                    || rows.iter().any(|r| !r.cell_text(col).trim().is_empty())
            })
            .collect()
    };
    let mut fitted: Vec<(WorkColumn, u16, u16)> = Vec::new(); // (col, x, width)
    let mut cur_x = 1u16;
    let reserve_overflow = 5u16;
    for (idx, col) in populated_vis.iter().copied().enumerate() {
        let w = state.col_width(col);
        let remaining_after = populated_vis.len().saturating_sub(idx + 1);
        let right_limit = if remaining_after > 0 {
            size.width.saturating_sub(reserve_overflow)
        } else {
            size.width
        };
        if cur_x + w <= right_limit || fitted.is_empty() {
            let actual_w = w.min(size.width.saturating_sub(cur_x));
            if actual_w >= 4 {
                fitted.push((col, cur_x, actual_w));
                cur_x = cur_x.saturating_add(actual_w + 1);
            }
        } else {
            break;
        }
    }
    let hidden_fit_count = populated_vis.len().saturating_sub(fitted.len());

    // Distribute spare horizontal space (after reserving room for `+Nc` if any) into flexible
    // text columns (`Title`, `Branch`, `Machine`) so no right-hand strip is wasted.
    let badge_reserve = if hidden_fit_count > 0 { 5u16 } else { 0u16 };
    let mut spare = size
        .width
        .saturating_sub(cur_x.saturating_add(badge_reserve));
    for target in [WorkColumn::Title, WorkColumn::Branch, WorkColumn::Machine] {
        if spare == 0 {
            break;
        }
        if let Some(pos) = fitted.iter().position(|(c, _, _)| *c == target) {
            let bonus = spare.min(6);
            if let Some(slot) = fitted.get_mut(pos) {
                slot.2 = slot.2.saturating_add(bonus);
            }
            spare = spare.saturating_sub(bonus);
        }
    }
    // Recompute x offsets cleanly after any bonus width.
    let mut x_cursor = 1u16;
    for slot in &mut fitted {
        slot.1 = x_cursor;
        x_cursor = x_cursor.saturating_add(slot.2 + 1);
    }
    cur_x = x_cursor;

    // Row 1: sticky column headers
    let col_hdr_style = Style::default()
        .fg(theme.fog())
        .bg(theme.ice())
        .add_modifier(Modifier::BOLD | Modifier::UNDERLINED);
    for (col_idx, &(col, x, w)) in fitted.iter().enumerate() {
        let arrow = if col == state.sort_col {
            if state.sort_desc { " ▼" } else { " ▲" }
        } else {
            ""
        };
        let label = format!("{}{arrow}", col.header());
        let cell = format_cell(&label, usize::from(w), col.right_align());
        buf.set_string(x, 1, &cell, col_hdr_style);
        hits.push(HitRegion {
            rect: Rect::new(x, 1, w, 1),
            kind: HitKind::TableHeader {
                column_index: col_idx,
                column_name: col.header().to_owned(),
            },
        });
    }
    if hidden_fit_count > 0 && cur_x < size.width {
        let badge = format!("+{hidden_fit_count}c");
        let badge_t = truncate_to_width(&badge, usize::from(size.width.saturating_sub(cur_x)));
        buf.set_string(
            cur_x,
            1,
            &badge_t,
            Style::default().fg(theme.fog()).bg(theme.ice()),
        );
    }

    // Body rows (virtualized slice)
    let footer_rows = if size.height >= 4 { 1u16 } else { 0u16 };
    let body_top = 2u16;
    let body_h = size.height.saturating_sub(body_top + footer_rows) as usize;
    let start = state
        .scroll_y
        .min(entries.len().saturating_sub(body_h.max(1)));
    let end = (start + body_h).min(entries.len());

    for (vis_idx, entry) in entries.get(start..end).unwrap_or(&[]).iter().enumerate() {
        let y = body_top + vis_idx as u16;
        let abs_idx = start + vis_idx;
        let is_selected = abs_idx == state.selected_row;

        match entry {
            WorkDisplayEntry::GroupHeader { label, count } => {
                let gtxt = truncate_to_width(
                    &format!("▾ {label} ({count})"),
                    usize::from(size.width.saturating_sub(1)),
                );
                let gstyle = Style::default()
                    .fg(theme.ember())
                    .bg(theme.night())
                    .add_modifier(Modifier::BOLD);
                buf.set_style(Rect::new(0, y, size.width, 1), gstyle);
                buf.set_string(1, y, &gtxt, gstyle);
            }
            WorkDisplayEntry::Row(row_idx) => {
                let Some(row) = rows.get(*row_idx) else {
                    continue;
                };
                let row_bg = if is_selected {
                    theme.ridge()
                } else {
                    theme.ice()
                };
                let mut row_fg = theme.snow();
                for (rcol, expected, color) in &state.color_rules {
                    if row.cell_text(*rcol).eq_ignore_ascii_case(expected) {
                        row_fg = *color;
                        break;
                    }
                }
                let row_style = Style::default().fg(row_fg).bg(row_bg);
                buf.set_style(Rect::new(0, y, size.width, 1), row_style);
                if is_selected {
                    buf.set_string(0, y, "▌", Style::default().fg(theme.ember()).bg(row_bg));
                }

                for &(col, x, w) in &fitted {
                    let raw_text = row.cell_text(col);
                    let cell_text = format_cell(&raw_text, usize::from(w), col.right_align());
                    let cell_fg = match col {
                        WorkColumn::Class => row.class_color.unwrap_or(row_fg),
                        WorkColumn::State => state_color(&row.state, theme),
                        WorkColumn::Conflicts if row.conflicts > 0 => theme.crit(),
                        WorkColumn::Diff if row.lines_added > 0 && row.lines_removed == 0 => {
                            theme.ok()
                        }
                        WorkColumn::Diff if row.lines_removed > row.lines_added => theme.warn(),
                        WorkColumn::Diff if row.lines_added > 0 => theme.ok(),
                        WorkColumn::Machine if row.machine_stale => theme.warn(),
                        WorkColumn::Sidetrack if row.sidetrack_text.starts_with("sidetrack") => {
                            theme.warn()
                        }
                        _ => row_fg,
                    };
                    buf.set_string(x, y, &cell_text, Style::default().fg(cell_fg).bg(row_bg));
                }

                hits.push(HitRegion {
                    rect: Rect::new(0, y, size.width, 1),
                    kind: HitKind::TableCell {
                        row_index: *row_idx,
                        column_index: 0,
                    },
                });
            }
        }
    }

    // Footer row
    if footer_rows > 0 {
        let fy = size.height - 1;
        let shown_lo = if entries.is_empty() { 0 } else { start + 1 };
        let footer = format!(
            " Showing {shown_lo}-{end} of {}  |  sort: {}  |  filter: {}",
            entries.len(),
            state.sort_col.header(),
            if state.filter_text.is_empty() {
                "none"
            } else {
                &state.filter_text
            }
        );
        let footer_t = truncate_to_width(&footer, usize::from(size.width));
        buf.set_string(
            0,
            fy,
            &footer_t,
            Style::default().fg(theme.fog()).bg(theme.night()),
        );
    }

    (buf, hits)
}

/// Pure view-model for one Note card on the Notes idea board.
#[derive(Debug, Clone)]
pub struct NoteCardView {
    pub id: String,
    pub column_name: String,
    pub body: String,
    pub author_label: String,
    pub age_label: String,
    pub class_label: Option<String>,
    pub link_count: usize,
}

/// Display layout for the Notes idea board.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NotesLayoutMode {
    Cards,
    List,
}

/// Pure renderer for the Notes idea board (columns of cards OR compact list view).
#[must_use]
pub fn render_notes_board(
    notes: &[NoteCardView],
    mode: NotesLayoutMode,
    theme: &Theme,
    size: Size,
) -> Buffer {
    let area = Rect::new(0, 0, size.width.max(1), size.height.max(1));
    let mut buf = Buffer::empty(area);
    let base = Style::default().fg(theme.snow()).bg(theme.ice());
    buf.set_style(area, base);

    let title = truncate_to_width(
        &format!(" Notes Idea Board ({} notes)", notes.len()),
        usize::from(size.width),
    );
    buf.set_string(
        0,
        0,
        &title,
        Style::default()
            .fg(theme.snow())
            .bg(theme.night())
            .add_modifier(Modifier::BOLD),
    );
    if size.height <= 1 {
        return buf;
    }

    match mode {
        NotesLayoutMode::List => {
            let max_rows = usize::from(size.height.saturating_sub(2));
            for (idx, note) in notes.iter().take(max_rows).enumerate() {
                let y = 1 + idx as u16;
                let links = if note.link_count > 0 {
                    format!(" [{} links]", note.link_count)
                } else {
                    String::new()
                };
                let line = format!(
                    " [{}] ({}, {}){} {}",
                    note.column_name,
                    note.author_label,
                    note.age_label,
                    links,
                    note.body.replace('\n', " ")
                );
                let trunc = truncate_to_width(&line, usize::from(size.width));
                buf.set_string(0, y, &trunc, base);
            }
            let hidden = notes.len().saturating_sub(max_rows);
            if hidden > 0 {
                let msg = format!(" +{hidden} more notes");
                buf.set_string(
                    0,
                    size.height - 1,
                    truncate_to_width(&msg, usize::from(size.width)),
                    Style::default().fg(theme.fog()).bg(theme.ice()),
                );
            }
        }
        NotesLayoutMode::Cards => {
            let mut cols: BTreeMap<&str, Vec<&NoteCardView>> = BTreeMap::new();
            for n in notes {
                cols.entry(n.column_name.as_str()).or_default().push(n);
            }
            if cols.is_empty() {
                buf.set_string(
                    1,
                    2,
                    "No notes yet. Add one with `tuifana note TEXT`.",
                    Style::default().fg(theme.fog()).bg(theme.ice()),
                );
                return buf;
            }
            let col_count = cols.len().clamp(1, 4);
            let col_w = (usize::from(size.width) / col_count).max(12);
            for (cidx, (col_name, cards)) in cols.into_iter().take(col_count).enumerate() {
                let x = (cidx * col_w) as u16;
                if x >= size.width {
                    break;
                }
                let avail_w = col_w.min(usize::from(size.width - x)).saturating_sub(1);
                let hdr = truncate_to_width(&format!(" {col_name} ({})", cards.len()), avail_w);
                buf.set_string(
                    x,
                    1,
                    &hdr,
                    Style::default()
                        .fg(theme.ember())
                        .bg(theme.ice())
                        .add_modifier(Modifier::BOLD | Modifier::UNDERLINED),
                );
                let mut y = 2u16;
                let mut shown = 0usize;
                for card in &cards {
                    if y + 2 > size.height {
                        break;
                    }
                    let line1 =
                        truncate_to_width(&format!(" • {}", card.body.replace('\n', " ")), avail_w);
                    let meta = truncate_to_width(
                        &format!(
                            "   {} · {} · {} links",
                            card.author_label, card.age_label, card.link_count
                        ),
                        avail_w,
                    );
                    buf.set_string(x, y, &line1, base);
                    buf.set_string(
                        x,
                        y + 1,
                        &meta,
                        Style::default().fg(theme.fog()).bg(theme.ice()),
                    );
                    y = y.saturating_add(2);
                    shown += 1;
                }
                let hidden = cards.len().saturating_sub(shown);
                if hidden > 0 && y < size.height {
                    let more = truncate_to_width(&format!("   +{hidden} more"), avail_w);
                    buf.set_string(
                        x,
                        y,
                        &more,
                        Style::default().fg(theme.fog()).bg(theme.ice()),
                    );
                }
            }
        }
    }

    buf
}

fn state_color(state: &str, theme: &Theme) -> Color {
    match state.to_ascii_lowercase().as_str() {
        "working" | "running" => theme.ok(),
        "blocked" | "waiting" => theme.warn(),
        "failed" | "error" => theme.crit(),
        "done" => theme.ember(),
        _ => theme.fog(),
    }
}

fn format_cell(s: &str, width: usize, right_align: bool) -> String {
    let trunc = truncate_to_width(s, width);
    let used = unicode_width::UnicodeWidthStr::width(trunc.as_str());
    let pad = width.saturating_sub(used);
    if right_align {
        format!("{}{trunc}", " ".repeat(pad))
    } else {
        format!("{trunc}{}", " ".repeat(pad))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::{ColorMode, ThemeName};
    use std::time::Instant;

    #[test]
    fn renders_5000_work_rows_well_within_16ms_frame_budget() {
        let mut rows = Vec::with_capacity(5_000);
        for i in 0..5_000usize {
            rows.push(WorkRowView {
                id: format!("w-{i}"),
                title: format!("Implement feature #{i}"),
                class_id: Some("cls-feat".to_owned()),
                class_name: if i % 5 == 0 {
                    "?".to_owned()
                } else {
                    "Feature".to_owned()
                },
                class_color: None,
                class_confirmed: i % 3 == 0,
                class_confidence: Some(0.84),
                state: match i % 4 {
                    0 => "working",
                    1 => "blocked",
                    2 => "idle",
                    _ => "done",
                }
                .to_owned(),
                waiting_ms: if i % 4 == 1 { Some(45_000) } else { None },
                agent: "claude".to_owned(),
                pane_id: Some(format!("pane-{i}")),
                machine: "local".to_owned(),
                machine_stale: false,
                workspace: format!("ws-{}", i % 8),
                repo: "tuifana".to_owned(),
                branch: format!("feat/item-{i}"),
                files_changed: (i % 12) as u32,
                lines_added: (i % 300) as u32,
                lines_removed: (i % 90) as u32,
                commits_ahead: (i % 5) as u32,
                commits_behind: 0,
                last_commit_age_ms: Some(120_000),
                conflicts: 0,
                progress_text: if i % 2 == 0 {
                    "3/5".to_owned()
                } else {
                    String::new()
                },
                sidetrack_text: String::new(),
                updated_age_ms: (i as i64) * 1_000,
            });
        }

        let theme = Theme::from_name(ThemeName::Kaamos, ColorMode::TrueColor);
        let mut state = WorkTableViewState::default();
        let entries = build_work_display_entries(&rows, &state);
        assert_eq!(entries.len(), 5_000);

        let mut max_ms = 0.0_f64;
        for step in 0..20 {
            state.scroll_y = step * 240;
            state.selected_row = state.scroll_y;
            let t0 = Instant::now();
            let (buf, hits) =
                render_work_table("Work", &rows, &entries, &state, &theme, Size::new(140, 36));
            let dt_ms = t0.elapsed().as_secs_f64() * 1_000.0;
            if dt_ms > max_ms {
                max_ms = dt_ms;
            }
            assert_eq!(buf.area.width, 140);
            assert!(!hits.is_empty());
        }
        assert!(
            max_ms < 16.0,
            "5,000-row virtualized scroll frame took {max_ms:.2}ms (exceeds 16ms budget)"
        );
    }
}
