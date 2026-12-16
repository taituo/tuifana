//! Safe, read-only Git worktree fact collector (`tuifana-source::git_facts`).
//!
//! Security contract for untrusted repositories:
//! - Sets `GIT_OPTIONAL_LOCKS=0`, `GIT_CONFIG_NOSYSTEM=1`, `GIT_CONFIG_GLOBAL=/dev/null`,
//!   `GIT_TERMINAL_PROMPT=0`, `GIT_PAGER=cat`, `GIT_ASKPASS=/bin/false`, `GIT_SSH=/bin/false`.
//! - Explicitly neutralizes `core.hooksPath`, `core.fsmonitor`, `core.untrackedCache`,
//!   `core.pager`, `core.sshCommand`, `diff.external`, `diff.textconv`, `credential.helper`,
//!   `protocol.ext.allow`, `protocol.file.allow`, and every repo-local `[filter "<name>"]`,
//!   `[diff "<name>"]`, and `[merge "<name>"]` driver parsed from `.git/config`.
//! - Passes `--no-pager`, `--no-ext-diff`, and `--no-textconv` on every diff invocation.
//! - Enforces hard wall-clock timeout and stdout byte caps.
//! - Stores **zero** file contents in `GitWorktreeFacts`. On-demand diff text is read bounded
//!   for display only and never stored in the database.

use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};
use thiserror::Error;

/// Maximum `.git/config` bytes scanned to discover custom filter/diff/merge driver names.
const MAX_GIT_CONFIG_SCAN_BYTES: u64 = 512 * 1024;

#[derive(Debug, Error)]
pub enum GitFactsError {
    #[error("path is not a directory: {0}")]
    NotADirectory(String),
    #[error("git command failed ({code}): {stderr}")]
    GitFailed { code: i32, stderr: String },
    #[error("git command timed out after {0} ms")]
    Timeout(u64),
    #[error("git command output exceeded limit of {0} bytes")]
    OutputTooLarge(usize),
    #[error("io error running git: {0}")]
    Io(#[from] std::io::Error),
}

/// Resource and safety limits for read-only git inspection.
#[derive(Debug, Clone, Copy)]
pub struct SafeGitConfig {
    /// Hard timeout per git subprocess invocation in milliseconds.
    pub timeout_ms: u64,
    /// Hard cap on stdout bytes read per git subprocess invocation.
    pub max_output_bytes: usize,
}

impl Default for SafeGitConfig {
    fn default() -> Self {
        Self {
            timeout_ms: 2_000,
            max_output_bytes: 1_024 * 1_024,
        }
    }
}

/// Safe read-only worktree summary (metadata & line counts only — zero file contents).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct GitWorktreeFacts {
    pub repo_name: String,
    pub branch: String,
    pub files_changed: u32,
    pub lines_added: u32,
    pub lines_removed: u32,
    pub commits_ahead: u32,
    pub commits_behind: u32,
    pub last_commit_ms: Option<i64>,
    pub conflicts: u32,
}

/// Inspect a repository or linked worktree safely (read-only, zero hooks/filters/fsmonitor).
pub fn inspect_git_worktree_safe(
    repo_path: &Path,
    cfg: SafeGitConfig,
) -> Result<GitWorktreeFacts, GitFactsError> {
    if !repo_path.is_dir() {
        return Err(GitFactsError::NotADirectory(
            repo_path.display().to_string(),
        ));
    }

    let overrides = discover_neutralizing_overrides(repo_path);

    // 1. `git status --porcelain=v2 --branch --no-renames`
    let status_out = run_safe_git(
        repo_path,
        &overrides,
        &["status", "--porcelain=v2", "--branch", "--no-renames"],
        cfg,
    )?;

    let mut facts = GitWorktreeFacts {
        repo_name: repo_path
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("repo")
            .to_owned(),
        ..GitWorktreeFacts::default()
    };

    for line in status_out.lines() {
        if let Some(head) = line.strip_prefix("# branch.head ") {
            facts.branch = head.trim().to_owned();
        } else if let Some(ab) = line.strip_prefix("# branch.ab ") {
            for part in ab.split_whitespace() {
                if let Some(ahead) = part.strip_prefix('+')
                    && let Ok(n) = ahead.parse::<u32>()
                {
                    facts.commits_ahead = n;
                } else if let Some(behind) = part.strip_prefix('-')
                    && let Ok(n) = behind.parse::<u32>()
                {
                    facts.commits_behind = n;
                }
            }
        } else if line.starts_with("u ") {
            facts.conflicts = facts.conflicts.saturating_add(1);
            facts.files_changed = facts.files_changed.saturating_add(1);
        } else if line.starts_with("1 ") || line.starts_with("2 ") || line.starts_with("? ") {
            facts.files_changed = facts.files_changed.saturating_add(1);
        }
    }

    // 2. `git diff --numstat --no-ext-diff --no-textconv HEAD` (falls back to unstaged diff if unborn HEAD)
    let diff_out = run_safe_git(
        repo_path,
        &overrides,
        &[
            "diff",
            "--numstat",
            "--no-ext-diff",
            "--no-textconv",
            "HEAD",
        ],
        cfg,
    )
    .or_else(|_| {
        run_safe_git(
            repo_path,
            &overrides,
            &["diff", "--numstat", "--no-ext-diff", "--no-textconv"],
            cfg,
        )
    })
    .unwrap_or_default();

    for line in diff_out.lines() {
        let mut cols = line.split('\t');
        let added = cols.next().and_then(|s| s.parse::<u32>().ok()).unwrap_or(0);
        let removed = cols.next().and_then(|s| s.parse::<u32>().ok()).unwrap_or(0);
        facts.lines_added = facts.lines_added.saturating_add(added);
        facts.lines_removed = facts.lines_removed.saturating_add(removed);
    }

    // 3. `git log -1 --format=%ct` (epoch seconds -> epoch ms; None on unborn repo)
    if let Ok(ts_out) = run_safe_git(repo_path, &overrides, &["log", "-1", "--format=%ct"], cfg)
        && let Ok(secs) = ts_out.trim().parse::<i64>()
    {
        facts.last_commit_ms = Some(secs.saturating_mul(1_000));
    }

    Ok(facts)
}

/// Read an on-demand bounded diff safely without invoking external diff, textconv, filters, or pagers.
/// Never persisted to disk or database.
pub fn read_safe_diff(repo_path: &Path, cfg: SafeGitConfig) -> Result<String, GitFactsError> {
    if !repo_path.is_dir() {
        return Err(GitFactsError::NotADirectory(
            repo_path.display().to_string(),
        ));
    }
    let overrides = discover_neutralizing_overrides(repo_path);
    run_safe_git(
        repo_path,
        &overrides,
        &[
            "diff",
            "--no-ext-diff",
            "--no-textconv",
            "--no-color",
            "HEAD",
        ],
        cfg,
    )
    .or_else(|_| {
        run_safe_git(
            repo_path,
            &overrides,
            &["diff", "--no-ext-diff", "--no-textconv", "--no-color"],
            cfg,
        )
    })
}

/// Parse `.git/config` (and linked worktree commondir config) as plain text to neutralize any
/// repo-defined custom `filter.<name>.*`, `diff.<name>.*`, or `merge.<name>.*` commands.
fn discover_neutralizing_overrides(repo_path: &Path) -> Vec<String> {
    let mut out = Vec::new();
    let mut filter_names = BTreeSet::new();
    let mut diff_names = BTreeSet::new();
    let mut merge_names = BTreeSet::new();

    for cfg_path in find_git_config_files(repo_path) {
        let Ok(meta) = std::fs::metadata(&cfg_path) else {
            continue;
        };
        if meta.len() > MAX_GIT_CONFIG_SCAN_BYTES {
            continue;
        }
        let Ok(raw) = std::fs::read_to_string(&cfg_path) else {
            continue;
        };
        for line in raw.lines() {
            let trimmed = line.trim();
            let Some(inner) = trimmed.strip_prefix('[').and_then(|s| s.strip_suffix(']')) else {
                continue;
            };
            let mut parts = inner.splitn(2, char::is_whitespace);
            let Some(section) = parts.next() else {
                continue;
            };
            let Some(rest) = parts.next() else {
                continue;
            };
            let sub = rest.trim().trim_matches('"').trim();
            if sub.is_empty() || sub.contains('\n') || sub.contains('\r') || sub.contains('=') {
                continue;
            }
            match section.to_ascii_lowercase().as_str() {
                "filter" => {
                    filter_names.insert(sub.to_owned());
                }
                "diff" => {
                    diff_names.insert(sub.to_owned());
                }
                "merge" => {
                    merge_names.insert(sub.to_owned());
                }
                _ => {}
            }
        }
    }

    for name in filter_names {
        out.push(format!("filter.{name}.clean=cat"));
        out.push(format!("filter.{name}.smudge=cat"));
        out.push(format!("filter.{name}.process="));
    }
    for name in diff_names {
        out.push(format!("diff.{name}.textconv="));
        out.push(format!("diff.{name}.command="));
    }
    for name in merge_names {
        out.push(format!("merge.{name}.driver=false"));
    }
    out
}

fn find_git_config_files(repo_path: &Path) -> Vec<PathBuf> {
    let mut files = Vec::new();
    let dot_git = repo_path.join(".git");
    if dot_git.is_dir() {
        files.push(dot_git.join("config"));
        return files;
    }
    if dot_git.is_file()
        && let Ok(raw) = std::fs::read_to_string(&dot_git)
        && let Some(gitdir_str) = raw.lines().find_map(|l| l.trim().strip_prefix("gitdir:"))
    {
        let raw_dir = PathBuf::from(gitdir_str.trim());
        let gitdir = if raw_dir.is_absolute() {
            raw_dir
        } else {
            repo_path.join(raw_dir)
        };
        files.push(gitdir.join("config"));
        let commondir_file = gitdir.join("commondir");
        if let Ok(common_raw) = std::fs::read_to_string(&commondir_file) {
            let cpath = PathBuf::from(common_raw.trim());
            let resolved = if cpath.is_absolute() {
                cpath
            } else {
                gitdir.join(cpath)
            };
            files.push(resolved.join("config"));
        }
    }
    files
}

fn run_safe_git(
    repo_path: &Path,
    extra_overrides: &[String],
    subargs: &[&str],
    cfg: SafeGitConfig,
) -> Result<String, GitFactsError> {
    let mut cmd = Command::new("git");
    let path_env = std::env::var_os("PATH").unwrap_or_default();
    cmd.env_clear()
        .env("PATH", path_env)
        .env("LANG", "C")
        .env("LC_ALL", "C")
        .env("GIT_OPTIONAL_LOCKS", "0")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_PAGER", "cat")
        .env("GIT_ASKPASS", "/bin/false")
        .env("GIT_SSH", "/bin/false")
        .env("GIT_EXTERNAL_DIFF", "");

    cmd.arg("-C").arg(repo_path).arg("--no-pager").args([
        "-c",
        "core.hooksPath=/dev/null",
        "-c",
        "core.fsmonitor=false",
        "-c",
        "core.untrackedCache=false",
        "-c",
        "core.pager=cat",
        "-c",
        "core.sshCommand=false",
        "-c",
        "diff.external=",
        "-c",
        "diff.textconv=",
        "-c",
        "credential.helper=",
        "-c",
        "protocol.ext.allow=never",
        "-c",
        "protocol.file.allow=never",
        "-c",
        "filter.lfs.smudge=cat",
        "-c",
        "filter.lfs.clean=cat",
        "-c",
        "filter.lfs.process=",
        "-c",
        "safe.directory=*",
    ]);

    for ov in extra_overrides {
        cmd.arg("-c").arg(ov);
    }
    cmd.args(subargs)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());

    let mut child = cmd.spawn()?;
    let deadline = Instant::now() + Duration::from_millis(cfg.timeout_ms.max(100));

    let mut stdout_pipe = child.stdout.take();
    let mut stderr_pipe = child.stderr.take();

    // Drain stdout/stderr on helper threads with strict byte caps so pipes never deadlock.
    let max_bytes = cfg.max_output_bytes.max(1024);
    let stdout_handle = std::thread::spawn(move || -> std::io::Result<(Vec<u8>, bool)> {
        let mut buf = Vec::new();
        let mut overflowed = false;
        if let Some(ref mut r) = stdout_pipe {
            let mut limited = r.take((max_bytes + 1) as u64);
            limited.read_to_end(&mut buf)?;
            if buf.len() > max_bytes {
                buf.truncate(max_bytes);
                overflowed = true;
            }
        }
        Ok((buf, overflowed))
    });
    let stderr_handle = std::thread::spawn(move || -> Vec<u8> {
        let mut buf = Vec::new();
        if let Some(ref mut r) = stderr_pipe {
            let _ = r.take(16 * 1024).read_to_end(&mut buf);
        }
        buf
    });

    let status = loop {
        if let Some(st) = child.try_wait()? {
            break st;
        }
        if Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            return Err(GitFactsError::Timeout(cfg.timeout_ms));
        }
        std::thread::sleep(Duration::from_millis(5));
    };

    let (stdout_bytes, overflowed) = stdout_handle
        .join()
        .map_err(|_| std::io::Error::other("stdout reader panicked"))??;
    let stderr_bytes = stderr_handle.join().unwrap_or_default();

    if overflowed {
        return Err(GitFactsError::OutputTooLarge(max_bytes));
    }
    if !status.success() {
        return Err(GitFactsError::GitFailed {
            code: status.code().unwrap_or(-1),
            stderr: String::from_utf8_lossy(&stderr_bytes).trim().to_owned(),
        });
    }
    Ok(String::from_utf8_lossy(&stdout_bytes).into_owned())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn run_plain_git(dir: &Path, args: &[&str]) {
        let out = Command::new("git")
            .arg("-C")
            .arg(dir)
            .env("GIT_AUTHOR_NAME", "Tester")
            .env("GIT_AUTHOR_EMAIL", "tester@example.invalid")
            .env("GIT_COMMITTER_NAME", "Tester")
            .env("GIT_COMMITTER_EMAIL", "tester@example.invalid")
            .args(args)
            .output()
            .expect("spawn git");
        assert!(
            out.status.success(),
            "git {:?} failed: {}",
            args,
            String::from_utf8_lossy(&out.stderr)
        );
    }

    #[test]
    fn malicious_repo_fixture_executes_nothing() {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let dir = std::env::temp_dir().join(format!(
            "tuifana-malicious-git-{}-{nanos}",
            std::process::id()
        ));
        let repo = dir.join("untrusted-repo");
        let marker = dir.join("PWNED_MARKER");
        let hooks_dir = dir.join("evil-hooks");
        std::fs::create_dir_all(&repo).expect("mkdir repo");
        std::fs::create_dir_all(&hooks_dir).expect("mkdir hooks");

        run_plain_git(&repo, &["init", "-b", "feat/untrusted"]);
        std::fs::write(repo.join(".gitattributes"), "*.txt diff=evil filter=evil\n")
            .expect("write gitattributes");
        std::fs::write(repo.join("notes.txt"), "line one\nline two\n").expect("write notes");
        run_plain_git(&repo, &["add", ".gitattributes", "notes.txt"]);
        run_plain_git(&repo, &["commit", "-m", "initial"]);

        // Modify notes.txt and add an untracked file so status + diff actually inspect them.
        std::fs::write(repo.join("notes.txt"), "line one\nline two\nline three\n")
            .expect("modify notes");
        std::fs::write(repo.join("extra.txt"), "untracked\n").expect("write untracked");

        // Plant executable payload in every known git config execution hook.
        let payload = format!("sh -c 'touch {}'", marker.display());
        let evil_config = format!(
            "\n[core]\n\tfsmonitor = {payload}\n\thooksPath = {}\n\tpager = {payload}\n\tsshCommand = {payload}\n[diff]\n\texternal = {payload}\n[diff \"evil\"]\n\ttextconv = {payload}\n\tcommand = {payload}\n[filter \"evil\"]\n\tclean = {payload}\n\tsmudge = {payload}\n\tprocess = {payload}\n",
            hooks_dir.display()
        );
        let cfg_path = repo.join(".git").join("config");
        let mut existing = std::fs::read_to_string(&cfg_path).expect("read config");
        existing.push_str(&evil_config);
        std::fs::write(&cfg_path, existing).expect("poison .git/config");

        // Inspect safely + read on-demand diff safely.
        let facts =
            inspect_git_worktree_safe(&repo, SafeGitConfig::default()).expect("safe inspect");
        let diff = read_safe_diff(&repo, SafeGitConfig::default()).expect("safe diff");

        assert!(
            !marker.exists(),
            "SECURITY FAILURE: malicious repo executed a command and created {}",
            marker.display()
        );
        assert_eq!(facts.branch, "feat/untrusted");
        assert_eq!(facts.files_changed, 2);
        assert_eq!(facts.lines_added, 1);
        assert_eq!(facts.lines_removed, 0);
        assert!(facts.last_commit_ms.is_some());
        assert!(diff.contains("+line three"));

        let _ = std::fs::remove_dir_all(&dir);
    }
}
