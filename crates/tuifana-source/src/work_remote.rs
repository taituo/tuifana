//! Multi-machine Work synchronization over SSH-forwarded `0600` Unix sockets (`tuifana-source::work_remote`).
//!
//! Security & reliability contract:
//! - **Zero open network ports:** remote machines run `tuifana serve` on a `0600` Unix socket,
//!   and the viewer connects over local or SSH-forwarded Unix sockets (`ssh -L local.sock:remote.sock`).
//! - Labels every remote row with its `machine` name.
//! - When a remote machine becomes unreachable, marks that machine `stale` and retains its
//!   last known rows so no context vanishes mid-incident.

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use thiserror::Error;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
#[cfg(unix)]
use tokio::net::{UnixListener, UnixStream};
use tokio::sync::Mutex;
use tuifana_store::{NoteAuthor, WorkClass, WorkItem, WorkStore};

#[derive(Debug, Error)]
pub enum WorkRemoteError {
    #[error("socket not reachable at {0}: {1}")]
    Unreachable(String, String),
    #[error("timed out contacting remote work socket after {0} ms")]
    Timeout(u64),
    #[error("io error: {0}")]
    Io(#[from] std::io::Error),
    #[error("json error: {0}")]
    Json(#[from] serde_json::Error),
    #[error("store error: {0}")]
    Store(#[from] tuifana_store::WorkStoreError),
    #[error("remote work sockets require Unix")]
    UnsupportedPlatform,
}

/// Wire snapshot returned by `work.snapshot` on a machine's `0600` Unix socket.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorkSnapshotResponse {
    pub ok: bool,
    pub machine: String,
    pub generated_ms: i64,
    pub items: Vec<WorkItem>,
    pub classes: Vec<WorkClass>,
}

/// Configured remote machine reachable via an SSH-forwarded Unix socket.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemoteMachineSpec {
    pub machine: String,
    pub socket_path: PathBuf,
}

/// Cached state for one remote machine in the Work viewer.
#[derive(Debug, Clone)]
pub struct RemoteMachineState {
    pub spec: RemoteMachineSpec,
    pub stale: bool,
    pub last_seen_ms: Option<i64>,
    pub last_error: Option<String>,
    pub rows: Vec<WorkItem>,
}

/// Multi-machine work aggregator that polls SSH-forwarded Unix sockets and preserves
/// last-known rows whenever a remote machine becomes unreachable.
#[derive(Debug, Default)]
pub struct MultiMachineWorkSync {
    machines: BTreeMap<String, RemoteMachineState>,
    timeout_ms: u64,
}

impl MultiMachineWorkSync {
    #[must_use]
    pub fn new(specs: Vec<RemoteMachineSpec>, timeout_ms: u64) -> Self {
        let mut machines = BTreeMap::new();
        for spec in specs {
            machines.insert(
                spec.machine.clone(),
                RemoteMachineState {
                    spec,
                    stale: false,
                    last_seen_ms: None,
                    last_error: None,
                    rows: Vec::new(),
                },
            );
        }
        Self {
            machines,
            timeout_ms: timeout_ms.max(100),
        }
    }

    /// Poll all configured SSH-forwarded Unix sockets once.
    /// Reachable machines refresh their rows and clear `stale`; unreachable machines keep
    /// their last-known rows and are flagged `stale = true`.
    pub async fn poll_all(&mut self, now_ms: i64) {
        let timeout_ms = self.timeout_ms;
        for state in self.machines.values_mut() {
            match fetch_remote_work_snapshot(&state.spec.socket_path, timeout_ms).await {
                Ok(mut snap) => {
                    for item in &mut snap.items {
                        item.machine = state.spec.machine.clone();
                    }
                    state.rows = snap.items;
                    state.stale = false;
                    state.last_seen_ms = Some(now_ms);
                    state.last_error = None;
                }
                Err(e) => {
                    state.stale = true;
                    state.last_error = Some(e.to_string());
                    // Intentionally keep `state.rows` intact (last known rows).
                }
            }
        }
    }

    /// Return all cached remote rows labeled by machine.
    #[must_use]
    pub fn all_remote_rows(&self) -> Vec<WorkItem> {
        let mut out = Vec::new();
        for st in self.machines.values() {
            out.extend(st.rows.iter().cloned());
        }
        out
    }

    /// Return per-machine reachability and stale status.
    #[must_use]
    pub fn machine_states(&self) -> Vec<&RemoteMachineState> {
        self.machines.values().collect()
    }
}

/// Fetch a read-only `work.snapshot` over a local or SSH-forwarded Unix domain socket.
#[cfg(unix)]
pub async fn fetch_remote_work_snapshot(
    socket_path: &std::path::Path,
    timeout_ms: u64,
) -> Result<WorkSnapshotResponse, WorkRemoteError> {
    let path_owned = socket_path.to_path_buf();
    let fut = async move {
        let stream = UnixStream::connect(&path_owned).await.map_err(|e| {
            WorkRemoteError::Unreachable(path_owned.display().to_string(), e.to_string())
        })?;
        let (reader, mut writer) = stream.into_split();
        writer
            .write_all(b"{\"method\":\"work.snapshot\"}\n")
            .await?;
        writer.flush().await?;

        let mut line = String::new();
        let n = BufReader::new(reader).read_line(&mut line).await?;
        if n == 0 {
            return Err(WorkRemoteError::Unreachable(
                path_owned.display().to_string(),
                "EOF from remote work socket".to_owned(),
            ));
        }
        let snap: WorkSnapshotResponse = serde_json::from_str(line.trim())?;
        Ok(snap)
    };
    tokio::time::timeout(Duration::from_millis(timeout_ms), fut)
        .await
        .map_err(|_| WorkRemoteError::Timeout(timeout_ms))?
}

#[cfg(not(unix))]
pub async fn fetch_remote_work_snapshot(
    _socket_path: &std::path::Path,
    _timeout_ms: u64,
) -> Result<WorkSnapshotResponse, WorkRemoteError> {
    Err(WorkRemoteError::UnsupportedPlatform)
}

/// Running `0600` Unix socket server exposing `work.snapshot` and `note.add` for `tuifana serve`
/// and SSH-forwarded multi-machine sync.
pub struct RunningWorkSocket {
    pub socket_path: PathBuf,
    shutdown: Arc<AtomicBool>,
    handle: tokio::task::JoinHandle<()>,
}

impl RunningWorkSocket {
    /// Bind a `0600` Unix socket serving `work.snapshot` and `note.add` backed by `WorkStore`.
    #[cfg(unix)]
    pub async fn start(
        socket_path: PathBuf,
        machine_name: String,
        store: Arc<Mutex<WorkStore>>,
    ) -> Result<Self, WorkRemoteError> {
        use std::os::unix::fs::PermissionsExt;

        if let Some(parent) = socket_path.parent()
            && !parent.as_os_str().is_empty()
        {
            std::fs::create_dir_all(parent)?;
        }
        if socket_path.exists() {
            let _ = std::fs::remove_file(&socket_path);
        }
        let listener = UnixListener::bind(&socket_path)?;
        std::fs::set_permissions(&socket_path, std::fs::Permissions::from_mode(0o600))?;

        let shutdown = Arc::new(AtomicBool::new(false));
        let stop_flag = Arc::clone(&shutdown);
        let sock_clone = socket_path.clone();

        let handle = tokio::spawn(async move {
            while !stop_flag.load(Ordering::Relaxed) {
                let accept_res =
                    tokio::time::timeout(Duration::from_millis(100), listener.accept()).await;
                let Ok(Ok((stream, _))) = accept_res else {
                    continue;
                };
                let store_inner = Arc::clone(&store);
                let machine_inner = machine_name.clone();
                tokio::spawn(async move {
                    handle_work_socket_client(stream, &machine_inner, store_inner).await;
                });
            }
            let _ = std::fs::remove_file(&sock_clone);
        });

        Ok(Self {
            socket_path,
            shutdown,
            handle,
        })
    }

    pub async fn stop(self) {
        self.shutdown.store(true, Ordering::Relaxed);
        let _ = self.handle.await;
    }
}

#[cfg(unix)]
async fn handle_work_socket_client(
    stream: UnixStream,
    machine_name: &str,
    store: Arc<Mutex<WorkStore>>,
) {
    let (reader, mut writer) = stream.into_split();
    let mut lines = BufReader::new(reader).lines();
    while let Ok(Some(line)) = lines.next_line().await {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let resp = match serde_json::from_str::<Value>(trimmed) {
            Ok(req) => dispatch_work_request(&req, machine_name, &store).await,
            Err(e) => json!({"ok": false, "error": format!("invalid JSON: {e}")}),
        };
        if let Ok(mut encoded) = serde_json::to_string(&resp) {
            encoded.push('\n');
            if writer.write_all(encoded.as_bytes()).await.is_err() {
                break;
            }
            let _ = writer.flush().await;
        }
    }
}

async fn dispatch_work_request(
    req: &Value,
    machine_name: &str,
    store: &Arc<Mutex<WorkStore>>,
) -> Value {
    let method = req.get("method").and_then(Value::as_str).unwrap_or("");
    let now_ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0);

    match method {
        "work.snapshot" => {
            let guard = store.lock().await;
            let items = guard.list_work_items(false).unwrap_or_default();
            let classes = guard.list_classes(false).unwrap_or_default();
            json!(WorkSnapshotResponse {
                ok: true,
                machine: machine_name.to_owned(),
                generated_ms: now_ms,
                items,
                classes,
            })
        }
        "note.add" => {
            let body = req.get("body").and_then(Value::as_str).unwrap_or("").trim();
            if body.is_empty() {
                return json!({"ok": false, "error": "note body is required"});
            }
            let col = req.get("column").and_then(Value::as_str).unwrap_or("inbox");
            let author = match req.get("agent").and_then(Value::as_str) {
                Some(a) if !a.trim().is_empty() => NoteAuthor::Agent(a.trim().to_owned()),
                _ => NoteAuthor::Person,
            };
            let id = req
                .get("id")
                .and_then(Value::as_str)
                .map(ToOwned::to_owned)
                .unwrap_or_else(|| format!("n-{now_ms}"));
            let mut guard = store.lock().await;
            match guard.add_note(id, col, body, author, Vec::new(), now_ms) {
                Ok(note) => json!({"ok": true, "note": note.to_agent_data_envelope()}),
                Err(e) => json!({"ok": false, "error": e.to_string()}),
            }
        }
        other => json!({"ok": false, "error": format!("unknown method '{other}'")}),
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    #[tokio::test]
    async fn ssh_forwarded_unix_socket_labels_machine_and_retains_stale_rows() {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let sock = std::env::temp_dir().join(format!(
            "tuifana-work-remote-{}-{nanos}.sock",
            std::process::id()
        ));

        let mut store = WorkStore::open_in_memory().expect("mem store");
        let mut item = WorkItem::new("w-remote-1", "Deploy search index v3", 10_000);
        item.repo = "nordshop-search".to_owned();
        item.branch = "feat/bm25".to_owned();
        item.state = "working".to_owned();
        store.upsert_work_item(&item).expect("upsert");

        let server = RunningWorkSocket::start(
            sock.clone(),
            "buildbox-eu".to_owned(),
            Arc::new(Mutex::new(store)),
        )
        .await
        .expect("start work socket");

        // Verify strict 0600 permissions.
        let mode = std::fs::metadata(&sock).expect("meta").permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);

        let mut sync = MultiMachineWorkSync::new(
            vec![RemoteMachineSpec {
                machine: "buildbox-eu".to_owned(),
                socket_path: sock.clone(),
            }],
            1_000,
        );

        // First poll while server is reachable.
        sync.poll_all(20_000).await;
        let rows = sync.all_remote_rows();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].machine, "buildbox-eu");
        assert!(!sync.machine_states()[0].stale);

        // Shut down remote server -> next poll marks machine stale and keeps last known rows!
        server.stop().await;
        sync.poll_all(30_000).await;
        assert!(
            sync.machine_states()[0].stale,
            "unreachable machine must be marked stale"
        );
        let retained = sync.all_remote_rows();
        assert_eq!(
            retained.len(),
            1,
            "last known rows must be retained when machine goes unreachable"
        );
        assert_eq!(retained[0].title, "Deploy search index v3");
    }
}
