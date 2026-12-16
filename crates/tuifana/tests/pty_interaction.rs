//! Real Linux PTY integration test driving `tuifana tui` with real SGR mouse
//! and keyboard escape byte sequences, asserting interactive state transitions
//! and clean terminal restoration (`termios` + exit sequences) on quit and `SIGTERM`.

#[cfg(unix)]
#[test]
fn pty_drives_real_mouse_and_key_sequences_and_restores_terminal() {
    use std::process::Command;

    let bin = env!("CARGO_BIN_EXE_tuifana");
    let script = r#"
import fcntl, os, pty, re, select, signal, struct, subprocess, sys, termios, time

bin_path = sys.argv[1]
ansi_re = re.compile(r'\x1b\[[0-9;?]*[A-Za-z]|\x1b\][^\x07]*\x07')
zoomed_range_re = re.compile(r'\b11:[0-5]\d–1[12]:[0-5]\d\b')

class PtyScreen:
    def __init__(self, master_fd: int, expected_rows: int):
        self.fd = master_fd
        self.expected_rows = expected_rows
        self.raw = bytearray()

    def latest_frame(self) -> str:
        parts = bytes(self.raw).split(b"\x1b[1;1H")
        # Return the newest complete frame delimited by MoveTo(0,0) with all expected rows.
        for chunk in reversed(parts):
            plain = ansi_re.sub("", chunk.decode("utf-8", errors="replace"))
            if len(plain.splitlines()) >= self.expected_rows:
                return plain
        return ""

    def wait_for(self, predicate, desc: str, timeout: float = 4.0) -> str:
        deadline = time.monotonic() + timeout
        while True:
            frame = self.latest_frame()
            if frame and predicate(frame):
                return frame
            rem = deadline - time.monotonic()
            if rem <= 0:
                raise AssertionError(f"timed out waiting for {desc}; latest frame:\n{frame[:900]}")
            r, _, _ = select.select([self.fd], [], [], min(0.05, rem))
            if not r:
                continue
            try:
                data = os.read(self.fd, 65536)
            except OSError:
                break
            if not data:
                break
            self.raw.extend(data)
        frame = self.latest_frame()
        if frame and predicate(frame):
            return frame
        raise AssertionError(f"EOF while waiting for {desc}; latest frame:\n{frame[:900]}")

    def drain_until_eof(self, timeout: float = 3.0) -> bytes:
        out = bytearray()
        deadline = time.monotonic() + timeout
        while time.monotonic() < deadline:
            r, _, _ = select.select([self.fd], [], [], min(0.05, deadline - time.monotonic()))
            if not r:
                continue
            try:
                data = os.read(self.fd, 65536)
            except OSError:
                break
            if not data:
                break
            out.extend(data)
            self.raw.extend(data)
        return bytes(out)

def spawn_in_controlling_pty(rows: int, cols: int):
    master, slave = pty.openpty()
    fcntl.ioctl(slave, termios.TIOCSWINSZ, struct.pack("HHHH", rows, cols, 0, 0))
    orig_attrs = termios.tcgetattr(slave)

    def attach_ctty():
        # Detach from parent's /dev/tty and make `slave` this child's controlling terminal
        # so crossterm reads TIOCGWINSZ and raw mode strictly from `slave` (never caller's tty).
        os.setsid()
        fcntl.ioctl(slave, termios.TIOCSCTTY, 0)

    env = dict(os.environ)
    env["TERM"] = "xterm-256color"
    env["COLORTERM"] = "truecolor"
    proc = subprocess.Popen(
        [bin_path, "tui", "--dashboard", "demo"],
        stdin=slave,
        stdout=slave,
        stderr=slave,
        close_fds=True,
        env=env,
        preexec_fn=attach_ctty,
    )
    return master, slave, orig_attrs, proc

def run_session():
    master, slave, orig_attrs, proc = spawn_in_controlling_pty(34, 120)
    scr = PtyScreen(master, 34)

    try:
        # 1. Wait for initial full 120x34 frame
        p0 = scr.wait_for(
            lambda f: "Polar Night Telemetry" in f and "API Request Latency" in f and "11:00–12:00" in f,
            "initial frame",
        )
        lines0 = p0.splitlines()
        assert len(lines0) >= 30 and len(lines0[0]) == 120, (
            f"expected 120x34 controlling PTY frame, got {len(lines0)} rows x {len(lines0[0]) if lines0 else 0} cols"
        )
        assert b"\x1b[?1049h" in scr.raw, "must enter alternate screen"
        assert b"\x1b[?1000h" in scr.raw or b"\x1b[?1006h" in scr.raw, "must enable mouse capture"

        # 2. Click row header "Core Telemetry" (1-based col=6, row=3) to fold, then click again to unfold
        os.write(master, b"\x1b[<0;6;3M\x1b[<0;6;3m")
        scr.wait_for(lambda f: "▸ Core Telemetry" in f, "row fold on click")
        # Wait past double-click window (450ms) before unfolding so second click is a clean single click
        time.sleep(0.5)
        os.write(master, b"\x1b[<0;6;3M\x1b[<0;6;3m")
        scr.wait_for(
            lambda f: "▾ Core Telemetry" in f and "API Request Latency" in f,
            "row unfold on second click",
        )

        # 3. Mouse wheel up on timeseries plot (1-based col=60, row=10) -> time zoom in
        os.write(master, b"\x1b[<64;60;10M")
        p_zoom = scr.wait_for(
            lambda f: "11:00–12:00" not in f and bool(zoomed_range_re.search(f)),
            "wheel zoom should change time range",
        )
        assert "11:00–12:00" not in p_zoom

        # 4. Key '[' -> undo zoom history back to 11:00–12:00
        os.write(master, b"[")
        scr.wait_for(lambda f: "11:00–12:00" in f, "'[' should restore 11:00–12:00")

        # 5. Drag across timeseries plot (col 25 -> col 65, row 10) -> time.set selection
        os.write(master, b"\x1b[<0;25;10M")
        time.sleep(0.03)
        os.write(master, b"\x1b[<32;65;10M")
        time.sleep(0.03)
        os.write(master, b"\x1b[<0;65;10m")
        scr.wait_for(
            lambda f: "11:00–12:00" not in f and bool(zoomed_range_re.search(f)),
            "drag select should zoom time range",
        )

        # 6. Double-click title rail of API Request Latency (col=10, row=5) -> fullscreen Panel zoom
        time.sleep(0.5)
        os.write(master, b"\x1b[<0;10;5M\x1b[<0;10;5m")
        time.sleep(0.04)
        os.write(master, b"\x1b[<0;10;5M\x1b[<0;10;5m")
        scr.wait_for(
            lambda f: "API Request Latency" in f and "Service Availability" not in f,
            "fullscreen should hide sibling panels",
        )

        # 7. Key '+' -> Point Inspector zoom level
        os.write(master, b"+")
        scr.wait_for(lambda f: "Point Inspector" in f, "'+' should open Point Inspector")

        # 8. Quit with 'q' and verify clean exit + terminal restoration
        os.write(master, b"q")
        rc = proc.wait(timeout=3)
        raw_end = scr.drain_until_eof(0.6)
        assert rc == 0, f"expected clean exit 0, got {rc}"
        assert b"\x1b[?1049l" in raw_end or b"\x1b[?1049l" in scr.raw, "must leave alternate screen on exit"
        assert b"\x1b[?1000l" in raw_end or b"\x1b[?1000l" in scr.raw, "must disable mouse capture on exit"
        end_attrs = termios.tcgetattr(slave)
        assert (end_attrs[3] & termios.ICANON) == (orig_attrs[3] & termios.ICANON), "ICANON not restored"
        assert (end_attrs[3] & termios.ECHO) == (orig_attrs[3] & termios.ECHO), "ECHO not restored"
    finally:
        if proc.poll() is None:
            proc.kill()
        os.close(master)
        os.close(slave)

def run_sigterm_restore():
    master, slave, orig_attrs, proc = spawn_in_controlling_pty(30, 100)
    scr = PtyScreen(master, 30)
    try:
        scr.wait_for(lambda f: "Polar Night Telemetry" in f, "initial frame before SIGTERM")
        assert b"\x1b[?1049h" in scr.raw
        proc.send_signal(signal.SIGTERM)
        rc = proc.wait(timeout=3)
        raw_end = scr.drain_until_eof(0.6)
        assert rc == 0, f"expected clean exit 0 on SIGTERM, got {rc}"
        assert b"\x1b[?1049l" in raw_end or b"\x1b[?1049l" in scr.raw, "must leave alternate screen on SIGTERM"
        assert b"\x1b[?1000l" in raw_end or b"\x1b[?1000l" in scr.raw, "must disable mouse capture on SIGTERM"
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
