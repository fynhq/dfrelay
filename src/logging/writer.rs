use super::*;

pub(super) type LogFile = BufWriter<Box<dyn Write + Send>>;

pub(super) struct Inner {
    pub(super) dir: PathBuf,
    pub(super) date: String,
    pub(super) lines: VecDeque<LogLine>,
    pub(super) generation: u64,
    pub(super) app_level: LogLevel,
    pub(super) singbox_level: LogLevel,
    pub(super) last_warning: Option<Instant>,
    pub(super) suppressed_warnings: u64,
}

impl Inner {
    // RELIABILITY: append a plain ASCII warning directly to the ring buffer; this never
    // calls Logger::log and never panics when the log file itself is failing.
    pub(super) fn warn_internal(&mut self, message: &str) {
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

pub(super) enum WriterMsg {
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

pub(super) struct LogWriter {
    pub(super) inner: Arc<Mutex<Inner>>,
    pub(super) date: String,
    pub(super) file: Option<LogFile>,
}

impl LogWriter {
    pub(super) fn run(mut self, rx: Receiver<WriterMsg>) {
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

pub(super) fn today() -> String {
    ZonedDateTime::now().date().to_string()
}

pub(super) fn ascii_safe(message: &str) -> String {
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

pub(super) fn write_log_line(
    file: &mut LogFile,
    line: &LogLine,
    flush: bool,
) -> std::io::Result<()> {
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

pub(super) fn open_log_file(dir: &Path, date: &str) -> std::io::Result<File> {
    let path = dir.join(format!("dfrelay-{date}.log"));
    fsutil::open_private_file(&path, true)
}
