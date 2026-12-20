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

pub fn parse_singbox_line(line: &str) -> (Option<LogLevel>, String) {
    let line = strip_ansi(line);
    let rest = strip_timestamp(line.as_ref()).unwrap_or(line.as_ref());
    let (level, rest) = strip_level(rest);
    (level, rest.trim_start().to_string())
}

fn strip_ansi(line: &str) -> Cow<'_, str> {
    if !line.contains('\x1b') {
        return Cow::Borrowed(line);
    }
    let mut out = String::with_capacity(line.len());
    let mut chars = line.chars();
    while let Some(ch) = chars.next() {
        if ch != '\x1b' {
            out.push(ch);
            continue;
        }
        match chars.next() {
            Some('[') => {
                for next in chars.by_ref() {
                    if ('\x40'..='\x7e').contains(&next) {
                        break;
                    }
                }
            }
            Some(']') => {
                while let Some(next) = chars.next() {
                    if next == '\x07' {
                        break;
                    }
                    if next == '\x1b' && chars.clone().next() == Some('\\') {
                        chars.next();
                        break;
                    }
                }
            }
            Some('(' | ')' | '#' | '%') => {
                chars.next();
            }
            Some(_) | None => {}
        }
    }
    Cow::Owned(out)
}

fn strip_timestamp(line: &str) -> Option<&str> {
    let trimmed = line.trim_start();
    let mut tokens = trimmed.split_whitespace();
    let first = tokens.next()?;
    let second = tokens.next();
    let third = tokens.next();

    if is_offset(first) {
        let date = second?;
        let time = third?;
        if is_date(date) && is_time(time) {
            return Some(skip_tokens(trimmed, 3));
        }
    }
    if is_date(first) {
        let time = second?;
        if is_time(time) {
            return Some(skip_tokens(trimmed, 2));
        }
    }
    if first.parse::<jiff::Timestamp>().is_ok() {
        return Some(skip_tokens(trimmed, 1));
    }
    None
}

fn skip_tokens(line: &str, count: usize) -> &str {
    let mut rest = line;
    for _ in 0..count {
        rest = rest.trim_start();
        let Some(index) = rest.find(char::is_whitespace) else {
            return "";
        };
        rest = &rest[index..];
    }
    rest
}

fn is_offset(value: &str) -> bool {
    value.len() == 5
        && matches!(value.as_bytes()[0], b'+' | b'-')
        && value[1..].bytes().all(|byte| byte.is_ascii_digit())
}

fn is_date(value: &str) -> bool {
    value.len() == 10
        && value.as_bytes()[4] == b'-'
        && value.as_bytes()[7] == b'-'
        && value
            .bytes()
            .enumerate()
            .all(|(index, byte)| index == 4 || index == 7 || byte.is_ascii_digit())
}

fn is_time(value: &str) -> bool {
    value.len() >= 8
        && value.as_bytes()[2] == b':'
        && value.as_bytes()[5] == b':'
        && value
            .bytes()
            .enumerate()
            .all(|(index, byte)| index == 2 || index == 5 || byte == b'.' || byte.is_ascii_digit())
}

fn strip_level(line: &str) -> (Option<LogLevel>, &str) {
    let trimmed = line.trim_start();
    let Some(index) = trimmed.find(char::is_whitespace) else {
        return match level_token(trimmed) {
            Some(level) => (Some(level), ""),
            None => (None, trimmed),
        };
    };
    let (token, rest) = trimmed.split_at(index);
    match level_token(token) {
        Some(level) => (Some(level), rest),
        None => (None, trimmed),
    }
}

fn level_token(token: &str) -> Option<LogLevel> {
    let token = token.trim_start_matches('[');
    let token = token.split(']').next().unwrap_or(token);
    let token = token.split('[').next().unwrap_or(token);
    let token = token.trim_end_matches(':');
    if token.eq_ignore_ascii_case("TRACE") {
        Some(LogLevel::Trace)
    } else if token.eq_ignore_ascii_case("DEBUG") {
        Some(LogLevel::Debug)
    } else if token.eq_ignore_ascii_case("INFO") {
        Some(LogLevel::Info)
    } else if token.eq_ignore_ascii_case("WARN") || token.eq_ignore_ascii_case("WARNING") {
        Some(LogLevel::Warn)
    } else if token.eq_ignore_ascii_case("ERROR")
        || token.eq_ignore_ascii_case("FATAL")
        || token.eq_ignore_ascii_case("PANIC")
    {
        Some(LogLevel::Error)
    } else {
        None
    }
}

type LogFile = BufWriter<Box<dyn Write + Send>>;

struct Inner {
    dir: PathBuf,
    date: String,
    lines: VecDeque<LogLine>,
    generation: u64,
    app_level: LogLevel,
    singbox_level: LogLevel,
    last_warning: Option<Instant>,
    suppressed_warnings: u64,
}

impl Inner {
    // RELIABILITY: append a plain ASCII warning directly to the ring buffer; this never
    // calls Logger::log and never panics when the log file itself is failing.
    fn warn_internal(&mut self, message: &str) {
        let now = Instant::now();
        let suppressed_recently = self
            .last_warning
            .is_some_and(|last| now.saturating_duration_since(last) < LOG_FAILURE_WARNING_INTERVAL);
        if suppressed_recently {
            self.suppressed_warnings = self.suppressed_warnings.saturating_add(1);
            return;
        }
        self.last_warning = Some(now);
        let suppressed = std::mem::take(&mut self.suppressed_warnings);
        let mut text = ascii_safe(message);
        if suppressed > 0 {
            text = format!("{text} ({suppressed} similar warnings suppressed)");
        }
        self.lines.push_back(LogLine {
            timestamp: ZonedDateTime::now()
                .strftime("%Y-%m-%d %H:%M:%S%.3f")
                .to_string(),
            level: LogLevel::Warn,
            component: Component::App,
            message: text,
        });
        self.generation = self.generation.wrapping_add(1);
        while self.lines.len() > MAX_BUFFER_LINES {
            self.lines.pop_front();
        }
    }
}

enum WriterMsg {
    Write {
        date: String,
        line: LogLine,
        flush: bool,
    },
    Flush(Option<SyncSender<()>>),
    #[cfg(test)]
    Replace {
        writer: Box<dyn Write + Send>,
        ack: SyncSender<()>,
    },
}

struct LogWriter {
    inner: Arc<Mutex<Inner>>,
    date: String,
    file: Option<LogFile>,
}

impl LogWriter {
    fn run(mut self, rx: Receiver<WriterMsg>) {
        while let Ok(message) = rx.recv() {
            match message {
                WriterMsg::Write { date, line, flush } => self.write(&date, &line, flush),
                WriterMsg::Flush(ack) => {
                    self.flush();
                    if let Some(ack) = ack {
                        let _ = ack.send(());
                    }
                }
                #[cfg(test)]
                WriterMsg::Replace { writer, ack } => {
                    self.flush();
                    self.date = today();
                    let writer: Box<dyn Write + Send> = writer;
                    self.file = Some(BufWriter::new(writer));
                    let _ = ack.send(());
                }
            }
        }
        self.flush();
    }

    fn write(&mut self, date: &str, line: &LogLine, flush: bool) {
        if self.file.is_none() || date != self.date {
            self.rotate(date);
        }
        let result = match self.file.as_mut() {
            Some(file) => write_log_line(file, line, flush),
            None => Ok(()),
        };
        if let Err(err) = result {
            self.file = None;
            self.warn(&format!("log file write failed ({:?})", err.kind()));
        }
    }

    fn rotate(&mut self, date: &str) {
        self.flush();
        let dir = self
            .inner
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .dir
            .clone();
        self.date = date.to_string();
        match open_log_file(&dir, date) {
            Ok(file) => {
                let writer: Box<dyn Write + Send> = Box::new(file);
                self.file = Some(BufWriter::new(writer));
                let mut inner = self
                    .inner
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
                inner.date = date.to_string();
            }
            Err(err) => {
                self.file = None;
                self.warn(&format!("log file open failed ({:?})", err.kind()));
            }
        }
    }

    fn flush(&mut self) {
        let result = match self.file.as_mut() {
            Some(file) => file.flush(),
            None => Ok(()),
        };
        if let Err(err) = result {
            self.file = None;
            self.warn(&format!("log file flush failed ({:?})", err.kind()));
        }
    }

    fn warn(&self, message: &str) {
        let mut inner = self
            .inner
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        inner.warn_internal(message);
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

fn today() -> String {
    ZonedDateTime::now().date().to_string()
}

fn ascii_safe(message: &str) -> String {
    message
        .chars()
        .map(|ch| {
            if ch.is_ascii_graphic() || ch == ' ' {
                ch
            } else {
                '?'
            }
        })
        .collect()
}

fn write_log_line(file: &mut LogFile, line: &LogLine, flush: bool) -> std::io::Result<()> {
    writeln!(
        file,
        "{} [{}] [{}] {}",
        line.timestamp,
        line.level.label(),
        line.component.label(),
        line.message
    )?;
    if flush {
        file.flush()?;
    }
    Ok(())
}

fn open_log_file(dir: &Path, date: &str) -> std::io::Result<File> {
    let path = dir.join(format!("dfrelay-{date}.log"));
    fsutil::open_private_file(&path, true)
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    #[test]
    fn display_cycles_time_date_and_hidden() {
        let line = LogLine {
            timestamp: "2026-10-31 12:34:56.789".to_string(),
            level: LogLevel::Info,
            component: Component::App,
            message: "message".to_string(),
        };
        let time = line.display(LogTimestamp::Time);
        assert_eq!(time, "12:34:56.789 [INFO] [app] message");
        let with_date = line.display(LogTimestamp::DateTime);
        assert_eq!(with_date, "2026-10-31 12:34:56.789 [INFO] [app] message");
        let hidden = line.display(LogTimestamp::Hidden);
        assert_eq!(hidden, "[INFO] [app] message");
    }

    #[test]
    fn timestamp_cycles_through_three_states() {
        assert_eq!(LogTimestamp::default(), LogTimestamp::Time);
        assert_eq!(LogTimestamp::Time.next(), LogTimestamp::DateTime);
        assert_eq!(LogTimestamp::DateTime.next(), LogTimestamp::Hidden);
        assert_eq!(LogTimestamp::Hidden.next(), LogTimestamp::Time);
    }

    #[test]
    fn writes_and_limits_buffer() {
        let dir = TempDir::new().unwrap();
        let logger = Logger::new(dir.path(), LogLevel::Info, LogLevel::Info).unwrap();
        for i in 0..(MAX_BUFFER_LINES + 10) {
            logger.app(LogLevel::Info, format!("line {i}"));
        }
        let recent = logger.recent(MAX_BUFFER_LINES + 100);
        assert_eq!(recent.len(), MAX_BUFFER_LINES);
        assert!(recent.last().unwrap().message.ends_with("2009"));
        logger.flush();
        assert!(logger.current_file().exists());
    }

    #[test]
    fn messages_are_sanitized_before_buffering_and_writing() {
        let dir = TempDir::new().unwrap();
        let logger = Logger::new(dir.path(), LogLevel::Info, LogLevel::Info).unwrap();
        logger.app(LogLevel::Info, "node \x1b]0;pwned\x07\nnext");
        logger.flush();
        let recent = logger.recent(1);
        assert_eq!(recent[0].message, "node ]0;pwned next");
        let file = fs::read_to_string(logger.current_file()).unwrap();
        assert!(!file.contains('\x1b'));
        assert!(!file.contains('\x07'));
        assert_eq!(file.lines().count(), 1);
    }

    #[test]
    fn oversized_messages_are_truncated_in_buffer_and_file() {
        let dir = TempDir::new().unwrap();
        let logger = Logger::new(dir.path(), LogLevel::Info, LogLevel::Info).unwrap();
        let huge = format!("start {}", "x".repeat(MAX_LINE_BYTES * 4));
        logger.app(LogLevel::Info, huge);
        logger.flush();
        let recent = logger.recent(1);
        assert!(recent[0].message.len() <= MAX_LINE_BYTES);
        assert!(recent[0].message.ends_with('…'));
        let file = fs::read_to_string(logger.current_file()).unwrap();
        let written = file.lines().next().unwrap();
        assert!(written.len() <= MAX_LINE_BYTES + 128);
        assert!(written.ends_with('…'));
    }

    #[test]
    fn filters_by_component_level() {
        let dir = TempDir::new().unwrap();
        let logger = Logger::new(dir.path(), LogLevel::Info, LogLevel::Error).unwrap();
        logger.app(LogLevel::Debug, "hidden");
        logger.app(LogLevel::Info, "shown");
        logger.singbox(LogLevel::Info, "hidden");
        logger.singbox(LogLevel::Error, "shown error");
        let lines = logger.recent(10);
        assert_eq!(lines.len(), 2);
        assert_eq!(lines[0].message, "shown");
        assert_eq!(lines[1].message, "shown error");
        assert_eq!(logger.count_recent(10, LogLevel::Info, LogSource::All), 2);
        assert_eq!(
            logger
                .recent_filtered(10, LogLevel::Info, LogSource::All)
                .len(),
            2
        );
        assert_eq!(logger.count_recent(10, LogLevel::Warn, LogSource::All), 1);
    }

    #[test]
    fn filters_by_source_before_truncating_the_view() {
        let dir = TempDir::new().unwrap();
        let logger = Logger::new(dir.path(), LogLevel::Info, LogLevel::Trace).unwrap();
        logger.app(LogLevel::Info, "app before flood");
        for index in 0..600 {
            logger.singbox(LogLevel::Debug, format!("sing-box {index}"));
        }

        let app = logger.recent_filtered(500, LogLevel::Info, LogSource::App);
        assert_eq!(app.len(), 1);
        assert_eq!(app[0].message, "app before flood");
        assert_eq!(logger.count_recent(500, LogLevel::Info, LogSource::App), 1);

        let singbox = logger.recent_filtered(3, LogLevel::Trace, LogSource::Singbox);
        assert_eq!(singbox.len(), 3);
        assert_eq!(singbox[2].message, "sing-box 599");

        let all = logger.recent_filtered(500, LogLevel::Info, LogSource::All);
        assert_eq!(all.len(), 1);
        assert_eq!(all[0].component, Component::App);
    }

    #[test]
    fn source_cycles_all_app_singbox() {
        assert_eq!(LogSource::default(), LogSource::All);
        assert_eq!(LogSource::All.next(), LogSource::App);
        assert_eq!(LogSource::App.next(), LogSource::Singbox);
        assert_eq!(LogSource::Singbox.next(), LogSource::All);
        assert!(LogSource::All.matches(Component::Singbox));
        assert!(LogSource::App.matches(Component::App));
        assert!(!LogSource::App.matches(Component::Singbox));
        assert!(LogSource::Singbox.matches(Component::Singbox));
        assert!(!LogSource::Singbox.matches(Component::App));
    }

    #[test]
    fn cleanup_keeps_exactly_seven_days_of_logs() {
        let dir = TempDir::new().unwrap();
        let boundary = ZonedDateTime::now()
            .date()
            .checked_sub(Span::new().days(RETENTION_DAYS - 1))
            .unwrap();
        let kept_path = dir.path().join(format!("dfrelay-{boundary}.log"));
        fs::write(&kept_path, "keep").unwrap();
        let old_path = dir.path().join(format!(
            "dfrelay-{}.log",
            boundary.checked_sub(Span::new().days(1)).unwrap()
        ));
        fs::write(&old_path, "old").unwrap();
        let logger = Logger::new(dir.path(), LogLevel::Info, LogLevel::Info).unwrap();
        logger.cleanup_old();
        assert!(kept_path.exists());
        assert!(!old_path.exists());
    }

    #[test]
    fn strips_timestamp_and_level_from_singbox_lines() {
        let cases = [
            (
                "+0800 2026-10-30 11:20:00 INFO inbound/mixed[0]: started",
                Some(LogLevel::Info),
                "inbound/mixed[0]: started",
            ),
            (
                "+0800 2026-10-30 11:20:00.123 WARN router: fallback",
                Some(LogLevel::Warn),
                "router: fallback",
            ),
            (
                "2026-10-30T11:20:00+08:00 ERROR outbound: dial failed",
                Some(LogLevel::Error),
                "outbound: dial failed",
            ),
            (
                "2026-10-30 11:20:00 DEBUG service: tick",
                Some(LogLevel::Debug),
                "service: tick",
            ),
            (
                "\u{1b}[36m+0800 2026-10-30 11:20:00 INFO inbound/mixed[0]: started\u{1b}[0m",
                Some(LogLevel::Info),
                "inbound/mixed[0]: started",
            ),
            (
                "INFO[0000] outbound/vless[n-1]: connected",
                Some(LogLevel::Info),
                "outbound/vless[n-1]: connected",
            ),
            (
                "[WARN] router: fallback",
                Some(LogLevel::Warn),
                "router: fallback",
            ),
            ("INFO: started", Some(LogLevel::Info), "started"),
            ("plain message", None, "plain message"),
        ];
        for (line, level, message) in cases {
            let parsed = parse_singbox_line(line);
            assert_eq!(parsed.0, level, "{line}");
            assert_eq!(parsed.1, message, "{line}");
        }
    }

    struct FailingWriter;

    impl Write for FailingWriter {
        fn write(&mut self, _buf: &[u8]) -> std::io::Result<usize> {
            Err(std::io::Error::other("injected write failure"))
        }

        fn flush(&mut self) -> std::io::Result<()> {
            Err(std::io::Error::other("injected flush failure"))
        }
    }

    fn inject_file(logger: &Logger, writer: impl Write + Send + 'static) {
        logger.replace_writer(Box::new(writer));
    }

    #[test]
    fn write_failures_are_reported_in_the_buffer() {
        let dir = TempDir::new().unwrap();
        let logger = Logger::new(dir.path(), LogLevel::Info, LogLevel::Info).unwrap();
        inject_file(&logger, FailingWriter);
        // Exceed the BufWriter capacity so the injected write error surfaces immediately.
        logger.app(LogLevel::Info, "x".repeat(16 * 1024));
        logger.flush();

        let warning = logger
            .recent(10)
            .into_iter()
            .find(|line| line.level == LogLevel::Warn)
            .expect("warning line");
        assert!(warning.message.contains("log file write failed"));
        assert!(warning
            .message
            .chars()
            .all(|ch| ch.is_ascii_graphic() || ch == ' '));
    }

    #[test]
    fn flush_failures_are_reported_in_the_buffer() {
        let dir = TempDir::new().unwrap();
        let logger = Logger::new(dir.path(), LogLevel::Info, LogLevel::Info).unwrap();
        inject_file(&logger, FailingWriter);
        logger.flush();

        let warning = logger
            .recent(10)
            .into_iter()
            .find(|line| line.level == LogLevel::Warn)
            .expect("warning line");
        assert!(warning.message.contains("log file flush failed"));
    }

    #[test]
    fn cleanup_failures_are_reported_in_the_buffer() {
        let dir = TempDir::new().unwrap();
        let logger = Logger::new(dir.path(), LogLevel::Info, LogLevel::Info).unwrap();
        let blocked = dir.path().join("blocked");
        fs::write(&blocked, b"not a directory").unwrap();
        logger.inner.lock().unwrap().dir = blocked;
        logger.cleanup_old();

        let warning = logger
            .recent(10)
            .into_iter()
            .find(|line| line.level == LogLevel::Warn)
            .expect("warning line");
        assert!(warning.message.contains("log cleanup read failed"));
    }

    #[test]
    fn open_failures_are_reported_and_rate_limited() {
        let dir = TempDir::new().unwrap();
        let logger = Logger::new(dir.path(), LogLevel::Info, LogLevel::Info).unwrap();
        let blocked = dir.path().join("blocked");
        fs::write(&blocked, b"not a directory").unwrap();
        logger.inner.lock().unwrap().dir = blocked;

        logger.app(LogLevel::Info, "one");
        logger.app(LogLevel::Info, "two");
        logger.app(LogLevel::Info, "three");
        logger.flush();
        let warnings: Vec<_> = logger
            .recent(10)
            .into_iter()
            .filter(|line| line.level == LogLevel::Warn)
            .collect();
        assert_eq!(warnings.len(), 1, "{warnings:?}");
        assert!(warnings[0].message.contains("log file open failed"));

        logger.inner.lock().unwrap().last_warning = None;
        logger.app(LogLevel::Info, "four");
        logger.flush();
        let warnings: Vec<_> = logger
            .recent(10)
            .into_iter()
            .filter(|line| line.level == LogLevel::Warn)
            .collect();
        assert_eq!(warnings.len(), 2, "{warnings:?}");
        assert!(
            warnings[1].message.contains("similar warnings suppressed"),
            "{warnings:?}"
        );
    }

    #[test]
    fn failure_warning_text_is_ascii_safe() {
        let text = ascii_safe("bad \u{1b}[31m路径\nline");
        assert!(text.chars().all(|ch| ch.is_ascii_graphic() || ch == ' '));
        assert!(!text.contains('\x1b'));
    }
}
