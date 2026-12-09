//! Integrated PTY terminal session powered by `portable-pty`.

use std::collections::VecDeque;
use std::io::{Read, Write};
use std::path::Path;
use std::sync::mpsc::{self, Receiver};
use std::thread::JoinHandle;

use portable_pty::{Child, CommandBuilder, MasterPty, PtySize, native_pty_system};

use crate::UiError;

const MAX_SCROLLBACK_LINES: usize = 500;

/// Live PTY shell session with background output reader and scrollback buffer.
pub struct TerminalSession {
    master: Box<dyn MasterPty + Send>,
    writer: Box<dyn Write + Send>,
    _child: Box<dyn Child + Send + Sync>,
    rx: Receiver<String>,
    _reader_thread: JoinHandle<()>,
    lines: VecDeque<String>,
    current_line: String,
    pending_cr: bool,
}

impl TerminalSession {
    /// Spawns a new interactive shell session in `cwd`.
    pub fn spawn(cwd: Option<&Path>, rows: u16, cols: u16) -> Result<Self, UiError> {
        let pty_system = native_pty_system();
        let pair = pty_system
            .openpty(PtySize {
                rows,
                cols,
                pixel_width: 0,
                pixel_height: 0,
            })
            .map_err(|err| UiError::Terminal(err.to_string()))?;

        let mut cmd = CommandBuilder::new_default_prog();
        if let Some(dir) = cwd
            && dir.is_dir()
        {
            cmd.cwd(dir);
        }

        let child = pair
            .slave
            .spawn_command(cmd)
            .map_err(|err| UiError::Terminal(err.to_string()))?;
        drop(pair.slave);

        let mut reader = pair
            .master
            .try_clone_reader()
            .map_err(|err| UiError::Terminal(err.to_string()))?;
        let writer = pair
            .master
            .take_writer()
            .map_err(|err| UiError::Terminal(err.to_string()))?;

        let (tx, rx) = mpsc::channel();
        let reader_thread = std::thread::spawn(move || {
            let mut buf = [0u8; 4096];
            loop {
                match reader.read(&mut buf) {
                    Ok(0) => break,
                    Err(_) => break,
                    Ok(n) => {
                        let chunk = String::from_utf8_lossy(&buf[..n]).into_owned();
                        if tx.send(chunk).is_err() {
                            break;
                        }
                    }
                }
            }
        });

        Ok(Self {
            master: pair.master,
            writer,
            _child: child,
            rx,
            _reader_thread: reader_thread,
            lines: VecDeque::new(),
            current_line: String::new(),
            pending_cr: false,
        })
    }

    /// Sends raw input (such as typed characters, Enter, or Ctrl+C) to the PTY.
    pub fn write_input(&mut self, input: &str) -> Result<(), UiError> {
        self.writer
            .write_all(input.as_bytes())
            .map_err(|err| UiError::Terminal(err.to_string()))?;
        self.writer
            .flush()
            .map_err(|err| UiError::Terminal(err.to_string()))
    }

    /// Resizes the underlying PTY viewport.
    pub fn resize(&self, rows: u16, cols: u16) {
        let _ = self.master.resize(PtySize {
            rows: rows.max(4),
            cols: cols.max(20),
            pixel_width: 0,
            pixel_height: 0,
        });
    }

    /// Drains any pending PTY output chunks and updates the scrollback buffer.
    ///
    /// Replies to ConPTY's `\x1b[6n` cursor-position query (`PSEUDOCONSOLE_INHERIT_CURSOR`)
    /// so Windows shells unblock immediately.
    ///
    /// Returns `true` if new output was processed.
    pub fn poll_output(&mut self) -> bool {
        let mut received = false;
        while let Ok(chunk) = self.rx.try_recv() {
            received = true;
            if chunk.contains("\x1b[6n") {
                let _ = self.write_input("\x1b[1;1R");
            }
            self.ingest_chunk(&chunk);
        }
        received
    }

    /// Returns the most recent `limit` lines (including the active prompt line).
    #[must_use]
    pub fn visible_lines(&self, limit: usize) -> Vec<String> {
        let mut all: Vec<String> = self.lines.iter().cloned().collect();
        all.push(self.current_line.clone());
        let skip = all.len().saturating_sub(limit);
        all.into_iter().skip(skip).collect()
    }

    fn ingest_chunk(&mut self, chunk: &str) {
        let cleaned = strip_ansi_sequences(chunk);
        for ch in cleaned.chars() {
            if self.pending_cr {
                self.pending_cr = false;
                if ch != '\n' {
                    self.current_line.clear();
                }
            }
            match ch {
                '\n' => {
                    let completed = std::mem::take(&mut self.current_line);
                    self.lines.push_back(completed);
                    while self.lines.len() > MAX_SCROLLBACK_LINES {
                        self.lines.pop_front();
                    }
                }
                '\r' => {
                    self.pending_cr = true;
                }
                '\x08' => {
                    self.current_line.pop();
                }
                c if !c.is_control() || c == '\t' => {
                    self.current_line.push(c);
                }
                _ => {}
            }
        }
    }
}

/// Strips common ANSI CSI (`\x1b[...`) and OSC (`\x1b]...`) sequences for plain-text display.
///
/// Cursor-positioning sequences that advance to a line (`H`, `f`, `E`, `B`) emit `\n` so ConPTY
/// screen updates preserve line boundaries in the scrollback buffer.
#[must_use]
pub fn strip_ansi_sequences(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut chars = input.chars().peekable();

    while let Some(ch) = chars.next() {
        if ch != '\x1b' {
            out.push(ch);
            continue;
        }
        match chars.peek().copied() {
            Some('[') => {
                chars.next();
                for c in chars.by_ref() {
                    if ('@'..='~').contains(&c) {
                        if matches!(c, 'H' | 'f' | 'E' | 'B')
                            && !out.is_empty()
                            && !out.ends_with('\n')
                        {
                            out.push('\n');
                        }
                        break;
                    }
                }
            }
            Some(']') => {
                chars.next();
                while let Some(c) = chars.next() {
                    if c == '\x07' {
                        break;
                    }
                    if c == '\x1b' && chars.peek() == Some(&'\\') {
                        chars.next();
                        break;
                    }
                }
            }
            _ => {}
        }
    }

    out
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::{TerminalSession, strip_ansi_sequences};

    #[test]
    fn strips_csi_and_osc_ansi_escape_sequences() {
        let raw = "\x1b]0;Title\x07\x1b[32mhello\x1b[0m world";
        assert_eq!(strip_ansi_sequences(raw), "hello world");
    }

    #[test]
    fn spawns_pty_and_captures_echoed_output() {
        let mut session = TerminalSession::spawn(None, 24, 80).unwrap();
        let cmd = if cfg!(windows) {
            "echo openide-pty-ok\r\nexit\r\n"
        } else {
            "echo openide-pty-ok\nexit\n"
        };
        session.write_input(cmd).unwrap();

        let mut found = false;
        for _ in 0..60 {
            session.poll_output();
            if session
                .visible_lines(50)
                .iter()
                .any(|line| line.contains("openide-pty-ok"))
            {
                found = true;
                break;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        assert!(
            found,
            "expected PTY output, visible={:?}",
            session.visible_lines(20)
        );
    }
}
