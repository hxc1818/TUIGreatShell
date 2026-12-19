//! Append-only JSONL session log.

use std::{
    fs::{self, File, OpenOptions},
    io::Write,
    path::{Path, PathBuf},
};

use anyhow::{Context, Result};
use great_protocol::Message;
use serde::{Deserialize, Serialize};

/// One persisted event in a session.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum SessionEvent {
    Message { message: Message },
    Note { text: String },
}

/// Append-only JSONL log for one session.
#[derive(Debug)]
pub struct SessionLog {
    path: PathBuf,
    file: File,
}

impl SessionLog {
    /// Create (or append to) a session log inside `dir`.
    pub fn create(dir: &Path, name: &str) -> Result<Self> {
        fs::create_dir_all(dir)
            .with_context(|| format!("creating session dir {}", dir.display()))?;
        let path = dir.join(format!("{name}.jsonl"));
        let file = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&path)
            .with_context(|| format!("opening session log {}", path.display()))?;
        Ok(Self { path, file })
    }

    /// Open an existing session log for appending.
    pub fn open(path: &Path) -> Result<Self> {
        let file = OpenOptions::new()
            .append(true)
            .open(path)
            .with_context(|| format!("opening session log {}", path.display()))?;
        Ok(Self {
            path: path.to_path_buf(),
            file,
        })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Append one event as a JSON line and flush it.
    pub fn append(&mut self, event: &SessionEvent) -> Result<()> {
        let line = serde_json::to_string(event).context("serializing session event")?;
        writeln!(self.file, "{line}").context("writing session event")?;
        self.file.flush().context("flushing session log")?;
        Ok(())
    }

    /// Read every message event from a session log, skipping other events.
    pub fn load_messages(path: &Path) -> Result<Vec<Message>> {
        let raw = fs::read_to_string(path)
            .with_context(|| format!("reading session log {}", path.display()))?;
        let mut messages = Vec::new();
        for line in raw.lines() {
            if line.trim().is_empty() {
                continue;
            }
            match serde_json::from_str::<SessionEvent>(line) {
                Ok(SessionEvent::Message { message }) => messages.push(message),
                Ok(_) => {}
                Err(error) => eprintln!("skipping malformed session line: {error}"),
            }
        }
        Ok(messages)
    }
}

/// Default directory for session logs.
pub fn default_session_dir() -> PathBuf {
    let base = std::env::var_os("APPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."));
    base.join("GreatShell").join("sessions")
}
