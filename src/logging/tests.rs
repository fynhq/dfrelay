use super::parse::*;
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
