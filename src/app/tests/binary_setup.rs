use super::*;

#[tokio::test]
async fn settings_install_entry_opens_setup_popup() {
    let (mut app, _dir) = test_app().await;
    app.ui_state.page = Page::Settings;
    app.ui_state.selected = setting_index(&app, SettingsItem::BinaryInfo);
    app.handle_key(key(KeyCode::Enter));
    assert_eq!(app.ui_state.page, Page::Settings);
    assert!(matches!(
        app.ui_state.overlay,
        Some(Overlay::Setup { selected: 0 })
    ));
    assert_eq!(app.view().tab_page, Page::Settings);

    app.handle_key(key(KeyCode::Esc));
    assert_eq!(app.ui_state.page, Page::Settings);
    assert!(app.ui_state.overlay.is_none());
    assert_eq!(app.view().tab_page, Page::Settings);
}

#[tokio::test]
async fn missing_binary_opens_the_setup_popup_on_startup() {
    let dir = TempDir::new().unwrap();
    let paths = Paths::discover(
        Some(dir.path().join("config.toml")),
        Some(dir.path().join("data")),
    )
    .unwrap();
    paths.ensure().unwrap();
    let logger = Logger::new(&paths.logs_dir, LogLevel::Info, LogLevel::Info).unwrap();
    let app = App::new(Config::default(), paths, logger).await;
    assert_eq!(app.ui_state.page, Page::Dashboard);
    assert!(matches!(
        app.ui_state.overlay,
        Some(Overlay::Setup { selected: 0 })
    ));
}

#[tokio::test]
async fn binary_status_tracks_install_and_upgrade() {
    let (mut app, _dir) = test_app().await;
    assert_eq!(app.view().binary_status, BinaryStatus::NotInstalled);

    app.binary_state.binary_installed = true;
    app.binary_state.binary_version = Some("1.14.4".to_string());
    assert_eq!(app.view().binary_status, BinaryStatus::Installed);

    app.binary_state.latest_binary_version = Some("1.15.0".to_string());
    assert_eq!(app.view().binary_status, BinaryStatus::UpgradeAvailable);

    app.binary_state.latest_binary_version = Some("1.14.4".to_string());
    assert_eq!(app.view().binary_status, BinaryStatus::Installed);

    app.binary_state.latest_binary_version = Some("1.14.4-alpha.13".to_string());
    assert_eq!(app.view().binary_status, BinaryStatus::Installed);

    app.handle_event(AppEvent::UpdateCheckDone(Ok("1.16.0".to_string())))
        .await;
    assert!(!app.binary_state.update_check_in_flight);
    assert_eq!(
        app.binary_state.latest_binary_version.as_deref(),
        Some("1.16.0")
    );
    assert_eq!(app.view().binary_status, BinaryStatus::UpgradeAvailable);

    app.handle_event(AppEvent::UpdateCheckDone(Err("offline".to_string())))
        .await;
    assert!(!app.binary_state.update_check_in_flight);
    assert_eq!(
        app.binary_state.latest_binary_version.as_deref(),
        Some("1.16.0")
    );
}

#[tokio::test]
async fn rollback_requires_previous_binary() {
    let (mut app, _dir) = test_app().await;
    app.ui_state.overlay = Some(Overlay::Setup { selected: 0 });
    app.handle_key(key(KeyCode::Char('b')));
    assert_eq!(
        app.ui_state.message.as_deref(),
        Some(app.text().msg_rollback_unavailable)
    );
    assert!(!matches!(app.ui_state.confirm, ConfirmAction::Rollback));
}

#[tokio::test]
async fn rollback_confirmation_is_consumed_by_other_keys() {
    let (mut app, _dir) = test_app().await;
    app.ui_state.overlay = Some(Overlay::Setup { selected: 0 });
    std::fs::write(app.paths.previous_binary(), b"previous").unwrap();
    app.handle_key(key(KeyCode::Char('b')));
    assert_eq!(app.ui_state.confirm, ConfirmAction::Rollback);
    app.handle_key(key(KeyCode::Char('j')));
    assert_eq!(app.ui_state.confirm, ConfirmAction::None);
}

#[tokio::test]
async fn unverified_install_confirmation_is_cancelled_by_other_keys() {
    let (mut app, _dir) = test_app().await;
    app.ui_state.overlay = Some(Overlay::Setup { selected: 0 });
    app.binary_state.setup.candidates = vec![InboxCandidate {
        path: PathBuf::from("/inbox/raw-sing-box"),
        label: "raw-sing-box".to_string(),
        has_checksum: false,
    }];
    let expected = PathBuf::from("/inbox/raw-sing-box");
    app.handle_key(key(KeyCode::Enter));
    assert_eq!(
        app.binary_state.setup.pending_install.as_ref(),
        Some(&expected)
    );
    assert!(app.binary_state.setup.message.is_none());
    assert!(!app.should_quit);

    app.handle_key(key(KeyCode::Char('j')));
    assert!(app.binary_state.setup.pending_install.is_none());
    assert!(matches!(app.ui_state.overlay, Some(Overlay::Setup { .. })));

    app.handle_key(key(KeyCode::Enter));
    assert!(app.binary_state.setup.pending_install.is_some());
    app.handle_key(key(KeyCode::Char('q')));
    assert!(app.binary_state.setup.pending_install.is_none());
    assert!(!app.should_quit);

    app.handle_key(key(KeyCode::Enter));
    assert!(app.binary_state.setup.pending_install.is_some());
    app.handle_key(key(KeyCode::Esc));
    assert!(app.binary_state.setup.pending_install.is_none());
    assert!(matches!(app.ui_state.overlay, Some(Overlay::Setup { .. })));
}

#[tokio::test]
async fn ctrl_c_clears_unverified_install_confirmation() {
    let (mut app, _dir) = test_app().await;
    app.ui_state.overlay = Some(Overlay::Setup { selected: 0 });
    app.binary_state.setup.pending_install = Some(PathBuf::from("/inbox/raw-sing-box"));
    app.handle_key(KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL));
    assert!(app.binary_state.setup.pending_install.is_none());
    assert!(!app.should_quit);
}

#[tokio::test]
async fn rollback_done_updates_the_current_version() {
    let (mut app, _dir) = test_app().await;
    app.binary_state.binary_installed = true;
    app.binary_state.binary_version = Some("1.15.0".to_string());
    app.binary_state.previous_binary_available = true;
    app.binary_state.previous_binary_version = Some("1.14.4".to_string());
    app.binary_state.setup.rollback_in_flight = true;
    let metadata = BinaryMetadata {
        version: "1.14.4".to_string(),
        source: "test".to_string(),
        sha256: None,
        installed_at: "2026-11-01 00:00:00".to_string(),
        verified: true,
    };
    app.handle_event(AppEvent::RollbackDone(Ok(metadata))).await;
    assert_eq!(app.binary_state.binary_version.as_deref(), Some("1.14.4"));
    assert!(!app.binary_state.setup.rollback_in_flight);
    assert!(app
        .ui_state
        .message
        .as_deref()
        .unwrap_or_default()
        .contains(app.text().msg_binary_switched));
}

#[tokio::test]
async fn auto_start_without_a_binary_opens_the_setup_popup() {
    let (mut app, _dir) = test_app().await;
    app.ui_state.overlay = None;
    app.metrics_state.nodes = vec![tagged_node("A", "n1")];
    app.handle_event(AppEvent::AutoStart).await;
    assert!(matches!(app.ui_state.overlay, Some(Overlay::Setup { .. })));
    assert!(app
        .ui_state
        .last_error
        .as_deref()
        .is_some_and(|error| error.contains(app.text().msg_singbox_missing)));
}

#[tokio::test]
async fn install_success_closes_setup_overlay_on_dashboard() {
    let (mut app, _dir) = test_app().await;
    app.ui_state.page = Page::Dashboard;
    app.ui_state.overlay = Some(Overlay::Setup { selected: 0 });
    app.handle_event(AppEvent::InstallDone(Ok(
        crate::singbox::binary::BinaryMetadata {
            version: "1.14.4".to_string(),
            source: "test".to_string(),
            sha256: None,
            installed_at: "2026-11-17 00:00:00".to_string(),
            verified: true,
        },
    )))
    .await;
    assert!(app.ui_state.overlay.is_none());
}

#[tokio::test]
async fn binary_install_success_clears_previous_error() {
    let (mut app, _dir) = test_app().await;
    app.ui_state.last_error = Some("download failed".to_string());
    app.handle_event(AppEvent::InstallDone(Ok(
        crate::singbox::binary::BinaryMetadata {
            version: "1.14.4".to_string(),
            source: "test".to_string(),
            sha256: Some("abc".to_string()),
            installed_at: "2026-12-17 00:00:00".to_string(),
            verified: true,
        },
    )))
    .await;
    assert!(app.ui_state.last_error.is_none());
    assert_eq!(app.binary_state.binary_sha256.as_deref(), Some("abc"));
}

#[tokio::test]
async fn pending_auto_start_is_retried_by_tick_after_setup_finishes() {
    let (mut app, _dir) = test_app().await;
    app.metrics_state.nodes = vec![tagged_node("A", "n1")];
    app.selection_state.pending_auto_start = true;
    app.binary_state.setup.downloading = true;
    app.on_tick().await;
    assert!(app.selection_state.pending_auto_start);
    assert_eq!(app.proxy_runtime.status, ProxyStatus::Stopped);

    std::fs::write(app.paths.binary(), b"").unwrap();
    app.binary_state.setup.downloading = false;
    app.on_tick().await;
    assert_eq!(app.proxy_runtime.status, ProxyStatus::Starting);
    if let Some(task) = app.proxy_runtime.start_task.take() {
        task.abort();
    }
}
