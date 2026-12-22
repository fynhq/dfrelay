use super::*;

#[test]
fn settings_values_wrap_and_indent_under_the_value_column() {
    let label_width = 18;
    let value_width = 30;
    let value = format!(
        "/home/example/.local/share/dfrelay/bin/{}/sing-box",
        "a".repeat(50)
    );
    let lines = settings_lines(
        false,
        "sing-box 路径",
        value,
        None,
        label_width,
        value_width,
        Palette::Dark,
    );
    assert!(lines.len() > 1, "long settings value should wrap");
    let rendered: Vec<String> = lines
        .iter()
        .map(|line| {
            line.spans
                .iter()
                .map(|span| span.content.as_ref())
                .collect::<String>()
        })
        .collect();
    assert!(
        rendered[1].starts_with(&" ".repeat(2 + label_width)),
        "{:?}",
        rendered[1]
    );
    for line in &rendered {
        assert!(
            UnicodeWidthStr::width(line.as_str()) <= 2 + label_width + value_width,
            "{line:?}"
        );
    }
    let joined: String = rendered.join("");
    let compact: String = joined.chars().filter(|ch| !ch.is_whitespace()).collect();
    assert!(compact.ends_with("/sing-box"), "{compact}");
}

#[tokio::test]
async fn footer_uses_default_key_color_and_unbold_keys() {
    let (app, _dir) = test_app(Lang::Zh).await;
    let backend = TestBackend::new(100, 30);
    let mut terminal = Terminal::new(backend).unwrap();
    let view = app.view();
    terminal.draw(|frame| render(frame, &view)).unwrap();
    let cells = terminal.backend().buffer().content.clone();
    let rows: Vec<&[ratatui::buffer::Cell]> = cells.chunks(100).collect();
    let footer = rows[29];
    let q = footer
        .iter()
        .position(|cell| cell.symbol() == "q")
        .expect("q shortcut");
    assert_eq!(footer[q].fg, Color::Reset);
    assert!(!footer[q].modifier.contains(Modifier::BOLD));
}

#[tokio::test]
async fn footer_keeps_two_blank_columns_at_both_edges() {
    let (mut app, _dir) = test_app(Lang::En).await;
    app.ui_state.page = Page::Settings;
    app.config.allow_lan = true;
    let backend = TestBackend::new(100, 30);
    let mut terminal = Terminal::new(backend).unwrap();
    let view = app.view();
    terminal.draw(|frame| render(frame, &view)).unwrap();
    let cells = terminal.backend().buffer().content.clone();
    let rows: Vec<&[ratatui::buffer::Cell]> = cells.chunks(100).collect();
    let footer = rows[29];
    assert_eq!(footer[0].symbol(), " ");
    assert_eq!(footer[1].symbol(), " ");
    assert_eq!(footer[2].symbol(), "L");
    let last = footer
        .iter()
        .rposition(|cell| cell.symbol() != " ")
        .expect("footer content");
    assert_eq!(last, 97);
}

#[tokio::test]
async fn dark_palette_uses_dark_gray_for_muted_text() {
    let (app, _dir) = test_app(Lang::Zh).await;
    let backend = TestBackend::new(100, 30);
    let mut terminal = Terminal::new(backend).unwrap();
    let view = app.view();
    terminal
        .draw(|frame| render_at(frame, &view, 0, false, Palette::Dark))
        .unwrap();
    let cells = terminal.backend().buffer().content.clone();
    let rows: Vec<&[ratatui::buffer::Cell]> = cells.chunks(100).collect();
    let footer = rows[29];
    let label = footer
        .iter()
        .position(|cell| cell.symbol() == "退")
        .expect("quit label");
    assert_eq!(footer[label].fg, Color::DarkGray);
}

#[tokio::test]
async fn light_palette_uses_dark_gray_for_muted_text() {
    let (app, _dir) = test_app(Lang::Zh).await;
    let backend = TestBackend::new(100, 30);
    let mut terminal = Terminal::new(backend).unwrap();
    let view = app.view();
    terminal
        .draw(|frame| render_at(frame, &view, 0, false, Palette::Light))
        .unwrap();
    let cells = terminal.backend().buffer().content.clone();
    let rows: Vec<&[ratatui::buffer::Cell]> = cells.chunks(100).collect();
    let footer = rows[29];
    let label = footer
        .iter()
        .position(|cell| cell.symbol() == "退")
        .expect("quit label");
    assert_eq!(footer[label].fg, Color::DarkGray);
}

#[tokio::test]
async fn settings_read_only_items_show_ro_marker() {
    let (mut app, _dir) = test_app(Lang::Zh).await;
    app.ui_state.page = Page::Settings;
    app.logger.app(LogLevel::Info, "settings path test");
    let content = rendered(&app, 40);
    let compact: String = content.chars().filter(|c| !c.is_whitespace()).collect();
    assert!(compact.contains("sing-box信息"), "{compact}");
    assert!(!compact.contains("sing-box日志"), "{compact}");
    assert!(!compact.contains("sing-box路径"), "{compact}");
    assert!(compact.contains("配置文件"), "{compact}");
    assert!(compact.contains("日志文件"), "{compact}");
    assert!(!compact.contains("[只读]"), "{compact}");
    assert!(compact.contains("[RO]"), "{compact}");
    assert!(
        compact.contains("测试URLhttps://www.gstatic.com/generate_204[RO]"),
        "{compact}"
    );
    assert!(compact.contains("应用日志"), "{compact}");
    assert!(compact.contains("j/k选择"), "{compact}");
}

#[tokio::test]
async fn settings_ro_marker_is_muted_but_the_value_is_not() {
    let (mut app, _dir) = test_app(Lang::En).await;
    app.ui_state.page = Page::Settings;
    let backend = TestBackend::new(120, 40);
    let mut terminal = Terminal::new(backend).unwrap();
    let view = app.view();
    terminal.draw(|frame| render(frame, &view)).unwrap();
    let cells = terminal.backend().buffer().content.clone();
    let rows: Vec<&[ratatui::buffer::Cell]> = cells.chunks(120).collect();
    let row = rows
        .iter()
        .find(|row| {
            let text: String = row.iter().map(|cell| cell.symbol()).collect();
            text.contains("Test URL")
        })
        .expect("Test URL row");
    let marker_start = row
        .iter()
        .position(|cell| cell.symbol() == "[")
        .expect("[RO] marker");
    for cell in &row[marker_start..marker_start + 4] {
        assert_eq!(cell.fg, Color::DarkGray, "marker must be muted");
    }
    assert_eq!(
        row[marker_start - 2].fg,
        Color::Reset,
        "the value must keep the default color"
    );
}

#[tokio::test]
async fn settings_keeps_space_between_english_labels_and_values() {
    let (mut app, _dir) = test_app(Lang::En).await;
    app.ui_state.page = Page::Settings;
    let backend = TestBackend::new(100, 40);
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
    let row = rows
        .iter()
        .find(|row| find_cell(row, "Include keywords").is_some())
        .expect("include keyword row");
    let label_start = find_cell(row, "Include keywords").unwrap();
    let value_start = find_cell(row, "all nodes").unwrap();
    assert!(value_start >= label_start + "Include keywords".len() + 2);
}

#[tokio::test]
async fn settings_lan_toggle_reflects_each_value() {
    let (mut app, _dir) = test_app(Lang::Zh).await;
    app.ui_state.page = Page::Settings;
    let content = rendered(&app, 30);
    let compact: String = content.chars().filter(|c| !c.is_whitespace()).collect();
    assert!(!compact.contains("跳过局域网"), "{compact}");
    assert!(compact.contains("局域网访问关"), "{compact}");

    app.toggle_allow_lan();
    let content = rendered(&app, 30);
    let compact: String = content.chars().filter(|c| !c.is_whitespace()).collect();
    assert!(compact.contains("局域网访问开"), "{compact}");
    assert!(compact.contains("局域网认证未设置/未设置"), "{compact}");
}

#[tokio::test]
async fn lan_auth_list_hides_password_and_popup_shows_it() {
    let (mut app, _dir) = test_app(Lang::Zh).await;
    app.ui_state.page = Page::Settings;
    app.config.allow_lan = true;
    app.config.lan_username = "alice".to_string();
    app.config.lan_password = "s3cret".to_string();
    let content = rendered(&app, 40);
    let compact: String = content.chars().filter(|c| !c.is_whitespace()).collect();
    assert!(compact.contains("局域网认证alice/已设置"), "{compact}");
    assert!(!compact.contains("s3cret"), "{compact}");
    assert!(compact.contains("LAN认证已启用"), "{compact}");

    app.ui_state.overlay = Some(Overlay::Edit(EditForm::Settings(SettingsForm::new(
        &app.config,
    ))));
    let content = rendered(&app, 40);
    assert!(content.contains("s3cret"), "password should be visible");
    let compact: String = content.chars().filter(|c| !c.is_whitespace()).collect();
    assert!(!compact.contains("Ctrl-R"), "{compact}");
    assert!(compact.contains("Tab/↑↓切字段"), "{compact}");
}

#[tokio::test]
async fn settings_lan_warning_is_compact_in_the_footer() {
    let (mut app, _dir) = test_app(Lang::En).await;
    app.ui_state.page = Page::Settings;
    app.config.allow_lan = true;
    let content = rendered_with_width(&app, 60, 24);
    let last_line: String = content.chars().skip(60 * 23).collect();
    let last_line: String = last_line.chars().filter(|c| !c.is_whitespace()).collect();
    assert!(last_line.ends_with("LAN:noauth"), "{last_line}");
    let compact: String = content.chars().filter(|c| !c.is_whitespace()).collect();
    assert!(!compact.contains("unauthenticatedproxy"), "{compact}");
}

#[tokio::test]
async fn restart_progress_replaces_footer_hints() {
    let (mut app, _dir) = test_app(Lang::Zh).await;
    app.set_restart_in_progress_for_test(true);
    let content = rendered(&app, 30);
    let last_line: String = content.chars().skip(100 * 29).collect();
    let compact: String = last_line.chars().filter(|c| !c.is_whitespace()).collect();
    assert!(compact.contains("正在重启代理"), "{last_line}");
    assert!(!compact.contains("q退出"), "{last_line}");
}

#[tokio::test]
async fn restart_confirmation_is_shown_in_the_footer() {
    let (mut app, _dir) = test_app(Lang::Zh).await;
    app.ui_state.confirm = ConfirmAction::Restart;
    let content = rendered(&app, 30);
    let last_line: String = content.chars().skip(100 * 29).collect();
    let compact: String = last_line.chars().filter(|c| !c.is_whitespace()).collect();
    assert!(compact.contains("再按R重启"), "{last_line}");
}

#[tokio::test]
async fn delete_confirmation_stays_in_the_footer() {
    let (mut app, _dir) = test_app(Lang::Zh).await;
    app.ui_state.page = Page::Subscriptions;
    app.ui_state.confirm = ConfirmAction::DeleteSubscription("s-1".to_string());
    let content = rendered(&app, 30);
    let last_line: String = content.chars().skip(100 * 29).collect();
    let compact: String = last_line.chars().filter(|c| !c.is_whitespace()).collect();
    assert!(compact.contains("再按d删除"), "{last_line}");
    let header: String = content.chars().take(100 * 4).collect();
    let header: String = header.chars().filter(|c| !c.is_whitespace()).collect();
    assert!(!header.contains("再按d删除"), "{header}");
}

#[tokio::test]
async fn overlay_hides_global_footer_hints() {
    let (mut app, _dir) = test_app(Lang::Zh).await;
    app.ui_state.page = Page::Settings;
    app.ui_state.overlay = Some(Overlay::Edit(EditForm::Settings(SettingsForm::new(
        &app.config,
    ))));
    let content = rendered(&app, 30);
    let last_line: String = content.chars().skip(100 * 29).collect();
    assert!(!last_line.contains("Language"), "{last_line}");
    assert!(!last_line.contains("退出"), "{last_line}");
    let compact: String = content.chars().filter(|c| !c.is_whitespace()).collect();
    assert!(compact.contains("Tab/↑↓切字段"), "{compact}");
}

#[tokio::test]
async fn read_only_settings_and_dashboard_labels_are_not_dimmed() {
    let (mut app, _dir) = test_app(Lang::Zh).await;
    app.ui_state.page = Page::Settings;
    let backend = TestBackend::new(100, 40);
    let mut terminal = Terminal::new(backend).unwrap();
    terminal.draw(|frame| render(frame, &app.view())).unwrap();
    let cells = terminal.backend().buffer().content.clone();
    let rows: Vec<&[ratatui::buffer::Cell]> = cells.chunks(100).collect();
    let port_row = rows
        .iter()
        .find(|row| {
            row.iter()
                .map(|cell| cell.symbol())
                .collect::<String>()
                .chars()
                .filter(|ch| !ch.is_whitespace())
                .collect::<String>()
                .contains("端口")
        })
        .expect("port row");
    let port_label = port_row
        .iter()
        .find(|cell| cell.symbol() == "端")
        .expect("port label");
    assert_eq!(port_label.fg, Color::Reset);

    app.ui_state.page = Page::Dashboard;
    terminal.draw(|frame| render(frame, &app.view())).unwrap();
    let cells = terminal.backend().buffer().content.clone();
    let rows: Vec<&[ratatui::buffer::Cell]> = cells.chunks(100).collect();
    let listen_row = rows
        .iter()
        .find(|row| {
            row.iter()
                .map(|cell| cell.symbol())
                .collect::<String>()
                .chars()
                .filter(|ch| !ch.is_whitespace())
                .collect::<String>()
                .contains("监听")
        })
        .expect("listen row");
    let listen_label = listen_row
        .iter()
        .find(|cell| cell.symbol() == "监")
        .expect("listen label");
    assert_eq!(listen_label.fg, Color::Reset);
}

#[tokio::test]
async fn footer_hides_list_navigation_hints() {
    let (app, _dir) = test_app(Lang::Zh).await;
    let content = rendered(&app, 30);
    let last_line: String = content.chars().skip(100 * 29).collect();
    assert!(!last_line.contains("h/l"), "{last_line}");
    assert!(!last_line.contains("j/k"), "{last_line}");
    let compact: String = last_line.chars().filter(|ch| !ch.is_whitespace()).collect();
    assert!(compact.contains("q退出"), "{last_line}");
}

#[tokio::test]
async fn restart_footer_spinner_advances_with_the_tick() {
    let (mut app, _dir) = test_app(Lang::En).await;
    app.set_restart_in_progress_for_test(true);
    let view = app.view();
    let first = footer_text(&view, 0);
    let second = footer_text(&view, 1);
    assert!(first.contains(spinner_frame(0)), "{first}");
    assert!(second.contains(spinner_frame(1)), "{second}");
    assert_ne!(first, second);
}

#[tokio::test]
async fn starting_status_shows_a_spinner() {
    let (mut app, _dir) = test_app(Lang::En).await;
    app.proxy_runtime.status = ProxyStatus::Starting;
    let content = rendered(&app, 30);
    let header: String = content.chars().take(100 * 4).collect();
    assert!(header.contains(spinner_frame(0)), "{header}");
    assert!(header.contains("Starting"), "{header}");
    assert!(!header.contains('◉'), "{header}");
}
