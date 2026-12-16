#[cfg(unix)]
use std::process::Command;

/// Drive the real compiled `tuifana tui` binary through a real Linux PTY using genuine
/// SGR mouse escape sequences and keyboard bytes, verifying interactive state transitions
/// and full terminal restoration on both normal exit and SIGTERM.
#[cfg(unix)]
#[test]
fn pty_drives_real_mouse_and_key_sequences_and_restores_terminal() {
    let bin = env!("CARGO_BIN_EXE_tuifana");

    let script = r#"
import fcntl, os, pty, re, select, signal, struct, subprocess, sys, termios, time

bin_path = sys.argv[1]
ansi_re = re.compile(r'\x1b\[[0-9;?]*[A-Za-z]|\x1b\][^\x07]*\x07')

def drain(fd, timeout=0.45):
    chunks = []
    end = time.monotonic() + timeout
    while time.monotonic() < end:
        r, _, _ = select.select([fd], [], [], max(0.01, end - time.monotonic()))
        if not r:
            if chunks:
                break
            continue
        try:
            data = os.read(fd, 65536)
        except OSError:
            break
        if not data:
            break
        chunks.append(data)
        end = min(end, time.monotonic() + 0.12)
    return b"".join(chunks)

def plain(raw: bytes) -> str:
    # Inspect the latest rendered frame (delimited by MoveTo(0,0) = ESC[1;1H) when present.
    parts = raw.split(b"\x1b[1;1H")
    latest = parts[-1] if len(parts) > 1 and parts[-1].strip() else raw
    return ansi_re.sub("", latest.decode("utf-8", errors="replace"))

def run_session():
    master, slave = pty.openpty()
    fcntl.ioctl(slave, termios.TIOCSWINSZ, struct.pack("HHHH", 34, 120, 0, 0))
    orig_attrs = termios.tcgetattr(slave)

    env = dict(os.environ)
    env["TERM"] = "xterm-256color"
    env["COLORTERM"] = "truecolor"
    proc = subprocess.Popen(
        [bin_path, "tui", "--dashboard", "demo"],
        stdin=slave, stdout=slave, stderr=slave,
        close_fds=True, env=env,
    )

    try:
        # 1. Initial frame
        raw0 = drain(master, 1.2)
        p0 = plain(raw0)
        assert b"\x1b[?1049h" in raw0, "must enter alternate screen"
        assert b"\x1b[?1000h" in raw0 or b"\x1b[?1006h" in raw0, "must enable mouse capture"
        assert "Polar Night Telemetry" in p0, f"missing title in initial frame:\n{p0[:600]}"
        assert "API Request Latency" in p0
        assert "11:00–12:00" in p0

        # 2. Click row header "Core Telemetry" (1-based col=6, row=3) to fold, then click again to unfold
        os.write(master, b"\x1b[<0;6;3M\x1b[<0;6;3m")
        p_fold = plain(drain(master, 0.5))
        assert "▸ Core Telemetry" in p_fold, f"click row should fold:\n{p_fold[:600]}"
        time.sleep(0.5)
        os.write(master, b"\x1b[<0;6;3M\x1b[<0;6;3m")
        p_unfold = plain(drain(master, 0.5))
        assert "▾ Core Telemetry" in p_unfold, f"click row again should unfold:\n{p_unfold[:600]}"

        # 3. Mouse wheel up on timeseries plot (col=60, row=10) -> time zoom in
        os.write(master, b"\x1b[<64;60;10M")
        p_zoom = plain(drain(master, 0.5))
        assert "11:00–12:00" not in p_zoom, f"wheel zoom should change time range:\n{p_zoom[:300]}"

        # 4. Key '[' -> undo zoom history back to 11:00–12:00
        os.write(master, b"[")
        p_back = plain(drain(master, 0.5))
        assert "11:00–12:00" in p_back, f"'[' should restore 11:00-12:00:\n{p_back[:300]}"

        # 5. Drag across timeseries plot (col 25 -> col 65, row 10) -> time.set selection
        os.write(master, b"\x1b[<0;25;10M")
        time.sleep(0.03)
        os.write(master, b"\x1b[<32;65;10M")
        time.sleep(0.03)
        os.write(master, b"\x1b[<0;65;10m")
        p_drag = plain(drain(master, 0.5))
        assert "11:00–12:00" not in p_drag, f"drag select should zoom time range:\n{p_drag[:300]}"

        # 6. Double-click title rail of API Request Latency (col=10, row=5) -> fullscreen Panel zoom
        time.sleep(0.5)
        os.write(master, b"\x1b[<0;10;5M\x1b[<0;10;5m")
        time.sleep(0.04)
        os.write(master, b"\x1b[<0;10;5M\x1b[<0;10;5m")
        p_fs = plain(drain(master, 0.5))
        assert "API Request Latency" in p_fs
        assert "Service Availability" not in p_fs, "fullscreen should hide sibling panels"

        # 7. Key '+' -> Point Inspector zoom level
        os.write(master, b"+")
        p_pt = plain(drain(master, 0.5))
        assert "Point Inspector" in p_pt, f"'+' should open Point Inspector:\n{p_pt[:600]}"

        # 8. Quit with 'q' and verify clean exit + terminal restoration
        os.write(master, b"q")
        raw_end = drain(master, 0.8)
        rc = proc.wait(timeout=3)
        assert rc == 0, f"expected clean exit 0, got {rc}"
        assert b"\x1b[?1049l" in raw_end, "must leave alternate screen on exit"
        assert b"\x1b[?1000l" in raw_end, "must disable mouse capture on exit"
        end_attrs = termios.tcgetattr(slave)
        assert (end_attrs[3] & termios.ICANON) == (orig_attrs[3] & termios.ICANON), "ICANON not restored"
        assert (end_attrs[3] & termios.ECHO) == (orig_attrs[3] & termios.ECHO), "ECHO not restored"
    finally:
        if proc.poll() is None:
            proc.kill()
        os.close(master)
        os.close(slave)

def run_sigterm_restore():
    master, slave = pty.openpty()
    fcntl.ioctl(slave, termios.TIOCSWINSZ, struct.pack("HHHH", 30, 100, 0, 0))
    orig_attrs = termios.tcgetattr(slave)
    env = dict(os.environ)
    env["TERM"] = "xterm-256color"
    proc = subprocess.Popen(
        [bin_path, "tui", "--dashboard", "demo"],
        stdin=slave, stdout=slave, stderr=slave,
        close_fds=True, env=env,
    )
    try:
        raw0 = drain(master, 1.0)
        assert b"\x1b[?1049h" in raw0
        proc.send_signal(signal.SIGTERM)
        raw_end = drain(master, 0.8)
        rc = proc.wait(timeout=3)
        assert rc == 0, f"expected clean exit 0 on SIGTERM, got {rc}"
        assert b"\x1b[?1049l" in raw_end, "must leave alternate screen on SIGTERM"
        assert b"\x1b[?1000l" in raw_end, "must disable mouse capture on SIGTERM"
        end_attrs = termios.tcgetattr(slave)
        assert (end_attrs[3] & termios.ICANON) == (orig_attrs[3] & termios.ICANON), "ICANON not restored after SIGTERM"
        assert (end_attrs[3] & termios.ECHO) == (orig_attrs[3] & termios.ECHO), "ECHO not restored after SIGTERM"
    finally:
        if proc.poll() is None:
            proc.kill()
        os.close(master)
        os.close(slave)

run_session()
run_sigterm_restore()
print("PTY_OK")
"#;

    let out = Command::new("python3")
        .args(["-c", script, bin])
        .output()
        .expect("run python3 pty driver");
    assert!(
        out.status.success(),
        "PTY test failed:\nstdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(String::from_utf8_lossy(&out.stdout).contains("PTY_OK"));
}
