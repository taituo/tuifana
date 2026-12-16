//! Text panel renderer: markdown, plain, and safe HTML-to-text reduction.

use crate::chrome::{ChromeLayout, paint_empty_state, paint_error_body, paint_panel_chrome};
use crate::output::{PanelRenderInput, PanelRenderOutput, SizeClass};
use crate::text::{set_cell, text_width, wrap_lines, write_text, write_text_right};
use crate::theme::Theme;
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use tuifana_frame::FieldKind;
use tuifana_model::{sanitize_multiline_text, sanitize_terminal_text};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TextMode {
    Markdown,
    Html,
    Plain,
}

#[derive(Debug, Clone)]
enum StyledLine {
    Heading1(String),
    Heading2(String),
    Rule,
    Bullet(String),
    Quote(String),
    Code(String),
    Body(String),
    Blank,
}

/// Render a Grafana `text` panel purely into a `PanelRenderOutput`.
#[must_use]
pub fn render_text(input: &PanelRenderInput<'_>) -> PanelRenderOutput {
    let area = Rect::new(0, 0, input.size.width, input.size.height);
    let mut buffer = Buffer::empty(area);
    let mut hit_regions = Vec::new();
    let size_class = SizeClass::from_size(input.size);
    let chrome = paint_panel_chrome(input, &mut buffer, &mut hit_regions, size_class);

    if let Some(err) = input.context.error {
        if area.height == 1 {
            let msg = format!("✖ {}: {err}", input.panel.title);
            write_text(
                &mut buffer,
                chrome.body.x,
                chrome.body.y,
                chrome.body.width,
                &msg,
                input.theme.crit_style(),
            );
        } else {
            paint_error_body(&mut buffer, chrome.body, err, input.theme);
        }
        return PanelRenderOutput {
            buffer,
            hit_regions,
            size_class,
            plot_area: None,
            x_domain: None,
            y_domain: None,
            y_right_domain: None,
            notices: Vec::new(),
        };
    }

    let mode = parse_mode(&input.panel.options);
    let raw_content = extract_content(input);

    if size_class == SizeClass::Tiny || chrome.body.height <= 1 {
        render_tiny_text(input, &mut buffer, chrome, &raw_content, mode);
        return PanelRenderOutput {
            buffer,
            hit_regions,
            size_class,
            plot_area: Some(chrome.body),
            x_domain: None,
            y_domain: None,
            y_right_domain: None,
            notices: Vec::new(),
        };
    }

    let body = chrome.body;
    if raw_content.trim().is_empty() {
        paint_empty_state(&mut buffer, body, "Empty text panel", input.theme);
        return PanelRenderOutput {
            buffer,
            hit_regions,
            size_class,
            plot_area: Some(body),
            x_domain: None,
            y_domain: None,
            y_right_domain: None,
            notices: Vec::new(),
        };
    }

    let prepared = match mode {
        TextMode::Html => reduce_html_to_markdown(&raw_content),
        TextMode::Markdown | TextMode::Plain => sanitize_multiline_text(&raw_content),
    };

    let styled_lines = if mode == TextMode::Plain {
        wrap_lines(&prepared, usize::from(body.width))
            .into_iter()
            .map(StyledLine::Body)
            .collect::<Vec<_>>()
    } else {
        parse_markdown_lines(&prepared, usize::from(body.width))
    };

    let scroll = usize::from(input.context.scroll_offset).min(styled_lines.len().saturating_sub(1));
    let remaining = styled_lines.len().saturating_sub(scroll);
    let max_rows = usize::from(body.height);
    let overflowed = remaining > max_rows;
    let shown = if overflowed && max_rows >= 2 {
        max_rows - 1
    } else {
        remaining.min(max_rows)
    };

    let theme = input.theme;
    for (idx, line) in styled_lines.iter().skip(scroll).take(shown).enumerate() {
        let y = body.y.saturating_add(idx as u16);
        paint_styled_line(&mut buffer, body.x, y, body.width, line, theme);
    }

    if overflowed && max_rows >= 2 {
        let omitted = remaining.saturating_sub(shown);
        let y = body.y.saturating_add(shown as u16);
        write_text(
            &mut buffer,
            body.x,
            y,
            body.width,
            &format!("+{omitted} more lines"),
            theme.fog_style(),
        );
    }

    PanelRenderOutput {
        buffer,
        hit_regions,
        size_class,
        plot_area: Some(body),
        x_domain: None,
        y_domain: None,
        y_right_domain: None,
        notices: Vec::new(),
    }
}

fn paint_styled_line(
    buf: &mut Buffer,
    x: u16,
    y: u16,
    width: u16,
    line: &StyledLine,
    theme: &Theme,
) {
    match line {
        StyledLine::Blank => {}
        StyledLine::Rule => {
            for dx in 0..width {
                set_cell(buf, x.saturating_add(dx), y, "─", theme.ridge_style());
            }
        }
        StyledLine::Heading1(txt) => {
            let st = theme.ember_style().add_modifier(Modifier::BOLD);
            write_text(buf, x, y, width, txt, st);
        }
        StyledLine::Heading2(txt) => {
            write_text(buf, x, y, width, txt, theme.title_style());
        }
        StyledLine::Bullet(txt) => {
            if width >= 3 {
                set_cell(buf, x, y, "•", theme.ember_style());
                write_text(
                    buf,
                    x.saturating_add(2),
                    y,
                    width.saturating_sub(2),
                    txt,
                    theme.panel_surface_style(),
                );
            } else {
                write_text(buf, x, y, width, txt, theme.panel_surface_style());
            }
        }
        StyledLine::Quote(txt) => {
            if width >= 3 {
                set_cell(buf, x, y, "▎", theme.ridge_style());
                write_text(
                    buf,
                    x.saturating_add(2),
                    y,
                    width.saturating_sub(2),
                    txt,
                    theme.fog_style(),
                );
            } else {
                write_text(buf, x, y, width, txt, theme.fog_style());
            }
        }
        StyledLine::Code(txt) => {
            let st = if theme.is_no_color() {
                Style::default().add_modifier(Modifier::DIM)
            } else {
                Style::default().fg(theme.series_color(0)).bg(theme.ice())
            };
            write_text(buf, x, y, width, txt, st);
        }
        StyledLine::Body(txt) => {
            write_text(buf, x, y, width, txt, theme.panel_surface_style());
        }
    }
}

fn parse_markdown_lines(text: &str, max_width: usize) -> Vec<StyledLine> {
    let mut out = Vec::new();
    let mut in_fence = false;

    for raw in text.split('\n') {
        let trimmed = raw.trim();
        if trimmed.starts_with("```") {
            in_fence = !in_fence;
            continue;
        }
        if in_fence {
            for wrapped in wrap_lines(raw, max_width) {
                out.push(StyledLine::Code(wrapped));
            }
            continue;
        }
        if trimmed.is_empty() {
            out.push(StyledLine::Blank);
            continue;
        }
        if trimmed == "---" || trimmed == "***" || trimmed == "___" {
            out.push(StyledLine::Rule);
            continue;
        }
        if let Some(h1) = trimmed.strip_prefix("# ") {
            let clean = strip_inline_markdown(h1);
            for w in wrap_lines(&clean, max_width) {
                out.push(StyledLine::Heading1(w));
            }
            continue;
        }
        if let Some(h2) = trimmed
            .strip_prefix("## ")
            .or_else(|| trimmed.strip_prefix("### "))
        {
            let clean = strip_inline_markdown(h2);
            for w in wrap_lines(&clean, max_width) {
                out.push(StyledLine::Heading2(w));
            }
            continue;
        }
        if let Some(item) = trimmed
            .strip_prefix("- ")
            .or_else(|| trimmed.strip_prefix("* "))
            .or_else(|| trimmed.strip_prefix("• "))
        {
            let clean = strip_inline_markdown(item);
            let bullet_w = max_width.saturating_sub(2).max(1);
            for (idx, w) in wrap_lines(&clean, bullet_w).into_iter().enumerate() {
                if idx == 0 {
                    out.push(StyledLine::Bullet(w));
                } else {
                    out.push(StyledLine::Body(format!("  {w}")));
                }
            }
            continue;
        }
        if let Some(q) = trimmed.strip_prefix("> ") {
            let clean = strip_inline_markdown(q);
            let qw = max_width.saturating_sub(2).max(1);
            for w in wrap_lines(&clean, qw) {
                out.push(StyledLine::Quote(w));
            }
            continue;
        }

        let clean = strip_inline_markdown(trimmed);
        for w in wrap_lines(&clean, max_width) {
            out.push(StyledLine::Body(w));
        }
    }

    out
}

fn strip_inline_markdown(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let chars: Vec<char> = s.chars().collect();
    let mut i = 0usize;
    while i < chars.len() {
        let Some(&c) = chars.get(i) else {
            break;
        };
        // Convert markdown links `[label](url)` -> `label`
        if c == '['
            && let Some(close_b) = chars
                .get(i + 1..)
                .and_then(|sl| sl.iter().position(|&x| x == ']'))
        {
            let after_b = i + 1 + close_b;
            if chars.get(after_b + 1) == Some(&'(')
                && let Some(close_p) = chars
                    .get(after_b + 2..)
                    .and_then(|sl| sl.iter().position(|&x| x == ')'))
            {
                for ch in chars.get(i + 1..after_b).unwrap_or(&[]) {
                    out.push(*ch);
                }
                i = after_b + 2 + close_p + 1;
                continue;
            }
        }
        if c == '*' && chars.get(i + 1) == Some(&'*') {
            i += 2;
            continue;
        }
        if c == '`' {
            i += 1;
            continue;
        }
        out.push(c);
        i += 1;
    }
    out
}

/// Safely reduce untrusted HTML into plain/markdown-like lines, discarding
/// `<script>` and `<style>` blocks and decoding basic HTML entities.
#[must_use]
pub fn reduce_html_to_markdown(html: &str) -> String {
    let clean = sanitize_multiline_text(html);
    let mut out = String::with_capacity(clean.len());
    let bytes = clean.as_bytes();
    let mut i = 0usize;
    let mut skip_tag: Option<&'static str> = None;

    while i < bytes.len() {
        if let Some(end_tag) = skip_tag {
            if let Some(rest) = clean.get(i..) {
                let lower = rest.to_ascii_lowercase();
                if let Some(pos) = lower.find(end_tag) {
                    i += pos + end_tag.len();
                    skip_tag = None;
                    continue;
                }
            }
            break;
        }

        if bytes.get(i) == Some(&b'<')
            && let Some(rel_end) = clean.get(i + 1..).and_then(|s| s.find('>'))
        {
            let tag_raw = clean.get(i + 1..i + 1 + rel_end).unwrap_or("").trim();
            let tag_name = tag_raw
                .split(|c: char| c.is_whitespace() || c == '/')
                .find(|s| !s.is_empty())
                .unwrap_or("")
                .to_ascii_lowercase();
            let is_closing = tag_raw.starts_with('/');

            if !is_closing {
                match tag_name.as_str() {
                    "script" => {
                        skip_tag = Some("</script>");
                    }
                    "style" => {
                        skip_tag = Some("</style>");
                    }
                    "h1" => out.push_str("\n# "),
                    "h2" | "h3" => out.push_str("\n## "),
                    "li" => out.push_str("\n- "),
                    "hr" => out.push_str("\n---\n"),
                    "br" | "p" | "div" | "tr" => out.push('\n'),
                    _ => {}
                }
            } else if matches!(tag_name.as_str(), "h1" | "h2" | "h3" | "p" | "div" | "li") {
                out.push('\n');
            }
            i = i + 1 + rel_end + 1;
            continue;
        }

        if bytes.get(i) == Some(&b'&')
            && let Some(semi) = clean.get(i + 1..).and_then(|s| s.find(';'))
            && semi <= 8
        {
            let entity = clean.get(i + 1..i + 1 + semi).unwrap_or("");
            let decoded = match entity {
                "amp" => Some("&"),
                "lt" => Some("<"),
                "gt" => Some(">"),
                "quot" => Some("\""),
                "apos" | "#39" => Some("'"),
                "nbsp" => Some(" "),
                "mdash" => Some("—"),
                "ndash" => Some("–"),
                _ => None,
            };
            if let Some(d) = decoded {
                out.push_str(d);
                i = i + 1 + semi + 1;
                continue;
            }
        }

        if let Some(ch) = clean.get(i..).and_then(|s| s.chars().next()) {
            out.push(ch);
            i += ch.len_utf8();
        } else {
            break;
        }
    }

    let mut collapsed = String::with_capacity(out.len());
    let mut prev_blank = true;
    for line in out.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            if !prev_blank {
                collapsed.push('\n');
                prev_blank = true;
            }
        } else {
            if !collapsed.is_empty() {
                collapsed.push('\n');
            }
            collapsed.push_str(trimmed);
            prev_blank = false;
        }
    }
    collapsed
}

fn extract_content(input: &PanelRenderInput<'_>) -> String {
    if let Some(c) = input
        .panel
        .options
        .get("content")
        .and_then(serde_json::Value::as_str)
    {
        return c.to_owned();
    }
    if let Some(frame) = input.frames.first()
        && let Some(sf) = frame.fields.iter().find(|f| f.kind() == FieldKind::String)
    {
        let lines: Vec<&str> = (0..sf.len()).filter_map(|i| sf.as_str(i)).collect();
        return lines.join("\n");
    }
    String::new()
}

fn parse_mode(options: &serde_json::Value) -> TextMode {
    match options
        .get("mode")
        .and_then(serde_json::Value::as_str)
        .unwrap_or("markdown")
    {
        "html" => TextMode::Html,
        "plain" | "code" => TextMode::Plain,
        _ => TextMode::Markdown,
    }
}

fn render_tiny_text(
    input: &PanelRenderInput<'_>,
    buf: &mut Buffer,
    chrome: ChromeLayout,
    raw: &str,
    mode: TextMode,
) {
    let body = chrome.body;
    if body.width == 0 || body.height == 0 {
        return;
    }
    let clean = match mode {
        TextMode::Html => reduce_html_to_markdown(raw),
        _ => sanitize_multiline_text(raw),
    };
    let preview = clean
        .lines()
        .map(str::trim)
        .find(|l| !l.is_empty())
        .map(|l| sanitize_terminal_text(l.trim_start_matches('#')))
        .unwrap_or_else(|| "Empty".to_owned());

    let title = if input.panel.title.is_empty() {
        "text"
    } else {
        input.panel.title.as_str()
    };
    let title_w = (text_width(title) as u16).min(body.width / 2);
    write_text(
        buf,
        body.x,
        body.y,
        title_w,
        title,
        input.theme.title_style(),
    );
    let rem = body.width.saturating_sub(title_w).saturating_sub(2);
    if rem > 0 {
        write_text_right(
            buf,
            body.x.saturating_add(body.width),
            body.y,
            rem,
            &preview,
            input.theme.fog_style(),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn html_reducer_strips_scripts_and_decodes_entities() {
        let html = "<h1>Runbook &amp; Ops</h1><script>alert('xss')</script><p>Check &lt;db&gt;.</p><ul><li>Drain</li></ul>";
        let reduced = reduce_html_to_markdown(html);
        assert!(!reduced.contains("alert"));
        assert!(reduced.contains("# Runbook & Ops"));
        assert!(reduced.contains("Check <db>."));
        assert!(reduced.contains("- Drain"));
    }
}
