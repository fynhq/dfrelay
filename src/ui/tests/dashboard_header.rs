use super::*;

#[test]
fn dashboard_labels_keep_two_spaces_before_values() {
    let line = key_value_wrapped("Listen", "value".to_string(), 80)
        .into_iter()
        .next()
        .expect("line");
    assert_eq!(
        UnicodeWidthStr::width(line.spans[0].content.as_ref()),
        DASHBOARD_LABEL_WIDTH
    );
    for lang in Lang::ALL {
        let text = lang.text();
        for label in [
            text.listen,
            text.selection_mode,
            text.current_node,
            text.latency,
            text.local_ip,
            text.proxy_ip,
            text.version,
            text.binary_version,
            text.subscription_summary,
            text.last_error,
        ] {
            let padding = DASHBOARD_LABEL_WIDTH.saturating_sub(UnicodeWidthStr::width(label));
            assert!(
                padding >= 2,
                "{lang:?}: {label} leaves {padding} blank columns"
            );
        }
    }
}

#[tokio::test]
async fn renders_chinese_by_default() {
    let (app, _dir) = test_app(Lang::Zh).await;
    let content = rendered(&app, 30);
    assert!(content.contains("DFRelay"));
    let compact: String = content.chars().filter(|c| !c.is_whitespace()).collect();
    assert!(compact.contains("监听"));
}

#[tokio::test]
async fn renders_english_when_selected() {
    let (app, _dir) = test_app(Lang::En).await;
    let content = rendered(&app, 30);
    assert!(content.contains("Listen"));
}

#[tokio::test]
async fn header_uses_fixed_title_and_status_value() {
    let (app, _dir) = test_app(Lang::Zh).await;
    let content = rendered(&app, 30);
    assert!(content.contains("DFRelay"));
    assert!(!content.contains("终端代理管理器"));
    let compact: String = content.chars().filter(|c| !c.is_whitespace()).collect();
    assert!(compact.contains("已停止"), "{compact}");
    assert!(!compact.contains("状态:"), "{compact}");
    assert!(!compact.contains("语言:中文"));
    assert!(!compact.contains("sing-box:—"));
}

#[tokio::test]
async fn local_ip_is_only_rendered_on_dashboard_and_one_per_line() {
    let (mut app, _dir) = test_app(Lang::Zh).await;
    app.ui_state.page = Page::Dashboard;
    app.metrics_state.local_ips = vec![
        "192.0.2.10 (eth0)".to_string(),
        "2001:db8::10 (eth0)".to_string(),
    ];
    let content = rendered(&app, 30);
    let compact: String = content.chars().filter(|c| !c.is_whitespace()).collect();
    assert!(compact.contains("本机IP192.0.2.10(eth0)"), "{compact}");
    assert!(compact.contains("2001:db8::10(eth0)"), "{compact}");
    assert!(
        !compact.contains("192.0.2.10(eth0)/2001:db8::10"),
        "{compact}"
    );

    let header: String = content.chars().take(100 * 6).collect();
    let header: String = header.chars().filter(|c| !c.is_whitespace()).collect();
    assert!(!header.contains("本机IP"));
}

#[tokio::test]
async fn dashboard_local_ip_values_start_at_the_same_column() {
    let (mut app, _dir) = test_app(Lang::Zh).await;
    app.ui_state.page = Page::Dashboard;
    app.metrics_state.local_ips = vec![
        "192.0.2.10 (eth0)".to_string(),
        "2001:db8::10 (eth0)".to_string(),
    ];
    let backend = TestBackend::new(100, 30);
    let mut terminal = Terminal::new(backend).unwrap();
    let view = app.view();
    terminal.draw(|frame| render(frame, &view)).unwrap();
    let cells: Vec<&str> = terminal
        .backend()
        .buffer()
        .content
        .iter()
        .map(|cell| cell.symbol())
        .collect();
    let rows: Vec<&[&str]> = cells.chunks(100).collect();
    let first_row = rows
        .iter()
        .position(|row| find_cell(row, "192.0.2.10").is_some())
        .unwrap();
    let second_row = rows
        .iter()
        .position(|row| find_cell(row, "2001:db8::10").is_some())
        .unwrap();
    assert_eq!(
        find_cell(rows[first_row], "192.0.2.10"),
        find_cell(rows[second_row], "2001:db8::10")
    );
}

#[tokio::test]
async fn dashboard_proxy_ips_go_on_separate_indented_lines() {
    let (mut app, _dir) = test_app(Lang::Zh).await;
    app.ui_state.page = Page::Dashboard;
    app.metrics_state.proxy_ips = vec!["v4 203.0.113.9".to_string(), "v6 2001:db8::9".to_string()];
    let backend = TestBackend::new(100, 30);
    let mut terminal = Terminal::new(backend).unwrap();
    let view = app.view();
    terminal.draw(|frame| render(frame, &view)).unwrap();
    let cells: Vec<&str> = terminal
        .backend()
        .buffer()
        .content
        .iter()
        .map(|cell| cell.symbol())
        .collect();
    let rows: Vec<&[&str]> = cells.chunks(100).collect();
    let v4_row = rows
        .iter()
        .position(|row| find_cell(row, "203.0.113.9").is_some())
        .expect("v4 proxy ip row");
    let v6_row = rows
        .iter()
        .position(|row| find_cell(row, "2001:db8::9").is_some())
        .expect("v6 proxy ip row");
    assert_ne!(v4_row, v6_row, "proxy IPs must use separate lines");
    assert_eq!(
        find_cell(rows[v4_row], "203.0.113.9"),
        find_cell(rows[v6_row], "2001:db8::9")
    );
}

#[tokio::test]
async fn header_shows_uptime_only_while_running() {
    let (mut app, _dir) = test_app(Lang::Zh).await;
    app.ui_state.page = Page::Dashboard;
    app.proxy_runtime.status = ProxyStatus::Running;
    app.proxy_runtime.started_at =
        Some(std::time::Instant::now() - std::time::Duration::from_secs(3723));
    let content: String = rendered(&app, 30)
        .chars()
        .filter(|ch| !ch.is_whitespace())
        .collect();
    assert!(content.contains("运行中（01:02:03）"), "{content}");
    assert!(!content.contains("运行时长"), "{content}");

    app.proxy_runtime.status = ProxyStatus::Stopped;
    app.proxy_runtime.started_at = None;
    let content: String = rendered(&app, 30)
        .chars()
        .filter(|ch| !ch.is_whitespace())
        .collect();
    assert!(content.contains("已停止"), "{content}");
    assert!(!content.contains("01:02:03"), "{content}");
}

#[tokio::test]
async fn header_shows_only_status_node_connections_and_network() {
    let (mut app, _dir) = test_app(Lang::Zh).await;
    app.ui_state.page = Page::Dashboard;
    app.metrics_state.proxy_ips = vec!["203.0.113.9".to_string()];
    let content = rendered(&app, 30);
    let header: String = content.chars().take(100 * 4).collect();
    let compact: String = header.chars().filter(|c| !c.is_whitespace()).collect();
    assert!(compact.contains("已停止"), "{compact}");
    assert!(!compact.contains("状态:"), "{compact}");
    assert!(compact.contains("节点"), "{compact}");
    assert!(compact.contains("连接数"), "{compact}");
    assert!(compact.contains("网速"), "{compact}");
    assert!(!compact.contains("监听"), "{compact}");
    assert!(!compact.contains("延迟"), "{compact}");
    assert!(!compact.contains("代理IP"), "{compact}");
    assert!(!compact.contains("运行时长"), "{compact}");
}

#[tokio::test]
async fn dashboard_omits_network_and_connections_rows() {
    let (mut app, _dir) = test_app(Lang::Zh).await;
    app.ui_state.page = Page::Dashboard;
    let view = app.view();
    let text: String = dashboard_lines(&view, 80)
        .iter()
        .flat_map(|line| line.spans.iter())
        .map(|span| span.content.as_ref())
        .collect();
    assert!(!text.contains(app.text().network), "{text}");
    assert!(!text.contains(app.text().connections), "{text}");
}

#[tokio::test]
async fn dashboard_shows_selection_mode_above_current_node() {
    for (lang, auto, manual) in [
        (Lang::Zh, "自动选择", "手动指定"),
        (Lang::En, "Auto", "Manual"),
    ] {
        let (mut app, _dir) = test_app(lang).await;
        app.ui_state.page = Page::Dashboard;
        app.metrics_state.nodes = vec![node("n1", "香港 01")];
        let labels = app.text();

        let lines = |app: &crate::app::App| -> Vec<String> {
            dashboard_lines(&app.view(), 80)
                .iter()
                .map(|line| {
                    line.spans
                        .iter()
                        .map(|span| span.content.as_ref())
                        .collect::<String>()
                })
                .collect()
        };

        app.metrics_state.metrics.selection.selected = Some("auto".to_string());
        let rendered = lines(&app);
        let mode = rendered
            .iter()
            .position(|line| line.contains(labels.selection_mode))
            .expect("selection mode line");
        let current = rendered
            .iter()
            .position(|line| line.contains(labels.current_node))
            .expect("current node line");
        assert_eq!(mode + 1, current, "{lang:?}");
        assert!(
            rendered[mode].contains(auto),
            "{lang:?}: {}",
            rendered[mode]
        );

        app.metrics_state.metrics.selection.selected = Some("n1".to_string());
        let rendered = lines(&app);
        assert!(
            rendered[mode].contains(manual),
            "{lang:?}: {}",
            rendered[mode]
        );

        app.metrics_state.metrics.selection.selected = None;
        app.selection_state.preferred_node = Some("n1".to_string());
        let rendered = lines(&app);
        assert!(
            rendered[mode].contains(manual),
            "{lang:?}: {}",
            rendered[mode]
        );

        app.selection_state.preferred_node = None;
        let rendered = lines(&app);
        assert!(
            rendered[mode].contains(auto),
            "{lang:?}: {}",
            rendered[mode]
        );
    }
}

#[tokio::test]
async fn tabs_use_compact_spacing() {
    let (app, _dir) = test_app(Lang::En).await;
    let content = rendered(&app, 30);
    assert!(
        content.contains("Dashboard | Nodes | Subscriptions | Connections | Logs | Settings"),
        "{content}"
    );
}

#[tokio::test]
async fn header_marks_a_stale_clash_api() {
    let (app, _dir) = test_app(Lang::Zh).await;
    let mut view = app.view();
    view.status = ProxyStatus::Running;
    view.metrics_stale = true;
    let backend = TestBackend::new(100, 30);
    let mut terminal = Terminal::new(backend).unwrap();
    terminal.draw(|frame| render(frame, &view)).unwrap();
    let content: String = terminal
        .backend()
        .buffer()
        .content
        .iter()
        .map(|cell| cell.symbol())
        .collect::<String>()
        .chars()
        .filter(|ch| !ch.is_whitespace())
        .collect();
    assert!(content.contains("API未知"), "{content}");
}

#[tokio::test]
async fn toast_replaces_the_header_slogan() {
    let (mut app, _dir) = test_app(Lang::Zh).await;
    app.notify("已保存");
    let content = rendered(&app, 30);
    let header: String = content
        .chars()
        .take(100 * 4)
        .filter(|c| !c.is_whitespace())
        .collect();
    assert!(header.contains("已保存"), "{header}");
    assert!(!header.contains("东风一箭，万里一线"), "{header}");
    let last_line: String = content.chars().skip(100 * 29).collect();
    assert!(!last_line.contains("已保存"), "{last_line}");
}

#[tokio::test]
async fn tabs_and_network_fit_at_sixty_columns_in_every_language() {
    for lang in Lang::ALL {
        let (app, _dir) = test_app(lang).await;
        let view = app.view();
        let rows = rendered_rows(&view, 60, 16);
        let tabs_row: String = rows[4].iter().map(|cell| cell.as_str()).collect();
        for page in MAIN_PAGES {
            let title = page.title(lang.text());
            let compact: String = title.chars().filter(|ch| !ch.is_whitespace()).collect();
            let row_compact: String = tabs_row.chars().filter(|ch| !ch.is_whitespace()).collect();
            assert!(
                row_compact.contains(&compact),
                "{lang:?}: missing tab {title:?} in {tabs_row:?}"
            );
        }
        let summary: String = rows[2].iter().map(|cell| cell.as_str()).collect();
        let summary_compact: String = summary.chars().filter(|ch| !ch.is_whitespace()).collect();
        let network_compact: String = lang
            .text()
            .network
            .chars()
            .filter(|ch| !ch.is_whitespace())
            .collect();
        assert!(
            summary_compact.contains(&network_compact),
            "{lang:?}: summary {summary:?}"
        );
    }
}

#[tokio::test]
async fn header_shows_the_slogan_on_the_right() {
    let (app, _dir) = test_app(Lang::Zh).await;
    let content: String = rendered(&app, 30)
        .chars()
        .filter(|c| !c.is_whitespace())
        .collect();
    assert!(content.contains("东风一箭，万里一线"), "{content}");

    let (app, _dir) = test_app(Lang::En).await;
    let content: String = rendered(&app, 30)
        .chars()
        .filter(|c| !c.is_whitespace())
        .collect();
    assert!(
        content.contains("Twelvethousandinflight,theworldinsight"),
        "{content}"
    );
}

#[tokio::test]
async fn dashboard_scroll_reveals_overflowing_lines() {
    let (mut app, _dir) = test_app(Lang::Zh).await;
    app.ui_state.page = Page::Dashboard;
    app.metrics_state.local_ips = (1..=20)
        .map(|index| format!("192.0.2.{index} (en0)"))
        .collect();
    let view = app.view();
    assert!(dashboard_max_scroll(&view, 80, 24) > 0);
    assert_eq!(dashboard_max_scroll(&view, 80, 80), 0);

    app.ui_state.dashboard_scroll = 10;
    let content: String = rendered_with_width(&app, 80, 24)
        .chars()
        .filter(|ch| !ch.is_whitespace())
        .collect();
    assert!(!content.contains("监听"), "{content}");
    assert!(content.contains("192.0.2.15(en0)"), "{content}");
}

#[tokio::test]
async fn dashboard_wraps_long_values_under_the_value_column() {
    let (mut app, _dir) = test_app(Lang::En).await;
    app.ui_state.page = Page::Dashboard;
    app.ui_state.last_error = Some(
        "a deliberately long error message that must wrap instead of being cropped by the dashboard"
            .to_string(),
    );
    let view = app.view();
    let width = 40;
    let lines: Vec<String> = dashboard_lines(&view, width)
        .iter()
        .map(|line| {
            line.spans
                .iter()
                .map(|span| span.content.as_ref())
                .collect()
        })
        .collect();
    let error_index = lines
        .iter()
        .position(|line| line.contains("Last error"))
        .expect("last error line");
    assert!(
        lines.len() > error_index + 1,
        "long error should occupy multiple lines"
    );
    let indent = " ".repeat(DASHBOARD_LABEL_WIDTH);
    for line in &lines[error_index + 1..] {
        assert!(
            line.starts_with(&indent),
            "continuation not indented: {line:?}"
        );
    }
    for line in &lines {
        assert!(
            UnicodeWidthStr::width(line.as_str()) <= width,
            "line exceeds dashboard width: {line:?}"
        );
    }
}

#[tokio::test]
async fn dashboard_marks_the_last_error_red_and_the_header_stays_clean() {
    let (mut app, _dir) = test_app(Lang::En).await;
    app.ui_state.page = Page::Dashboard;
    app.ui_state.last_error = Some(
        "a deliberately long error message that must wrap instead of being cropped by the dashboard"
            .to_string(),
    );
    let view = app.view();
    let lines = dashboard_lines(&view, 40);
    let error_index = lines
        .iter()
        .position(|line| {
            line.spans
                .iter()
                .any(|span| span.content.contains("Last error"))
        })
        .expect("last error line");
    assert!(error_index + 1 < lines.len(), "long error should wrap");
    for line in &lines[error_index..] {
        assert_eq!(
            line.style.fg,
            Some(Color::Red),
            "last error line is not red: {line:?}"
        );
    }

    let compact: String = rendered(&app, 30)
        .chars()
        .filter(|c| !c.is_whitespace())
        .collect();
    assert_eq!(
        compact.matches("Lasterror").count(),
        1,
        "header repeats the persistent error: {compact}"
    );

    for (width, height) in [(80, 24), (120, 40)] {
        let rows = rendered_rows(&view, width, height);
        let tabs: String = rows[4].join("");
        assert!(
            tabs.contains("Dashboard"),
            "header grew past two lines at {width}x{height}: {tabs}"
        );
        let all: String = rows.concat().join("");
        assert_eq!(
            all.matches("Last error").count(),
            1,
            "persistent error rendered outside the dashboard at {width}x{height}"
        );
    }

    let backend = TestBackend::new(80, 24);
    let mut terminal = Terminal::new(backend).unwrap();
    terminal.draw(|frame| render(frame, &view)).unwrap();
    let buffer = terminal.backend().buffer().clone();
    let mut found_error_row = false;
    for y in 0..buffer.area.height {
        let row: String = (0..buffer.area.width)
            .map(|x| buffer.content[(y * buffer.area.width + x) as usize].symbol())
            .collect();
        if !row.contains("Last error") {
            continue;
        }
        found_error_row = true;
        for x in 0..buffer.area.width {
            let cell = &buffer.content[(y * buffer.area.width + x) as usize];
            if cell.symbol().trim().is_empty() || cell.symbol() == "│" {
                continue;
            }
            assert_eq!(cell.fg, Color::Red, "last error row is not red: {row}");
        }
    }
    assert!(found_error_row, "dashboard did not render the last error");

    app.ui_state.last_error = None;
    let view = app.view();
    let lines = dashboard_lines(&view, 80);
    let error_index = lines
        .iter()
        .position(|line| {
            line.spans
                .iter()
                .any(|span| span.content.contains("Last error"))
        })
        .expect("last error line");
    assert_ne!(lines[error_index].style.fg, Some(Color::Red));
}

#[tokio::test]
async fn dashboard_shows_the_active_node_delay() {
    let (mut app, _dir) = test_app(Lang::Zh).await;
    app.ui_state.page = Page::Dashboard;
    app.metrics_state.metrics.selection.selected = Some("n2".to_string());
    app.metrics_state.node_delays.insert("n2".to_string(), 88);
    let content: String = rendered(&app, 30)
        .chars()
        .filter(|ch| !ch.is_whitespace())
        .collect();
    assert!(content.contains("88ms"), "{content}");

    app.metrics_state.metrics.selection.selected = Some("auto".to_string());
    app.metrics_state.metrics.selection.auto_now = Some("n1".to_string());
    app.metrics_state.node_delays.insert("n1".to_string(), 42);
    let content: String = rendered(&app, 30)
        .chars()
        .filter(|ch| !ch.is_whitespace())
        .collect();
    assert!(content.contains("42ms"), "{content}");
}

#[tokio::test]
async fn dashboard_shows_app_version_and_prefixed_singbox_version() {
    let (mut app, _dir) = test_app(Lang::Zh).await;
    app.ui_state.page = Page::Dashboard;
    app.binary_state.binary_version = Some("1.14.4".to_string());
    let content: String = rendered(&app, 40)
        .chars()
        .filter(|c| !c.is_whitespace())
        .collect();
    assert!(
        content.contains(crate::version::DISPLAY),
        "version display missing from dashboard: {content}"
    );
    assert!(content.contains("v1.14.4"), "{content}");
}

#[tokio::test]
async fn footer_shows_the_localized_language_label() {
    for lang in Lang::ALL {
        let (app, _dir) = test_app(lang).await;
        let content: String = rendered(&app, 30)
            .chars()
            .filter(|c| !c.is_whitespace())
            .collect();
        let expected = format!("L{}", lang.text().settings_language);
        assert!(content.contains(&expected), "{lang:?}: {content}");
    }
}

#[tokio::test]
async fn language_picker_lists_every_language_and_its_hint() {
    let (mut app, _dir) = test_app(Lang::Zh).await;
    app.ui_state.overlay = Some(Overlay::LanguagePicker { selected: 2 });
    let content = rendered(&app, 30);
    let compact: String = content.chars().filter(|c| !c.is_whitespace()).collect();
    for lang in Lang::ALL {
        let label: String = lang
            .label()
            .chars()
            .filter(|c| !c.is_whitespace())
            .collect();
        assert!(compact.contains(&label), "{lang:?}: {compact}");
    }
    assert!(compact.contains("语言"), "{compact}");
    assert!(compact.contains("Enter应用"), "{compact}");
    assert!(compact.contains("Esc取消"), "{compact}");
}

#[tokio::test]
async fn status_dot_follows_state_and_pulses_while_running() {
    let (mut app, _dir) = test_app(Lang::En).await;
    app.proxy_runtime.status = ProxyStatus::Stopped;
    let view = app.view();
    assert_eq!(header_dot_color(&view, false), Color::DarkGray);

    app.proxy_runtime.status = ProxyStatus::Failed;
    let view = app.view();
    assert_eq!(header_dot_color(&view, false), Color::Red);

    app.proxy_runtime.status = ProxyStatus::Running;
    let view = app.view();
    assert_eq!(header_dot_color(&view, false), Color::DarkGray);
    assert_eq!(header_dot_color(&view, true), Color::Green);
}
