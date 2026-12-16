//! Interactive TUI driver built on `crossterm` and `tuifana-core`.
//!
//! Guarantees clean terminal restoration on normal exit, panic, `SIGINT`, and `SIGTERM`.

use crossterm::cursor::{Hide, MoveTo, Show};
use crossterm::event::{
    self, DisableMouseCapture, EnableMouseCapture, Event, KeyCode, KeyEvent, KeyEventKind,
    KeyModifiers, MouseButton, MouseEvent, MouseEventKind,
};
use crossterm::execute;
use crossterm::terminal::{
    EnterAlternateScreen, LeaveAlternateScreen, disable_raw_mode, enable_raw_mode,
};
use ratatui::buffer::Buffer;
use ratatui::layout::Size;
use std::io::{self, Write};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};
use tuifana_core::{
    Command, InputKey, InputKeyCode, InputModifiers, InputMouse, InputMouseKind, SessionState,
};
use tuifana_render::{ColorMode, Theme, ThemeName, buffer_to_ansi};

/// RAII terminal guard restoring raw mode, mouse capture, cursor, and alternate screen on drop.
struct TerminalGuard {
    active: bool,
}

impl TerminalGuard {
    fn enter() -> Result<Self, String> {
        enable_raw_mode().map_err(|e| format!("failed to enable raw mode: {e}"))?;
        let mut stdout = io::stdout();
        if let Err(e) = execute!(stdout, EnterAlternateScreen, EnableMouseCapture, Hide) {
            let _ = disable_raw_mode();
            return Err(format!("failed to enter alternate screen: {e}"));
        }
        install_panic_restore_hook();
        Ok(Self { active: true })
    }
}

impl Drop for TerminalGuard {
    fn drop(&mut self) {
        if self.active {
            restore_terminal_now();
            self.active = false;
        }
    }
}

fn restore_terminal_now() {
    let mut stdout = io::stdout();
    let _ = execute!(stdout, DisableMouseCapture, Show, LeaveAlternateScreen);
    let _ = stdout.flush();
    let _ = disable_raw_mode();
}

fn install_panic_restore_hook() {
    let prev = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        restore_terminal_now();
        prev(info);
    }));
}

/// Run the interactive mouse-first TUI event loop on `session` until quit or signal.
pub fn run_tui(
    mut session: SessionState,
    mut theme_name: ThemeName,
    color_mode: ColorMode,
) -> Result<(), String> {
    let shutdown = Arc::new(AtomicBool::new(false));
    #[cfg(unix)]
    {
        let _ = signal_hook::flag::register(signal_hook::consts::SIGINT, Arc::clone(&shutdown));
        let _ = signal_hook::flag::register(signal_hook::consts::SIGTERM, Arc::clone(&shutdown));
    }

    let _guard = TerminalGuard::enter()?;
    let start = Instant::now();
    let mut dirty = true;

    while !shutdown.load(Ordering::Relaxed) {
        let (cols, rows) = crossterm::terminal::size().unwrap_or((80, 24));
        let eff_color = if theme_name == ThemeName::Mono {
            ColorMode::NoColor
        } else {
            color_mode
        };
        let theme = Theme::from_name(theme_name, eff_color);

        if dirty {
            let buf = session.render(Size::new(cols.max(20), rows.max(6)), &theme);
            paint_buffer_to_stdout(&buf, eff_color)?;
            dirty = false;
        }

        let has_ev = event::poll(Duration::from_millis(25))
            .map_err(|e| format!("terminal event poll failed: {e}"))?;
        if !has_ev {
            continue;
        }

        let mut quit = false;
        let mut cycle_theme = false;

        // Drain already-queued events (bounded) so rapid clicks/wheel events coalesce
        // without rendering stale intermediate frames between paired down/up sequences.
        for batch_idx in 0..32usize {
            if batch_idx > 0
                && !event::poll(Duration::ZERO)
                    .map_err(|e| format!("terminal event poll failed: {e}"))?
            {
                break;
            }
            let ev = event::read().map_err(|e| format!("terminal event read failed: {e}"))?;
            let now_ms = start.elapsed().as_millis() as u64;

            match ev {
                Event::Resize(_, _) => {
                    dirty = true;
                }
                Event::Key(ke) => {
                    if matches!(ke.kind, KeyEventKind::Press | KeyEventKind::Repeat)
                        && let Some(ik) = translate_key(ke)
                    {
                        let cmds = session.handle_key(ik);
                        if !cmds.is_empty() {
                            dirty = true;
                        }
                        for c in cmds {
                            if matches!(c, Command::Quit) {
                                quit = true;
                            } else if matches!(c, Command::ThemeCycle) {
                                cycle_theme = true;
                            }
                        }
                    }
                }
                Event::Mouse(me) => {
                    if let Some(im) = translate_mouse(me) {
                        let was_dragging = session.is_dragging();
                        let cmds = session.handle_mouse(im, now_ms);
                        let now_dragging = session.is_dragging();
                        if !cmds.is_empty() || was_dragging || now_dragging {
                            dirty = true;
                        }
                    }
                }
                _ => {}
            }
            if quit {
                break;
            }
        }

        if cycle_theme {
            theme_name = match theme_name {
                ThemeName::Kaamos => ThemeName::Paper,
                ThemeName::Paper => ThemeName::Mono,
                ThemeName::Mono => ThemeName::Kaamos,
            };
            dirty = true;
        }
        if quit {
            break;
        }
    }

    Ok(())
}

fn paint_buffer_to_stdout(buf: &Buffer, color_mode: ColorMode) -> Result<(), String> {
    let ansi = buffer_to_ansi(buf, color_mode);
    let mut stdout = io::stdout().lock();
    execute!(stdout, MoveTo(0, 0)).map_err(|e| format!("write error: {e}"))?;
    let mut first = true;
    for line in ansi.lines() {
        if !first {
            stdout
                .write_all(b"\r\n")
                .map_err(|e| format!("write error: {e}"))?;
        }
        first = false;
        stdout
            .write_all(line.as_bytes())
            .map_err(|e| format!("write error: {e}"))?;
    }
    stdout.flush().map_err(|e| format!("flush error: {e}"))
}

fn translate_modifiers(m: KeyModifiers) -> InputModifiers {
    InputModifiers {
        ctrl: m.contains(KeyModifiers::CONTROL),
        shift: m.contains(KeyModifiers::SHIFT),
        alt: m.contains(KeyModifiers::ALT),
    }
}

fn translate_key(ke: KeyEvent) -> Option<InputKey> {
    let code = match ke.code {
        KeyCode::Char(c) => InputKeyCode::Char(c),
        KeyCode::Enter => InputKeyCode::Enter,
        KeyCode::Esc => InputKeyCode::Esc,
        KeyCode::Backspace => InputKeyCode::Backspace,
        KeyCode::Left => InputKeyCode::Left,
        KeyCode::Right => InputKeyCode::Right,
        KeyCode::Up => InputKeyCode::Up,
        KeyCode::Down => InputKeyCode::Down,
        KeyCode::PageUp => InputKeyCode::PageUp,
        KeyCode::PageDown => InputKeyCode::PageDown,
        KeyCode::Tab => InputKeyCode::Tab,
        KeyCode::BackTab => InputKeyCode::BackTab,
        _ => return None,
    };
    Some(InputKey {
        code,
        modifiers: translate_modifiers(ke.modifiers),
    })
}

fn translate_mouse(me: MouseEvent) -> Option<InputMouse> {
    let kind = match me.kind {
        MouseEventKind::Down(MouseButton::Left) => InputMouseKind::DownLeft,
        MouseEventKind::Drag(MouseButton::Left) => InputMouseKind::DragLeft,
        MouseEventKind::Up(MouseButton::Left) => InputMouseKind::UpLeft,
        MouseEventKind::Moved => InputMouseKind::Moved,
        MouseEventKind::ScrollUp => InputMouseKind::ScrollUp,
        MouseEventKind::ScrollDown => InputMouseKind::ScrollDown,
        MouseEventKind::ScrollLeft => InputMouseKind::ScrollLeft,
        MouseEventKind::ScrollRight => InputMouseKind::ScrollRight,
        _ => return None,
    };
    Some(InputMouse {
        kind,
        col: me.column,
        row: me.row,
        modifiers: translate_modifiers(me.modifiers),
    })
}
