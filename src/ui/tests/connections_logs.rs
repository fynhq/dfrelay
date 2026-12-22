use super::*;

#[tokio::test]
async fn logs_timestamp_cycles_time_date_and_hidden() {
    let (mut app, _dir) = test_app(Lang::Zh).await;
    app.ui_state.page = Page::Logs;
    app.logger.app(LogLevel::Info, "date toggle test");
    let timestamp = app
        .log_lines()
        .first()
        .map(|line| line.timestamp.clone())
        .expect("log timestamp");
    let time = timestamp
        .split_once(' ')
        .map(|(_, time)| time)
        .expect("time of day");
    let content = rendered(&app, 30);
    assert!(content.contains(time), "{content}");
    assert!(!content.contains(&timestamp), "{content}");
    app.ui_state.log_timestamp = LogTimestamp::DateTime;
    let content = rendered(&app, 30);
    assert!(content.contains(&timestamp), "{content}");
    app.ui_state.log_timestamp = LogTimestamp::Hidden;
    let content = rendered(&app, 30);
    assert!(!content.contains(time), "{content}");
    assert!(!content.contains(&timestamp), "{content}");
    assert!(
        content.contains("[INFO] [app] date toggle test"),
        "{content}"
    );
}

#[tokio::test]
async fn logs_source_filter_scopes_lines_and_title() {
    let (mut app, _dir) = test_app(Lang::Zh).await;
    app.ui_state.page = Page::Logs;
    app.logger.app(LogLevel::Info, "app only line");
    app.logger.singbox(LogLevel::Info, "sing-box only line");

    app.ui_state.log_source = LogSource::App;
    let content = rendered(&app, 30);
    assert!(content.contains("[app] [INFO]"), "{content}");
    assert!(content.contains("app only line"), "{content}");
    assert!(!content.contains("sing-box only line"), "{content}");

    app.ui_state.log_source = LogSource::Singbox;
    let content = rendered(&app, 30);
    assert!(content.contains("[sing-box] [INFO]"), "{content}");
    assert!(content.contains("sing-box only line"), "{content}");
    assert!(!content.contains("app only line"), "{content}");

    app.logger.clear_view();
    app.ui_state.log_source = LogSource::App;
    let content = rendered(&app, 30);
    let compact: String = content.chars().filter(|c| !c.is_whitespace()).collect();
    assert!(compact.contains(app.text().logs_empty_source), "{compact}");
}

#[tokio::test]
async fn logs_title_does_not_show_the_log_file_path() {
    let (mut app, _dir) = test_app(Lang::Zh).await;
    app.ui_state.page = Page::Logs;
    app.logger.app(LogLevel::Info, "logs title test");
    let content = rendered(&app, 24);
    let compact: String = content.chars().filter(|c| !c.is_whitespace()).collect();
    assert!(compact.contains("日志[all][INFO]"), "{compact}");
    assert!(!compact.contains("dfrelay-"), "{compact}");
}

#[test]
fn connection_destination_adapts_while_traffic_keeps_its_fixed_width() {
    let columns = Layout::horizontal(CONNECTION_COLUMNS)
        .spacing(TABLE_COLUMN_SPACING)
        .split(Rect::new(0, 0, 94, 1));
    assert_eq!(columns[0].width, 94 - 3 * 2 - 7 - 21 - 9);
    assert_eq!(columns[1].width, 7);
    assert_eq!(columns[2].width, 21);
    assert_eq!(columns[3].width, 9);
}

#[test]
fn rates_use_compact_binary_suffixes() {
    assert_eq!(format_rate(1024.0), "1.0 K/s");
}

#[test]
fn byte_counts_use_compact_binary_suffixes() {
    assert_eq!(format_bytes(1024), "1.0 K");
}

#[test]
fn connection_durations_are_compact_clock_values() {
    assert_eq!(format_duration(None), "—");
    assert_eq!(format_duration(Some(0)), "00:00");
    assert_eq!(format_duration(Some(59)), "00:59");
    assert_eq!(format_duration(Some(3725)), "1:02:05");
    assert_eq!(format_duration(Some(90000)), "25:00:00");
}

#[test]
fn connection_target_keeps_only_one_address() {
    let mut item = connection();
    assert_eq!(connection_target(&item), "example.com:443");

    item.host.clear();
    assert_eq!(connection_target(&item), "203.0.113.5:443");

    item.destination_ip.clear();
    assert_eq!(connection_target(&item), "—");
}

#[tokio::test]
async fn connections_have_one_target_column_and_no_summary() {
    let (mut app, _dir) = test_app(Lang::Zh).await;
    app.ui_state.page = Page::Connections;
    app.metrics_state.metrics.connections.push(connection());
    let raw = rendered(&app, 30);
    assert!(raw.contains("↓ 2.0 K ↑ 1.0 K"), "{raw}");
    let content: String = raw.chars().filter(|ch| !ch.is_whitespace()).collect();
    assert!(content.contains("目标"), "{content}");
    assert!(content.contains("example.com:443"), "{content}");
    assert!(!content.contains("主机"), "{content}");
    assert!(!content.contains("规则"), "{content}");
    assert!(!content.contains("id1"), "{content}");
    assert!(!content.contains("/usr/bin/curl"), "{content}");
}

#[tokio::test]
async fn switching_to_logs_does_not_keep_the_connection_summary() {
    let (mut app, _dir) = test_app(Lang::Zh).await;
    app.ui_state.page = Page::Connections;
    app.metrics_state.metrics.connections.push(connection());
    let backend = TestBackend::new(100, 30);
    let mut terminal = Terminal::new(backend).unwrap();
    terminal.draw(|frame| render(frame, &app.view())).unwrap();

    app.ui_state.page = Page::Logs;
    app.logger.app(LogLevel::Info, "log after switching");
    terminal.clear().unwrap();
    terminal.draw(|frame| render(frame, &app.view())).unwrap();

    let content: String = terminal
        .backend()
        .buffer()
        .content
        .iter()
        .map(|cell| cell.symbol())
        .collect();
    let compact: String = content.chars().filter(|ch| !ch.is_whitespace()).collect();
    assert!(compact.contains("日志"), "{content}");
    assert!(!content.contains("id1"), "{content}");
    assert!(!content.contains("/usr/bin/curl"), "{content}");
    assert!(!content.contains("127.0.0.1:50000"), "{content}");
}
