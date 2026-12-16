use std::process::Command;

#[test]
fn tuifana_render_outputs_exact_dimensions_and_honors_no_color() {
    let bin = env!("CARGO_BIN_EXE_tuifana");

    // Plain text render at 80x24
    let out = Command::new(bin)
        .args([
            "render",
            "--dashboard",
            "demo",
            "--width",
            "80",
            "--height",
            "24",
            "--format",
            "text",
        ])
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let stdout = String::from_utf8(out.stdout).unwrap();
    let lines: Vec<&str> = stdout.lines().collect();
    assert_eq!(lines.len(), 24);
    assert!(stdout.contains("API Request Latency"));
    assert!(stdout.contains("150 ms"));
    assert!(!stdout.contains('\x1b'));

    // ANSI render with NO_COLOR=1 must not emit RGB/256 color escapes
    let no_color_out = Command::new(bin)
        .env("NO_COLOR", "1")
        .args([
            "render",
            "--dashboard",
            "demo",
            "--width",
            "44",
            "--height",
            "10",
            "--format",
            "ansi",
        ])
        .output()
        .unwrap();
    assert!(no_color_out.status.success());
    let ansi = String::from_utf8(no_color_out.stdout).unwrap();
    assert!(!ansi.contains(";38;2;"));
    assert!(!ansi.contains(";48;2;"));
    assert!(ansi.contains("API Request Latency"));

    // SVG output must always emit full TrueColor Kaamos hex colors even when COLORTERM is unset
    let svg_out = Command::new(bin)
        .env_remove("COLORTERM")
        .env_remove("NO_COLOR")
        .env("TERM", "dumb")
        .args([
            "render",
            "--dashboard",
            "demo",
            "--width",
            "80",
            "--height",
            "24",
            "--format",
            "svg",
        ])
        .output()
        .unwrap();
    assert!(svg_out.status.success());
    let svg = String::from_utf8(svg_out.stdout).unwrap();
    assert!(svg.starts_with("<svg "));
    assert!(svg.contains("#0D1424"));
    assert!(svg.contains("#4DE1C1"));
    assert!(svg.ends_with("</svg>\n"));

    // Demo static output must NOT advertise non-working key hints and must not repeat TUIFANA
    let demo_out = Command::new(bin)
        .args(["demo", "--width", "120", "--format", "text"])
        .output()
        .unwrap();
    assert!(demo_out.status.success());
    let demo_txt = String::from_utf8(demo_out.stdout).unwrap();
    assert!(demo_txt.contains("TUIFANA / Polar Night Telemetry"));
    assert!(!demo_txt.contains("TUIFANA / TUIFANA"));
    assert!(!demo_txt.contains("hjkl focus"));
}

#[test]
fn tuifana_render_loads_dashboard_and_recorded_frames_as_svg_and_text() {
    let bin = env!("CARGO_BIN_EXE_tuifana");
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(std::path::Path::parent)
        .unwrap();
    let dash = root.join("examples/panel-atlas.json");
    let frames = root.join("compare/fixtures/panel-atlas.frames.json");

    // Panel 1: dual-axis timeseries rendered from recorded Grafana /api/ds/query frames
    let txt_out = Command::new(bin)
        .args([
            "render",
            "--dashboard",
            dash.to_str().unwrap(),
            "--frames",
            frames.to_str().unwrap(),
            "--panel",
            "1",
            "--width",
            "80",
            "--height",
            "18",
            "--format",
            "text",
        ])
        .output()
        .unwrap();
    assert!(
        txt_out.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&txt_out.stderr)
    );
    let txt = String::from_utf8(txt_out.stdout).unwrap();
    assert!(txt.contains("Checkout p99 Latency vs Total Throughput"));
    assert!(txt.contains("Total RPS"));
    assert!(!txt.contains("No data"));

    // Same panel in exact unretouched SVG format (independent of terminal COLORTERM)
    let svg_out = Command::new(bin)
        .env_remove("COLORTERM")
        .env_remove("NO_COLOR")
        .env("TERM", "dumb")
        .args([
            "render",
            "--dashboard",
            dash.to_str().unwrap(),
            "--frames",
            frames.to_str().unwrap(),
            "--panel",
            "1",
            "--width",
            "80",
            "--height",
            "18",
            "--format",
            "svg",
        ])
        .output()
        .unwrap();
    assert!(svg_out.status.success());
    let svg = String::from_utf8(svg_out.stdout).unwrap();
    assert!(svg.starts_with("<svg "));
    assert!(svg.contains("#0D1424"));
    assert!(svg.contains("#4DE1C1"));
    assert!(svg.ends_with("</svg>\n"));
}

#[test]
fn tuifana_herd_demo_renders_cleanly_and_honors_hide_names() {
    let bin = env!("CARGO_BIN_EXE_tuifana");
    let shown = Command::new(bin)
        .args([
            "herd", "--demo", "--once", "--width", "120", "--format", "text",
        ])
        .output()
        .unwrap();
    assert!(
        shown.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&shown.stderr)
    );
    let txt = String::from_utf8(shown.stdout).unwrap();
    assert!(txt.contains("TUIFANA Herd"));
    assert!(txt.contains("nordshop-api"));
    assert!(txt.contains("Agents by Kind"));

    let hidden = Command::new(bin)
        .args([
            "herd",
            "--demo",
            "--once",
            "--hide-names",
            "--width",
            "120",
            "--format",
            "text",
        ])
        .output()
        .unwrap();
    assert!(hidden.status.success());
    let htxt = String::from_utf8(hidden.stdout).unwrap();
    assert!(!htxt.contains("nordshop-api"));
    assert!(htxt.contains("ws-1"));
}
