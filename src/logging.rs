use std::borrow::Cow;
use std::collections::VecDeque;
use std::fs::{self, File};
use std::io::{BufWriter, Write};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, SyncSender};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use jiff::civil::Date;
use jiff::{Span, ZonedDateTime};
use serde::{Deserialize, Serialize};

use crate::fsutil;

const MAX_BUFFER_LINES: usize = 2000;
const MAX_LINE_BYTES: usize = 8 * 1024;
const RETENTION_DAYS: i64 = 7;
const LOG_FAILURE_WARNING_INTERVAL: Duration = Duration::from_secs(60);
const WRITER_QUEUE: usize = 4096;
const FLUSH_TIMEOUT: Duration = Duration::from_secs(5);

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum LogLevel {
    Error,
    Warn,
    #[default]
    Info,
    Debug,
    Trace,
}

impl LogLevel {
    pub fn label(self) -> &'static str {
        match self {
            Self::Error => "ERROR",
            Self::Warn => "WARN",
            Self::Info => "INFO",
            Self::Debug => "DEBUG",
            Self::Trace => "TRACE",
        }
    }

    pub fn next_filter(self) -> Self {
        match self {
            Self::Error => Self::Warn,
            Self::Warn => Self::Info,
            Self::Info => Self::Debug,
            Self::Debug => Self::Trace,
            Self::Trace => Self::Error,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Component {
    App,
    Singbox,
}

impl Component {
    pub fn label(self) -> &'static str {
        match self {
            Self::App => "app",
            Self::Singbox => "sing-box",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum LogSource {
    #[default]
    All,
    App,
    Singbox,
}

impl LogSource {
    pub fn label(self) -> &'static str {
        match self {
            Self::All => "all",
            Self::App => "app",
            Self::Singbox => "sing-box",
        }
    }

    pub fn next(self) -> Self {
        match self {
            Self::All => Self::App,
            Self::App => Self::Singbox,
            Self::Singbox => Self::All,
        }
    }

    pub fn matches(self, component: Component) -> bool {
        match self {
            Self::All => true,
            Self::App => component == Component::App,
            Self::Singbox => component == Component::Singbox,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum LogTimestamp {
    #[default]
    Time,
    DateTime,
    Hidden,
}

impl LogTimestamp {
    pub fn next(self) -> Self {
        match self {
            Self::Time => Self::DateTime,
            Self::DateTime => Self::Hidden,
            Self::Hidden => Self::Time,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LogLine {
    pub timestamp: String,
    pub level: LogLevel,
    pub component: Component,
    pub message: String,
}

impl LogLine {
    pub fn display(&self, timestamp: LogTimestamp) -> String {
        let prefix = match timestamp {
            LogTimestamp::Time => Some(
                self.timestamp
                    .split_once(' ')
                    .map(|(_, time)| time)
                    .unwrap_or(self.timestamp.as_str()),
            ),
            LogTimestamp::DateTime => Some(self.timestamp.as_str()),
            LogTimestamp::Hidden => None,
        };
        match prefix {
            Some(prefix) => format!(
                "{} [{}] [{}] {}",
                prefix,
                self.level.label(),
                self.component.label(),
                self.message
            ),
            None => format!(
                "[{}] [{}] {}",
                self.level.label(),
                self.component.label(),
                self.message
            ),
        }
    }
}

#[derive(Clone)]
pub struct Logger {
    inner: Arc<Mutex<Inner>>,
    writer: SyncSender<WriterMsg>,
}

impl Logger {
    pub fn new(dir: &Path, app_level: LogLevel, singbox_level: LogLevel) -> std::io::Result<Self> {
        fsutil::ensure_owned_private_dir(dir)?;
        let date = today();
        let inner = Arc::new(Mutex::new(Inner {
            dir: dir.to_path_buf(),
            date: date.clone(),
            lines: VecDeque::new(),
            generation: 0,
            app_level,
            singbox_level,
            last_warning: None,
            suppressed_warnings: 0,
        }));
        let (writer, writer_rx) = mpsc::sync_channel(WRITER_QUEUE);
        let log_writer = LogWriter {
            inner: inner.clone(),
            date,
            file: None,
        };
        let _writer_thread = thread::Builder::new()
            .name("dfrelay-log".to_string())
            .spawn(move || log_writer.run(writer_rx))?;
        let logger = Self { inner, writer };
        logger.cleanup_old();
        Ok(logger)
    }

    pub fn set_levels(&self, app_level: LogLevel, singbox_level: LogLevel) {
        let mut inner = match self.inner.lock() {
            Ok(guard) => guard,
            Err(poisoned) => poisoned.into_inner(),
        };
        inner.app_level = app_level;
        inner.singbox_level = singbox_level;
    }

    pub fn log(&self, component: Component, level: LogLevel, message: impl Into<String>) {
        let mut inner = match self.inner.lock() {
            Ok(guard) => guard,
            Err(poisoned) => poisoned.into_inner(),
        };
        let min_level = match component {
            Component::App => inner.app_level,
            Component::Singbox => inner.singbox_level,
        };
        if level > min_level {
            return;
        }

        let now = ZonedDateTime::now();
        let date = now.date().to_string();
        let date_changed = date != inner.date;
        if date_changed {
            inner.date = date.clone();
        }
        let message = crate::text::sanitize_owned(message.into());
        let line = LogLine {
            timestamp: now.strftime("%Y-%m-%d %H:%M:%S%.3f").to_string(),
            level,
            component,
            message: crate::text::truncate_summary(&message, MAX_LINE_BYTES),
        };
        inner.lines.push_back(line.clone());
        inner.generation = inner.generation.wrapping_add(1);
        while inner.lines.len() > MAX_BUFFER_LINES {
            inner.lines.pop_front();
        }
        let queued = self
            .writer
            .try_send(WriterMsg::Write {
                date,
                line,
                flush: level <= LogLevel::Warn,
            })
            .is_ok();
        if !queued {
            inner.warn_internal("log writer queue is full or unavailable; file write skipped");
        }
        drop(inner);
        if date_changed {
            self.cleanup_old();
        }
    }

    pub fn app(&self, level: LogLevel, message: impl Into<String>) {
        self.log(Component::App, level, message);
    }

    pub fn singbox(&self, level: LogLevel, message: impl Into<String>) {
        self.log(Component::Singbox, level, message);
    }

    #[cfg(test)]
    pub fn recent(&self, limit: usize) -> Vec<LogLine> {
        let inner = match self.inner.lock() {
            Ok(guard) => guard,
            Err(poisoned) => poisoned.into_inner(),
        };
        let skip = inner.lines.len().saturating_sub(limit);
        inner.lines.iter().skip(skip).cloned().collect()
    }

    pub fn recent_filtered(
        &self,
        limit: usize,
        filter: LogLevel,
        source: LogSource,
    ) -> Vec<LogLine> {
        let inner = match self.inner.lock() {
            Ok(guard) => guard,
            Err(poisoned) => poisoned.into_inner(),
        };
        let mut lines: Vec<LogLine> = inner
            .lines
            .iter()
            .rev()
            .filter(|line| line.level <= filter && source.matches(line.component))
            .take(limit)
            .cloned()
            .collect();
        lines.reverse();
        lines
    }

    pub fn count_recent(&self, limit: usize, filter: LogLevel, source: LogSource) -> usize {
        let inner = match self.inner.lock() {
            Ok(guard) => guard,
            Err(poisoned) => poisoned.into_inner(),
        };
        inner
            .lines
            .iter()
            .rev()
            .filter(|line| line.level <= filter && source.matches(line.component))
            .take(limit)
            .count()
    }

    pub fn flush(&self) {
        let (ack, done) = mpsc::sync_channel(1);
        let deadline = Instant::now() + FLUSH_TIMEOUT;
        let mut message = WriterMsg::Flush(Some(ack));
        // RELIABILITY: never block shutdown forever on a stalled writer thread.
        loop {
            match self.writer.try_send(message) {
                Ok(()) => break,
                Err(mpsc::TrySendError::Full(returned)) => {
                    if Instant::now() >= deadline {
                        self.internal_warning("log writer is busy; flush skipped");
                        return;
                    }
                    message = returned;
                    thread::sleep(Duration::from_millis(10));
                }
                Err(mpsc::TrySendError::Disconnected(_)) => {
                    self.internal_warning("log writer is unavailable; flush skipped");
                    return;
                }
            }
        }
        if done.recv_timeout(FLUSH_TIMEOUT).is_err() {
            self.internal_warning("log writer did not flush within the timeout");
        }
    }

    pub fn flush_async(&self) {
        let _ = self.writer.try_send(WriterMsg::Flush(None));
    }

    #[cfg(test)]
    pub fn replace_writer(&self, writer: Box<dyn Write + Send>) {
        let (ack, done) = mpsc::sync_channel(1);
        if self.writer.send(WriterMsg::Replace { writer, ack }).is_ok() {
            let _ = done.recv_timeout(FLUSH_TIMEOUT);
        }
    }

    pub fn clear_view(&self) {
        let mut inner = match self.inner.lock() {
            Ok(guard) => guard,
            Err(poisoned) => poisoned.into_inner(),
        };
        inner.lines.clear();
        inner.generation = inner.generation.wrapping_add(1);
    }

    pub fn generation(&self) -> u64 {
        let inner = match self.inner.lock() {
            Ok(guard) => guard,
            Err(poisoned) => poisoned.into_inner(),
        };
        inner.generation
    }

    pub fn current_file(&self) -> PathBuf {
        let inner = match self.inner.lock() {
            Ok(guard) => guard,
            Err(poisoned) => poisoned.into_inner(),
        };
        inner.dir.join(format!("dfrelay-{}.log", inner.date))
    }

    pub fn cleanup_old(&self) {
        let dir = {
            let inner = match self.inner.lock() {
                Ok(guard) => guard,
                Err(poisoned) => poisoned.into_inner(),
            };
            inner.dir.clone()
        };
        let Ok(cutoff) = ZonedDateTime::now()
            .date()
            .checked_sub(Span::new().days(RETENTION_DAYS - 1))
        else {
            return;
        };
        let entries = match fs::read_dir(&dir) {
            Ok(entries) => entries,
            Err(err) => {
                self.internal_warning(&format!("log cleanup read failed ({:?})", err.kind()));
                return;
            }
        };
        let mut warning = None;
        for entry in entries {
            let entry = match entry {
                Ok(entry) => entry,
                Err(err) => {
                    warning.get_or_insert_with(|| {
                        format!("log cleanup entry failed ({:?})", err.kind())
                    });
                    continue;
                }
            };
            let name = entry.file_name();
            let Some(name) = name.to_str() else {
                continue;
            };
            let Some(date_part) = name
                .strip_prefix("dfrelay-")
                .and_then(|s| s.strip_suffix(".log"))
            else {
                continue;
            };
            let Ok(date) = Date::strptime("%Y-%m-%d", date_part) else {
                continue;
            };
            if date < cutoff {
                if let Err(err) = fs::remove_file(entry.path()) {
                    warning.get_or_insert_with(|| {
                        format!("log cleanup remove failed ({:?})", err.kind())
                    });
                }
            }
        }
        if let Some(warning) = warning {
            self.internal_warning(&warning);
        }
    }

    fn internal_warning(&self, message: &str) {
        let mut inner = match self.inner.lock() {
            Ok(guard) => guard,
            Err(poisoned) => poisoned.into_inner(),
        };
        inner.warn_internal(message);
    }
}

mod parse;
mod writer;

#[cfg(test)]
mod tests;

pub use parse::parse_singbox_line;
use writer::*;
