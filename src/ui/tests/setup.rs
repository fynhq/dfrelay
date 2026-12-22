use super::*;

#[test]
fn setup_labels_pad_to_the_configured_width() {
    for label in ["本机 IP", "包含关键词", "Local IP", "Include keywords"] {
        let line = setup_lines(label, "value".to_string(), 16, 40)
            .into_iter()
            .next()
            .expect("line");
        assert_eq!(
            UnicodeWidthStr::width(line.spans[0].content.as_ref()),
            16,
            "{label}"
        );
    }
}

#[tokio::test]
async fn setup_wrapped_values_stay_aligned_with_the_value_column() {
    let (mut app, _dir) = test_app(Lang::En).await;
    app.ui_state.overlay = Some(Overlay::Setup { selected: 0 });
    app.binary_state.binary_installed = true;
    app.binary_state.binary_version = Some("1.14.4".to_string());
    app.paths.bin_dir = std::path::PathBuf::from(format!("/tmp/{}", "a".repeat(100)));
    let view = app.view();
    let rows = rendered_rows(&view, 60, 30);
    let current = rows
        .iter()
        .find(|row| row.concat().contains("Current version"))
        .expect("current version row");
    let value_col = current
        .windows(7)
        .position(|cells| cells.concat() == "v1.14.4")
        .expect("version value column");
    let path_row = rows
        .iter()
        .position(|row| row.concat().contains("sing-box path"))
        .expect("binary path row");
    let continuation = &rows[path_row + 1];
    let continuation_col = continuation
        .iter()
        .position(|cell| !matches!(cell.as_str(), " " | "│"))
        .expect("wrapped path continuation");
    assert_eq!(continuation_col, value_col, "{:?}", continuation.concat());
}

#[tokio::test]
async fn setup_page_shows_versions_status_and_neutral_hint() {
    let (mut app, _dir) = test_app(Lang::Zh).await;
    app.ui_state.overlay = Some(Overlay::Setup { selected: 0 });
    app.binary_state.binary_installed = true;
    app.binary_state.binary_version = Some("1.14.4".to_string());
    let content = rendered(&app, 30);
    let compact: String = content.chars().filter(|c| !c.is_whitespace()).collect();
    assert!(compact.contains("当前版本v1.14.4"), "{compact}");
    assert!(compact.contains("状态已安装"), "{compact}");
    assert!(compact.contains("sing-box日志INFO"), "{compact}");
    assert!(!compact.contains("[RO]"), "{compact}");
    assert!(compact.contains("sing-box路径"), "{compact}");
    assert!(compact.contains("按d下载最新版"), "{compact}");
    assert!(compact.contains("j/k选择"), "{compact}");
    assert!(compact.contains("Enter安装"), "{compact}");
    assert!(compact.contains("b切换"), "{compact}");
    assert!(!compact.contains("自动下载失败"), "{compact}");

    app.binary_state.latest_binary_version = Some("1.15.0".to_string());
    app.binary_state.previous_binary_available = true;
    app.binary_state.previous_binary_version = Some("1.14.0".to_string());
    let content = rendered(&app, 30);
    let compact: String = content.chars().filter(|c| !c.is_whitespace()).collect();
    assert!(compact.contains("最新版本v1.15.0"), "{compact}");
    assert!(compact.contains("上一版本v1.14.0"), "{compact}");
    assert!(compact.contains("状态可升级"), "{compact}");

    app.ui_state.confirm = ConfirmAction::Rollback;
    let content = rendered(&app, 30);
    let last_line: String = content.chars().skip(100 * 29).collect();
    let compact: String = last_line.chars().filter(|c| !c.is_whitespace()).collect();
    assert!(compact.contains("再按b切换版本"), "{last_line}");

    app.ui_state.confirm = ConfirmAction::None;
    app.binary_state.setup.rollback_in_flight = true;
    let content = rendered(&app, 30);
    let compact: String = content.chars().filter(|c| !c.is_whitespace()).collect();
    assert!(compact.contains("正在切换sing-box"), "{compact}");
}

#[tokio::test]
async fn english_settings_and_setup_hints_fit_at_eighty_columns() {
    let (mut app, _dir) = test_app(Lang::En).await;
    app.ui_state.page = Page::Settings;
    let content = rendered_with_width(&app, 80, 24);
    let compact: String = content.chars().filter(|c| !c.is_whitespace()).collect();
    assert!(compact.contains("j/kselect"), "{compact}");
    assert!(compact.contains("Enteraction"), "{compact}");

    app.ui_state.overlay = Some(Overlay::Setup { selected: 0 });
    app.binary_state.binary_installed = true;
    app.binary_state.binary_version = Some("1.14.4".to_string());
    let content = rendered_with_width(&app, 80, 24);
    let compact: String = content.chars().filter(|c| !c.is_whitespace()).collect();
    assert!(compact.contains("sing-boxlogINFO"), "{compact}");
    assert!(!compact.contains("[RO]"), "{compact}");
    assert!(compact.contains("sing-boxpath"), "{compact}");
    assert!(compact.contains("j/kselect"), "{compact}");
    assert!(compact.contains("Enterinstall"), "{compact}");
    assert!(compact.contains("bprev"), "{compact}");
    assert!(!compact.contains("dupdate"), "{compact}");
    assert!(!compact.contains("Escback"), "{compact}");
}

#[tokio::test]
async fn setup_fits_key_hints_at_eighty_columns() {
    let (mut app, _dir) = test_app(Lang::Zh).await;
    app.ui_state.overlay = Some(Overlay::Setup { selected: 0 });
    app.binary_state.binary_installed = true;
    app.binary_state.binary_version = Some("1.14.4".to_string());
    app.binary_state.latest_binary_version = Some("1.15.0".to_string());
    app.binary_state.previous_binary_available = true;
    app.binary_state.previous_binary_version = Some("1.14.0".to_string());
    let content = rendered_with_width(&app, 80, 24);
    let compact: String = content.chars().filter(|c| !c.is_whitespace()).collect();
    assert!(compact.contains("sing-box日志"), "{compact}");
    assert!(compact.contains("sing-box路径"), "{compact}");
    assert!(compact.contains("j/k选择"), "{compact}");
    assert!(compact.contains("Enter安装"), "{compact}");
    assert!(compact.contains("b切换"), "{compact}");
    assert_eq!(compact.matches("Enter安装").count(), 1, "{compact}");
}

#[tokio::test]
async fn setup_shows_binary_verification_state() {
    let (mut app, _dir) = test_app(Lang::Zh).await;
    app.ui_state.overlay = Some(Overlay::Setup { selected: 0 });
    app.binary_state.binary_installed = true;
    app.binary_state.binary_version = Some("1.14.4".to_string());
    app.binary_state.binary_verified = Some(false);
    let content: String = rendered(&app, 30)
        .chars()
        .filter(|c| !c.is_whitespace())
        .collect();
    assert!(content.contains("校验未校验"), "{content}");

    app.binary_state.binary_verified = Some(true);
    let content: String = rendered(&app, 30)
        .chars()
        .filter(|c| !c.is_whitespace())
        .collect();
    assert!(content.contains("校验已校验"), "{content}");
}

#[tokio::test]
async fn setup_hides_current_version_when_not_installed() {
    let (mut app, _dir) = test_app(Lang::Zh).await;
    app.ui_state.overlay = Some(Overlay::Setup { selected: 0 });
    app.binary_state.binary_installed = false;
    app.binary_state.latest_binary_version = Some("1.15.0".to_string());
    let content = rendered(&app, 30);
    let compact: String = content.chars().filter(|c| !c.is_whitespace()).collect();
    assert!(!compact.contains("当前版本"), "{compact}");
    assert!(!compact.contains("上一版本"), "{compact}");
    assert!(compact.contains("最新版本v1.15.0"), "{compact}");
    assert_eq!(compact.matches("未安装").count(), 1, "{compact}");
    assert!(!compact.contains("[RO]"), "{compact}");
}

#[tokio::test]
async fn setup_keeps_two_spaces_between_english_labels_and_values() {
    let (mut app, _dir) = test_app(Lang::En).await;
    app.ui_state.overlay = Some(Overlay::Setup { selected: 0 });
    app.binary_state.binary_installed = true;
    app.binary_state.binary_version = Some("1.14.4".to_string());
    app.binary_state.previous_binary_available = true;
    app.binary_state.previous_binary_version = Some("1.14.0".to_string());
    let content = rendered(&app, 30);
    assert!(content.contains("Previous version  v1.14.0"), "{content}");
}

#[tokio::test]
async fn setup_candidates_use_the_standard_selection_style() {
    let (mut app, _dir) = test_app(Lang::En).await;
    app.ui_state.overlay = Some(Overlay::Setup { selected: 0 });
    app.binary_state.binary_installed = true;
    app.binary_state.binary_version = Some("1.14.4".to_string());
    app.binary_state.setup.candidates = vec![
        crate::singbox::binary::InboxCandidate {
            path: std::path::PathBuf::from("/inbox/cand-a.tar.gz"),
            label: "cand-a.tar.gz".to_string(),
            has_checksum: true,
        },
        crate::singbox::binary::InboxCandidate {
            path: std::path::PathBuf::from("/inbox/cand-b.tar.gz"),
            label: "cand-b.tar.gz".to_string(),
            has_checksum: false,
        },
    ];
    let backend = TestBackend::new(100, 30);
    let mut terminal = Terminal::new(backend).unwrap();
    let view = app.view();
    terminal.draw(|frame| render(frame, &view)).unwrap();
    let cells = terminal.backend().buffer().content.clone();
    let rows: Vec<&[ratatui::buffer::Cell]> = cells.chunks(100).collect();

    let selected_row = rows
        .iter()
        .find(|row| row.iter().any(|cell| cell.symbol() == "▸"))
        .expect("selected candidate row");
    let marker = selected_row
        .iter()
        .position(|cell| cell.symbol() == "▸")
        .expect("selection marker");
    assert_eq!(marker, 8);
    assert_eq!(selected_row[marker].fg, Color::Black);
    assert_eq!(selected_row[marker].bg, Color::Cyan);
    assert_eq!(
        selected_row
            .iter()
            .filter(|cell| cell.bg == Color::Cyan)
            .count(),
        84
    );

    let unselected_row = rows
        .iter()
        .find(|row| row.iter().any(|cell| cell.symbol() == "!"))
        .expect("unchecked candidate row");
    let bang = unselected_row
        .iter()
        .position(|cell| cell.symbol() == "!")
        .expect("warning marker");
    assert_eq!(unselected_row[bang].fg, Color::Yellow);
}

#[tokio::test]
async fn setup_unverified_install_confirmation_is_in_the_footer() {
    let (mut app, _dir) = test_app(Lang::Zh).await;
    app.ui_state.overlay = Some(Overlay::Setup { selected: 0 });
    app.binary_state.setup.pending_install = Some(std::path::PathBuf::from("/inbox/raw"));
    let content = rendered(&app, 30);
    let last_line: String = content.chars().skip(100 * 29).collect();
    let compact: String = last_line.chars().filter(|c| !c.is_whitespace()).collect();
    assert!(compact.contains("再按Enter安装未校验文件"), "{last_line}");
    assert!(compact.contains("Esc取消"), "{last_line}");
}

#[tokio::test]
async fn setup_shows_installing_status() {
    let (mut app, _dir) = test_app(Lang::Zh).await;
    app.ui_state.overlay = Some(Overlay::Setup { selected: 0 });
    app.binary_state.setup.installing = true;
    let content = rendered(&app, 30);
    let compact: String = content.chars().filter(|c| !c.is_whitespace()).collect();
    assert!(compact.contains("正在安装sing-box"), "{compact}");
    assert!(!compact.contains("按d下载最新版"), "{compact}");
}

#[tokio::test]
async fn setup_title_hints_fit_at_sixty_columns_in_both_languages() {
    for (lang, hints) in [
        (Lang::Zh, "j/k选择Enter安装b切换"),
        (Lang::En, "j/kselectEnterinstallbprev"),
    ] {
        let (mut app, _dir) = test_app(lang).await;
        app.ui_state.overlay = Some(Overlay::Setup { selected: 0 });
        app.binary_state.binary_installed = true;
        app.binary_state.binary_version = Some("1.14.4".to_string());
        let content = rendered_with_width(&app, 60, 24);
        let compact: String = content.chars().filter(|c| !c.is_whitespace()).collect();
        assert!(compact.contains(hints), "{lang:?}: {compact}");
    }
}

#[tokio::test]
async fn setup_download_status_is_not_duplicated() {
    let (mut app, _dir) = test_app(Lang::Zh).await;
    app.ui_state.overlay = Some(Overlay::Setup { selected: 0 });
    app.binary_state.setup.downloading = true;
    app.binary_state.setup.message = None;
    let content = rendered(&app, 30);
    let compact: String = content.chars().filter(|c| !c.is_whitespace()).collect();
    assert_eq!(compact.matches("正在下载sing-box").count(), 1, "{compact}");
    assert!(compact.contains('█'), "{compact}");
    assert!(compact.contains('░'), "{compact}");
}

#[tokio::test]
async fn settings_shows_singbox_info_status() {
    let (mut app, _dir) = test_app(Lang::Zh).await;
    app.ui_state.page = Page::Settings;
    app.ui_state.selected = settings_items(app.config.allow_lan)
        .iter()
        .position(|item| *item == SettingsItem::BinaryInfo)
        .unwrap();
    let content = rendered(&app, 30);
    let compact: String = content.chars().filter(|c| !c.is_whitespace()).collect();
    assert!(compact.contains("sing-box信息"), "{compact}");
    assert!(compact.contains("未安装"), "{compact}");

    app.binary_state.binary_installed = true;
    app.binary_state.binary_version = Some("1.14.4".to_string());
    let content = rendered(&app, 30);
    let compact: String = content.chars().filter(|c| !c.is_whitespace()).collect();
    assert!(compact.contains("已安装"), "{compact}");

    app.binary_state.latest_binary_version = Some("1.15.0".to_string());
    let content = rendered(&app, 30);
    let compact: String = content.chars().filter(|c| !c.is_whitespace()).collect();
    assert!(compact.contains("可升级"), "{compact}");
}

#[tokio::test]
async fn setup_scrolls_the_selected_candidate_into_view() {
    let (mut app, _dir) = test_app(Lang::En).await;
    app.ui_state.overlay = Some(Overlay::Setup { selected: 0 });
    app.binary_state.setup.candidates = (0..30)
        .map(|index| crate::singbox::binary::InboxCandidate {
            path: std::path::PathBuf::from(format!("/inbox/cand-{index}")),
            label: format!("cand-{index:02}"),
            has_checksum: true,
        })
        .collect();
    app.ui_state.overlay = Some(Overlay::Setup { selected: 29 });
    let content = rendered(&app, 30);
    assert!(content.contains("cand-29"), "{content}");
}

#[tokio::test]
async fn setup_wrapped_message_keeps_the_last_candidate_visible_at_sixty_columns() {
    let (mut app, _dir) = test_app(Lang::En).await;
    app.binary_state.setup.message = Some(format!("install failed: {}", "detail ".repeat(80)));
    app.binary_state.setup.candidates = (0..30)
        .map(|index| crate::singbox::binary::InboxCandidate {
            path: std::path::PathBuf::from(format!("/inbox/cand-{index}")),
            label: format!("cand-{index:02}"),
            has_checksum: true,
        })
        .collect();
    app.ui_state.overlay = Some(Overlay::Setup { selected: 29 });

    let rows = rendered_rows(&app.view(), 60, 20);
    let selected = rows
        .iter()
        .find(|row| row.concat().contains("cand-29"))
        .expect("selected candidate must stay visible after a wrapped message");
    assert!(
        selected.iter().any(|cell| cell.as_str() == "▸"),
        "{:?}",
        selected.concat()
    );
}
