//! The host's event log: one JSON object per line, written at once, so that
//! it is whole up to the moment a host was killed.

use std::io::Write;
use std::path::Path;
use std::sync::Mutex;

use serde::{Deserialize, Serialize};
use serde_json::Value;

pub const EVENTS_FILE: &str = "events.jsonl";
/// A page's console line with this mark carries a JSON report for the trial.
pub const PAGE_MARK: &str = "SPTRIAL:";
const MAX_PAGE_MESSAGE: usize = 16 * 1024;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "event", rename_all = "snake_case")]
pub enum Event {
    /// CEF is initialised.
    Started {
        cef: String,
        sandbox: bool,
    },
    /// The main page finished loading.
    Loaded {
        url: String,
        status: i32,
    },
    LoadFailed {
        url: String,
        code: i32,
        text: String,
    },
    /// A script step was carried out.
    Step {
        index: usize,
    },
    Page {
        message: Value,
    },
    SoundStarted {
        sample_rate: u32,
        channels: u32,
    },
    SoundStopped,
    SoundFailed {
        text: String,
    },
    RendererGone {
        status: i32,
        code: i32,
        text: String,
    },
    CookiesFlushed,
    /// Something the page asked for and did not get.
    Refused {
        what: String,
    },
    Problem {
        text: String,
    },
    Finished,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Line {
    pub at_ms: u64,
    #[serde(flatten)]
    pub event: Event,
}

pub struct EventLog {
    file: Mutex<std::fs::File>,
}

impl EventLog {
    pub fn create(path: &Path) -> Result<Self, String> {
        let file = std::fs::File::create(path)
            .map_err(|e| format!("making the event log {}: {e}", path.display()))?;
        Ok(Self {
            file: Mutex::new(file),
        })
    }

    /// Write one line. The error goes to the caller: a trial without its log
    /// proves nothing.
    pub fn write(&self, line: &Line) -> Result<(), String> {
        let mut text = serde_json::to_string(line).map_err(|e| format!("an event: {e}"))?;
        text.push('\n');
        let mut file = self.file.lock().unwrap_or_else(|p| p.into_inner());
        file.write_all(text.as_bytes())
            .map_err(|e| format!("writing the event log: {e}"))
    }
}

/// The whole lines of an event log; a last line without its end (the host is
/// writing it, or was killed) is left out.
pub fn parse(text: &str) -> Result<Vec<Line>, String> {
    let whole = text.rfind('\n').map_or("", |end| &text[..end]);
    whole
        .lines()
        .map(|l| serde_json::from_str(l).map_err(|e| format!("the event '{l}': {e}")))
        .collect()
}

/// The lines so far; none while the host has not made the file yet.
pub fn read(path: &Path) -> Result<Vec<Line>, String> {
    match std::fs::read(path) {
        Ok(bytes) => parse(&String::from_utf8_lossy(&bytes)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(e) => Err(format!("reading {}: {e}", path.display())),
    }
}

/// The report in a console line; `None` for a page's ordinary line.
pub fn page_message(console: &str) -> Option<Result<Value, String>> {
    let json = console.strip_prefix(PAGE_MARK)?;
    if json.len() > MAX_PAGE_MESSAGE {
        return Some(Err(format!("a page message of {} bytes", json.len())));
    }
    Some(serde_json::from_str(json).map_err(|e| format!("a page message: {e}")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_log_is_read_back_without_its_torn_end() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(EVENTS_FILE);
        assert_eq!(read(&path).unwrap(), []);
        let log = EventLog::create(&path).unwrap();
        let lines = [
            Line {
                at_ms: 1,
                event: Event::Started {
                    cef: "x".into(),
                    sandbox: true,
                },
            },
            Line {
                at_ms: 5,
                event: Event::SoundStopped,
            },
        ];
        for l in &lines {
            log.write(l).unwrap();
        }
        assert_eq!(read(&path).unwrap(), lines);
        let whole = std::fs::read_to_string(&path).unwrap();
        let torn = &whole[..whole.len() - 3];
        assert_eq!(parse(torn).unwrap(), lines[..1]);
    }

    #[test]
    fn a_damaged_line_is_an_error() {
        assert!(parse("{\"at_ms\":1}\n").is_err());
    }

    #[test]
    fn only_marked_console_lines_are_messages() {
        assert!(page_message("hello").is_none());
        let msg = page_message("SPTRIAL:{\"kind\":\"typed\",\"value\":\"ľš\"}");
        assert_eq!(msg.unwrap().unwrap()["value"], "ľš");
        assert!(page_message("SPTRIAL:{").unwrap().is_err());
        let long = format!("SPTRIAL:\"{}\"", "a".repeat(MAX_PAGE_MESSAGE));
        assert!(page_message(&long).unwrap().is_err());
    }
}
