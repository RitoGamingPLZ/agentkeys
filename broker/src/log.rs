//! A small log file in the data folder, so that warnings are not lost.
//!
//! Only warnings and errors, only of agentkeys and mcp-warden: what they say
//! names secrets, presets and files, never a value, a token, a password or
//! what a call sent. Other libraries' messages may quote a request, so they
//! are left out.

use std::fmt::Write as _;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use tracing::field::{Field, Visit};
use tracing::level_filters::LevelFilter;
use tracing::span::{Attributes, Id, Record};
use tracing::subscriber::Interest;
use tracing::{Event, Level, Metadata, Subscriber};

pub const FILE: &str = "agentkeys.log";
/// The one older file that is kept.
const OLD: &str = "agentkeys.log.old";
/// The size at which the file becomes the older one.
const MAX_BYTES: u64 = 64 * 1024;
const MAX_LINE: usize = 500;

/// Send this process's warnings to the log in `dir`. The first call counts.
/// Until `dir` exists, nothing is written.
pub fn init(dir: &Path) {
    let _ = tracing::subscriber::set_global_default(FileLog::new(dir));
}

struct FileLog {
    path: PathBuf,
    old: PathBuf,
    writing: Mutex<()>,
}

impl FileLog {
    fn new(dir: &Path) -> Self {
        Self {
            path: dir.join(FILE),
            old: dir.join(OLD),
            writing: Mutex::default(),
        }
    }

    fn write(&self, line: &str) {
        let _writing = self
            .writing
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if std::fs::metadata(&self.path).is_ok_and(|m| m.len() >= MAX_BYTES) {
            let _ = std::fs::rename(&self.path, &self.old);
        }
        // Nothing to tell if this fails: this is where it would be told.
        let _ = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&self.path)
            .and_then(|mut f| f.write_all(line.as_bytes()));
    }
}

fn ours(target: &str) -> bool {
    target.starts_with("agentkeys") || target.starts_with("mcp_warden")
}

struct Text(String);

impl Visit for Text {
    fn record_debug(&mut self, field: &Field, value: &dyn std::fmt::Debug) {
        if field.name() == "message" {
            let _ = write!(self.0, " {value:?}");
        } else {
            let _ = write!(self.0, " {}={value:?}", field.name());
        }
    }
}

impl Subscriber for FileLog {
    fn register_callsite(&self, metadata: &'static Metadata<'static>) -> Interest {
        if self.enabled(metadata) {
            Interest::always()
        } else {
            Interest::never()
        }
    }

    fn enabled(&self, metadata: &Metadata<'_>) -> bool {
        *metadata.level() <= Level::WARN && ours(metadata.target())
    }

    fn max_level_hint(&self) -> Option<LevelFilter> {
        Some(LevelFilter::WARN)
    }

    fn event(&self, event: &Event<'_>) {
        let metadata = event.metadata();
        let mut text = Text(String::new());
        event.record(&mut text);
        // One line each, whatever the message holds.
        let text: String = text.0.chars().filter(|c| !c.is_control()).collect();
        let text = &text[..text.floor_char_boundary(MAX_LINE)];
        self.write(&format!(
            "{} {} {}:{text}\n",
            chrono::Utc::now().format("%Y-%m-%dT%H:%M:%SZ"),
            metadata.level(),
            metadata.target(),
        ));
    }

    // Spans are not written.
    fn new_span(&self, _: &Attributes<'_>) -> Id {
        Id::from_u64(1)
    }
    fn record(&self, _: &Id, _: &Record<'_>) {}
    fn record_follows_from(&self, _: &Id, _: &Id) {}
    fn enter(&self, _: &Id) {}
    fn exit(&self, _: &Id) {}
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_our_warnings_are_written_and_the_file_stays_small() {
        let dir = tempfile::tempdir().unwrap();
        tracing::subscriber::with_default(FileLog::new(dir.path()), || {
            tracing::info!(target: "agentkeys", "info-line");
            tracing::error!(target: "rmcp::service", "other-library");
            tracing::warn!(target: "agentkeys", "our\nwarning {}", 7);
        });
        let text = std::fs::read_to_string(dir.path().join(FILE)).unwrap();
        assert!(text.ends_with("WARN agentkeys: ourwarning 7\n"), "{text}");
        assert_eq!(text.lines().count(), 1, "{text}");

        tracing::subscriber::with_default(FileLog::new(dir.path()), || {
            for _ in 0..1000 {
                tracing::warn!(target: "mcp_warden", "{}", "x".repeat(1000));
            }
        });
        for name in [FILE, OLD] {
            let len = std::fs::metadata(dir.path().join(name)).unwrap().len();
            assert!(len < MAX_BYTES + 1000, "{name}: {len}");
        }
    }
}
