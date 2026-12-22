use super::*;

#[tokio::test]
async fn renders_settings_form_overlay() {
    let (mut app, _dir) = test_app(Lang::Zh).await;
    app.ui_state.page = Page::Settings;
    app.ui_state.overlay = Some(Overlay::Edit(EditForm::Settings(SettingsForm::new(
        &app.config,
    ))));
    let content = rendered(&app, 30);
    let compact: String = content.chars().filter(|c| !c.is_whitespace()).collect();
    assert!(compact.contains("局域网认证"), "{compact}");
    assert!(compact.contains("用户名"), "{compact}");
    assert!(compact.contains("密码"), "{compact}");
    assert!(compact.contains("Tab/↑↓切字段"), "{compact}");
    assert!(compact.contains("←/→光标"), "{compact}");
    assert!(compact.contains("Enter保存"), "{compact}");
    assert!(compact.contains("Esc取消"), "{compact}");
}

#[tokio::test]
async fn overlays_hide_the_page_background_but_keep_the_header() {
    let (mut app, _dir) = test_app(Lang::En).await;
    app.ui_state.page = Page::Settings;
    app.ui_state.overlay = Some(Overlay::Setup { selected: 0 });
    let content = rendered(&app, 30);
    assert!(content.contains("DFRelay"));
    assert!(content.contains("sing-box info"));
    assert!(!content.contains("Language"), "{content}");
}

#[tokio::test]
async fn multi_field_edit_forms_mark_the_active_field_and_dim_inactive_labels() {
    let (mut app, _dir) = test_app(Lang::Zh).await;
    app.ui_state.page = Page::Settings;
    app.ui_state.overlay = Some(Overlay::Edit(EditForm::Settings(SettingsForm::new(
        &app.config,
    ))));
    let backend = TestBackend::new(100, 30);
    let mut terminal = Terminal::new(backend).unwrap();
    let view = app.view();
    terminal.draw(|frame| render(frame, &view)).unwrap();
    let cells = terminal.backend().buffer().content.clone();
    let rows: Vec<&[ratatui::buffer::Cell]> = cells.chunks(100).collect();
    let find_row = |label: &str| {
        rows.iter()
            .find(|row| {
                let text: String = row
                    .iter()
                    .map(|cell| cell.symbol())
                    .filter(|symbol| !symbol.trim().is_empty())
                    .collect();
                text.contains(label)
            })
            .expect("label row")
    };

    let username_row = find_row("用户名");
    let username_label = username_row
        .iter()
        .position(|cell| cell.symbol() == "用")
        .expect("username label");
    assert_eq!(username_row[username_label - 2].symbol(), "▸");
    assert_eq!(username_row[username_label - 2].fg, Color::Cyan);
    assert_eq!(username_row[username_label].fg, Color::Cyan);
    assert!(username_row[username_label]
        .modifier
        .contains(Modifier::BOLD));

    let password_row = find_row("密码");
    let password_label = password_row
        .iter()
        .position(|cell| cell.symbol() == "密")
        .expect("password label");
    assert_eq!(password_row[password_label - 2].symbol(), " ");
    assert_eq!(password_row[password_label].fg, Color::DarkGray);
}

#[tokio::test]
async fn renders_keyword_form_overlay_with_one_field() {
    let (mut app, _dir) = test_app(Lang::Zh).await;
    app.ui_state.page = Page::Settings;
    app.ui_state.overlay = Some(Overlay::Edit(EditForm::Keyword(KeywordForm::from_config(
        &app.config,
        KeywordField::Include,
    ))));
    let content = rendered(&app, 30);
    let compact: String = content.chars().filter(|c| !c.is_whitespace()).collect();
    assert!(compact.contains("节点关键词"), "{compact}");
    assert!(compact.contains("包含关键词"), "{compact}");
    let form = app.keyword_form().unwrap();
    assert_eq!(form.title(app.text()), app.text().settings_keywords_include);
}

#[tokio::test]
async fn renders_subscription_form_overlay() {
    let (mut app, _dir) = test_app(Lang::Zh).await;
    app.ui_state.page = Page::Subscriptions;
    app.ui_state.overlay = Some(Overlay::Edit(EditForm::Subscription(
        SubscriptionForm::new(),
    )));
    let content = rendered(&app, 30);
    let compact: String = content.chars().filter(|c| !c.is_whitespace()).collect();
    assert!(compact.contains("新增订阅"));
    assert!(compact.contains("启用"));
    assert!(compact.contains("[✓]"));
    assert!(!content.contains("[ ]"));

    if let Some(Overlay::Edit(EditForm::Subscription(form))) = &mut app.ui_state.overlay {
        form.enabled = false;
    }
    let content = rendered(&app, 30);
    assert!(content.contains("[ ]"));
    assert!(!content.contains("[✓]"));
}

#[tokio::test]
async fn subscription_form_values_start_at_the_same_column() {
    let (mut app, _dir) = test_app(Lang::Zh).await;
    app.ui_state.page = Page::Subscriptions;
    let mut form = SubscriptionForm::new();
    form.name = LineInput::new("alpha");
    form.url = LineInput::new("https://example.com/sub");
    app.ui_state.overlay = Some(Overlay::Edit(EditForm::Subscription(form)));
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
    let name_row = rows
        .iter()
        .position(|row| find_cell(row, "alpha").is_some())
        .expect("name value");
    let url_row = rows
        .iter()
        .position(|row| find_cell(row, "https://example.com/sub").is_some())
        .expect("url value");
    let enabled_row = rows
        .iter()
        .position(|row| find_cell(row, "[✓]").is_some())
        .expect("enabled value");
    let name_column = find_cell(rows[name_row], "alpha").unwrap();
    assert_eq!(
        name_column,
        find_cell(rows[url_row], "https://example.com/sub").unwrap()
    );
    assert_eq!(name_column, find_cell(rows[enabled_row], "[✓]").unwrap());
}

#[test]
fn long_url_wraps_under_its_value_column() {
    let long_url = format!("https://example.com/{}", "a".repeat(120));
    let input = LineInput::new(long_url);
    let lines = input_lines(
        InputField {
            marker: "▸ ",
            label: "URL",
            label_width: 3,
            input: &input,
            focused: true,
            label_style: Style::default(),
        },
        40,
    );
    assert!(lines.len() > 1, "long URL should wrap");
    let indent = lines[1].spans[0].content.as_ref();
    assert!(
        !indent.is_empty() && indent.chars().all(|ch| ch == ' '),
        "continuation line should be indented: {indent:?}"
    );
    assert_eq!(
        UnicodeWidthStr::width(indent),
        UnicodeWidthStr::width("▸ URL: ")
    );
    let all: String = lines
        .iter()
        .flat_map(|line| line.spans.iter())
        .map(|span| span.content.as_ref())
        .collect();
    assert!(all.contains("https://example.com/"));
    assert!(all.matches('▏').count() == 1);
}

#[test]
fn caret_at_an_ascii_wrap_boundary_moves_to_the_next_chunk() {
    let input = LineInput {
        value: "abcdef".to_string(),
        cursor: 3,
    };
    let lines = input_lines(
        InputField {
            marker: "▸ ",
            label: "L",
            label_width: 1,
            input: &input,
            focused: true,
            label_style: Style::default(),
        },
        9,
    );
    assert_eq!(lines.len(), 2);
    assert!(!input_line_text(&lines[0]).contains('▏'));
    assert_eq!(input_line_text(&lines[1]).trim_start(), "▏def");

    let end = LineInput {
        value: "abcdef".to_string(),
        cursor: 6,
    };
    let lines = input_lines(
        InputField {
            marker: "▸ ",
            label: "L",
            label_width: 1,
            input: &end,
            focused: true,
            label_style: Style::default(),
        },
        9,
    );
    assert!(!input_line_text(&lines[0]).contains('▏'));
    assert_eq!(input_line_text(&lines[1]).trim_start(), "def▏");
}

#[test]
fn caret_at_a_cjk_wrap_boundary_moves_to_the_next_chunk() {
    let input = LineInput {
        value: "订阅链接".to_string(),
        cursor: 2,
    };
    let lines = input_lines(
        InputField {
            marker: "▸ ",
            label: "L",
            label_width: 1,
            input: &input,
            focused: true,
            label_style: Style::default(),
        },
        10,
    );
    assert_eq!(lines.len(), 2);
    assert!(!input_line_text(&lines[0]).contains('▏'));
    assert_eq!(input_line_text(&lines[1]).trim_start(), "▏链接");
}

#[tokio::test]
async fn terminal_too_small_uses_the_rendered_minimum() {
    let (mut app, _dir) = test_app(Lang::Zh).await;
    app.ui_state.page = Page::Dashboard;
    let too_small = rendered_with_width(&app, 59, 15);
    assert!(too_small.contains("60"), "{too_small}");
    let minimum = rendered_with_width(&app, 60, 16);
    assert!(!minimum.contains("终端太小"), "{minimum}");
}

#[tokio::test]
async fn small_terminal_renders_main_pages_without_panicking() {
    let (mut app, _dir) = test_app(Lang::Zh).await;
    app.metrics_state.nodes = vec![node("n1", "香港 01")];
    app.metrics_state.node_delays.insert("n1".to_string(), 68);
    app.metrics_state.metrics.connections.push(connection());
    for page in [
        Page::Dashboard,
        Page::Nodes,
        Page::Connections,
        Page::Logs,
        Page::Settings,
    ] {
        app.ui_state.page = page;
        let content = rendered_with_width(&app, 60, 20);
        assert!(!content.is_empty(), "{page:?}");
    }
    app.ui_state.overlay = Some(Overlay::Setup { selected: 0 });
    let content = rendered_with_width(&app, 60, 20);
    assert!(content.contains("DFRelay"), "{content}");
}

#[tokio::test]
async fn renders_log_detail_overlay() {
    let (mut app, _dir) = test_app(Lang::Zh).await;
    app.ui_state.page = Page::Logs;
    app.logger
        .app(LogLevel::Warn, "a long detail message for the popup");
    app.ui_state.selected = 0;
    app.ui_state.overlay = app
        .log_lines()
        .first()
        .cloned()
        .map(|line| Overlay::LogDetail { line, scroll: 0 });
    let content = rendered(&app, 30);
    let compact: String = content.chars().filter(|c| !c.is_whitespace()).collect();
    assert!(compact.contains("日志详情"), "{compact}");
    assert!(
        compact.contains("alongdetailmessageforthepopup"),
        "{compact}"
    );
}

#[tokio::test]
async fn log_detail_scrolls_a_long_message() {
    let (mut app, _dir) = test_app(Lang::Zh).await;
    app.ui_state.page = Page::Dashboard;
    let message = format!("start-marker {} tail-marker", "filler ".repeat(400));
    let line = LogLine {
        timestamp: "2026-11-01 12:00:00.000".to_string(),
        level: LogLevel::Info,
        component: crate::logging::Component::App,
        message,
    };
    app.ui_state.overlay = Some(Overlay::LogDetail { line, scroll: 0 });

    let view = app.view();
    let max = log_detail_max_scroll(&view, 100, 30, Palette::Dark);
    assert!(max > 0, "long messages must be scrollable");
    let top = rendered(&app, 30);
    assert!(top.contains("start-marker"), "{top}");
    assert!(!top.contains("tail-marker"), "{top}");
    let top_compact: String = top.chars().filter(|c| !c.is_whitespace()).collect();
    assert!(top_compact.contains("j/k滚动"), "{top_compact}");

    if let Some(Overlay::LogDetail { scroll, .. }) = app.ui_state.overlay.as_mut() {
        *scroll = max;
    }
    let bottom = rendered(&app, 30);
    assert!(bottom.contains("tail-marker"), "{bottom}");
    assert!(!bottom.contains("start-marker"), "{bottom}");
    let bottom_compact: String = bottom.chars().filter(|c| !c.is_whitespace()).collect();
    assert!(bottom_compact.contains("j/k滚动"), "{bottom_compact}");
}

#[tokio::test]
async fn long_edit_form_feedback_does_not_clip_the_hint() {
    let (mut app, _dir) = test_app(Lang::Zh).await;
    app.ui_state.page = Page::Settings;
    let mut form = KeywordForm::from_config(&app.config, KeywordField::Include);
    form.error = Some("word ".repeat(200));
    app.ui_state.overlay = Some(Overlay::Edit(EditForm::Keyword(form)));
    let content = rendered_with_width(&app, 100, 30);
    let compact: String = content.chars().filter(|c| !c.is_whitespace()).collect();
    assert!(compact.contains("Esc取消"), "{compact}");
}

#[tokio::test]
async fn minimal_terminal_edit_forms_keep_focus_error_and_hint_visible() {
    let (mut app, _dir) = test_app(Lang::En).await;
    app.ui_state.page = Page::Settings;

    let mut subscription = SubscriptionForm::new();
    subscription.name = LineInput::new(format!("name-{}", "n".repeat(400)));
    subscription.url = LineInput::new(format!("https://example.com/{}", "u".repeat(200)));
    subscription.focus = 1;
    subscription.error = Some(format!(
        "subscription error token: {}",
        "invalid ".repeat(40)
    ));
    app.ui_state.overlay = Some(Overlay::Edit(EditForm::Subscription(subscription)));
    assert_minimal_overlay_contains(
        &app,
        &["▏", "subscription error token", "Enter save", "Esc cancel"],
    );
    if let Some(Overlay::Edit(EditForm::Subscription(form))) = app.ui_state.overlay.as_mut() {
        form.focus = 2;
    }
    assert_minimal_overlay_contains(
        &app,
        &["Enabled", "[✓]", "subscription error token", "Esc cancel"],
    );

    let mut keyword = KeywordForm::from_config(&app.config, KeywordField::Include);
    keyword.value = LineInput::new(format!("keyword-{}-tail-marker", "k".repeat(400)));
    keyword.error = Some("keyword error token: cannot apply these keywords".to_string());
    app.ui_state.overlay = Some(Overlay::Edit(EditForm::Keyword(keyword)));
    assert_minimal_overlay_contains(
        &app,
        &[
            "▏",
            "tail-marker",
            "keyword error token",
            "Enter save",
            "Esc cancel",
        ],
    );

    let mut settings = SettingsForm::new(&app.config);
    settings.username = LineInput::new(format!("user-{}", "u".repeat(400)));
    settings.password = LineInput::new(format!("{}secret-tail", "p".repeat(80)));
    settings.active = SettingsField::LanPassword;
    settings.error = Some(format!("settings error token: {}", "failure ".repeat(40)));
    app.ui_state.overlay = Some(Overlay::Edit(EditForm::Settings(settings)));
    assert_minimal_overlay_contains(
        &app,
        &[
            "▏",
            "secret-tail",
            "settings error token",
            "Enter save",
            "Esc cancel",
        ],
    );
}
