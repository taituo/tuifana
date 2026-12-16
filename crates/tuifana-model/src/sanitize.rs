//! Terminal control-sequence sanitization for all server-supplied text.

/// Strip ANSI escape sequences (CSI, OSC, DCS, SOS/PM/APC, 2-byte ESC) and
/// C0/C1 control characters from server-supplied strings so untrusted text can
/// never inject terminal commands or corrupt cell alignment.
///
/// Newlines are collapsed into single spaces for single-line contexts.
#[must_use]
pub fn sanitize_terminal_text(input: &str) -> String {
    sanitize_internal(input, false)
}

/// Sanitize server-supplied text while preserving `\n` line breaks (for
/// multiline panel bodies like text panels or wrapped error messages).
#[must_use]
pub fn sanitize_multiline_text(input: &str) -> String {
    sanitize_internal(input, true)
}

fn sanitize_internal(input: &str, preserve_newlines: bool) -> String {
    let mut out = String::with_capacity(input.len());
    let mut chars = input.chars().peekable();

    while let Some(ch) = chars.next() {
        match ch {
            // ESC starts ANSI / VT escape sequences.
            '\x1b' => skip_escape_sequence(&mut chars),
            // C1 8-bit CSI (U+009B).
            '\u{009B}' => skip_csi_body(&mut chars),
            // C1 8-bit OSC (U+009D) / DCS (U+0090) / SOS/PM/APC.
            '\u{0090}' | '\u{0098}' | '\u{009D}' | '\u{009E}' | '\u{009F}' => {
                skip_string_terminated(&mut chars);
            }
            '\n' => {
                if preserve_newlines {
                    out.push('\n');
                } else {
                    out.push(' ');
                }
            }
            '\r' => {
                // Skip CR (CRLF becomes LF or space on the '\n').
            }
            '\t' => {
                out.push(' ');
            }
            c if c.is_control() => {
                // Drop remaining C0/C1/DEL control characters.
            }
            // Strip Unicode bidirectional override/isolate controls that can spoof text.
            '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}' => {}
            c => out.push(c),
        }
    }

    out
}

fn skip_escape_sequence(chars: &mut std::iter::Peekable<std::str::Chars<'_>>) {
    let Some(&next) = chars.peek() else {
        return;
    };
    match next {
        // CSI: ESC [ ... final byte 0x40..=0x7E
        '[' => {
            chars.next();
            skip_csi_body(chars);
        }
        // OSC: ESC ] ... BEL or ST (ESC \)
        // DCS (P), SOS (X), PM (^), APC (_)
        ']' | 'P' | 'X' | '^' | '_' => {
            chars.next();
            skip_string_terminated(chars);
        }
        // Charset designations like ESC ( B
        '(' | ')' | '*' | '+' | '-' | '.' | '/' => {
            chars.next();
            let _ = chars.next();
        }
        // Single-byte escape sequence
        _ => {
            chars.next();
        }
    }
}

fn skip_csi_body(chars: &mut std::iter::Peekable<std::str::Chars<'_>>) {
    for c in chars.by_ref() {
        let code = c as u32;
        if (0x40..=0x7E).contains(&code) {
            break;
        }
    }
}

fn skip_string_terminated(chars: &mut std::iter::Peekable<std::str::Chars<'_>>) {
    while let Some(c) = chars.next() {
        if c == '\x07' || c == '\u{009C}' {
            break;
        }
        if c == '\x1b' && chars.peek() == Some(&'\\') {
            chars.next();
            break;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strips_csi_osc_and_control_chars() {
        let dirty = "\x1b[31mALERT\x1b[0m \x1b]0;pwned title\x07ok\x00\x08!";
        assert_eq!(sanitize_terminal_text(dirty), "ALERT ok!");
    }

    #[test]
    fn strips_st_terminated_osc_and_c1_csi() {
        let dirty = "a\x1b]52;c;YmFk\x1b\\b\u{009B}2Jc";
        assert_eq!(sanitize_terminal_text(dirty), "abc");
    }

    #[test]
    fn preserves_newlines_only_when_requested() {
        let input = "line1\r\nline2\tval";
        assert_eq!(sanitize_terminal_text(input), "line1 line2 val");
        assert_eq!(sanitize_multiline_text(input), "line1\nline2 val");
    }
}
