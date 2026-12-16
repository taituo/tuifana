//! M2.4 Milestone Gate Tests:
//! 1. Sustained disk-backed SQLite WAL ingestion load test (measures exact samples/sec on this host).
//! 2. `SIGKILL` crash & restart durability gate (`tuifana listen` loses at most the last 1,000 ms
//!    of streamed samples on `kill -9`, recovers cleanly on restart, and preserves prior + new data).

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic
)]

use std::collections::BTreeMap;
use std::io::Write;
#[cfg(unix)]
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use tuifana_model::TimeRange;
use tuifana_store::{IngestSample, MetricsStore, SeriesKey, StoreConfig};

fn unique_tmp_dir(label: &str) -> PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let dir = std::env::temp_dir().join(format!(
        "tuifana-m24-{label}-{}-{nanos}",
        std::process::id()
    ));
    std::fs::create_dir_all(&dir).expect("create temp test dir");
    dir
}

/// Gate: sustained ingestion throughput into disk-backed SQLite WAL `MetricsStore`.
/// Prints exact measured rates (raw pre-resolved batch & full `IngestSample` batch)
/// so they can be recorded truthfully in `docs/STATUS.md`.
#[test]
fn m24_gate_load_test_disk_wal_ingest_throughput() {
    let dir = unique_tmp_dir("load");
    let db_path = dir.join("load.db");

    // 1. Raw pre-resolved batch ingestion (200,000 samples across 50 series, 10k per tx).
    let mut store = MetricsStore::open(&db_path, StoreConfig::default()).expect("open WAL store");
    let series_count = 50usize;
    let mut sids = Vec::with_capacity(series_count);
    for i in 0..series_count {
        let mut labels = BTreeMap::new();
        labels.insert("service".to_owned(), format!("svc-{i}"));
        let key = SeriesKey::new("listener", "req_latency_ms", labels);
        let sid = store
            .resolve_series_id(&key)
            .expect("resolve series")
            .expect("within limit");
        sids.push(sid);
    }

    let raw_total = 200_000usize;
    let batch_size = 10_000usize;
    let base_ts = 1_734_346_800_000i64;
    let mut batches: Vec<Vec<(i64, i64, f64)>> = Vec::with_capacity(raw_total / batch_size);
    let mut seq = 0usize;
    while seq < raw_total {
        let mut batch = Vec::with_capacity(batch_size);
        for _ in 0..batch_size {
            let sid = sids[seq % series_count];
            let ts = base_ts + (seq / series_count) as i64 * 1_000;
            let val = 10.0 + (seq % 100) as f64 * 0.5;
            batch.push((sid, ts, val));
            seq += 1;
        }
        batches.push(batch);
    }

    let t0 = Instant::now();
    let mut written = 0usize;
    for batch in &batches {
        written += store
            .ingest_raw_numeric_batch(batch)
            .expect("ingest raw batch");
    }
    let raw_elapsed = t0.elapsed();
    let raw_rate = written as f64 / raw_elapsed.as_secs_f64();
    assert_eq!(written, raw_total);
    assert_eq!(
        store.total_numeric_samples().expect("count raw"),
        raw_total,
        "all 200,000 raw samples must persist"
    );

    // 2. Full `IngestSample` batch ingestion (100,000 samples across 50 series, 10k per tx).
    let db_path2 = dir.join("load_full.db");
    let mut store2 =
        MetricsStore::open(&db_path2, StoreConfig::default()).expect("open WAL store 2");
    let full_total = 100_000usize;
    let mut full_batches: Vec<Vec<IngestSample>> = Vec::with_capacity(full_total / batch_size);
    let mut fseq = 0usize;
    while fseq < full_total {
        let mut batch = Vec::with_capacity(batch_size);
        for _ in 0..batch_size {
            let sidx = fseq % series_count;
            let mut labels = BTreeMap::new();
            labels.insert("service".to_owned(), format!("svc-{sidx}"));
            let ts = base_ts + (fseq / series_count) as i64 * 1_000;
            batch.push(IngestSample::number(
                "listener",
                "http_req_rate",
                labels,
                ts,
                100.0 + sidx as f64,
            ));
            fseq += 1;
        }
        full_batches.push(batch);
    }

    let t1 = Instant::now();
    let mut full_written = 0usize;
    for batch in &full_batches {
        let stats = store2.ingest_batch(batch).expect("ingest full batch");
        full_written += stats.written_numeric;
    }
    let full_elapsed = t1.elapsed();
    let full_rate = full_written as f64 / full_elapsed.as_secs_f64();
    assert_eq!(full_written, full_total);
    assert_eq!(
        store2.total_numeric_samples().expect("count full"),
        full_total
    );

    eprintln!(
        "M2.4 LOAD MEASURED ({}): raw_batch={raw_total} in {:.1}ms ({:.0} samples/sec), full_batch={full_total} in {:.1}ms ({:.0} samples/sec)",
        if cfg!(debug_assertions) {
            "debug"
        } else {
            "release"
        },
        raw_elapsed.as_secs_f64() * 1_000.0,
        raw_rate,
        full_elapsed.as_secs_f64() * 1_000.0,
        full_rate,
    );

    let _ = std::fs::remove_dir_all(&dir);
}

/// Gate: `SIGKILL` (`kill -9`) during live streaming into `tuifana listen` loses at most
/// the last 1,000 ms of samples, and restarting against the same SQLite WAL database
/// succeeds cleanly with both pre-crash and post-restart samples intact.
#[cfg(unix)]
#[test]
fn m24_gate_sigkill_and_restart_loses_at_most_one_second() {
    let dir = unique_tmp_dir("sigkill");
    let db_path = dir.join("crash.db");
    let sock_path = dir.join("ingest.sock");
    let bin = env!("CARGO_BIN_EXE_tuifana");

    let mut child = Command::new(bin)
        .args([
            "listen",
            "--db",
            db_path.to_str().expect("utf8 db"),
            "--socket",
            sock_path.to_str().expect("utf8 sock"),
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn tuifana listen");

    // Wait for Unix socket to accept connections (up to 5 s).
    let connect_deadline = Instant::now() + Duration::from_secs(5);
    let mut stream = loop {
        if let Ok(s) = UnixStream::connect(&sock_path) {
            break s;
        }
        assert!(
            Instant::now() < connect_deadline,
            "timed out waiting for tuifana listen socket at {}",
            sock_path.display()
        );
        std::thread::sleep(Duration::from_millis(20));
    };

    // Stream 1 sample every 10 ms for ~1.4 seconds, stamping real monotonic ms timestamps.
    let base_ts = 1_734_400_000_000i64;
    let stream_start = Instant::now();
    let mut last_sent_ts = base_ts;
    let mut sent_count = 0usize;
    while stream_start.elapsed() < Duration::from_millis(1_400) {
        let elapsed_ms = stream_start.elapsed().as_millis() as i64;
        let ts = base_ts + elapsed_ms;
        // Guarantee strictly monotonic timestamps per sample so primary key never collides.
        let ts = if sent_count > 0 && ts <= last_sent_ts {
            last_sent_ts + 1
        } else {
            ts
        };
        let line = format!(
            "{{\"metric\":\"crash_probe\",\"source\":\"sigkill_test\",\"labels\":{{\"phase\":\"pre\"}},\"ts_ms\":{ts},\"value\":{sent_count}}}\n"
        );
        stream.write_all(line.as_bytes()).expect("write jsonl");
        stream.flush().expect("flush jsonl");
        last_sent_ts = ts;
        sent_count += 1;
        std::thread::sleep(Duration::from_millis(10));
    }

    // Abruptly SIGKILL (`kill -9`) the listener mid-stream (no graceful shutdown!).
    child.kill().expect("SIGKILL tuifana listen");
    let _ = child.wait();
    drop(stream);

    // Reopen SQLite WAL database offline and check maximum persisted timestamp.
    let store_after_crash =
        MetricsStore::open(&db_path, StoreConfig::default()).expect("reopen WAL db after SIGKILL");
    let frames = store_after_crash
        .query_numeric_frames(
            "crash_probe",
            Some("sigkill_test"),
            &[("phase".to_owned(), "pre".to_owned())],
            TimeRange::new(base_ts - 1_000, last_sent_ts + 10_000),
        )
        .expect("query pre-crash frames");
    assert_eq!(frames.len(), 1, "expected 1 pre-crash series");
    let persisted_count = frames[0].row_count();
    let max_persisted_ts = frames[0]
        .first_time_field()
        .and_then(|f| match &f.values {
            tuifana_frame::FieldValues::Time(ts) => ts.iter().flatten().copied().max(),
            _ => None,
        })
        .expect("must have persisted samples before SIGKILL");

    let lost_ms = last_sent_ts - max_persisted_ts;
    eprintln!(
        "M2.4 SIGKILL MEASURED: sent={sent_count}, persisted={persisted_count}, last_sent_ts={last_sent_ts}, max_persisted_ts={max_persisted_ts}, lost_window={lost_ms}ms"
    );
    assert!(persisted_count > 0, "must persist samples prior to SIGKILL");
    assert!(
        lost_ms <= 1_000,
        "SIGKILL lost {lost_ms} ms (> 1,000 ms gate limit!)"
    );
    drop(store_after_crash);

    // Restart a fresh `tuifana listen` against the SAME database and ingest post-restart samples.
    let mut restarted = Command::new(bin)
        .args([
            "listen",
            "--db",
            db_path.to_str().expect("utf8 db"),
            "--socket",
            sock_path.to_str().expect("utf8 sock"),
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .expect("restart tuifana listen");

    let connect_deadline2 = Instant::now() + Duration::from_secs(5);
    let mut stream2 = loop {
        if let Ok(s) = UnixStream::connect(&sock_path) {
            break s;
        }
        assert!(
            Instant::now() < connect_deadline2,
            "timed out waiting for restarted tuifana listen socket"
        );
        std::thread::sleep(Duration::from_millis(20));
    };

    let post_base = last_sent_ts + 5_000;
    for i in 0..10i64 {
        let line = format!(
            "{{\"metric\":\"crash_probe\",\"source\":\"sigkill_test\",\"labels\":{{\"phase\":\"post\"}},\"ts_ms\":{},\"value\":{i}}}\n",
            post_base + i * 10
        );
        stream2.write_all(line.as_bytes()).expect("write post");
    }
    stream2.flush().expect("flush post");
    drop(stream2);

    // Give the 250 ms flush ticker time to commit the post-restart batch, then stop cleanly.
    std::thread::sleep(Duration::from_millis(450));
    restarted.kill().expect("stop restarted listener");
    let _ = restarted.wait();

    let store_final =
        MetricsStore::open(&db_path, StoreConfig::default()).expect("reopen WAL db after restart");
    let pre_frames = store_final
        .query_numeric_frames(
            "crash_probe",
            Some("sigkill_test"),
            &[("phase".to_owned(), "pre".to_owned())],
            TimeRange::new(base_ts - 1_000, post_base + 10_000),
        )
        .expect("query pre after restart");
    let post_frames = store_final
        .query_numeric_frames(
            "crash_probe",
            Some("sigkill_test"),
            &[("phase".to_owned(), "post".to_owned())],
            TimeRange::new(base_ts - 1_000, post_base + 10_000),
        )
        .expect("query post after restart");
    assert_eq!(pre_frames[0].row_count(), persisted_count);
    assert_eq!(post_frames.len(), 1);
    assert_eq!(
        post_frames[0].row_count(),
        10,
        "all 10 post-restart samples must be persisted cleanly"
    );

    let _ = std::fs::remove_dir_all(&dir);
}

/// Review fixes (1)-(4): verify `tuifana herd --socket` against a schema-faithful herdr 0.9.1
/// server with 5 agents shows `live` and all 5 agents, while a rejecting/malformed server NEVER
/// shows `live` and displays the exact herdr error text on the panels.
#[cfg(unix)]
#[test]
fn m24_gate_herd_cli_verifies_protocol22_envelope_and_shows_errors_honestly() {
    use std::io::{BufRead, BufReader};
    use std::os::unix::net::UnixListener;

    let dir = unique_tmp_dir("herd-proto22");
    let ok_sock = dir.join("herdr-ok.sock");
    let bad_sock = dir.join("herdr-bad.sock");
    let bin = env!("CARGO_BIN_EXE_tuifana");

    // 1. Valid schema-faithful herdr 0.9.1 server with 5 agents (including unnamed agent with
    //    noisy terminal_title, 15 empty workspaces, and one already-blocked agent).
    //    CRITICAL: real herdr closes each request/response connection after answering ONE request!
    let ok_listener = UnixListener::bind(&ok_sock).expect("bind ok sock");
    let ok_server = std::thread::spawn(move || {
        let mut workspaces = Vec::new();
        for i in 1..=15 {
            workspaces.push(serde_json::json!({
                "workspace_id": format!("ws-empty-{i:02}"),
                "number": i,
                "label": format!("aa-empty-{i:02}"),
                "focused": false,
                "pane_count": 1,
                "tab_count": 1,
                "active_tab_id": format!("t-empty-{i}"),
                "agent_status": "unknown"
            }));
        }
        workspaces.push(serde_json::json!({
            "workspace_id": "ws-1",
            "number": 16,
            "label": "zz-prod-ops",
            "focused": true,
            "pane_count": 5,
            "tab_count": 1,
            "active_tab_id": "tab-1",
            "agent_status": "working"
        }));

        // Connection 1: answer session.snapshot then CLOSE immediately (like real herdr 0.9.1!).
        if let Ok((stream, _)) = ok_listener.accept() {
            let mut reader = BufReader::new(stream.try_clone().expect("clone"));
            let mut writer = stream;
            let mut line1 = String::new();
            let _ = reader.read_line(&mut line1);
            let req1: serde_json::Value = serde_json::from_str(&line1).expect("snap req");
            assert_eq!(req1["method"], "session.snapshot");
            let snap_resp = serde_json::json!({
                "id": req1["id"],
                "result": {
                    "type": "session_snapshot",
                    "snapshot": {
                        "version": "0.9.1",
                        "protocol": 22,
                        "workspaces": workspaces,
                        "tabs": [{"tab_id": "tab-1", "workspace_id": "ws-1", "label": "agents", "pane_count": 5}],
                        "panes": [],
                        "layouts": [],
                        "agents": [
                            {"terminal_id": "t1", "agent": "claude", "agent_status": "working", "name": null, "title": null, "pane_id": "p1", "tab_id": "tab-1", "workspace_id": "ws-1", "cwd": "/tmp", "terminal_title": "NOISY_SHELL_TITLE_123", "focused": true, "revision": 1, "state_change_seq": 1},
                            {"terminal_id": "t2", "agent": "codex", "agent_status": "working", "name": "beta-two", "pane_id": "p2", "tab_id": "tab-1", "workspace_id": "ws-1", "cwd": "/tmp", "terminal_title": "codex", "focused": false, "revision": 1, "state_change_seq": 1},
                            {"terminal_id": "t3", "agent": "kiro", "agent_status": "blocked", "name": "gamma-three", "pane_id": "p3", "tab_id": "tab-1", "workspace_id": "ws-1", "cwd": "/tmp", "terminal_title": "kiro", "focused": false, "revision": 1, "state_change_seq": 1},
                            {"terminal_id": "t4", "agent": "antigravity", "agent_status": "idle", "name": "delta-four", "pane_id": "p4", "tab_id": "tab-1", "workspace_id": "ws-1", "cwd": "/tmp", "terminal_title": "agy", "focused": false, "revision": 1, "state_change_seq": 1},
                            {"terminal_id": "t5", "agent": "opencode", "agent_status": "done", "name": "epsilon-five", "pane_id": "p5", "tab_id": "tab-1", "workspace_id": "ws-1", "cwd": "/tmp", "terminal_title": "oc", "focused": false, "revision": 1, "state_change_seq": 1}
                        ]
                    }
                }
            });
            let _ = writer.write_all(format!("{snap_resp}\n").as_bytes());
            let _ = writer.flush();
        }

        // Connection 2 (SEPARATE connection for events.subscribe):
        if let Ok((stream, _)) = ok_listener.accept() {
            let mut reader = BufReader::new(stream.try_clone().expect("clone"));
            let mut writer = stream;
            let mut line2 = String::new();
            let _ = reader.read_line(&mut line2);
            let req2: serde_json::Value = serde_json::from_str(&line2).expect("sub req");
            assert_eq!(req2["method"], "events.subscribe");
            let subs = req2["params"]["subscriptions"]
                .as_array()
                .expect("subs array");
            let mut per_pane_count = 0usize;
            for s in subs {
                if s["type"] == "pane.agent_status_changed" {
                    assert!(
                        s["pane_id"].as_str().is_some_and(|p| !p.is_empty()),
                        "pane.agent_status_changed must include pane_id"
                    );
                    per_pane_count += 1;
                }
            }
            assert_eq!(
                per_pane_count, 5,
                "must subscribe per-pane for all 5 agents"
            );
            let sub_resp = serde_json::json!({
                "id": req2["id"],
                "result": {"type": "subscription_started"}
            });
            let _ = writer.write_all(format!("{sub_resp}\n").as_bytes());
            let _ = writer.flush();
        }
    });

    let ok_out = Command::new(bin)
        .env("TZ", "Europe/Helsinki")
        .args([
            "herd",
            "--socket",
            ok_sock.to_str().expect("ok sock"),
            "--once",
            "--format",
            "text",
            "--width",
            "120",
        ])
        .output()
        .expect("run tuifana herd ok");
    let _ = ok_server.join();
    assert!(ok_out.status.success());
    let ok_txt = String::from_utf8_lossy(&ok_out.stdout);
    assert!(
        ok_txt.contains("live"),
        "verified snapshot+subscription must show live:\n{ok_txt}"
    );
    // (1) No invented history before first snapshot:
    assert!(
        !ok_txt.contains("● WORKING") && !ok_txt.contains("▪ DONE"),
        "single snapshot must NOT invent an hour of prior state-timeline history:\n{ok_txt}"
    );
    // (2) Blocked wait minimum bound (>0 s) when already blocked before connect:
    assert!(
        ok_txt.contains(">0 s"),
        "already-blocked agent must show minimum bound '>0 s':\n{ok_txt}"
    );
    // (4) Unnamed agent shows `claude (zz-prod-ops)`, NEVER noisy terminal title:
    assert!(
        !ok_txt.contains("NOISY_SHELL_TITLE_123"),
        "unnamed agent must never display raw terminal_title:\n{ok_txt}"
    );
    assert!(
        ok_txt.contains("claude (zz-prod"),
        "unnamed agent must use agent_kind + workspace label:\n{ok_txt}"
    );
    // (5) Workspaces with active agents sort FIRST ahead of 15 empty workspaces:
    let ws_idx = ok_txt
        .find("Workspaces (Tabs, Panes & Active Agents)")
        .expect("workspaces panel");
    let ws_section = &ok_txt[ws_idx..];
    let prod_pos = ws_section
        .find("zz-prod-ops")
        .expect("zz-prod-ops must appear first");
    let empty_pos = ws_section.find("aa-empty-01").unwrap_or(usize::MAX);
    assert!(
        prod_pos < empty_pos,
        "workspace with agents ('zz-prod-ops') must sort before empty workspaces:\n{ws_section}"
    );
    // (7) Local timezone EET is used and visibly displayed:
    assert!(
        ok_txt.contains("EET"),
        "local timezone label 'EET' must appear on header/axes:\n{ok_txt}"
    );

    // 2. Rejecting herdr server (closes after snapshot, rejects separate subscribe connection).
    let bad_listener = UnixListener::bind(&bad_sock).expect("bind bad sock");
    let bad_server = std::thread::spawn(move || {
        // Connection 1: snapshot -> close immediately.
        if let Ok((stream, _)) = bad_listener.accept() {
            let mut reader = BufReader::new(stream.try_clone().expect("clone"));
            let mut writer = stream;
            let mut line1 = String::new();
            let _ = reader.read_line(&mut line1);
            let req1: serde_json::Value = serde_json::from_str(&line1).expect("snap req");
            let snap_resp = serde_json::json!({
                "id": req1["id"],
                "result": {
                    "type": "session_snapshot",
                    "snapshot": {
                        "version": "0.9.1",
                        "protocol": 22,
                        "workspaces": [],
                        "tabs": [],
                        "panes": [],
                        "layouts": [],
                        "agents": []
                    }
                }
            });
            let _ = writer.write_all(format!("{snap_resp}\n").as_bytes());
            let _ = writer.flush();
        }
        // Connection 2: subscribe -> reject with invalid_request.
        if let Ok((stream, _)) = bad_listener.accept() {
            let mut reader = BufReader::new(stream.try_clone().expect("clone"));
            let mut writer = stream;
            let mut line2 = String::new();
            let _ = reader.read_line(&mut line2);
            let err_resp = serde_json::json!({
                "id": "",
                "error": {"code": "invalid_request", "message": "missing field pane_id"}
            });
            let _ = writer.write_all(format!("{err_resp}\n").as_bytes());
            let _ = writer.flush();
        }
    });

    let bad_out = Command::new(bin)
        .args([
            "herd",
            "--socket",
            bad_sock.to_str().expect("bad sock"),
            "--once",
            "--format",
            "text",
            "--width",
            "120",
        ])
        .output()
        .expect("run tuifana herd bad");
    let _ = bad_server.join();
    assert!(bad_out.status.success());
    let bad_txt = String::from_utf8_lossy(&bad_out.stdout);
    assert!(
        !bad_txt.contains("● live"),
        "rejected subscription must NEVER show live:\n{bad_txt}"
    );
    assert!(
        bad_txt.contains("herdr error") && bad_txt.contains("invalid_request"),
        "rejected subscription must display visible herdr error text on panels:\n{bad_txt}"
    );

    let _ = std::fs::remove_dir_all(&dir);
}

/// Real-data fixes (3) and (6): verify Done stat uses blue (not red) and
/// State Changes per Hour draws NO bar cells extending below the zero tick center line.
#[test]
fn m24_gate_herd_done_stat_is_blue_and_state_changes_bar_never_runs_below_zero() {
    let bin = env!("CARGO_BIN_EXE_tuifana");

    let herd_json: serde_json::Value =
        serde_json::from_str(include_str!("../../../examples/herd.json")).expect("parse herd.json");
    let stat_overrides = herd_json["panels"][1]["fieldConfig"]["overrides"]
        .as_array()
        .expect("stat overrides");
    let done_override = stat_overrides
        .iter()
        .find(|o| o["matcher"]["options"] == "Done")
        .expect("Done must have explicit color override");
    assert_eq!(
        done_override["properties"][0]["value"]["fixedColor"],
        "blue"
    );

    let txt_out = Command::new(bin)
        .args([
            "herd", "--demo", "--once", "--format", "text", "--width", "120",
        ])
        .output()
        .expect("run tuifana herd text");
    assert!(txt_out.status.success());
    let txt = String::from_utf8_lossy(&txt_out.stdout);
    let zero_row = txt
        .lines()
        .find(|l| l.contains("0 h ┤") && l.contains("0 ┤"))
        .expect("expected 0 tick row for State Changes per Hour");
    let right_half = zero_row.split("0 ┤").nth(1).expect("right half after 0 ┤");
    assert!(
        !right_half.starts_with('█'),
        "bar on 0 ┤ row must NOT run below the zero line with full block █:\n{zero_row}"
    );
}
