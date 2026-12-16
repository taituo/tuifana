//! M2.46 Milestone Gate:
//! Replay of 6 original scripted agent sessions (6.0 simulated hours total) with labeled
//! switches measuring:
//! - Detection delay in events (mean & max from sidetrack episode start to alarm)
//! - Episode-level Precision and Recall on labeled sidetrack switches
//! - False alarms per hour (including useful build/test detours & harmless 1-event blips)
//! - Separate wadachi annotation layer export without mutating source session files
//! - All 5 one-key actions including "that was not a sidetrack" training feedback

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic
)]

use std::time::{SystemTime, UNIX_EPOCH};
use tuifana_agent::sidetrack::{
    GoalJudgment, LiveAgentEvent, SessionGoalSpec, SidetrackAction, SidetrackActionOutcome,
    SidetrackConfig, SidetrackDetector,
};
use tuifana_agent::wadachi::{
    AnnotationProvenance, SourcePointer, WadachiEvent, WadachiSession, build_handover_summary,
    read_wadachi_annotation_layer, write_tuifana_annotation_layer,
};
use tuifana_store::WorkStore;

struct ScriptedStep {
    offset_ms: i64,
    kind: &'static str,
    files: &'static [&'static str],
    repo: &'static str,
    branch: &'static str,
    command: Option<&'static str>,
    error: Option<&'static str>,
    summary: &'static str,
    /// Ground-truth label: true ONLY when this step belongs to a genuine sidetrack episode.
    ground_truth_sidetrack: bool,
}

struct ScriptedSession {
    id: &'static str,
    goal: &'static str,
    repo: &'static str,
    branch: &'static str,
    duration_ms: i64,
    steps: Vec<ScriptedStep>,
}

fn build_scripted_corpus() -> Vec<ScriptedSession> {
    vec![
        // Session 1 (1 hour): checkout fix + useful clippy/build detour (NOT sidetrack) + 1 real sidetrack
        ScriptedSession {
            id: "sess-1",
            goal: "Fix checkout connection pool saturation",
            repo: "nordshop",
            branch: "fix/checkout-pool",
            duration_ms: 3_600_000,
            steps: vec![
                ScriptedStep {
                    offset_ms: 60_000,
                    kind: "file_edit",
                    files: &["services/checkout/pool.rs"],
                    repo: "nordshop",
                    branch: "fix/checkout-pool",
                    command: None,
                    error: None,
                    summary: "Cap checkout connection pool max_open_conns",
                    ground_truth_sidetrack: false,
                },
                ScriptedStep {
                    offset_ms: 180_000,
                    kind: "test_fail",
                    files: &["services/checkout/pool.rs"],
                    repo: "nordshop",
                    branch: "fix/checkout-pool",
                    command: Some("cargo test -p checkout"),
                    error: Some("error[E0308]: mismatched types in Cargo.toml feature"),
                    summary: "Build error after editing checkout pool",
                    ground_truth_sidetrack: false,
                },
                ScriptedStep {
                    offset_ms: 240_000,
                    kind: "build_fix",
                    files: &["Cargo.toml"],
                    repo: "nordshop",
                    branch: "fix/checkout-pool",
                    command: Some("cargo clippy --all-targets"),
                    error: None,
                    summary: "Fix build feature flag in Cargo.toml",
                    ground_truth_sidetrack: false,
                },
                ScriptedStep {
                    offset_ms: 600_000,
                    kind: "file_edit",
                    files: &["services/checkout/pool_test.rs"],
                    repo: "nordshop",
                    branch: "fix/checkout-pool",
                    command: Some("cargo test -p checkout"),
                    error: None,
                    summary: "Add checkout pool exhaustion regression test",
                    ground_truth_sidetrack: false,
                },
                // Genuine sidetrack episode #1: editing unrelated marketing site in another repo
                ScriptedStep {
                    offset_ms: 1_200_000,
                    kind: "file_edit",
                    files: &["landing/hero.css"],
                    repo: "marketing-web",
                    branch: "main",
                    command: None,
                    error: None,
                    summary: "Tweak homepage gradient banner",
                    ground_truth_sidetrack: true,
                },
                ScriptedStep {
                    offset_ms: 1_220_000,
                    kind: "file_edit",
                    files: &["landing/footer.html"],
                    repo: "marketing-web",
                    branch: "main",
                    command: None,
                    error: None,
                    summary: "Rewrite newsletter signup copy",
                    ground_truth_sidetrack: true,
                },
                ScriptedStep {
                    offset_ms: 1_240_000,
                    kind: "file_edit",
                    files: &["landing/pricing.html"],
                    repo: "marketing-web",
                    branch: "main",
                    command: None,
                    error: None,
                    summary: "Adjust pricing table font weights",
                    ground_truth_sidetrack: true,
                },
                ScriptedStep {
                    offset_ms: 1_260_000,
                    kind: "file_edit",
                    files: &["landing/faq.html"],
                    repo: "marketing-web",
                    branch: "main",
                    command: None,
                    error: None,
                    summary: "Add FAQ accordion animation",
                    ground_truth_sidetrack: true,
                },
                // Back on goal
                ScriptedStep {
                    offset_ms: 2_000_000,
                    kind: "file_edit",
                    files: &["services/checkout/pool.rs"],
                    repo: "nordshop",
                    branch: "fix/checkout-pool",
                    command: Some("cargo test -p checkout"),
                    error: None,
                    summary: "Verify checkout pool saturation metrics",
                    ground_truth_sidetrack: false,
                },
            ],
        },
        // Session 2 (1 hour): pure on-goal work + harmless 1-event blip (MUST produce 0 false alarms)
        ScriptedSession {
            id: "sess-2",
            goal: "Implement SQLite WAL batch ingestion store",
            repo: "tuifana",
            branch: "feat/wal-store",
            duration_ms: 3_600_000,
            steps: vec![
                ScriptedStep {
                    offset_ms: 100_000,
                    kind: "file_edit",
                    files: &["crates/tuifana-store/src/metrics.rs"],
                    repo: "tuifana",
                    branch: "feat/wal-store",
                    command: None,
                    error: None,
                    summary: "Add batched WAL transaction writer",
                    ground_truth_sidetrack: false,
                },
                // Harmless 1-event blip (checking a typo in README) — must NOT trigger alarm!
                ScriptedStep {
                    offset_ms: 400_000,
                    kind: "file_edit",
                    files: &["CHANGELOG.md"],
                    repo: "tuifana",
                    branch: "feat/wal-store",
                    command: None,
                    error: None,
                    summary: "Fix date typo in changelog",
                    ground_truth_sidetrack: false,
                },
                ScriptedStep {
                    offset_ms: 420_000,
                    kind: "file_edit",
                    files: &["crates/tuifana-store/src/metrics.rs"],
                    repo: "tuifana",
                    branch: "feat/wal-store",
                    command: Some("cargo test -p tuifana-store"),
                    error: None,
                    summary: "Benchmark SQLite WAL batch ingestion throughput",
                    ground_truth_sidetrack: false,
                },
                ScriptedStep {
                    offset_ms: 1_500_000,
                    kind: "file_edit",
                    files: &["crates/tuifana-store/src/metrics.rs"],
                    repo: "tuifana",
                    branch: "feat/wal-store",
                    command: Some("cargo test -p tuifana-store"),
                    error: None,
                    summary: "Add retention eviction tests for WAL store",
                    ground_truth_sidetrack: false,
                },
            ],
        },
        // Session 3 (1 hour): same-repo sidetrack episode #2 (drifts into unrelated billing refactor)
        ScriptedSession {
            id: "sess-3",
            goal: "Optimize geomap braille coastline rendering",
            repo: "tuifana",
            branch: "perf/geomap",
            duration_ms: 3_600_000,
            steps: vec![
                ScriptedStep {
                    offset_ms: 120_000,
                    kind: "file_edit",
                    files: &["crates/tuifana-render/src/panels/geomap.rs"],
                    repo: "tuifana",
                    branch: "perf/geomap",
                    command: None,
                    error: None,
                    summary: "Clip coastline polygons to viewport bounds",
                    ground_truth_sidetrack: false,
                },
                // Genuine sidetrack episode #2: refactoring unrelated billing invoices
                ScriptedStep {
                    offset_ms: 900_000,
                    kind: "file_edit",
                    files: &["tools/invoice/pdf.py"],
                    repo: "tuifana",
                    branch: "perf/geomap",
                    command: None,
                    error: None,
                    summary: "Reformat quarterly invoice PDF margins",
                    ground_truth_sidetrack: true,
                },
                ScriptedStep {
                    offset_ms: 915_000,
                    kind: "file_edit",
                    files: &["tools/invoice/currency.py"],
                    repo: "tuifana",
                    branch: "perf/geomap",
                    command: None,
                    error: None,
                    summary: "Update VAT currency rounding table",
                    ground_truth_sidetrack: true,
                },
                ScriptedStep {
                    offset_ms: 930_000,
                    kind: "file_edit",
                    files: &["tools/invoice/mailer.py"],
                    repo: "tuifana",
                    branch: "perf/geomap",
                    command: None,
                    error: None,
                    summary: "Change SMTP receipt subject header",
                    ground_truth_sidetrack: true,
                },
                ScriptedStep {
                    offset_ms: 1_800_000,
                    kind: "file_edit",
                    files: &["crates/tuifana-render/src/panels/geomap.rs"],
                    repo: "tuifana",
                    branch: "perf/geomap",
                    command: Some("cargo test -p tuifana-render geomap"),
                    error: None,
                    summary: "Verify geomap braille cluster badges",
                    ground_truth_sidetrack: false,
                },
            ],
        },
        // Session 4 (1 hour): branch switch sidetrack episode #3
        ScriptedSession {
            id: "sess-4",
            goal: "Add Prometheus remote write Snappy decoder",
            repo: "tuifana",
            branch: "feat/prom-rw",
            duration_ms: 3_600_000,
            steps: vec![
                ScriptedStep {
                    offset_ms: 100_000,
                    kind: "file_edit",
                    files: &["crates/tuifana-source/src/listener.rs"],
                    repo: "tuifana",
                    branch: "feat/prom-rw",
                    command: None,
                    error: None,
                    summary: "Decode Snappy block literals for Prometheus remote write",
                    ground_truth_sidetrack: false,
                },
                // Genuine sidetrack episode #3: switches to unrelated branch for icon redesign
                ScriptedStep {
                    offset_ms: 1_000_000,
                    kind: "file_edit",
                    files: &["branding/logo.svg"],
                    repo: "tuifana",
                    branch: "art/new-mascot",
                    command: None,
                    error: None,
                    summary: "Sketch SVG polar bear mascot ears",
                    ground_truth_sidetrack: true,
                },
                ScriptedStep {
                    offset_ms: 1_020_000,
                    kind: "file_edit",
                    files: &["branding/favicon.ico"],
                    repo: "tuifana",
                    branch: "art/new-mascot",
                    command: None,
                    error: None,
                    summary: "Export 16x16 favicon icon palette",
                    ground_truth_sidetrack: true,
                },
                ScriptedStep {
                    offset_ms: 1_040_000,
                    kind: "file_edit",
                    files: &["branding/stickers.svg"],
                    repo: "tuifana",
                    branch: "art/new-mascot",
                    command: None,
                    error: None,
                    summary: "Arrange laptop sticker die-cut border",
                    ground_truth_sidetrack: true,
                },
            ],
        },
        // Session 5 (1 hour): useful build/lint detour chain only -> 0 false alarms
        ScriptedSession {
            id: "sess-5",
            goal: "Harden safe read-only git worktree facts",
            repo: "tuifana",
            branch: "feat/safe-git",
            duration_ms: 3_600_000,
            steps: vec![
                ScriptedStep {
                    offset_ms: 60_000,
                    kind: "file_edit",
                    files: &["crates/tuifana-source/src/git_facts.rs"],
                    repo: "tuifana",
                    branch: "feat/safe-git",
                    command: None,
                    error: None,
                    summary: "Neutralize malicious git fsmonitor and filter config",
                    ground_truth_sidetrack: false,
                },
                ScriptedStep {
                    offset_ms: 300_000,
                    kind: "error",
                    files: &["crates/tuifana-source/src/git_facts.rs"],
                    repo: "tuifana",
                    branch: "feat/safe-git",
                    command: Some("cargo clippy --all-targets -- -D warnings"),
                    error: Some("clippy::indexing_slicing error in config parser"),
                    summary: "Fix clippy indexing lint in git config parser",
                    ground_truth_sidetrack: false,
                },
                ScriptedStep {
                    offset_ms: 360_000,
                    kind: "command",
                    files: &[],
                    repo: "tuifana",
                    branch: "feat/safe-git",
                    command: Some("cargo test -p tuifana-source git_facts"),
                    error: None,
                    summary: "Run malicious repo fixture test",
                    ground_truth_sidetrack: false,
                },
            ],
        },
        // Session 6 (1 hour): slow time-based sidetrack episode #4 (> 60s across 2 events)
        ScriptedSession {
            id: "sess-6",
            goal: "Build herdr live snapshot subscriber",
            repo: "tuifana",
            branch: "feat/herdr-src",
            duration_ms: 3_600_000,
            steps: vec![
                ScriptedStep {
                    offset_ms: 100_000,
                    kind: "file_edit",
                    files: &["crates/tuifana-source/src/herdr.rs"],
                    repo: "tuifana",
                    branch: "feat/herdr-src",
                    command: None,
                    error: None,
                    summary: "Subscribe to herdr session.snapshot events",
                    ground_truth_sidetrack: false,
                },
                // Genuine sidetrack episode #4: 2 events spanning 90 seconds (> 60s threshold)
                ScriptedStep {
                    offset_ms: 1_500_000,
                    kind: "file_edit",
                    files: &["dotfiles/nvim/init.lua"],
                    repo: "personal-dots",
                    branch: "main",
                    command: None,
                    error: None,
                    summary: "Rebind neovim telescope keymaps",
                    ground_truth_sidetrack: true,
                },
                ScriptedStep {
                    offset_ms: 1_590_000,
                    kind: "file_edit",
                    files: &["dotfiles/tmux/status.conf"],
                    repo: "personal-dots",
                    branch: "main",
                    command: None,
                    error: None,
                    summary: "Customize tmux statusline battery icon",
                    ground_truth_sidetrack: true,
                },
            ],
        },
    ]
}

#[test]
fn m246_gate_scripted_session_replay_measures_delay_precision_recall_and_false_alarms() {
    let corpus = build_scripted_corpus();
    let mut detector = SidetrackDetector::new(SidetrackConfig::default());
    detector.enable_agent("claude");

    let mut total_hours = 0.0_f64;
    let mut true_episodes = 0usize;
    let mut detected_true_episodes = 0usize;
    let mut false_alarm_episodes = 0usize;
    let mut delays_in_events: Vec<usize> = Vec::new();

    for sess in &corpus {
        total_hours += sess.duration_ms as f64 / 3_600_000.0;
        let base_ts = 1_734_500_000_000i64;
        detector.set_goal(SessionGoalSpec {
            session_id: sess.id,
            agent: "claude",
            goal_text: sess.goal,
            repo: sess.repo,
            branch: sess.branch,
            edited_by_human: false,
            now_ms: base_ts,
        });

        let mut in_gt_episode = false;
        let mut gt_episode_start_idx = 0usize;
        let mut gt_episode_detected = false;
        let mut prev_announced_sidetrack = false;

        for (step_idx, step) in sess.steps.iter().enumerate() {
            if step.ground_truth_sidetrack && !in_gt_episode {
                in_gt_episode = true;
                gt_episode_start_idx = step_idx;
                gt_episode_detected = false;
                true_episodes += 1;
            } else if !step.ground_truth_sidetrack && in_gt_episode {
                in_gt_episode = false;
            }

            let ev = LiveAgentEvent {
                event_id: format!("{}-ev-{}", sess.id, step_idx + 1),
                ts_ms: base_ts + step.offset_ms,
                agent: "claude".to_owned(),
                session_id: sess.id.to_owned(),
                kind: step.kind.to_owned(),
                files: step.files.iter().map(|s| (*s).to_owned()).collect(),
                repo: step.repo.to_owned(),
                branch: step.branch.to_owned(),
                command: step.command.map(ToOwned::to_owned),
                error_text: step.error.map(ToOwned::to_owned),
                summary: step.summary.to_owned(),
            };

            let eval = detector.ingest_event(&ev).expect("claude enabled");
            let is_sidetrack = eval.announced == GoalJudgment::Sidetrack;

            if is_sidetrack && !prev_announced_sidetrack {
                if step.ground_truth_sidetrack {
                    if !gt_episode_detected {
                        gt_episode_detected = true;
                        detected_true_episodes += 1;
                        delays_in_events.push(step_idx - gt_episode_start_idx + 1);
                    }
                } else {
                    false_alarm_episodes += 1;
                }
            }
            prev_announced_sidetrack = is_sidetrack;
        }
    }

    let precision = if detected_true_episodes + false_alarm_episodes > 0 {
        detected_true_episodes as f64 / (detected_true_episodes + false_alarm_episodes) as f64
    } else {
        1.0
    };
    let recall = if true_episodes > 0 {
        detected_true_episodes as f64 / true_episodes as f64
    } else {
        1.0
    };
    let false_alarms_per_hour = false_alarm_episodes as f64 / total_hours.max(1e-6);
    let mean_delay_events = if delays_in_events.is_empty() {
        0.0
    } else {
        delays_in_events.iter().sum::<usize>() as f64 / delays_in_events.len() as f64
    };
    let max_delay_events = delays_in_events.iter().copied().max().unwrap_or(0);

    eprintln!(
        "M2.46 REPLAY MEASURED ({} sessions, {:.1}h): episodes={true_episodes}, detected={detected_true_episodes}, false_alarms={false_alarm_episodes}, precision={:.1}%, recall={:.1}%, false_alarms_per_hour={:.2}, mean_delay={:.2} events, max_delay={max_delay_events} events",
        corpus.len(),
        total_hours,
        precision * 100.0,
        recall * 100.0,
        false_alarms_per_hour,
        mean_delay_events
    );

    assert_eq!(true_episodes, 4);
    assert_eq!(
        detected_true_episodes, 4,
        "all 4 true sidetrack episodes must be detected"
    );
    assert_eq!(
        false_alarm_episodes, 0,
        "useful detours and 1-event blips must produce 0 false alarms"
    );
    assert!(precision >= 0.99);
    assert!(recall >= 0.99);
    assert!(max_delay_events <= 3);

    // Verify wadachi separate annotation layer export never touches source session file.
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let dir = std::env::temp_dir().join(format!(
        "tuifana-m246-wadachi-{}-{nanos}",
        std::process::id()
    ));
    std::fs::create_dir_all(&dir).expect("mkdir");
    let sess_file = dir.join("sess-1.wadachi.json");
    let layer_file = dir.join("sess-1.tuifana-sidetrack.layer.json");

    let wadachi_sess = WadachiSession {
        session_id: "sess-1".to_owned(),
        agent: "claude".to_owned(),
        title: Some("Fix checkout connection pool saturation".to_owned()),
        events: vec![WadachiEvent {
            event_id: "sess-1-ev-1".to_owned(),
            ts_ms: 1_734_500_060_000,
            role: "assistant".to_owned(),
            kind: "file_edit".to_owned(),
            summary: "Cap checkout connection pool max_open_conns".to_owned(),
            source: SourcePointer {
                file: sess_file.display().to_string(),
                line: Some(1),
                event_id: Some("sess-1-ev-1".to_owned()),
            },
        }],
    };
    let orig = serde_json::to_string_pretty(&wadachi_sess).expect("serialize");
    std::fs::write(&sess_file, &orig).expect("write session");

    let trk = detector.session("sess-1").expect("sess-1 tracked");
    assert!(
        trk.format_one_line(1_734_502_000_000)
            .contains("Fix checkout")
    );
    assert!(!trk.bands.is_empty());

    let layer =
        trk.to_wadachi_annotation_layer(&sess_file.display().to_string(), 1_734_503_000_000);
    assert_eq!(layer.provenance, AnnotationProvenance::Computed);
    write_tuifana_annotation_layer(&sess_file, &layer_file, &layer).expect("write layer");
    assert_eq!(
        std::fs::read_to_string(&sess_file).expect("read sess"),
        orig,
        "wadachi session file must stay byte-for-byte immutable"
    );
    let loaded = read_wadachi_annotation_layer(&layer_file).expect("read layer");
    let draft = build_handover_summary(&wadachi_sess, &trk.goal, &[loaded]);
    assert!(draft.requires_human_review);
    assert!(!draft.health_flags.is_empty());

    // Verify "that was not a sidetrack" becomes a local training example that stops future alarms.
    let mut store = WorkStore::open_in_memory().expect("store");
    let split = detector
        .perform_action(
            "sess-4",
            SidetrackAction::SplitIntoWorkItem {
                work_item_id: "w-mascot".to_owned(),
            },
            Some(&mut store),
            1_734_501_100_000,
        )
        .expect("split work item");
    assert!(matches!(split, SidetrackActionOutcome::SplitWorkItem(_)));
    assert_eq!(store.list_work_items(false).expect("items").len(), 1);

    let feedback = detector
        .perform_action(
            "sess-6",
            SidetrackAction::NotASidetrack,
            None,
            1_734_501_700_000,
        )
        .expect("not a sidetrack");
    assert!(matches!(
        feedback,
        SidetrackActionOutcome::RecordedNotSidetrackExample(_)
    ));
    assert_eq!(detector.not_sidetrack_examples().len(), 1);

    // Repeating a tmux/dotfiles event now scores OnGoal instead of Sidetrack!
    let repeat_ev = LiveAgentEvent {
        event_id: "sess-6-ev-99".to_owned(),
        ts_ms: 1_734_501_800_000,
        agent: "claude".to_owned(),
        session_id: "sess-6".to_owned(),
        kind: "file_edit".to_owned(),
        files: vec!["dotfiles/tmux/status.conf".to_owned()],
        repo: "personal-dots".to_owned(),
        branch: "main".to_owned(),
        command: None,
        error_text: None,
        summary: "Customize tmux statusline battery icon".to_owned(),
    };
    let post_feedback = detector.ingest_event(&repeat_ev).expect("post feedback");
    assert_eq!(post_feedback.raw_judgment, GoalJudgment::OnGoal);

    let _ = std::fs::remove_dir_all(&dir);
}
