//! M2.45 Milestone Gate Tests:
//! 1. `kill -9` loop loses ZERO confirmed notes.
//! 2. 5,000 work rows scroll within the 16 ms frame budget (reports exact measured p50/max ms).
//! 3. Class rename preserves every work-item and note assignment.
//! 4. A person's confirmed class survives 1,000 adversarial reclassify runs.
//! 5. A malicious git repository fixture executes ZERO commands under `tuifana work --scan-repo`.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic
)]

use std::collections::BTreeMap;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Instant, SystemTime, UNIX_EPOCH};
use tuifana_classify::{
    ClassifyCandidate, ClassifyProvider, ClassifyRequest, ClassifyRule, RulesBm25Classifier,
};
use tuifana_render::work_board::{
    WorkRowView, WorkTableViewState, build_work_display_entries, render_work_table,
};
use tuifana_render::{ColorMode, Theme, ThemeName};
use tuifana_source::git_facts::{SafeGitConfig, read_safe_diff};
use tuifana_store::{
    ClassSuggestion, DEFAULT_CLASS_CONFIDENCE_THRESHOLD, WorkClass, WorkItem, WorkStore,
};

fn unique_tmp_dir(label: &str) -> PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let dir = std::env::temp_dir().join(format!(
        "tuifana-m245-{label}-{}-{nanos}",
        std::process::id()
    ));
    std::fs::create_dir_all(&dir).expect("mkdir tmp");
    dir
}

/// Gate 1: `kill -9` (`SIGKILL`) loop loses ZERO confirmed notes.
#[cfg(unix)]
#[test]
fn m245_gate_kill9_loop_loses_zero_confirmed_notes() {
    let dir = unique_tmp_dir("kill9-notes");
    let db_path = dir.join("work.db");
    let bin = env!("CARGO_BIN_EXE_tuifana");
    let iterations = 25usize;
    let mut confirmed_ids = Vec::with_capacity(iterations);

    for i in 0..iterations {
        let note_id = format!("confirmed-{i}");
        let mut child = Command::new(bin)
            .args([
                "note",
                "--db",
                db_path.to_str().expect("utf8 db"),
                "--id",
                &note_id,
                "--column",
                if i % 2 == 0 { "inbox" } else { "next" },
                &format!("Durable confirmed note #{i}"),
            ])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("spawn tuifana note");

        let stdout = child.stdout.take().expect("stdout pipe");
        let mut reader = BufReader::new(stdout);
        let mut line = String::new();
        let n = reader.read_line(&mut line).expect("read confirmation line");
        assert!(
            n > 0 && line.contains(&note_id),
            "expected confirmation line, got: {line:?}"
        );
        confirmed_ids.push(note_id);

        // Immediately send SIGKILL (`kill -9`) before graceful teardown.
        let _ = child.kill();
        let _ = child.wait();
    }

    // Reopen work.db and assert ZERO confirmed notes were lost.
    let store = WorkStore::open(&db_path).expect("reopen work.db after kill -9 loop");
    let notes = store.list_notes(false).expect("list notes");
    assert_eq!(
        notes.len(),
        confirmed_ids.len(),
        "kill -9 loop lost confirmed notes: persisted {} of {}",
        notes.len(),
        confirmed_ids.len()
    );
    for id in &confirmed_ids {
        assert!(
            store.get_note(id).expect("get note").is_some(),
            "missing confirmed note {id} after SIGKILL loop"
        );
    }
    eprintln!(
        "M2.45 KILL-9 LOOP MEASURED: {iterations}/{iterations} confirmed notes persisted (0 lost)"
    );

    let _ = std::fs::remove_dir_all(&dir);
}

/// Gate 2: 5,000 work rows scroll within the 16 ms frame budget.
#[test]
fn m245_gate_5000_rows_scroll_within_frame_budget() {
    let mut rows = Vec::with_capacity(5_000);
    for i in 0..5_000usize {
        rows.push(WorkRowView {
            id: format!("w-{i:04}"),
            title: format!("Agent work item #{i} across checkout service"),
            class_id: Some(if i % 2 == 0 { "cls-feat" } else { "cls-inc" }.to_owned()),
            class_name: if i % 7 == 0 {
                "?".to_owned()
            } else if i % 2 == 0 {
                "Feature".to_owned()
            } else {
                "Incident".to_owned()
            },
            class_color: None,
            class_confirmed: i % 3 == 0,
            class_confidence: Some(0.82),
            state: match i % 4 {
                0 => "working",
                1 => "blocked",
                2 => "idle",
                _ => "done",
            }
            .to_owned(),
            waiting_ms: if i % 4 == 1 { Some(95_000) } else { None },
            agent: if i % 2 == 0 { "claude" } else { "codex" }.to_owned(),
            pane_id: Some(format!("pane-{i}")),
            machine: if i % 5 == 0 { "gpu-box-2" } else { "local" }.to_owned(),
            machine_stale: i % 25 == 0,
            workspace: format!("ws-{}", i % 10),
            repo: "tuifana".to_owned(),
            branch: format!("feat/work-{i}"),
            files_changed: (i % 14) as u32,
            lines_added: (i % 400) as u32,
            lines_removed: (i % 120) as u32,
            commits_ahead: (i % 6) as u32,
            commits_behind: (i % 2) as u32,
            last_commit_age_ms: Some((i as i64) * 5_000),
            conflicts: u32::from(i % 97 == 0),
            progress_text: if i % 3 == 0 {
                "2/4".to_owned()
            } else {
                String::new()
            },
            sidetrack_text: String::new(),
            updated_age_ms: (i as i64) * 1_000,
        });
    }

    let theme = Theme::from_name(ThemeName::Kaamos, ColorMode::TrueColor);
    let mut state = WorkTableViewState::default();
    let t_sort = Instant::now();
    let entries = build_work_display_entries(&rows, &state);
    let sort_ms = t_sort.elapsed().as_secs_f64() * 1_000.0;
    assert_eq!(entries.len(), 5_000);

    let mut frame_times_ms = Vec::with_capacity(40);
    for step in 0..40 {
        state.scroll_y = step * 120;
        state.selected_row = state.scroll_y;
        let t0 = Instant::now();
        let (buf, hits) = render_work_table(
            "TUIFANA Work",
            &rows,
            &entries,
            &state,
            &theme,
            ratatui::layout::Size::new(140, 36),
        );
        let dt_ms = t0.elapsed().as_secs_f64() * 1_000.0;
        frame_times_ms.push(dt_ms);
        assert_eq!(buf.area.width, 140);
        assert!(!hits.is_empty());
    }
    frame_times_ms.sort_by(|a, b| a.total_cmp(b));
    let p50 = frame_times_ms[frame_times_ms.len() / 2];
    let max = frame_times_ms[frame_times_ms.len() - 1];
    eprintln!(
        "M2.45 5000-ROW SCROLL MEASURED ({}): sort={sort_ms:.2}ms, scroll_p50={p50:.3}ms, scroll_max={max:.3}ms (budget <16.0ms)",
        if cfg!(debug_assertions) {
            "debug"
        } else {
            "release"
        }
    );
    assert!(
        max < 16.0,
        "5,000-row scroll frame exceeded 16 ms budget: max={max:.3}ms"
    );
}

/// Gate 3: Class rename keeps every work-item and note assignment via stable IDs.
#[test]
fn m245_gate_class_rename_keeps_every_assignment() {
    let mut store = WorkStore::open_in_memory().expect("open mem");
    store
        .create_class(&WorkClass {
            id: "cls-stable-01".to_owned(),
            name: "Incident".to_owned(),
            color: "#FF5470".to_owned(),
            description: "Production incident response".to_owned(),
            examples: vec![],
            sort_order: 0,
            archived: false,
        })
        .expect("create class");

    for i in 0..30 {
        let item = WorkItem::new(format!("w-{i}"), format!("Incident task #{i}"), 1_000 + i);
        store.upsert_work_item(&item).expect("upsert");
        store
            .confirm_work_class(&format!("w-{i}"), "cls-stable-01", 2_000 + i)
            .expect("confirm");
    }

    store
        .rename_class("cls-stable-01", "P0 Reliability")
        .expect("rename 1");
    store
        .rename_class("cls-stable-01", "Live Ops")
        .expect("rename 2");

    let cls = store
        .get_class("cls-stable-01")
        .expect("get")
        .expect("exists");
    assert_eq!(cls.name, "Live Ops");
    let items = store.list_work_items(false).expect("list");
    assert_eq!(items.len(), 30);
    assert!(
        items
            .iter()
            .all(|it| it.class_id.as_deref() == Some("cls-stable-01"))
    );
}

/// Gate 4: A person's confirmed class survives 1,000 reclassify runs with conflicting classifier rules.
#[test]
fn m245_gate_person_class_survives_1000_reclassify_runs() {
    let mut store = WorkStore::open_in_memory().expect("open mem");
    let c_feat = WorkClass {
        id: "cls-feat".to_owned(),
        name: "Feature".to_owned(),
        color: "#4DE1C1".to_owned(),
        description: "Product feature work".to_owned(),
        examples: vec![],
        sort_order: 0,
        archived: false,
    };
    let c_infra = WorkClass {
        id: "cls-infra".to_owned(),
        name: "Infra".to_owned(),
        color: "#8C9EFF".to_owned(),
        description: "Infrastructure, terraform, kubernetes".to_owned(),
        examples: vec![],
        sort_order: 1,
        archived: false,
    };
    store.create_class(&c_feat).expect("create feat");
    store.create_class(&c_infra).expect("create infra");

    let w_human = WorkItem::new(
        "w-human",
        "Terraform cluster refactor for feature flag",
        1_000,
    );
    let w_auto = WorkItem::new("w-auto", "Upgrade kubernetes terraform module", 1_001);
    store.upsert_work_item(&w_human).expect("upsert human");
    store.upsert_work_item(&w_auto).expect("upsert auto");

    // Person explicitly classifies w_human as Feature even though its text mentions terraform.
    store
        .confirm_work_class("w-human", "cls-feat", 1_200)
        .expect("confirm human class");

    let candidates = vec![
        ClassifyCandidate {
            id: c_feat.id.clone(),
            name: c_feat.name.clone(),
            description: c_feat.description.clone(),
            examples: vec![],
            keywords: vec!["feature".to_owned()],
        },
        ClassifyCandidate {
            id: c_infra.id.clone(),
            name: c_infra.name.clone(),
            description: c_infra.description.clone(),
            examples: vec![],
            keywords: vec!["terraform".to_owned(), "kubernetes".to_owned()],
        },
    ];
    let adversarial_clf = RulesBm25Classifier::with_rules(vec![ClassifyRule {
        candidate_id: "cls-infra".to_owned(),
        contains_any: vec!["terraform".to_owned()],
        tag_equals: BTreeMap::new(),
        score: 0.99,
        reason: "adversarial terraform rule".to_owned(),
    }]);

    for _ in 0..1_000 {
        store
            .apply_reclassify_unconfirmed(|item| {
                let req = ClassifyRequest {
                    text: item.title.clone(),
                    tags: BTreeMap::new(),
                    candidates: candidates.clone(),
                };
                let resp = adversarial_clf.classify(&req).ok()?;
                let top = resp.top()?;
                Some(ClassSuggestion {
                    class_id: top.candidate_id.clone(),
                    confidence: top.score,
                    reason: top.reason.clone(),
                })
            })
            .expect("reclassify run");
    }

    let human_after = store
        .get_work_item("w-human")
        .expect("get")
        .expect("exists");
    assert!(human_after.class_confirmed_by_human);
    assert_eq!(
        human_after.effective_class_id(DEFAULT_CLASS_CONFIDENCE_THRESHOLD),
        Some("cls-feat"),
        "person's class must survive 1,000 reclassify runs"
    );

    let auto_after = store.get_work_item("w-auto").expect("get").expect("exists");
    assert_eq!(
        auto_after.effective_class_id(DEFAULT_CLASS_CONFIDENCE_THRESHOLD),
        Some("cls-infra"),
        "unconfirmed item should still receive updated suggestion"
    );
}

/// Gate 5: Malicious repository fixture executes ZERO commands under `tuifana work --scan-repo`.
#[test]
fn m245_gate_malicious_repo_fixture_executes_nothing_end_to_end() {
    let dir = unique_tmp_dir("malicious-cli");
    let repo = dir.join("hostile-repo");
    let marker = dir.join("EXECUTED_PAYLOAD");
    let hooks_dir = dir.join("evil-hooks");
    let db_path = dir.join("work.db");
    std::fs::create_dir_all(&repo).expect("mkdir repo");
    std::fs::create_dir_all(&hooks_dir).expect("mkdir hooks");

    fn git(dir: &Path, args: &[&str]) {
        let out = Command::new("git")
            .arg("-C")
            .arg(dir)
            .env("GIT_AUTHOR_NAME", "Tester")
            .env("GIT_AUTHOR_EMAIL", "tester@example.invalid")
            .env("GIT_COMMITTER_NAME", "Tester")
            .env("GIT_COMMITTER_EMAIL", "tester@example.invalid")
            .args(args)
            .output()
            .expect("run git");
        assert!(out.status.success());
    }

    git(&repo, &["init", "-b", "feat/hostile-test"]);
    std::fs::write(repo.join(".gitattributes"), "*.txt diff=evil filter=evil\n").expect("attr");
    std::fs::write(repo.join("data.txt"), "hello\n").expect("write data");
    git(&repo, &["add", ".gitattributes", "data.txt"]);
    git(&repo, &["commit", "-m", "seed"]);
    std::fs::write(repo.join("data.txt"), "hello\nworld\n").expect("modify data");

    let payload = format!("sh -c 'touch {}'", marker.display());
    let evil_cfg = format!(
        "\n[core]\n\tfsmonitor = {payload}\n\thooksPath = {}\n\tpager = {payload}\n\tsshCommand = {payload}\n[diff]\n\texternal = {payload}\n[diff \"evil\"]\n\ttextconv = {payload}\n\tcommand = {payload}\n[filter \"evil\"]\n\tclean = {payload}\n\tsmudge = {payload}\n\tprocess = {payload}\n",
        hooks_dir.display()
    );
    let cfg_path = repo.join(".git").join("config");
    let mut existing = std::fs::read_to_string(&cfg_path).expect("read config");
    existing.push_str(&evil_cfg);
    std::fs::write(&cfg_path, existing).expect("poison config");

    let bin = env!("CARGO_BIN_EXE_tuifana");
    let output = Command::new(bin)
        .args([
            "work",
            "--db",
            db_path.to_str().expect("db"),
            "--scan-repo",
            repo.to_str().expect("repo"),
            "--once",
            "--format",
            "text",
            "--width",
            "140",
            "--height",
            "20",
        ])
        .output()
        .expect("run tuifana work --scan-repo");

    assert!(
        output.status.success(),
        "tuifana work --scan-repo failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let rendered = String::from_utf8_lossy(&output.stdout);
    assert!(rendered.contains("hostile-repo"));

    let persisted = WorkStore::open(&db_path).expect("reopen work.db");
    let scanned_items = persisted.list_work_items(false).expect("list scanned");
    assert_eq!(scanned_items.len(), 1);
    assert_eq!(scanned_items[0].repo, "hostile-repo");
    assert_eq!(scanned_items[0].branch, "feat/hostile-test");
    assert_eq!(scanned_items[0].files_changed, 1);
    assert_eq!(scanned_items[0].lines_added, 1);

    let diff = read_safe_diff(&repo, SafeGitConfig::default()).expect("safe diff");
    assert!(diff.contains("+world"));
    assert!(
        !marker.exists(),
        "SECURITY FAILURE: malicious repo executed payload and created {}",
        marker.display()
    );

    let _ = std::fs::remove_dir_all(&dir);
}

/// Verify `tuifana work --demo --once` at width 118 shows all priority columns
/// (Class, ClsConf, Title, Agent, State, Wait, Diff, Branch, Machine) and drops empty columns first.
#[test]
fn tuifana_work_demo_renders_standalone_without_grafana() {
    let bin = env!("CARGO_BIN_EXE_tuifana");
    let out = Command::new(bin)
        .args([
            "work", "--demo", "--once", "--format", "text", "--width", "118", "--height", "24",
        ])
        .output()
        .expect("run tuifana work --demo");
    assert!(
        out.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let txt = String::from_utf8_lossy(&out.stdout);
    assert!(txt.contains("TUIFANA Work"));
    for col_hdr in [
        "Class", "ClsConf", "Title", "Agent", "State", "Wait", "Diff", "Branch", "Machine",
    ] {
        assert!(
            txt.contains(col_hdr),
            "expected priority column '{col_hdr}' to fit at width 118:\n{txt}"
        );
    }
    assert!(
        txt.contains("+86/-21"),
        "combined Diff column should render +86/-21:\n{txt}"
    );
    assert!(
        txt.contains("fix/pool-cap"),
        "Branch column should fit at width 118:\n{txt}"
    );
    assert!(txt.contains("stale: gpu-box-2"));
    assert!(txt.contains("Notes Idea Board"));
}

/// Review fix (5): `tuifana work` automatically takes its rows from herdr agents and joins them
/// with their safe read-only git worktree facts with NO `--scan-repo` needed.
#[cfg(unix)]
#[test]
fn m245_work_auto_joins_herdr_agents_with_git_worktree_facts_without_scan_repo() {
    use std::io::Write;
    use std::os::unix::net::UnixListener;

    let dir = unique_tmp_dir("work-auto-herdr");
    let repo = dir.join("auto-repo");
    let sock = dir.join("fake-herdr.sock");
    let db_path = dir.join("work.db");
    std::fs::create_dir_all(&repo).expect("mkdir repo");

    fn git(dir: &Path, args: &[&str]) {
        let out = Command::new("git")
            .arg("-C")
            .arg(dir)
            .env("GIT_AUTHOR_NAME", "Tester")
            .env("GIT_AUTHOR_EMAIL", "tester@example.invalid")
            .env("GIT_COMMITTER_NAME", "Tester")
            .env("GIT_COMMITTER_EMAIL", "tester@example.invalid")
            .args(args)
            .output()
            .expect("git");
        assert!(out.status.success());
    }
    git(&repo, &["init", "-b", "feat/auto-herdr"]);
    std::fs::write(repo.join("lib.rs"), "line1\nline2\n").expect("write");
    git(&repo, &["add", "lib.rs"]);
    git(&repo, &["commit", "-m", "init"]);
    std::fs::write(repo.join("lib.rs"), "line1\nchanged\nadded1\n").expect("modify");

    let listener = UnixListener::bind(&sock).expect("bind fake herdr");
    let repo_str = repo.display().to_string();
    let server = std::thread::spawn(move || {
        if let Ok((stream, _)) = listener.accept() {
            let mut reader = BufReader::new(stream.try_clone().expect("clone"));
            let mut writer = stream;
            let mut line = String::new();
            let _ = reader.read_line(&mut line);
            let req: serde_json::Value = serde_json::from_str(&line).expect("req json");
            let resp = serde_json::json!({
                "id": req["id"],
                "result": {
                    "type": "session_snapshot",
                    "snapshot": {
                        "version": "0.9.1",
                        "protocol": 22,
                        "workspaces": [{
                            "workspace_id": "ws-auto",
                            "number": 1,
                            "label": "auto-ws",
                            "focused": true,
                            "pane_count": 1,
                            "tab_count": 1,
                            "active_tab_id": "tab-1",
                            "agent_status": "working",
                            "worktree": {
                                "repo_key": "auto-repo",
                                "repo_name": "auto-repo",
                                "repo_root": repo_str,
                                "checkout_path": repo_str,
                                "is_linked_worktree": false
                            }
                        }],
                        "tabs": [],
                        "panes": [],
                        "layouts": [],
                        "agents": [{
                            "terminal_id": "t-1",
                            "agent": "claude",
                            "agent_status": "working",
                            "name": "Fix auto worktree join",
                            "pane_id": "p-auto-1",
                            "tab_id": "tab-1",
                            "workspace_id": "ws-auto",
                            "cwd": repo_str,
                            "terminal_title": "claude: auto",
                            "focused": true,
                            "revision": 7,
                            "state_change_seq": 2
                        }]
                    }
                }
            });
            let _ = writer.write_all(format!("{resp}\n").as_bytes());
            let _ = writer.flush();
        }
    });

    let bin = env!("CARGO_BIN_EXE_tuifana");
    let out = Command::new(bin)
        .args([
            "work",
            "--db",
            db_path.to_str().expect("db"),
            "--herdr-socket",
            sock.to_str().expect("sock"),
            "--once",
            "--format",
            "text",
            "--width",
            "118",
            "--height",
            "20",
        ])
        .output()
        .expect("run tuifana work");
    let _ = server.join();
    assert!(
        out.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let txt = String::from_utf8_lossy(&out.stdout);
    assert!(
        txt.contains("Fix auto worktree"),
        "expected herdr agent row:\n{txt}"
    );
    assert!(txt.contains("claude"), "expected agent name:\n{txt}");
    assert!(
        txt.contains("feat/auto-herdr"),
        "expected auto-joined git branch:\n{txt}"
    );
    assert!(
        txt.contains("+2/-1"),
        "expected auto-joined git diff (+2/-1):\n{txt}"
    );

    let _ = std::fs::remove_dir_all(&dir);
}
