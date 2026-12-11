use std::io::{Write, stdout};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use anyhow::Result;
use crossterm::cursor::{MoveToColumn, MoveUp};
use crossterm::event::{self, Event, KeyCode, KeyEvent, KeyModifiers};
use crossterm::execute;
use crossterm::terminal::{self, Clear, ClearType};

use crate::render::{BOLD, DIM, MUTED, RESET, WHITE, YELLOW, term_width};

pub enum PromptAction {
    Submit(String),
    Exit,
}

struct RawModeGuard;

impl RawModeGuard {
    fn enter() -> Result<Self> {
        terminal::enable_raw_mode()?;
        Ok(Self)
    }
}

impl Drop for RawModeGuard {
    fn drop(&mut self) {
        let _ = terminal::disable_raw_mode();
    }
}

/// Renders the two parallel straight white lines prompt bar:
/// ────────────────────────────────────────────────────────────────────────
/// >> type your prompt
/// ────────────────────────────────────────────────────────────────────────
pub fn read_prompt_line(history: &[String]) -> Result<PromptAction> {
    let _guard = RawModeGuard::enter()?;
    let mut out = stdout();
    let mut buf: Vec<char> = Vec::new();
    let mut cursor: usize = 0;
    let mut hist_idx: Option<usize> = None;

    // Reserve 3 lines and draw initial frame
    write!(out, "\r\n\r\n")?;
    execute!(out, MoveUp(2))?;
    let mut drawn_w = term_width();
    draw_box(&mut out, &buf, cursor, drawn_w, 0)?;

    loop {
        match event::read()? {
            Event::Resize(mut new_cols, _) => {
                // Coalesce rapid resize events during window maximize/un-maximize
                while event::poll(Duration::from_millis(20))? {
                    if let Event::Resize(w, _) = event::read()? {
                        new_cols = w;
                    } else {
                        break;
                    }
                }
                let cols = (new_cols as usize).max(1);
                let top_wrapped_rows = ((drawn_w.saturating_sub(1)) / cols) + 1;
                drawn_w = (cols.saturating_sub(1)).max(20);
                draw_box(&mut out, &buf, cursor, drawn_w, top_wrapped_rows as u16)?;
            }
            Event::Key(KeyEvent {
                code,
                modifiers,
                kind,
                ..
            }) => {
                if kind != event::KeyEventKind::Press && kind != event::KeyEventKind::Repeat {
                    continue;
                }

                if modifiers.contains(KeyModifiers::CONTROL)
                    && matches!(code, KeyCode::Char('c' | 'd'))
                {
                    clear_box(&mut out)?;
                    return Ok(PromptAction::Exit);
                }

                match code {
                    KeyCode::Enter => {
                        let text: String = buf.iter().collect();
                        clear_box(&mut out)?;
                        if !text.trim().is_empty() {
                            writeln!(
                                out,
                                "{YELLOW}{BOLD}>>{RESET} {WHITE}{}{RESET}\r",
                                text.trim()
                            )?;
                            out.flush()?;
                        }
                        return Ok(PromptAction::Submit(text));
                    }
                    KeyCode::Backspace => {
                        if cursor > 0 {
                            cursor -= 1;
                            buf.remove(cursor);
                        }
                    }
                    KeyCode::Delete => {
                        if cursor < buf.len() {
                            buf.remove(cursor);
                        }
                    }
                    KeyCode::Left => {
                        cursor = cursor.saturating_sub(1);
                    }
                    KeyCode::Right => {
                        if cursor < buf.len() {
                            cursor += 1;
                        }
                    }
                    KeyCode::Home => {
                        cursor = 0;
                    }
                    KeyCode::End => {
                        cursor = buf.len();
                    }
                    KeyCode::Up => {
                        if !history.is_empty() {
                            let next = match hist_idx {
                                None => history.len() - 1,
                                Some(i) => i.saturating_sub(1),
                            };
                            hist_idx = Some(next);
                            buf = history[next].chars().collect();
                            cursor = buf.len();
                        }
                    }
                    KeyCode::Down => {
                        if let Some(i) = hist_idx {
                            if i + 1 < history.len() {
                                hist_idx = Some(i + 1);
                                buf = history[i + 1].chars().collect();
                                cursor = buf.len();
                            } else {
                                hist_idx = None;
                                buf.clear();
                                cursor = 0;
                            }
                        }
                    }
                    KeyCode::Char(c) => {
                        if !modifiers.contains(KeyModifiers::CONTROL) {
                            buf.insert(cursor, c);
                            cursor += 1;
                        }
                    }
                    _ => {}
                }

                drawn_w = term_width();
                draw_box(&mut out, &buf, cursor, drawn_w, 1)?;
            }
            _ => {}
        }
    }
}

fn draw_box(
    out: &mut impl Write,
    buf: &[char],
    cursor: usize,
    width: usize,
    move_up_rows: u16,
) -> Result<()> {
    let rule = "─".repeat(width);

    // Move to the start of the top line and wipe everything from there down
    // so wrapped lines from a previous wider terminal width never leave artifacts.
    if move_up_rows > 0 {
        execute!(out, MoveUp(move_up_rows))?;
    }
    execute!(out, MoveToColumn(0), Clear(ClearType::FromCursorDown))?;

    write!(out, "{WHITE}{rule}{RESET}\r\n")?;

    if buf.is_empty() {
        write!(
            out,
            "{YELLOW}{BOLD}>>{RESET} {MUTED}{DIM}type your prompt{RESET}\r\n"
        )?;
    } else {
        let text: String = buf.iter().collect();
        write!(out, "{YELLOW}{BOLD}>>{RESET} {WHITE}{text}{RESET}\r\n")?;
    }

    write!(out, "{WHITE}{rule}{RESET}")?;

    // Return cursor to line 2 at column `3 + cursor`
    execute!(out, MoveUp(1), MoveToColumn((3 + cursor) as u16))?;
    out.flush()?;
    Ok(())
}

fn clear_box(out: &mut impl Write) -> Result<()> {
    execute!(out, MoveUp(1), MoveToColumn(0), Clear(ClearType::FromCursorDown))?;
    out.flush()?;
    Ok(())
}

// ---- Live Yellow Spinner ----

pub struct Spinner {
    label: Arc<Mutex<String>>,
    running: Arc<std::sync::atomic::AtomicBool>,
    handle: Option<tokio::task::JoinHandle<()>>,
}

impl Spinner {
    pub fn start(initial_label: impl Into<String>) -> Self {
        let label = Arc::new(Mutex::new(initial_label.into()));
        let running = Arc::new(std::sync::atomic::AtomicBool::new(true));

        let label_cl = Arc::clone(&label);
        let running_cl = Arc::clone(&running);

        let handle = tokio::spawn(async move {
            const FRAMES: &[&str] = &["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧", "⠇", "⠏"];
            let mut idx = 0usize;
            while running_cl.load(std::sync::atomic::Ordering::Relaxed) {
                let text = label_cl
                    .lock()
                    .map(|g| g.clone())
                    .unwrap_or_default();
                {
                    let mut out = stdout().lock();
                    let _ = write!(
                        out,
                        "\r\x1b[2K{YELLOW}{BOLD}{}{RESET} {MUTED}{text}{RESET}",
                        FRAMES[idx % FRAMES.len()]
                    );
                    let _ = out.flush();
                }
                idx += 1;
                tokio::time::sleep(Duration::from_millis(80)).await;
            }
        });

        Self {
            label,
            running,
            handle: Some(handle),
        }
    }

    pub fn set_label(&self, new_label: impl Into<String>) {
        if let Ok(mut g) = self.label.lock() {
            *g = new_label.into();
        }
    }

    pub async fn stop_and_clear(mut self) {
        self.running
            .store(false, std::sync::atomic::Ordering::Relaxed);
        if let Some(h) = self.handle.take() {
            let _ = h.await;
        }
        let mut out = stdout().lock();
        let _ = write!(out, "\r\x1b[2K");
        let _ = out.flush();
    }
}
