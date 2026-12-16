//! Standalone `tuifana work` and `tuifana note` commands (M2.45).
//!
//! Useful completely standalone without Grafana, across one or several machines.

use crate::RenderFormat;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};
use tuifana_classify::{ClassifyCandidate, ClassifyProvider, ClassifyRequest, RulesBm25Classifier};
use tuifana_model::time::format_age_ms;
use tuifana_render::work_board::{
    NoteCardView, NotesLayoutMode, WorkColumn, WorkRowView, WorkTableViewState,
    build_work_display_entries, render_notes_board, render_work_table,
};
use tuifana_render::{
    ColorMode, Theme, ThemeName, buffer_to_ansi, buffer_to_plain_text, buffer_to_svg,
};
use tuifana_source::git_facts::{SafeGitConfig, inspect_git_worktree_safe};
use tuifana_source::herdr::{default_herdr_socket_path, fetch_herdr_snapshot};
use tuifana_source::work_remote::{MultiMachineWorkSync, RemoteMachineSpec};
use tuifana_store::{
    AutoPage, ClassSuggestion, DEFAULT_CLASS_CONFIDENCE_THRESHOLD, NoteAuthor, NoteLink, WorkClass,
    WorkItem, WorkItemKind, WorkStore,
};

pub struct NoteCmdArgs<'a> {
    pub db: Option<PathBuf>,
    pub text: &'a str,
    pub column: &'a str,
    pub agent: Option<&'a str>,
    pub id: Option<&'a str>,
    pub link_work: Option<&'a str>,
    pub link_panel: Option<&'a str>,
    pub link_commit: Option<&'a str>,
    pub link_url: Option<&'a str>,
    pub json: bool,
}

pub struct WorkCmdArgs<'a> {
    pub db: Option<PathBuf>,
    pub demo: bool,
    pub once: bool,
    pub herdr_socket: Option<PathBuf>,
    pub no_herdr: bool,
    pub notes_mode: &'a str,
    pub sort: &'a str,
    pub desc: bool,
    pub filter: &'a str,
    pub group_by: Option<&'a str>,
    pub page: Option<PathBuf>,
    pub remotes: Vec<String>,
    pub scan_repos: Vec<PathBuf>,
    pub export_json: bool,
    pub export_md: bool,
    pub width: u16,
    pub height: u16,
    pub theme: &'a str,
    pub format: RenderFormat,
    pub color_mode: &'a str,
}

pub fn default_work_db_path() -> PathBuf {
    if let Some(data_home) = std::env::var_os("XDG_DATA_HOME") {
        return PathBuf::from(data_home).join("tuifana").join("work.db");
    }
    if let Some(home) = std::env::var_os("HOME") {
        return PathBuf::from(home)
            .join(".local")
            .join("share")
            .join("tuifana")
            .join("work.db");
    }
    std::env::temp_dir().join("tuifana-work.db")
}

pub fn cmd_note(args: NoteCmdArgs<'_>) -> Result<(), String> {
    let db_path = args.db.unwrap_or_else(default_work_db_path);
    let mut store =
        WorkStore::open(&db_path).map_err(|e| format!("failed to open work store: {e}"))?;
    let now_ms = now_epoch_ms();
    let note_id = args
        .id
        .map(ToOwned::to_owned)
        .unwrap_or_else(|| format!("n-{now_ms}-{}", std::process::id()));
    let author = match args.agent {
        Some(name) if !name.trim().is_empty() => NoteAuthor::Agent(name.trim().to_owned()),
        _ => NoteAuthor::Person,
    };

    let mut links = Vec::new();
    if let Some(w) = args.link_work {
        links.push(NoteLink::WorkItem(w.to_owned()));
    }
    if let Some(p) = args.link_panel {
        links.push(NoteLink::Panel(p.to_owned()));
    }
    if let Some(c) = args.link_commit {
        links.push(NoteLink::Commit(c.to_owned()));
    }
    if let Some(u) = args.link_url {
        links.push(NoteLink::Url(u.to_owned()));
    }

    let note = store
        .add_note(note_id, args.column, args.text, author, links, now_ms)
        .map_err(|e| format!("failed to save note: {e}"))?;

    if args.json {
        let out = serde_json::to_string_pretty(&note.to_agent_data_envelope())
            .map_err(|e| format!("json serialize error: {e}"))?;
        println!("{out}");
    } else {
        println!(
            "saved note {} in [{}] ({})",
            note.id,
            note.column_name,
            note.author.display_name()
        );
    }
    Ok(())
}

pub fn cmd_work(args: WorkCmdArgs<'_>) -> Result<(), String> {
    let theme_name = ThemeName::parse(args.theme).ok_or_else(|| {
        format!(
            "unknown theme '{}' (expected kaamos, paper, or mono)",
            args.theme
        )
    })?;
    let color_mode = crate::resolve_color_mode(
        args.color_mode,
        theme_name,
        if args.once { Some(args.format) } else { None },
    )?;
    let theme = Theme::from_name(theme_name, color_mode);

    let now_ms = now_epoch_ms();
    let mut store = if args.demo {
        seed_demo_work_store(now_ms)?
    } else {
        let db_path = args.db.unwrap_or_else(default_work_db_path);
        WorkStore::open(&db_path).map_err(|e| format!("failed to open work store: {e}"))?
    };

    // Automatically populate rows from live herdr agents joined with safe read-only git worktree
    // facts (no `--scan-repo` needed). If herdr socket is absent, proceed quietly with stored rows.
    let mut herdr_notice: Option<String> = None;
    if !args.demo && !args.no_herdr {
        let herdr_sock = args.herdr_socket.unwrap_or_else(default_herdr_socket_path);
        if herdr_sock.exists() {
            let rt = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .map_err(|e| format!("tokio runtime failed: {e}"))?;
            match rt.block_on(fetch_herdr_snapshot(&herdr_sock)) {
                Ok(snap) => {
                    ingest_herdr_snapshot_into_work_store(&mut store, &snap, now_ms)?;
                }
                Err(e) => {
                    herdr_notice = Some(format!("herdr error: {e}"));
                }
            }
        }
    }

    // Safe read-only git scan for any requested `--scan-repo` directories.
    for (idx, repo_path) in args.scan_repos.iter().enumerate() {
        let facts = inspect_git_worktree_safe(repo_path, SafeGitConfig::default())
            .map_err(|e| format!("safe git scan failed for '{}': {e}", repo_path.display()))?;
        let mut item = WorkItem::new(
            format!("repo-scan-{idx}-{}", facts.repo_name),
            format!("{} ({})", facts.repo_name, facts.branch),
            now_ms,
        );
        item.kind = WorkItemKind::WorktreeOnly;
        item.state = if facts.conflicts > 0 {
            "blocked".to_owned()
        } else if facts.files_changed > 0 {
            "working".to_owned()
        } else {
            "idle".to_owned()
        };
        item.repo = facts.repo_name;
        item.branch = facts.branch;
        item.files_changed = facts.files_changed;
        item.lines_added = facts.lines_added;
        item.lines_removed = facts.lines_removed;
        item.commits_ahead = facts.commits_ahead;
        item.commits_behind = facts.commits_behind;
        item.last_commit_ms = facts.last_commit_ms;
        item.conflicts = facts.conflicts;
        store
            .upsert_work_item(&item)
            .map_err(|e| format!("upsert scanned repo failed: {e}"))?;
    }

    // Run rules+BM25 suggestions on unconfirmed items if classes exist.
    let classes = store
        .list_classes(false)
        .map_err(|e| format!("list classes failed: {e}"))?;
    if !classes.is_empty() {
        let clf = RulesBm25Classifier::default();
        let candidates: Vec<ClassifyCandidate> = classes
            .iter()
            .map(|c| ClassifyCandidate {
                id: c.id.clone(),
                name: c.name.clone(),
                description: c.description.clone(),
                examples: c.examples.clone(),
                keywords: vec![c.name.clone()],
            })
            .collect();
        let _ = store.apply_reclassify_unconfirmed(|item| {
            let req = ClassifyRequest {
                text: format!("{} {} {}", item.title, item.repo, item.branch),
                tags: BTreeMap::from([
                    ("repo".to_owned(), item.repo.clone()),
                    ("state".to_owned(), item.state.clone()),
                ]),
                candidates: candidates.clone(),
            };
            let resp = clf.classify(&req).ok()?;
            let top = resp.top()?;
            Some(ClassSuggestion {
                class_id: top.candidate_id.clone(),
                confidence: top.score,
                reason: top.reason.clone(),
            })
        });
    }

    if args.export_json {
        let dump = store
            .export_json()
            .map_err(|e| format!("export JSON failed: {e}"))?;
        println!("{dump}");
        return Ok(());
    }
    if args.export_md {
        let dump = store
            .export_markdown()
            .map_err(|e| format!("export Markdown failed: {e}"))?;
        println!("{dump}");
        return Ok(());
    }

    // Optional AutoPage filter file (strictly data-only, never executes commands).
    let active_page: Option<AutoPage> = match &args.page {
        Some(path) => {
            let raw = std::fs::read_to_string(path)
                .map_err(|e| format!("failed to read auto page '{}': {e}", path.display()))?;
            let page: AutoPage = serde_json::from_str(&raw)
                .map_err(|e| format!("invalid auto page '{}': {e}", path.display()))?;
            page.validate().map_err(|e| e.to_string())?;
            Some(page)
        }
        None => None,
    };

    // Poll any SSH-forwarded remote Unix sockets (`--remote machine=/path/to/sock`).
    let mut remote_rows = Vec::new();
    let mut stale_machines = std::collections::BTreeSet::new();
    if !args.remotes.is_empty() {
        let mut specs = Vec::new();
        for raw in &args.remotes {
            let Some((machine, sock)) = raw.split_once('=') else {
                return Err(format!(
                    "invalid --remote '{raw}' (expected machine=/path/to/socket.sock)"
                ));
            };
            specs.push(RemoteMachineSpec {
                machine: machine.trim().to_owned(),
                socket_path: PathBuf::from(sock.trim()),
            });
        }
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .map_err(|e| format!("tokio runtime failed: {e}"))?;
        let mut sync = MultiMachineWorkSync::new(specs, 500);
        rt.block_on(sync.poll_all(now_ms));
        for st in sync.machine_states() {
            if st.stale {
                stale_machines.insert(st.spec.machine.clone());
            }
        }
        remote_rows = sync.all_remote_rows();
    }

    let mut all_items = store
        .list_work_items(false)
        .map_err(|e| format!("list work items failed: {e}"))?;
    all_items.extend(remote_rows);
    if let Some(ref page) = active_page {
        all_items.retain(|it| page.matches(it, DEFAULT_CLASS_CONFIDENCE_THRESHOLD));
    }

    let notes = store
        .list_notes(false)
        .map_err(|e| format!("list notes failed: {e}"))?;
    let class_map: BTreeMap<String, &WorkClass> =
        classes.iter().map(|c| (c.id.clone(), c)).collect();

    let row_views: Vec<WorkRowView> = all_items
        .iter()
        .map(|it| {
            let eff_id = it.effective_class_id(DEFAULT_CLASS_CONFIDENCE_THRESHOLD);
            let cls = eff_id.and_then(|cid| class_map.get(cid).copied());
            let class_name = cls
                .map(|c| c.name.clone())
                .unwrap_or_else(|| "?".to_owned());
            let class_color = cls
                .and_then(|c| tuifana_model::color::parse_color_spec(&c.color))
                .and_then(|spec| match spec {
                    tuifana_model::color::ColorSpec::Rgb(rgb) => Some(theme.adapt_rgb(rgb)),
                    _ => None,
                });
            WorkRowView {
                id: it.id.clone(),
                title: it.title.clone(),
                class_id: eff_id.map(ToOwned::to_owned),
                class_name,
                class_color,
                class_confirmed: it.class_confirmed_by_human,
                class_confidence: it.class_confidence,
                state: it.state.clone(),
                waiting_ms: it.waiting_since_ms.map(|s| now_ms.saturating_sub(s)),
                agent: it.agent.clone().unwrap_or_default(),
                pane_id: it.pane_id.clone(),
                machine: it.machine.clone(),
                machine_stale: stale_machines.contains(&it.machine)
                    || (args.demo && it.machine == "gpu-box-2"),
                workspace: it.workspace.clone(),
                repo: it.repo.clone(),
                branch: it.branch.clone(),
                files_changed: it.files_changed,
                lines_added: it.lines_added,
                lines_removed: it.lines_removed,
                commits_ahead: it.commits_ahead,
                commits_behind: it.commits_behind,
                last_commit_age_ms: it.last_commit_ms.map(|ts| now_ms.saturating_sub(ts)),
                conflicts: it.conflicts,
                progress_text: it.format_progress(),
                sidetrack_text: String::new(),
                updated_age_ms: now_ms.saturating_sub(it.updated_ms),
            }
        })
        .collect();

    let note_views: Vec<NoteCardView> = notes
        .iter()
        .map(|n| NoteCardView {
            id: n.id.clone(),
            column_name: n.column_name.clone(),
            body: n.body.clone(),
            author_label: n.author.display_name().to_owned(),
            age_label: format_age_ms(now_ms.saturating_sub(n.updated_ms).max(0)),
            class_label: n
                .class_id
                .as_deref()
                .and_then(|cid| class_map.get(cid))
                .map(|c| c.name.clone()),
            link_count: n.links.len(),
        })
        .collect();

    let mut table_state = WorkTableViewState {
        sort_col: WorkColumn::parse(args.sort).unwrap_or(WorkColumn::Updated),
        sort_desc: args.desc,
        filter_text: args.filter.to_owned(),
        group_by: args.group_by.and_then(WorkColumn::parse),
        ..WorkTableViewState::default()
    };
    let notes_layout = if args.notes_mode.eq_ignore_ascii_case("list") {
        NotesLayoutMode::List
    } else {
        NotesLayoutMode::Cards
    };

    let base_title = active_page
        .as_ref()
        .map(|p| format!("TUIFANA Work — {}", p.title))
        .unwrap_or_else(|| "TUIFANA Work".to_owned());
    let board_title = if let Some(ref err) = herdr_notice {
        format!("{base_title}  [{err}]")
    } else {
        base_title
    };

    if args.once {
        let entries = build_work_display_entries(&row_views, &table_state);
        let w = args.width.max(40);
        let total_h = args.height.max(12);
        let table_h = (total_h * 2 / 3).max(8);
        let notes_h = total_h.saturating_sub(table_h).max(4);
        let (tbuf, _) = render_work_table(
            &board_title,
            &row_views,
            &entries,
            &table_state,
            &theme,
            ratatui::layout::Size::new(w, table_h),
        );
        let nbuf = render_notes_board(
            &note_views,
            notes_layout,
            &theme,
            ratatui::layout::Size::new(w, notes_h),
        );

        let combined_h = table_h + notes_h;
        let mut out_buf =
            ratatui::buffer::Buffer::empty(ratatui::layout::Rect::new(0, 0, w, combined_h));
        tuifana_render::blit_buffer(
            &tbuf,
            &mut out_buf,
            ratatui::layout::Rect::new(0, 0, w, table_h),
        );
        tuifana_render::blit_buffer(
            &nbuf,
            &mut out_buf,
            ratatui::layout::Rect::new(0, table_h, w, notes_h),
        );

        match args.format {
            RenderFormat::Ansi => print!("{}", buffer_to_ansi(&out_buf, color_mode)),
            RenderFormat::Text => print!("{}", buffer_to_plain_text(&out_buf)),
            RenderFormat::Svg => print!("{}", buffer_to_svg(&out_buf, &theme)),
        }
        return Ok(());
    }

    // Interactive standalone `tuifana work` TUI (restores terminal on exit/panic/signals).
    run_interactive_work_tui(
        &board_title,
        &row_views,
        &note_views,
        &mut table_state,
        notes_layout,
        &theme,
        color_mode,
    )
}

fn run_interactive_work_tui(
    title: &str,
    rows: &[WorkRowView],
    notes: &[NoteCardView],
    state: &mut WorkTableViewState,
    mut notes_mode: NotesLayoutMode,
    theme: &Theme,
    color_mode: ColorMode,
) -> Result<(), String> {
    use crossterm::event::{self, Event, KeyCode, KeyEventKind, KeyModifiers};
    use crossterm::terminal::{EnterAlternateScreen, LeaveAlternateScreen};
    use std::io::Write;
    use std::time::Duration;

    struct Guard;
    impl Drop for Guard {
        fn drop(&mut self) {
            let _ = crossterm::terminal::disable_raw_mode();
            let mut out = std::io::stdout();
            let _ = crossterm::execute!(out, crossterm::cursor::Show, LeaveAlternateScreen);
            let _ = out.flush();
        }
    }

    crossterm::terminal::enable_raw_mode().map_err(|e| format!("enable raw mode failed: {e}"))?;
    let mut stdout = std::io::stdout();
    crossterm::execute!(stdout, EnterAlternateScreen, crossterm::cursor::Hide)
        .map_err(|e| format!("enter alt screen failed: {e}"))?;
    let _guard = Guard;

    let mut entries = build_work_display_entries(rows, state);
    let mut sort_idx = WorkColumn::ALL
        .iter()
        .position(|&c| c == state.sort_col)
        .unwrap_or(0);

    loop {
        let (cols, term_rows) = crossterm::terminal::size().unwrap_or((120, 34));
        let w = cols.max(20);
        let h = term_rows.max(10);
        let table_h = (h.saturating_sub(1) * 2 / 3).max(6);
        let notes_h = h.saturating_sub(table_h + 1).max(3);

        let (tbuf, _) = render_work_table(
            title,
            rows,
            &entries,
            state,
            theme,
            ratatui::layout::Size::new(w, table_h),
        );
        let nbuf = render_notes_board(
            notes,
            notes_mode,
            theme,
            ratatui::layout::Size::new(w, notes_h),
        );
        let mut frame = ratatui::buffer::Buffer::empty(ratatui::layout::Rect::new(0, 0, w, h));
        tuifana_render::blit_buffer(
            &tbuf,
            &mut frame,
            ratatui::layout::Rect::new(0, 0, w, table_h),
        );
        tuifana_render::blit_buffer(
            &nbuf,
            &mut frame,
            ratatui::layout::Rect::new(0, table_h, w, notes_h),
        );
        let hints = " j/k move · s sort · r reverse · m cards/list · q quit";
        frame.set_string(
            0,
            h - 1,
            tuifana_render::text::truncate_to_width(hints, usize::from(w)),
            ratatui::style::Style::default()
                .fg(theme.fog())
                .bg(theme.night()),
        );

        let ansi = buffer_to_ansi(&frame, color_mode);
        let _ = write!(stdout, "\x1b[H{ansi}");
        let _ = stdout.flush();

        if event::poll(Duration::from_millis(100)).unwrap_or(false)
            && let Ok(Event::Key(k)) = event::read()
            && k.kind == KeyEventKind::Press
        {
            match k.code {
                KeyCode::Char('q') | KeyCode::Esc => break,
                KeyCode::Char('c') if k.modifiers.contains(KeyModifiers::CONTROL) => break,
                KeyCode::Down | KeyCode::Char('j') if state.selected_row + 1 < entries.len() => {
                    state.selected_row += 1;
                    let body_h = usize::from(table_h.saturating_sub(3)).max(1);
                    if state.selected_row >= state.scroll_y + body_h {
                        state.scroll_y = state.selected_row + 1 - body_h;
                    }
                }
                KeyCode::Up | KeyCode::Char('k') if state.selected_row > 0 => {
                    state.selected_row -= 1;
                    if state.selected_row < state.scroll_y {
                        state.scroll_y = state.selected_row;
                    }
                }
                KeyCode::Char('s') => {
                    sort_idx = (sort_idx + 1) % WorkColumn::ALL.len();
                    if let Some(&col) = WorkColumn::ALL.get(sort_idx) {
                        state.sort_col = col;
                        entries = build_work_display_entries(rows, state);
                    }
                }
                KeyCode::Char('r') => {
                    state.sort_desc = !state.sort_desc;
                    entries = build_work_display_entries(rows, state);
                }
                KeyCode::Char('m') => {
                    notes_mode = match notes_mode {
                        NotesLayoutMode::Cards => NotesLayoutMode::List,
                        NotesLayoutMode::List => NotesLayoutMode::Cards,
                    };
                }
                _ => {}
            }
        }
    }
    Ok(())
}

fn seed_demo_work_store(now_ms: i64) -> Result<WorkStore, String> {
    let mut store = WorkStore::open_in_memory().map_err(|e| e.to_string())?;
    let classes = [
        WorkClass {
            id: "cls-inc".to_owned(),
            name: "Incident".to_owned(),
            color: "#FF5470".to_owned(),
            description: "Production outage, 5xx errors, rollback, saturation".to_owned(),
            examples: vec!["checkout db pool saturation rollback".to_owned()],
            sort_order: 0,
            archived: false,
        },
        WorkClass {
            id: "cls-feat".to_owned(),
            name: "Feature".to_owned(),
            color: "#4DE1C1".to_owned(),
            description: "New TUI panel, table column, dashboard layout".to_owned(),
            examples: vec!["add work table virtualization".to_owned()],
            sort_order: 1,
            archived: false,
        },
        WorkClass {
            id: "cls-infra".to_owned(),
            name: "Infra".to_owned(),
            color: "#8C9EFF".to_owned(),
            description: "CI build, rust toolchain, sqlite WAL storage, ssh sync".to_owned(),
            examples: vec!["sqlite WAL batch throughput".to_owned()],
            sort_order: 2,
            archived: false,
        },
    ];
    for c in &classes {
        store.create_class(c).map_err(|e| e.to_string())?;
    }

    let mut w1 = WorkItem::new(
        "w-1",
        "Mitigate checkout 5xx pool exhaustion",
        now_ms - 18_000,
    );
    w1.state = "working".to_owned();
    w1.agent = Some("claude".to_owned());
    w1.pane_id = Some("pane-101".to_owned());
    w1.machine = "local".to_owned();
    w1.workspace = "checkout".to_owned();
    w1.repo = "nordshop-checkout".to_owned();
    w1.branch = "fix/pool-cap".to_owned();
    w1.files_changed = 4;
    w1.lines_added = 86;
    w1.lines_removed = 21;
    w1.commits_ahead = 2;
    w1.last_commit_ms = Some(now_ms - 420_000);
    w1.progress_done = Some(3);
    w1.progress_total = Some(5);
    store.upsert_work_item(&w1).map_err(|e| e.to_string())?;
    store
        .confirm_work_class("w-1", "cls-inc", now_ms - 18_000)
        .map_err(|e| e.to_string())?;

    let mut w2 = WorkItem::new("w-2", "Add virtualized Work table view", now_ms - 45_000);
    w2.state = "blocked".to_owned();
    w2.waiting_since_ms = Some(now_ms - 190_000);
    w2.agent = Some("codex".to_owned());
    w2.pane_id = Some("pane-102".to_owned());
    w2.machine = "local".to_owned();
    w2.workspace = "tuifana".to_owned();
    w2.repo = "tuifana".to_owned();
    w2.branch = "feat/m245-work".to_owned();
    w2.files_changed = 7;
    w2.lines_added = 412;
    w2.lines_removed = 34;
    w2.commits_ahead = 3;
    w2.last_commit_ms = Some(now_ms - 900_000);
    store.upsert_work_item(&w2).map_err(|e| e.to_string())?;

    let mut w3 = WorkItem::new("w-3", "Benchmark WAL ingest on NVMe", now_ms - 600_000);
    w3.state = "done".to_owned();
    w3.agent = Some("antigravity".to_owned());
    w3.machine = "gpu-box-2".to_owned();
    w3.workspace = "bench".to_owned();
    w3.repo = "tuifana".to_owned();
    w3.branch = "perf/wal-batch".to_owned();
    w3.files_changed = 2;
    w3.lines_added = 95;
    w3.lines_removed = 12;
    w3.last_commit_ms = Some(now_ms - 1_800_000);
    w3.progress_done = Some(4);
    w3.progress_total = Some(4);
    store.upsert_work_item(&w3).map_err(|e| e.to_string())?;

    let mut w4 = WorkItem::new(
        "w-4",
        "Clean up quarterly archive notes",
        now_ms - 3_600_000,
    );
    w4.kind = WorkItemKind::WorktreeOnly;
    w4.state = "idle".to_owned();
    w4.machine = "local".to_owned();
    w4.repo = "docs-archive".to_owned();
    w4.branch = "main".to_owned();
    store.upsert_work_item(&w4).map_err(|e| e.to_string())?;

    let _ = store.add_note(
        "n-1",
        "inbox",
        "Verify max_open_conns cap across eu-north-1 replicas",
        NoteAuthor::Person,
        vec![NoteLink::WorkItem("w-1".to_owned())],
        now_ms - 300_000,
    );
    let _ = store.add_note(
        "n-2",
        "next",
        "Write SSH socket forwarding guide for multi-machine work",
        NoteAuthor::Person,
        vec![],
        now_ms - 1_200_000,
    );
    let _ = store.add_note(
        "n-3",
        "parked",
        "Observed 142ms SIGKILL loss window on WAL flush interval 250ms",
        NoteAuthor::Agent("antigravity".to_owned()),
        vec![NoteLink::WorkItem("w-3".to_owned())],
        now_ms - 2_400_000,
    );

    Ok(store)
}

fn ingest_herdr_snapshot_into_work_store(
    store: &mut WorkStore,
    snap: &tuifana_source::herdr::SessionSnapshot,
    now_ms: i64,
) -> Result<(), String> {
    use std::collections::{BTreeSet, HashMap};
    use tuifana_source::git_facts::GitWorktreeFacts;

    let ws_map: HashMap<&str, &tuifana_source::herdr::WorkspaceInfo> = snap
        .workspaces
        .iter()
        .map(|w| (w.workspace_id.as_str(), w))
        .collect();

    // Cache safe read-only git inspection per checkout directory so multiple agents in the same
    // worktree do not re-run git unnecessarily.
    let mut git_cache: HashMap<String, Option<GitWorktreeFacts>> = HashMap::new();
    let mut inspect_cached = |dir: &str| -> Option<GitWorktreeFacts> {
        if let Some(cached) = git_cache.get(dir) {
            return cached.clone();
        }
        let path = Path::new(dir);
        let res = if path.is_dir() {
            inspect_git_worktree_safe(path, SafeGitConfig::default()).ok()
        } else {
            None
        };
        git_cache.insert(dir.to_owned(), res.clone());
        res
    };

    let mut seen_panes: BTreeSet<String> = BTreeSet::new();
    let mut workspaces_with_agents: BTreeSet<String> = BTreeSet::new();

    for agent in &snap.agents {
        seen_panes.insert(agent.pane_id.clone());
        workspaces_with_agents.insert(agent.workspace_id.clone());
        let ws = ws_map.get(agent.workspace_id.as_str()).copied();

        let dir_candidate = agent.effective_cwd().or_else(|| {
            ws.and_then(|w| w.worktree.as_ref())
                .map(|wt| wt.effective_path())
                .filter(|p| !p.is_empty())
        });
        let git = dir_candidate.and_then(&mut inspect_cached);

        let ws_label = ws
            .map(|w| {
                if w.label.is_empty() {
                    w.workspace_id.as_str()
                } else {
                    w.label.as_str()
                }
            })
            .unwrap_or(agent.workspace_id.as_str());
        let mut item = WorkItem::new(
            format!("herdr:{}", agent.pane_id),
            agent.display_label_in_workspace(Some(ws_label)),
            now_ms,
        );
        item.kind = WorkItemKind::AgentWorktree;
        item.state = agent.agent_status.as_str().to_owned();
        item.agent = agent.agent_kind();
        item.pane_id = Some(agent.pane_id.clone());
        item.machine = "local".to_owned();
        item.workspace = ws
            .map(|w| {
                if w.label.is_empty() {
                    w.workspace_id.clone()
                } else {
                    w.label.clone()
                }
            })
            .unwrap_or_else(|| agent.workspace_id.clone());

        if let Some(ref f) = git {
            item.repo = f.repo_name.clone();
            item.branch = f.branch.clone();
            item.files_changed = f.files_changed;
            item.lines_added = f.lines_added;
            item.lines_removed = f.lines_removed;
            item.commits_ahead = f.commits_ahead;
            item.commits_behind = f.commits_behind;
            item.last_commit_ms = f.last_commit_ms;
            item.conflicts = f.conflicts;
        } else if let Some(wt) = ws.and_then(|w| w.worktree.as_ref()) {
            item.repo = wt.effective_label().to_owned();
            if let Some(ref b) = wt.branch {
                item.branch = b.clone();
            }
        }
        store
            .upsert_work_item(&item)
            .map_err(|e| format!("upsert herdr agent work item failed: {e}"))?;
    }

    // Also include agent-bearing panes if not already covered by `snap.agents`.
    for pane in &snap.panes {
        if seen_panes.contains(&pane.pane_id) {
            continue;
        }
        let kind = pane.display_agent.clone().or_else(|| pane.agent.clone());
        if kind.is_none() {
            continue;
        }
        workspaces_with_agents.insert(pane.workspace_id.clone());
        let ws = ws_map.get(pane.workspace_id.as_str()).copied();
        let dir_candidate = pane
            .foreground_cwd
            .as_deref()
            .filter(|s| !s.trim().is_empty())
            .or_else(|| pane.cwd.as_deref().filter(|s| !s.trim().is_empty()))
            .or_else(|| {
                ws.and_then(|w| w.worktree.as_ref())
                    .map(|wt| wt.effective_path())
                    .filter(|p| !p.is_empty())
            });
        let git = dir_candidate.and_then(&mut inspect_cached);
        let title = pane
            .title
            .as_deref()
            .or(pane.label.as_deref())
            .or(pane.terminal_title_stripped.as_deref())
            .or(pane.terminal_title.as_deref())
            .unwrap_or(&pane.pane_id);
        let mut item = WorkItem::new(format!("herdr:{}", pane.pane_id), title, now_ms);
        item.kind = WorkItemKind::AgentWorktree;
        item.state = pane
            .agent_status
            .unwrap_or(tuifana_source::herdr::AgentStatus::Unknown)
            .as_str()
            .to_owned();
        item.agent = kind;
        item.pane_id = Some(pane.pane_id.clone());
        item.machine = "local".to_owned();
        item.workspace = ws
            .map(|w| w.label.clone())
            .unwrap_or_else(|| pane.workspace_id.clone());
        if let Some(ref f) = git {
            item.repo = f.repo_name.clone();
            item.branch = f.branch.clone();
            item.files_changed = f.files_changed;
            item.lines_added = f.lines_added;
            item.lines_removed = f.lines_removed;
            item.commits_ahead = f.commits_ahead;
            item.commits_behind = f.commits_behind;
            item.last_commit_ms = f.last_commit_ms;
            item.conflicts = f.conflicts;
        }
        store
            .upsert_work_item(&item)
            .map_err(|e| format!("upsert herdr pane work item failed: {e}"))?;
    }

    // Finally, include workspaces that have a worktree without an active agent.
    for ws in &snap.workspaces {
        if workspaces_with_agents.contains(&ws.workspace_id) {
            continue;
        }
        let Some(ref wt) = ws.worktree else {
            continue;
        };
        let eff_path = wt.effective_path();
        if eff_path.is_empty() {
            continue;
        }
        let git = inspect_cached(eff_path);
        let mut item = WorkItem::new(
            format!("herdr-ws:{}", ws.workspace_id),
            if ws.label.is_empty() {
                wt.effective_label().to_owned()
            } else {
                ws.label.clone()
            },
            now_ms,
        );
        item.kind = WorkItemKind::WorktreeOnly;
        item.state = "idle".to_owned();
        item.machine = "local".to_owned();
        item.workspace = ws.label.clone();
        if let Some(ref f) = git {
            item.repo = f.repo_name.clone();
            item.branch = f.branch.clone();
            item.files_changed = f.files_changed;
            item.lines_added = f.lines_added;
            item.lines_removed = f.lines_removed;
            item.commits_ahead = f.commits_ahead;
            item.commits_behind = f.commits_behind;
            item.last_commit_ms = f.last_commit_ms;
            item.conflicts = f.conflicts;
        } else {
            item.repo = wt.effective_label().to_owned();
        }
        store
            .upsert_work_item(&item)
            .map_err(|e| format!("upsert herdr worktree item failed: {e}"))?;
    }

    Ok(())
}

fn now_epoch_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

/// Ensure path exists helper used in tests/exports.
#[allow(dead_code)]
pub fn _work_cli_path_exists(p: &Path) -> bool {
    p.exists()
}
