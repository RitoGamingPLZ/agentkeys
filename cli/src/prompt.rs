//! Masked password and secret input helpers.
//!
//! Passwords are only ever accepted from an interactive terminal with echo off,
//! never from command-line arguments or piped stdin. Secret values may come
//! from either an interactive terminal (masked) or a single line on stdin.

use anyhow::{Result, bail};
use crossterm::event::{self, Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use crossterm::terminal::{disable_raw_mode, enable_raw_mode};
use is_terminal::IsTerminal;
use mcp_warden_core::secret::Secret;
use std::io::{self, BufRead, Write};
use zeroize::Zeroizing;

struct RawModeGuard;

impl RawModeGuard {
    fn enter() -> Result<Self> {
        enable_raw_mode()?;
        Ok(Self)
    }
}

impl Drop for RawModeGuard {
    fn drop(&mut self) {
        let _ = disable_raw_mode();
    }
}

/// Read a vault password from an interactive terminal without echoing it.
pub(crate) fn read_password(prompt: &str) -> Result<Secret> {
    if !io::stdin().is_terminal() {
        bail!(
            "a password must be typed in an interactive terminal, never piped or passed as an argument"
        );
    }
    read_masked(prompt)
}

/// Read a secret value. Uses masked input on a terminal, or one line from stdin.
pub(crate) fn read_secret_value(prompt: &str) -> Result<Secret> {
    if io::stdin().is_terminal() {
        return read_masked(prompt);
    }
    let mut line = Zeroizing::new(String::new());
    io::stdin().lock().read_line(&mut line)?;
    let trimmed = line.trim_end_matches(['\r', '\n']);
    if trimmed.is_empty() {
        bail!("the secret value is empty");
    }
    Ok(Secret::new(trimmed.to_owned()))
}

/// Read a yes/no confirmation from an interactive terminal.
pub(crate) fn confirm(prompt: &str) -> Result<bool> {
    if !io::stdin().is_terminal() {
        bail!("confirmation needs an interactive terminal");
    }
    let mut stderr = io::stderr();
    write!(stderr, "{prompt} [y/N]: ")?;
    stderr.flush()?;
    let mut answer = String::new();
    io::stdin().lock().read_line(&mut answer)?;
    Ok(matches!(
        answer.trim().to_ascii_lowercase().as_str(),
        "y" | "yes"
    ))
}

fn read_masked(prompt: &str) -> Result<Secret> {
    let mut stderr = io::stderr();
    write!(stderr, "{prompt}")?;
    stderr.flush()?;
    let guard = RawModeGuard::enter()?;
    // Room from the start: a growing buffer leaves copies of itself behind.
    let mut buf = Zeroizing::new(String::with_capacity(256));
    loop {
        if let Event::Key(KeyEvent {
            code,
            modifiers,
            kind,
            ..
        }) = event::read()?
        {
            if kind == KeyEventKind::Release {
                continue;
            }
            match code {
                KeyCode::Enter => {
                    drop(guard);
                    writeln!(stderr)?;
                    // Moved, not copied.
                    return Ok(Secret::new(std::mem::take(&mut *buf)));
                }
                KeyCode::Backspace => {
                    buf.pop();
                }
                KeyCode::Char('c') if modifiers.contains(KeyModifiers::CONTROL) => {
                    drop(guard);
                    writeln!(stderr)?;
                    bail!("cancelled");
                }
                KeyCode::Char('d')
                    if modifiers.contains(KeyModifiers::CONTROL) && buf.is_empty() =>
                {
                    drop(guard);
                    writeln!(stderr)?;
                    bail!("cancelled");
                }
                KeyCode::Char(c)
                    if !modifiers.contains(KeyModifiers::CONTROL)
                        && !modifiers.contains(KeyModifiers::ALT) =>
                {
                    buf.push(c);
                }
                _ => {}
            }
        }
    }
}
