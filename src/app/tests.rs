#![allow(clippy::field_reassign_with_default)]
use super::health::{http_probe_outcome, probe_failure_outcome, probe_proxy_outcome};
use super::selection_state::PendingSelection;
use super::subscriptions::{
    subscription_apply_reason, PendingRefreshApply, SubscriptionApplyReason, SubscriptionDiff,
};
use super::ui_state::{ConfirmAction, PageCursor};
use super::*;
use crate::config::FALLBACK_TEST_URL;
use crate::i18n::Lang;
use crate::singbox::binary::InboxCandidate;
use crate::singbox::supervisor::test_running_proxy;
use crate::state::{KeywordField, SettingsField, SettingsItem};
use crate::view::{BinaryStatus, View};
use tempfile::TempDir;

async fn test_app() -> (App, TempDir) {
    let dir = TempDir::new().unwrap();
    let paths = Paths::discover(
        Some(dir.path().join("config.toml")),
        Some(dir.path().join("data")),
    )
    .unwrap();
    paths.ensure().unwrap();
    let config = Config::default();
    let logger = Logger::new(&paths.logs_dir, LogLevel::Info, LogLevel::Info).unwrap();
    let mut app = App::new(config, paths, logger).await;
    app.ui_state.overlay = None;
    (app, dir)
}

fn key(code: KeyCode) -> KeyEvent {
    KeyEvent::new(code, KeyModifiers::NONE)
}

fn setting_index(app: &App, item: SettingsItem) -> usize {
    settings_items(app.config.allow_lan)
        .iter()
        .position(|entry| *entry == item)
        .unwrap()
}

fn connection_cursor(app: &App) -> Option<String> {
    match &app.ui_state.page_cursors[Page::Connections.index()] {
        PageCursor::Connection { id, .. } => id.clone(),
        _ => None,
    }
}

async fn attach_client(app: &mut App, id: u64, viewer: bool) -> mpsc::UnboundedReceiver<ServerMsg> {
    let (tx, rx) = crate::ipc::ClientTx::test_channel();
    let (accept, accept_rx) = tokio::sync::oneshot::channel();
    app.handle_event(AppEvent::ClientAttached {
        id,
        viewer,
        tx,
        accept,
        revoked: Arc::new(AtomicBool::new(false)),
    })
    .await;
    assert!(accept_rx.await.expect("client acceptance result"));
    rx
}

fn set_runtime_topology(app: &mut App, tags: &[&str], auto_tags: &[&str]) {
    app.proxy_runtime.topology.tags = tags.iter().map(|tag| (*tag).to_string()).collect();
    app.proxy_runtime.topology.auto_tags = auto_tags.iter().map(|tag| (*tag).to_string()).collect();
    app.proxy_runtime.topology.auto_order =
        auto_tags.iter().map(|tag| (*tag).to_string()).collect();
}

fn set_latest_subscription_nodes(app: &mut App, nodes: Vec<Node>) {
    let config = SubscriptionConfig {
        id: "latest".to_string(),
        name: "latest".to_string(),
        url: "https://example.com/latest".to_string(),
        enabled: true,
    };
    let mut runtime = empty_runtime(config);
    runtime.nodes = nodes;
    app.subscription_state.subscriptions = vec![runtime];
}

fn node(name: &str) -> Node {
    Node::new(
        name.to_string(),
        "test".to_string(),
        "shadowsocks".to_string(),
        "example.com".to_string(),
        443,
        serde_json::json!({
            "type": "shadowsocks", "server": "example.com", "server_port": 443,
            "method": "aes-128-gcm", "password": "secret"
        }),
    )
}

#[tokio::test]
async fn hjkl_navigates_pages_and_lists() {
    let (mut app, _dir) = test_app().await;
    app.metrics_state.nodes = vec![node("one"), node("two"), node("three")];
    app.ui_state.page = Page::Nodes;

    app.handle_key(key(KeyCode::Char('j')));
    assert_eq!(app.ui_state.selected, 1);
    app.handle_key(key(KeyCode::Char('k')));
    assert_eq!(app.ui_state.selected, 0);
    app.handle_key(key(KeyCode::Char('G')));
    assert_eq!(app.ui_state.selected, 2);
    app.handle_key(key(KeyCode::Char('g')));
    assert_eq!(app.ui_state.selected, 0);

    app.handle_key(key(KeyCode::Char('l')));
    assert_eq!(app.ui_state.page, Page::Subscriptions);
    app.handle_key(key(KeyCode::Char('h')));
    assert_eq!(app.ui_state.page, Page::Nodes);
    app.handle_key(key(KeyCode::Right));
    assert_eq!(app.ui_state.page, Page::Subscriptions);
    app.handle_key(key(KeyCode::Left));
    assert_eq!(app.ui_state.page, Page::Nodes);
}

#[tokio::test]
async fn home_and_end_jump_like_g_and_big_g() {
    let (mut app, _dir) = test_app().await;
    app.metrics_state.nodes = vec![node("one"), node("two"), node("three")];
    app.ui_state.page = Page::Nodes;
    app.handle_key(key(KeyCode::End));
    assert_eq!(app.ui_state.selected, 2);
    app.handle_key(key(KeyCode::Home));
    assert_eq!(app.ui_state.selected, 0);

    app.ui_state.page = Page::Dashboard;
    app.ui_state.dashboard_max_scroll = 4;
    app.handle_key(key(KeyCode::End));
    assert_eq!(app.ui_state.dashboard_scroll, 4);
    app.handle_key(key(KeyCode::Home));
    assert_eq!(app.ui_state.dashboard_scroll, 0);

    app.ui_state.page = Page::Help;
    app.ui_state.help_max_scroll = 3;
    app.handle_key(key(KeyCode::End));
    assert_eq!(app.ui_state.help_scroll, 3);
    app.handle_key(key(KeyCode::Home));
    assert_eq!(app.ui_state.help_scroll, 0);
}

#[tokio::test]
async fn confirmation_keys_only_cancel() {
    let (mut app, _dir) = test_app().await;
    app.metrics_state.nodes = vec![node("one"), node("two")];
    app.ui_state.page = Page::Nodes;
    app.ui_state.selected = 0;

    app.proxy_runtime.status = ProxyStatus::Running;
    app.handle_key(key(KeyCode::Char('R')));
    assert_eq!(app.ui_state.confirm, ConfirmAction::Restart);
    app.handle_key(key(KeyCode::Char('j')));
    assert_eq!(app.ui_state.confirm, ConfirmAction::None);
    assert_eq!(app.ui_state.selected, 0);

    app.ui_state.page = Page::Subscriptions;
    let config = SubscriptionConfig {
        id: "s-1".to_string(),
        name: "test".to_string(),
        url: "https://example.com/sub".to_string(),
        enabled: false,
    };
    app.config.subscriptions.push(config.clone());
    app.subscription_state
        .subscriptions
        .push(empty_runtime(config));
    app.ui_state.selected = 0;
    app.handle_key(key(KeyCode::Char('d')));
    assert!(matches!(
        app.ui_state.confirm,
        ConfirmAction::DeleteSubscription(_)
    ));
    app.handle_key(key(KeyCode::Char('n')));
    assert_eq!(app.ui_state.confirm, ConfirmAction::None);
    assert!(app.ui_state.overlay.is_none());
}

#[tokio::test]
async fn ctrl_c_clears_other_confirmations() {
    let (mut app, _dir) = test_app().await;
    app.ui_state.confirm = ConfirmAction::Restart;
    app.handle_key(KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL));
    assert_eq!(app.ui_state.confirm, ConfirmAction::None);
    assert!(!app.should_quit);

    app.ui_state.confirm = ConfirmAction::DeleteSubscription("s-1".to_string());
    app.handle_key(KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL));
    assert_eq!(app.ui_state.confirm, ConfirmAction::None);
    assert!(!app.should_quit);
}

#[tokio::test]
async fn start_stop_reports_busy_state() {
    let (mut app, _dir) = test_app().await;
    app.proxy_runtime.status = ProxyStatus::Starting;
    app.handle_key(key(KeyCode::Char('s')));
    assert_eq!(
        app.ui_state.message.as_deref(),
        Some(app.text().msg_proxy_busy)
    );
}

#[tokio::test]
async fn dashboard_enter_opens_logs_only_when_an_error_is_shown() {
    let (mut app, _dir) = test_app().await;
    app.ui_state.page = Page::Dashboard;
    app.handle_key(key(KeyCode::Enter));
    assert_eq!(app.ui_state.page, Page::Dashboard);

    app.ui_state.last_error = Some("boom".to_string());
    app.handle_key(key(KeyCode::Enter));
    assert_eq!(app.ui_state.page, Page::Logs);
}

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
async fn subscription_refresh_clears_pending_auto_restart() {
    let (mut app, _dir) = test_app().await;
    let config = SubscriptionConfig {
        id: "s-1".to_string(),
        name: "test".to_string(),
        url: "https://example.com/sub".to_string(),
        enabled: true,
    };
    app.config.subscriptions.push(config.clone());
    app.subscription_state
        .subscriptions
        .push(empty_runtime(config.clone()));
    app.subscription_state
        .subscription_refresh_seq
        .insert(config.id.clone(), 7);
    app.subscription_state.pending_restart_subscription = Some(config.id.clone());
    app.handle_event(AppEvent::SubscriptionUpdated {
        seq: 7,
        runtime: empty_runtime(config),
    })
    .await;
    assert!(app
        .subscription_state
        .pending_restart_subscription
        .is_none());
}

#[tokio::test]
async fn pending_start_acknowledges_all_live_clients_and_prunes_detached() {
    let (mut app, _dir) = test_app().await;
    let mut first = attach_client(&mut app, 1, false).await;
    let mut second = attach_client(&mut app, 2, false).await;
    app.metrics_state.nodes.clear();
    app.subscription_state.refreshing_subscriptions = true;

    app.handle_start_request(Some(1));
    app.handle_start_request(Some(2));
    assert_eq!(app.selection_state.pending_start.len(), 2);

    app.handle_event(AppEvent::ClientDetached(1)).await;
    assert_eq!(
        app.selection_state
            .pending_start
            .iter()
            .copied()
            .collect::<Vec<_>>(),
        vec![2]
    );

    app.ack_pending_start(true, "proxy started");
    assert!(matches!(
        second.try_recv(),
        Ok(ServerMsg::Ack { ok: true, .. })
    ));
    assert!(first.try_recv().is_err());
    assert!(app.selection_state.pending_start.is_empty());
}

#[tokio::test]
async fn unexpected_exit_invalidates_old_proxy_generations() {
    let (mut app, _dir) = test_app().await;
    let epoch = app.proxy_runtime.epoch;
    let generation = app
        .selection_state
        .selection_generation
        .load(std::sync::atomic::Ordering::Relaxed);

    assert_eq!(app.invalidate_proxy_generations(), epoch.wrapping_add(1));
    assert_eq!(app.proxy_runtime.epoch, epoch.wrapping_add(1));
    assert_eq!(
        app.selection_state
            .selection_generation
            .load(std::sync::atomic::Ordering::Relaxed),
        generation.wrapping_add(1)
    );
}

#[tokio::test]
async fn unregistered_control_requests_are_ignored() {
    let (mut app, _dir) = test_app().await;
    app.handle_event(AppEvent::ShutdownRequest { client_id: 99 })
        .await;
    assert!(!app.should_quit);
    app.handle_event(AppEvent::StartProxyRequest { client_id: 99 })
        .await;
    assert_eq!(app.proxy_runtime.status, ProxyStatus::Stopped);
}

#[tokio::test]
async fn background_panic_clears_related_in_flight_state() {
    let (mut app, _dir) = test_app().await;
    app.subscription_state.refreshing_subscriptions = true;
    app.health.recovery_refresh_pending = true;
    app.handle_event(AppEvent::BackgroundPanic {
        task: BackgroundTask::SubscriptionRefresh,
        message: "boom".into(),
    })
    .await;
    assert!(!app.subscription_state.refreshing_subscriptions);
    assert!(!app.health.recovery_refresh_pending);

    app.subscription_state.pending_restart_subscription = Some("sub".into());
    app.handle_event(AppEvent::BackgroundPanic {
        task: BackgroundTask::Other,
        message: "boom".into(),
    })
    .await;
    assert!(app
        .subscription_state
        .pending_restart_subscription
        .is_none());
}

#[tokio::test]
async fn restart_in_progress_blocks_keys_except_detach() {
    let (mut app, _dir) = test_app().await;
    app.metrics_state.nodes = vec![node("one"), node("two")];
    app.ui_state.page = Page::Nodes;
    app.ui_state.selected = 0;
    app.set_restart_in_progress_for_test(true);
    let mut rx = attach_client(&mut app, 11, true).await;

    app.handle_key(key(KeyCode::Char('j')));
    assert_eq!(app.ui_state.selected, 0);
    app.handle_key(key(KeyCode::Char('l')));
    assert_eq!(app.ui_state.page, Page::Nodes);
    app.handle_key(key(KeyCode::Char('q')));
    assert!(!app.should_quit);
    assert!(!app.has_viewer());
    assert!(drain_until_detach(&mut rx));
    app.handle_key(key(KeyCode::Char('s')));
    assert_eq!(app.proxy_runtime.status, ProxyStatus::Stopped);
}

#[tokio::test]
async fn connections_enter_copies_the_selected_target() {
    let (mut app, _dir) = test_app().await;
    let mut rx = attach_client(&mut app, 1, true).await;
    app.ui_state.page = Page::Connections;
    app.metrics_state
        .metrics
        .connections
        .push(crate::singbox::clash::ConnectionInfo {
            id: "id1".to_string(),
            host: "example.com".to_string(),
            destination_ip: "203.0.113.5".to_string(),
            destination_port: "443".to_string(),
            network: "tcp".to_string(),
            upload: 1,
            download: 2,
            duration_secs: None,
        });
    app.metrics_state.metrics.total_connections = 1;
    app.remember_cursor();
    app.ui_state.selected = 0;
    app.handle_key(key(KeyCode::Enter));
    assert_eq!(
        app.ui_state.message.as_deref(),
        Some(app.text().settings_copied)
    );
    let mut copied = None;
    while let Ok(message) = rx.try_recv() {
        if let ServerMsg::Copy { text } = message {
            copied = Some(text);
        }
    }
    assert_eq!(copied.as_deref(), Some("example.com:443"));
}

#[tokio::test]
async fn setup_copies_the_binary_path() {
    let (mut app, _dir) = test_app().await;
    let mut rx = attach_client(&mut app, 1, true).await;
    app.ui_state.overlay = Some(Overlay::Setup { selected: 0 });
    let expected = app.paths.binary().display().to_string();
    app.handle_key(key(KeyCode::Char('p')));
    assert_eq!(
        app.ui_state.message.as_deref(),
        Some(app.text().settings_copied)
    );
    let mut copied = None;
    while let Ok(message) = rx.try_recv() {
        if let ServerMsg::Copy { text } = message {
            copied = Some(text);
        }
    }
    assert_eq!(copied.as_deref(), Some(expected.as_str()));
}

#[tokio::test]
async fn logs_follow_tail_until_scrolled() {
    let (mut app, _dir) = test_app().await;
    for index in 0..20 {
        app.logger.app(LogLevel::Info, format!("line {index}"));
    }
    app.ui_state.page = Page::Logs;
    app.ui_state.log_follow = true;
    app.ui_state.selected = app.max_selection().saturating_sub(1);
    assert_eq!(app.ui_state.selected, 19);

    app.handle_key(key(KeyCode::Char('k')));
    assert!(!app.ui_state.log_follow);
    assert_eq!(app.ui_state.selected, 18);
    app.handle_key(key(KeyCode::Char('j')));
    assert!(app.ui_state.log_follow);
    assert_eq!(app.ui_state.selected, 19);
    app.handle_key(key(KeyCode::Char('k')));
    assert!(!app.ui_state.log_follow);
    assert_eq!(app.ui_state.selected, 18);
    app.handle_key(key(KeyCode::Char('G')));
    assert!(app.ui_state.log_follow);
    assert_eq!(app.ui_state.selected, 19);
    app.handle_key(key(KeyCode::Char('f')));
    assert!(!app.ui_state.log_follow);
}

#[tokio::test]
async fn logs_source_cycles_and_filters_lines() {
    let (mut app, _dir) = test_app().await;
    app.logger.app(LogLevel::Info, "app line");
    app.logger.singbox(LogLevel::Info, "sing-box line");
    app.ui_state.page = Page::Logs;
    app.ui_state.log_follow = true;
    app.ui_state.selected = app.max_selection().saturating_sub(1);

    assert_eq!(app.ui_state.log_source, LogSource::All);
    assert_eq!(app.log_lines().len(), 2);

    app.handle_key(key(KeyCode::Char('x')));
    assert_eq!(app.ui_state.log_source, LogSource::App);
    assert_eq!(
        app.ui_state.message.as_deref(),
        Some(format!("{}: app", app.text().logs_source).as_str())
    );
    assert_eq!(app.log_lines().len(), 1);
    assert_eq!(app.log_lines()[0].message, "app line");
    assert_eq!(app.ui_state.selected, 0);

    app.handle_key(key(KeyCode::Char('x')));
    assert_eq!(app.ui_state.log_source, LogSource::Singbox);
    assert_eq!(app.log_lines().len(), 1);
    assert_eq!(app.log_lines()[0].message, "sing-box line");

    app.handle_key(key(KeyCode::Char('x')));
    assert_eq!(app.ui_state.log_source, LogSource::All);
    assert_eq!(app.log_lines().len(), 2);
}

#[tokio::test]
async fn nodes_sort_by_auto_candidates_and_latency_then_name() {
    let (mut app, _dir) = test_app().await;
    app.metrics_state.nodes = vec![node("Alpha"), node("Beta"), node("Gamma"), node("Delta")];
    for item in &mut app.metrics_state.nodes {
        item.tag = format!("tag-{}", item.name);
    }
    app.config.keywords_include = vec!["Alpha".to_string(), "Beta".to_string()];
    for item in &app.metrics_state.nodes {
        let delay = match item.name.as_str() {
            "Alpha" => 100,
            "Beta" => 20,
            "Delta" => 50,
            _ => 0,
        };
        if delay > 0 {
            app.metrics_state
                .node_delays
                .insert(item.tag.clone(), delay);
        }
    }
    app.ui_state.page = Page::Nodes;
    app.ui_state.selected = app
        .metrics_state
        .nodes
        .iter()
        .position(|item| item.name == "Delta")
        .unwrap();
    app.sort_nodes_preserving_selection();
    assert_eq!(
        app.metrics_state
            .nodes
            .iter()
            .map(|item| item.name.as_str())
            .collect::<Vec<_>>(),
        vec!["Beta", "Alpha", "Delta", "Gamma"]
    );
    assert_eq!(app.metrics_state.nodes[app.ui_state.selected].name, "Delta");

    app.handle_key(key(KeyCode::Char('n')));
    assert_eq!(
        app.metrics_state
            .nodes
            .iter()
            .map(|item| item.name.as_str())
            .collect::<Vec<_>>(),
        vec!["Alpha", "Beta", "Delta", "Gamma"]
    );
    assert_eq!(app.metrics_state.nodes[app.ui_state.selected].name, "Delta");

    app.handle_key(key(KeyCode::Char('n')));
    assert_eq!(
        app.metrics_state
            .nodes
            .iter()
            .map(|item| item.name.as_str())
            .collect::<Vec<_>>(),
        vec!["Beta", "Alpha", "Delta", "Gamma"]
    );
}

#[tokio::test]
async fn restart_requires_two_presses_and_can_be_cancelled() {
    let (mut app, _dir) = test_app().await;
    app.proxy_runtime.status = ProxyStatus::Running;
    app.handle_key(key(KeyCode::Char('R')));
    assert_eq!(app.ui_state.confirm, ConfirmAction::Restart);
    assert!(app.view().restart_confirm);
    app.handle_key(key(KeyCode::Esc));
    assert_eq!(app.ui_state.confirm, ConfirmAction::None);

    app.proxy_runtime.status = ProxyStatus::Stopped;
    app.handle_key(key(KeyCode::Char('R')));
    assert_eq!(app.ui_state.confirm, ConfirmAction::None);
    assert_eq!(
        app.ui_state.message.as_deref(),
        Some(app.text().msg_proxy_not_running)
    );
}

#[tokio::test]
async fn logs_timestamp_cycles_through_time_date_and_hidden() {
    let (mut app, _dir) = test_app().await;
    app.ui_state.page = Page::Logs;
    assert_eq!(app.ui_state.log_timestamp, LogTimestamp::Time);
    app.handle_key(key(KeyCode::Char('d')));
    assert_eq!(app.ui_state.log_timestamp, LogTimestamp::DateTime);
    app.handle_key(key(KeyCode::Char('d')));
    assert_eq!(app.ui_state.log_timestamp, LogTimestamp::Hidden);
    app.handle_key(key(KeyCode::Char('d')));
    assert_eq!(app.ui_state.log_timestamp, LogTimestamp::Time);
}

#[tokio::test]
async fn modified_shortcuts_are_ignored() {
    let (mut app, _dir) = test_app().await;
    app.ui_state.page = Page::Nodes;
    app.handle_key(KeyEvent::new(KeyCode::Char('l'), KeyModifiers::CONTROL));
    assert_eq!(app.ui_state.page, Page::Nodes);
    app.handle_key(KeyEvent::new(KeyCode::Char('q'), KeyModifiers::ALT));
    assert!(app.ui_state.message.is_none());
}

#[test]
fn listen_addresses_use_the_actual_ipv6_binding() {
    assert_eq!(
        format_listen_addresses("127.0.0.1", 12000, true),
        "127.0.0.1:12000 + [::1]:12000"
    );
    assert_eq!(
        format_listen_addresses("0.0.0.0", 12000, false),
        "0.0.0.0:12000"
    );
}

#[tokio::test]
async fn stale_subscription_refresh_results_are_ignored() {
    let (mut app, _dir) = test_app().await;
    let config = SubscriptionConfig {
        id: "sub".to_string(),
        name: "sub".to_string(),
        url: "https://example.com/sub".to_string(),
        enabled: true,
    };
    app.config.subscriptions = vec![config.clone()];
    app.subscription_state.subscription_seq = 2;
    app.subscription_state
        .subscription_refresh_seq
        .insert(config.id.clone(), app.subscription_state.subscription_seq);

    let mut stale = empty_runtime(config.clone());
    stale.nodes = vec![node("stale")];
    app.handle_event(AppEvent::SubscriptionUpdated {
        seq: 1,
        runtime: stale,
    })
    .await;
    assert!(app.subscription_state.subscriptions.is_empty());

    let mut fresh = empty_runtime(config);
    fresh.nodes = vec![node("fresh")];
    app.handle_event(AppEvent::SubscriptionUpdated {
        seq: app.subscription_state.subscription_seq,
        runtime: fresh,
    })
    .await;
    assert_eq!(app.subscription_state.subscriptions.len(), 1);
    assert_eq!(app.metrics_state.nodes[0].name, "fresh");
}

#[tokio::test]
async fn language_key_opens_picker_and_enter_saves_selection() {
    let (mut app, _dir) = test_app().await;
    app.handle_key(key(KeyCode::Char('L')));
    assert!(matches!(
        app.ui_state.overlay,
        Some(Overlay::LanguagePicker { selected: 1 })
    ));
    app.handle_key(key(KeyCode::Char('j')));
    app.handle_key(key(KeyCode::Enter));
    assert_eq!(app.config.language, Lang::Ru);
    assert!(app.ui_state.overlay.is_none());

    app.handle_key(key(KeyCode::Char('L')));
    app.handle_key(key(KeyCode::Esc));
    assert!(app.ui_state.overlay.is_none());
    assert_eq!(app.config.language, Lang::Ru);
}

#[tokio::test]
async fn config_save_failure_keeps_the_in_memory_config() {
    let (mut app, _dir) = test_app().await;
    let _ = std::fs::remove_file(&app.paths.config_file);
    std::fs::create_dir(&app.paths.config_file).unwrap();
    let language = app.config.language;
    app.ui_state.overlay = Some(Overlay::LanguagePicker { selected: 0 });
    app.apply_language_selection();
    assert_eq!(app.config.language, language);
    assert!(app.ui_state.last_error.is_some());
}

#[tokio::test]
async fn subscription_errors_are_not_cleared_by_another_success() {
    let (mut app, _dir) = test_app().await;
    let config_a = SubscriptionConfig {
        id: "a".to_string(),
        name: "a".to_string(),
        url: "https://example.com/a".to_string(),
        enabled: true,
    };
    let config_b = SubscriptionConfig {
        id: "b".to_string(),
        name: "b".to_string(),
        url: "https://example.com/b".to_string(),
        enabled: true,
    };
    app.config.subscriptions = vec![config_a.clone(), config_b.clone()];
    let mut failed = empty_runtime(config_a);
    failed.error = Some("HTTP 500".to_string());
    app.subscription_state.subscriptions = vec![failed, empty_runtime(config_b.clone())];
    app.refresh_last_error_from_subscriptions();
    assert!(app
        .ui_state
        .last_error
        .as_deref()
        .is_some_and(|error| error.contains("a: HTTP 500")));

    let seq = app.next_subscription_seq();
    app.subscription_state
        .subscription_refresh_seq
        .insert(config_b.id.clone(), seq);
    app.handle_event(AppEvent::SubscriptionUpdated {
        seq,
        runtime: empty_runtime(config_b),
    })
    .await;
    assert!(app
        .ui_state
        .last_error
        .as_deref()
        .is_some_and(|error| error.contains("a: HTTP 500")));
}

#[tokio::test]
async fn lan_access_defaults_off_and_toggle_warns() {
    let (mut app, _dir) = test_app().await;
    assert!(!app.config.allow_lan);
    assert!(app.listen_addresses().starts_with("127.0.0.1"));

    app.toggle_allow_lan();
    assert!(app.config.allow_lan);
    assert!(app.listen_addresses().starts_with("0.0.0.0"));
    assert!(app
        .ui_state
        .message
        .as_deref()
        .unwrap_or_default()
        .contains(app.text().settings_lan_warning));

    app.toggle_allow_lan();
    assert!(!app.config.allow_lan);
}

#[tokio::test]
async fn settings_jk_selects_and_enter_toggles_or_edits() {
    let (mut app, _dir) = test_app().await;
    app.ui_state.page = Page::Settings;
    app.ui_state.selected = setting_index(&app, SettingsItem::Language);
    let language = app.config.language;
    app.handle_key(key(KeyCode::Enter));
    assert!(matches!(
        app.ui_state.overlay,
        Some(Overlay::LanguagePicker { .. })
    ));
    app.handle_key(key(KeyCode::Char('j')));
    app.handle_key(key(KeyCode::Enter));
    assert_eq!(app.config.language.index(), language.index() + 1);

    app.ui_state.selected = setting_index(&app, SettingsItem::AllowLan);
    app.handle_key(key(KeyCode::Enter));
    assert!(app.config.allow_lan);

    app.handle_key(key(KeyCode::Char('j')));
    assert_eq!(
        app.ui_state.selected,
        setting_index(&app, SettingsItem::LanAuth)
    );
    app.handle_key(key(KeyCode::Char('k')));
    assert_eq!(
        app.ui_state.selected,
        setting_index(&app, SettingsItem::AllowLan)
    );

    app.ui_state.selected = setting_index(&app, SettingsItem::KeywordsExclude);
    app.handle_key(key(KeyCode::Enter));
    assert_eq!(
        app.keyword_form().map(|form| form.field),
        Some(KeywordField::Exclude)
    );
}

#[tokio::test]
async fn test_url_is_read_only_and_copyable() {
    let (mut app, _dir) = test_app().await;
    let mut rx = attach_client(&mut app, 1, true).await;
    app.ui_state.page = Page::Settings;
    app.ui_state.selected = setting_index(&app, SettingsItem::TestUrl);
    let expected = app.config.test_url.clone();
    app.handle_key(key(KeyCode::Enter));
    assert!(app.settings_form().is_none());
    assert_eq!(
        app.ui_state.message.as_deref(),
        Some(app.text().settings_copied)
    );
    let mut copied = None;
    while let Ok(message) = rx.try_recv() {
        if let ServerMsg::Copy { text } = message {
            copied = Some(text);
        }
    }
    assert_eq!(copied.as_deref(), Some(expected.as_str()));
}

#[tokio::test]
async fn settings_read_only_item_copies_its_value() {
    let (mut app, _dir) = test_app().await;
    let mut rx = attach_client(&mut app, 1, true).await;
    app.ui_state.page = Page::Settings;
    app.ui_state.selected = setting_index(&app, SettingsItem::ConfigPath);
    let expected = app.paths.config_file.display().to_string();
    app.handle_key(key(KeyCode::Enter));
    assert!(app.settings_form().is_none());
    assert_eq!(
        app.ui_state.message.as_deref(),
        Some(app.text().settings_copied)
    );
    let mut copied = None;
    while let Ok(message) = rx.try_recv() {
        if let ServerMsg::Copy { text } = message {
            copied = Some(text);
        }
    }
    assert_eq!(copied.as_deref(), Some(expected.as_str()));
}

#[tokio::test]
async fn port_and_dns_are_read_only_and_copyable() {
    let (mut app, _dir) = test_app().await;
    let mut rx = attach_client(&mut app, 1, true).await;
    app.ui_state.page = Page::Settings;
    for (item, expected) in [
        (SettingsItem::Port, "12000".to_string()),
        (SettingsItem::DnsServers, "1.1.1.1, 8.8.8.8".to_string()),
    ] {
        app.ui_state.selected = setting_index(&app, item);
        app.handle_key(key(KeyCode::Enter));
        assert!(app.settings_form().is_none());
        let mut copied = None;
        while let Ok(message) = rx.try_recv() {
            if let ServerMsg::Copy { text } = message {
                copied = Some(text);
            }
        }
        assert_eq!(copied, Some(expected));
    }
}

#[tokio::test]
async fn lan_auth_is_one_setting_and_persists_both_fields() {
    let (mut app, _dir) = test_app().await;
    app.ui_state.page = Page::Settings;
    let base = settings_items(false).len();
    assert_eq!(settings_items(true).len(), base + 1);
    assert!(!settings_items(false).contains(&SettingsItem::LanAuth));

    app.toggle_allow_lan();
    assert!(app.config.allow_lan);
    assert!(settings_items(true).contains(&SettingsItem::LanAuth));

    app.ui_state.selected = setting_index(&app, SettingsItem::LanAuth);
    app.handle_key(key(KeyCode::Enter));
    let form = app.settings_form().expect("LAN auth form");
    assert_eq!(form.active, SettingsField::LanUsername);
    assert!(form.username.value.is_empty());
    assert!(form.password.value.is_empty());
    assert_eq!(form.title(app.text()), app.text().settings_lan_auth_title);

    if let Some(form) = app.settings_form_mut() {
        form.username = LineInput::new("alice");
    }
    app.handle_key(key(KeyCode::Tab));
    assert_eq!(
        app.settings_form().unwrap().active,
        SettingsField::LanPassword
    );
    if let Some(form) = app.settings_form_mut() {
        form.password = LineInput::new("s3cret");
    }
    app.handle_key(key(KeyCode::Enter));
    assert_eq!(app.config.lan_username, "alice");
    assert_eq!(app.config.lan_password, "s3cret");
    assert_eq!(app.config.lan_auth(), Some(("alice", "s3cret")));

    let (loaded, warnings) = Config::load_or_default(&app.paths.config_file, Lang::Zh);
    assert!(warnings.is_empty(), "{warnings:?}");
    assert_eq!(loaded.lan_auth(), Some(("alice", "s3cret")));

    let view = app.view();
    assert!(view.lan_password_set);
    assert!(view.lan_auth_configured());
    let encoded = serde_json::to_string(&view).unwrap();
    assert!(!encoded.contains("s3cret"));
    assert!(!encoded.contains("\"lan_password\":"));
}

#[tokio::test]
async fn lan_auth_form_keeps_password_visible_and_ignores_ctrl_r() {
    let (mut app, _dir) = test_app().await;
    app.ui_state.page = Page::Settings;
    app.config.allow_lan = true;
    app.config.lan_username = "alice".into();
    app.config.lan_password = "s3cret".into();
    app.ui_state.selected = setting_index(&app, SettingsItem::LanAuth);
    app.handle_key(key(KeyCode::Enter));
    let form = app.settings_form().expect("LAN auth form");
    assert_eq!(form.username.value, "alice");
    assert_eq!(form.password.value, "s3cret");
    app.handle_key(KeyEvent::new(KeyCode::Char('r'), KeyModifiers::CONTROL));
    assert_eq!(app.settings_form().unwrap().password.value, "s3cret");
    assert_eq!(
        app.settings_form().unwrap().active,
        SettingsField::LanUsername
    );
}

#[tokio::test]
async fn singbox_log_level_is_read_only_on_setup() {
    let (mut app, _dir) = test_app().await;
    app.ui_state.overlay = Some(Overlay::Setup { selected: 0 });
    let before = app.config.singbox_log_level;
    app.handle_key(key(KeyCode::Char('v')));
    assert_eq!(app.config.singbox_log_level, before);
    let (loaded, _) = Config::load_or_default(&app.paths.config_file, Lang::Zh);
    assert_eq!(loaded.singbox_log_level, before);
}

#[tokio::test]
async fn q_detaches_viewers_without_stopping_daemon() {
    let (mut app, _dir) = test_app().await;
    let mut rx = attach_client(&mut app, 7, true).await;
    app.handle_key(key(KeyCode::Char('q')));
    assert!(drain_until_detach(&mut rx));
    assert!(!app.should_quit);
    assert!(app.clients.is_empty());
    assert!(!app.has_viewer());

    let mut rx = attach_client(&mut app, 8, true).await;
    app.handle_key(KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL));
    assert!(drain_until_detach(&mut rx));
    assert!(!app.should_quit);
    assert!(app.clients.is_empty());
    assert!(!app.has_viewer());
}

fn drain_until_detach(rx: &mut mpsc::UnboundedReceiver<ServerMsg>) -> bool {
    while let Ok(message) = rx.try_recv() {
        if matches!(message, ServerMsg::Detach) {
            return true;
        }
    }
    false
}

#[tokio::test]
async fn status_request_reports_mode_and_proxy_state() {
    let (mut app, _dir) = test_app().await;
    app.proxy_runtime.status = ProxyStatus::Running;
    app.managed = true;
    app.service = Some(crate::service::ServiceIdentity {
        manager: crate::service::ServiceManager::SystemdUser,
        unit: "dfrelay.service".into(),
        target: None,
        uid: crate::service::current_uid(),
    });
    let mut rx = attach_client(&mut app, 9, false).await;
    app.handle_event(AppEvent::StatusRequest { client_id: 9 })
        .await;
    let Ok(ServerMsg::Status(status)) = rx.try_recv() else {
        panic!("expected status response");
    };
    assert!(status.managed);
    assert_eq!(status.proxy, ProxyStatus::Running);
    assert_eq!(status.pid, std::process::id());
    assert_eq!(
        status.service.as_ref().map(|service| service.unit.as_str()),
        Some("dfrelay.service")
    );
}

#[tokio::test]
async fn restart_backoff_keeps_retrying_at_a_low_frequency() {
    let (mut app, _dir) = test_app().await;
    for _ in 0..MAX_RESTART_ATTEMPTS {
        app.schedule_restart();
        assert!(app.proxy_runtime.restart_at.is_some());
    }
    assert_eq!(app.proxy_runtime.restart_attempts, MAX_RESTART_ATTEMPTS);
    app.schedule_restart();
    assert!(app.proxy_runtime.restart_at.is_some());
    assert!(app.proxy_runtime.restart_attempts > MAX_RESTART_ATTEMPTS);
    assert_eq!(
        app.ui_state.message.as_deref(),
        Some(app.text().msg_restart_degraded)
    );
}

#[tokio::test]
async fn safe_fallback_keeps_the_current_security_settings() {
    let (mut app, _dir) = test_app().await;
    app.config.allow_lan = true;
    app.metrics_state.nodes = vec![tagged_node("old", "n-old")];
    let previous = app.current_start_plan();
    app.proxy_runtime.last_running_plan = Some(previous);
    app.config.allow_lan = false;
    app.metrics_state.nodes = vec![tagged_node("new", "n-new")];
    let desired = app.current_start_plan();

    let fallback = app.safe_fallback_plan(&desired).unwrap();
    assert_eq!(fallback.nodes[0].tag, "n-old");
    assert!(!fallback.config.allow_lan);
    assert_eq!(fallback.binary_identity, desired.binary_identity);
}

#[tokio::test]
async fn failed_startup_lkg_falls_back_to_the_latest_fetched_nodes() {
    let (mut app, _dir) = test_app().await;
    let subscription = SubscriptionConfig {
        id: "s-1".to_string(),
        name: "airport".to_string(),
        url: "https://example.com/sub".to_string(),
        enabled: true,
    };
    app.config.subscriptions.push(subscription.clone());
    let mut latest = empty_runtime(subscription);
    latest.nodes = vec![tagged_node("latest", "n-latest")];
    app.subscription_state.subscriptions = vec![latest];
    app.metrics_state.nodes = vec![tagged_node("lkg", "n-lkg")];
    app.startup_lkg_active = true;
    set_runtime_topology(&mut app, &["n-lkg"], &["n-lkg"]);
    app.note_subscription_apply();
    let pending = app
        .subscription_state
        .pending_refresh_apply
        .as_ref()
        .expect("LKG must be compared with the latest fetched nodes");
    assert_eq!((pending.diff.added, pending.diff.removed), (1, 1));

    assert!(app.promote_latest_cache_after_lkg_failure());
    assert_eq!(app.metrics_state.nodes[0].tag, "n-latest");
    assert!(!app.startup_lkg_active);
    assert!(!app.promote_latest_cache_after_lkg_failure());
}

#[tokio::test]
async fn subscription_anomaly_is_held_until_the_second_result() {
    let (mut app, _dir) = test_app().await;
    let subscription = SubscriptionConfig {
        id: "s-1".to_string(),
        name: "airport".to_string(),
        url: "https://example.com/sub".to_string(),
        enabled: true,
    };
    app.config.subscriptions.push(subscription.clone());
    let mut previous = empty_runtime(subscription.clone());
    previous.nodes = (0..10)
        .map(|index| tagged_node(&format!("old{index}"), &format!("n-old{index}")))
        .collect();
    app.subscription_state.subscriptions = vec![previous];
    let mut candidate = empty_runtime(subscription);
    candidate.nodes = vec![tagged_node("new", "n-new")];

    app.config.subscription_refresh_hours = 1;
    app.subscription_state.last_subscription_refresh =
        Some(Instant::now() - Duration::from_secs(2 * 3600));
    assert!(app.handle_suspicious_subscription_result(std::slice::from_ref(&candidate), true));
    assert!(app.subscription_state.suspect_refresh.is_some());
    assert!(!app.subscription_refresh_due());
    assert!(app.handle_suspicious_subscription_result(std::slice::from_ref(&candidate), false));
    assert!(app.subscription_state.suspect_refresh.is_some());
    assert!(!app.handle_suspicious_subscription_result(std::slice::from_ref(&candidate), true));
    assert!(app.subscription_state.suspect_refresh.is_none());
}

#[tokio::test]
async fn subscription_anomaly_confirmation_requires_the_same_sources() {
    let (mut app, _dir) = test_app().await;
    let config = |id: &str| SubscriptionConfig {
        id: id.to_string(),
        name: id.to_string(),
        url: format!("https://example.com/{id}"),
        enabled: true,
    };
    app.config.subscriptions = vec![config("a"), config("b")];
    let previous = app
        .config
        .subscriptions
        .iter()
        .cloned()
        .map(|config| {
            let mut runtime = empty_runtime(config);
            runtime.nodes = (0..10)
                .map(|index| {
                    tagged_node(
                        &format!("{}-{index}", runtime.config.id),
                        &format!("n-{}-{index}", runtime.config.id),
                    )
                })
                .collect();
            runtime
        })
        .collect::<Vec<_>>();
    app.subscription_state.subscriptions = previous;

    fn candidate(configs: &[SubscriptionConfig], source: &str) -> Vec<SubscriptionRuntime> {
        configs
            .iter()
            .cloned()
            .map(|config| {
                let mut runtime = empty_runtime(config);
                let count = if runtime.config.id == source { 1 } else { 10 };
                runtime.nodes = (0..count)
                    .map(|index| {
                        tagged_node(
                            &format!("{}-{index}", runtime.config.id),
                            &format!("n-{}-{index}", runtime.config.id),
                        )
                    })
                    .collect();
                runtime
            })
            .collect()
    }

    assert!(
        app.handle_suspicious_subscription_result(&candidate(&app.config.subscriptions, "a"), true)
    );
    assert!(
        app.handle_suspicious_subscription_result(&candidate(&app.config.subscriptions, "b"), true)
    );
    assert!(app.subscription_state.suspect_refresh.is_some());
    assert!(!app
        .handle_suspicious_subscription_result(&candidate(&app.config.subscriptions, "b"), true));
    assert!(app.subscription_state.suspect_refresh.is_none());
}

#[tokio::test]
async fn subscription_anomaly_guard_yields_to_a_failed_data_plane() {
    let (mut app, _dir) = test_app().await;
    let subscription = SubscriptionConfig {
        id: "s-1".to_string(),
        name: "airport".to_string(),
        url: "https://example.com/sub".to_string(),
        enabled: true,
    };
    app.config.subscriptions.push(subscription.clone());
    let mut previous = empty_runtime(subscription.clone());
    previous.nodes = (0..10)
        .map(|index| tagged_node(&format!("old{index}"), &format!("n-old{index}")))
        .collect();
    app.subscription_state.subscriptions = vec![previous];
    app.proxy_runtime.status = ProxyStatus::Running;
    app.health.no_node_level = 1;
    let mut candidate = empty_runtime(subscription);
    candidate.nodes = vec![tagged_node("new", "n-new")];

    assert!(!app.handle_suspicious_subscription_result(std::slice::from_ref(&candidate), true));
    assert!(app.subscription_state.suspect_refresh.is_none());
}

#[tokio::test]
async fn emergency_all_requires_a_failed_verified_plan_and_clears_on_a_match() {
    let (mut app, _dir) = test_app().await;
    app.metrics_state.nodes = vec![tagged_node("Japan 1", "n-jp")];
    app.config.keywords_include = vec!["Hong Kong".to_string()];
    app.proxy_runtime.status = ProxyStatus::Failed;
    app.last_good.loaded = true;

    assert!(app.maybe_enable_emergency_all("test"));
    assert!(app.selection_state.emergency_all);
    assert_eq!(app.auto_candidate_tags(), vec!["n-jp".to_string()]);

    app.config.keywords_include = vec!["Japan".to_string()];
    app.clear_emergency_all_if_matched();
    assert!(!app.selection_state.emergency_all);
}

#[tokio::test]
async fn auto_start_uses_emergency_all_after_a_verified_plan_lost_its_candidates() {
    let (mut app, _dir) = test_app().await;
    app.metrics_state.nodes = vec![tagged_node("Japan 1", "n-jp")];
    app.config.keywords_include = vec!["Hong Kong".to_string()];
    app.last_good.loaded = true;

    app.handle_start_request(None);

    assert!(app.selection_state.emergency_all);
    assert!(!app.selection_state.pending_auto_start);
}

#[tokio::test]
async fn subscription_retry_honors_retry_after_and_auth_backoff() {
    let (mut app, _dir) = test_app().await;
    app.config.subscriptions.push(SubscriptionConfig {
        id: "s-1".to_string(),
        name: "test".to_string(),
        url: "https://example.com/sub".to_string(),
        enabled: true,
    });
    let mut runtime = empty_runtime(app.config.subscriptions[0].clone());
    runtime.error = Some("HTTP 429".to_string());
    runtime.error_kind = Some(subscription::SubscriptionErrorKind::RateLimited);
    runtime.retry_after_secs = Some(120 * 60);
    app.subscription_state.subscriptions = vec![runtime.clone()];
    app.schedule_subscription_retry();
    let retry = app
        .subscription_state
        .subscription_refresh_retry_at
        .unwrap()
        .saturating_duration_since(Instant::now());
    assert!(retry >= Duration::from_secs(119 * 60));

    runtime.retry_after_secs = Some(12 * 3600);
    app.subscription_state.subscriptions = vec![runtime.clone()];
    app.schedule_subscription_retry();
    let retry = app
        .subscription_state
        .subscription_refresh_retry_at
        .unwrap()
        .saturating_duration_since(Instant::now());
    assert!(retry >= Duration::from_secs(11 * 3600));

    let mut runtime = empty_runtime(app.config.subscriptions[0].clone());
    runtime.error = Some("HTTP 401".to_string());
    runtime.error_kind = Some(subscription::SubscriptionErrorKind::Auth);
    app.subscription_state.subscriptions = vec![runtime];
    app.subscription_state.subscription_refresh_backoff = Duration::from_secs(5 * 60);
    app.schedule_subscription_retry();
    let retry = app
        .subscription_state
        .subscription_refresh_retry_at
        .unwrap()
        .saturating_duration_since(Instant::now());
    assert!(retry >= Duration::from_secs(59 * 60));
}

#[tokio::test]
async fn system_resume_wakes_retries_and_probes() {
    let (mut app, _dir) = test_app().await;
    app.proxy_runtime.status = ProxyStatus::Failed;
    app.proxy_runtime.restart_at = Some(Instant::now() + Duration::from_secs(3600));
    app.health.pause_until = Some(Instant::now() + Duration::from_secs(3600));
    app.last_wall_tick = jiff::Timestamp::now()
        .checked_sub(jiff::SignedDuration::from_mins(10))
        .unwrap();

    assert!(app.handle_system_resume());
    assert!(app.health.last_probe.is_none());
    assert!(app.health.pause_until.is_none());
    assert!(app
        .proxy_runtime
        .restart_at
        .is_some_and(|at| at <= Instant::now() + Duration::from_secs(1)));
    assert!(!app.handle_system_resume());
}

#[tokio::test]
async fn subscription_form_validates_and_saves_disabled_entry() {
    let (mut app, _dir) = test_app().await;
    app.ui_state.page = Page::Subscriptions;
    app.ui_state.overlay = Some(Overlay::Edit(EditForm::Subscription(
        SubscriptionForm::new(),
    )));
    if let Some(form) = app.subscription_form_mut() {
        form.url = LineInput::new("ftp://example.com/sub");
    }
    app.save_subscription_form();
    assert!(app.config.subscriptions.is_empty());
    assert!(app
        .subscription_form()
        .and_then(|form| form.error.as_ref())
        .is_some());

    if let Some(form) = app.subscription_form_mut() {
        form.url = LineInput::new("https://example.com/sub");
        form.enabled = false;
    }
    app.save_subscription_form();
    assert!(app.subscription_form().is_none());
    assert_eq!(app.config.subscriptions.len(), 1);
    assert!(!app.config.subscriptions[0].enabled);
    assert_eq!(app.subscription_state.subscriptions.len(), 1);
    assert!(app.config.subscriptions[0].name.contains("example.com"));

    let id = app.config.subscriptions[0].id.clone();
    app.delete_subscription(&id);
    assert!(app.config.subscriptions.is_empty());
    assert!(app.subscription_state.subscriptions.is_empty());
}

#[tokio::test]
async fn subscription_form_clears_its_error_when_the_user_edits() {
    let (mut app, _dir) = test_app().await;
    app.ui_state.page = Page::Subscriptions;
    app.ui_state.overlay = Some(Overlay::Edit(EditForm::Subscription(
        SubscriptionForm::new(),
    )));
    if let Some(form) = app.subscription_form_mut() {
        form.url = LineInput::new("ftp://example.com/sub");
    }
    app.save_subscription_form();
    assert!(app.subscription_form().unwrap().error.is_some());

    app.handle_key(key(KeyCode::Char('x')));
    assert!(app.subscription_form().unwrap().error.is_none());
}

#[tokio::test]
async fn subscription_delete_confirmation_is_persistent_and_cancellable() {
    let (mut app, _dir) = test_app().await;
    let config = SubscriptionConfig {
        id: "s-1".to_string(),
        name: "test".to_string(),
        url: "https://example.com/sub".to_string(),
        enabled: false,
    };
    app.config.subscriptions.push(config.clone());
    app.subscription_state
        .subscriptions
        .push(empty_runtime(config));
    app.ui_state.page = Page::Subscriptions;
    app.ui_state.selected = 0;

    app.handle_key(key(KeyCode::Char('d')));
    assert!(matches!(
        app.ui_state.confirm,
        ConfirmAction::DeleteSubscription(_)
    ));
    assert!(app.view().subscription_delete);
    assert!(
        app.ui_state.message.is_none(),
        "confirmations must not use the toast"
    );

    app.ui_state.message = Some("expired toast".to_string());
    app.ui_state.message_at = Some(Instant::now() - TOAST_TTL - Duration::from_secs(1));
    app.on_tick().await;
    assert!(
        matches!(app.ui_state.confirm, ConfirmAction::DeleteSubscription(_)),
        "toast expiry must not cancel the confirmation"
    );

    app.handle_key(key(KeyCode::Char('j')));
    assert_eq!(app.ui_state.confirm, ConfirmAction::None);

    app.handle_key(key(KeyCode::Char('d')));
    app.handle_key(key(KeyCode::Esc));
    assert_eq!(app.ui_state.confirm, ConfirmAction::None);
    assert_eq!(app.config.subscriptions.len(), 1);

    app.handle_key(key(KeyCode::Char('d')));
    assert!(matches!(
        app.ui_state.confirm,
        ConfirmAction::DeleteSubscription(_)
    ));
    app.handle_key(key(KeyCode::Char('d')));
    assert!(app.config.subscriptions.is_empty());
}

#[tokio::test]
async fn node_selection_while_stopped_applies_on_start() {
    let (mut app, _dir) = test_app().await;
    app.metrics_state.nodes = vec![node("香港 01"), node("日本 02")];
    app.ui_state.page = Page::Nodes;
    app.ui_state.selected = 1;

    app.handle_key(key(KeyCode::Enter));
    assert_eq!(
        app.selection_state.preferred_node.as_deref(),
        Some(app.metrics_state.nodes[1].tag.as_str())
    );
    assert_eq!(
        app.selection_state.pending_selection,
        Some(PendingSelection::Node(
            app.metrics_state.nodes[1].tag.clone()
        ))
    );
    assert!(app
        .ui_state
        .message
        .as_deref()
        .unwrap_or_default()
        .contains("日本 02"));

    app.handle_key(key(KeyCode::Char('a')));
    assert!(app.selection_state.preferred_node.is_none());
    assert_eq!(
        app.selection_state.pending_selection,
        Some(PendingSelection::Auto)
    );
}

#[tokio::test]
async fn current_node_falls_back_to_name_when_stopped() {
    let (mut app, _dir) = test_app().await;
    app.metrics_state.nodes = vec![node("香港 01")];
    app.selection_state.preferred_node = Some(app.metrics_state.nodes[0].tag.clone());
    assert_eq!(app.current_node().as_deref(), Some("香港 01"));

    app.selection_state.preferred_node = None;
    assert_eq!(app.current_node().as_deref(), Some(app.text().common_auto));
}

#[tokio::test]
async fn current_node_labels_removed_and_unknown_tags() {
    let (mut app, _dir) = test_app().await;
    app.metrics_state.nodes.clear();
    app.proxy_runtime
        .topology
        .names
        .insert("n-old".to_string(), "香港 01".to_string());
    app.metrics_state.metrics.selection.selected = Some("n-old".to_string());
    assert_eq!(
        app.current_node(),
        Some(format!("香港 01{}", app.text().node_removed_suffix))
    );

    app.metrics_state.metrics.selection.selected = Some("n-missing".to_string());
    assert_eq!(app.current_node().as_deref(), Some(app.text().node_unknown));
}

#[tokio::test]
async fn selection_mode_follows_selector_state_and_pending_node() {
    let (mut app, _dir) = test_app().await;
    assert!(app.selection_mode_auto());

    app.selection_state.preferred_node = Some("n1".to_string());
    assert!(!app.selection_mode_auto());

    app.metrics_state.metrics.selection.selected = Some("auto".to_string());
    assert!(app.selection_mode_auto());

    app.metrics_state.metrics.selection.selected = Some("n2".to_string());
    assert!(!app.selection_mode_auto());
}

#[tokio::test]
async fn keyword_form_saves_each_field_separately() {
    let (mut app, _dir) = test_app().await;
    app.metrics_state.nodes = vec![node("香港 01"), node("日本 02")];
    app.config.keywords_exclude = vec!["过期".to_string()];
    let mut form = KeywordForm::from_config(&app.config, KeywordField::Include);
    form.value = LineInput::new("香港, HK");
    app.ui_state.overlay = Some(Overlay::Edit(EditForm::Keyword(form)));

    app.save_keyword_form();

    assert_eq!(app.config.keywords_include, vec!["香港", "HK"]);
    assert_eq!(app.config.keywords_exclude, vec!["过期"]);
    assert!(app.keyword_form().is_none());
    let message = app.ui_state.message.as_deref().unwrap_or_default();
    assert!(message.contains("1/2"), "{message}");

    let mut form = KeywordForm::from_config(&app.config, KeywordField::Exclude);
    form.value = LineInput::new("过期, 剩余");
    app.ui_state.overlay = Some(Overlay::Edit(EditForm::Keyword(form)));
    app.save_keyword_form();
    assert_eq!(app.config.keywords_include, vec!["香港", "HK"]);
    assert_eq!(app.config.keywords_exclude, vec!["过期", "剩余"]);
}

#[tokio::test]
async fn missing_preferred_node_is_cleared() {
    let (mut app, _dir) = test_app().await;
    app.metrics_state.nodes = vec![node("香港 01")];
    app.proxy_runtime
        .topology
        .names
        .insert("n-missing".to_string(), "旧节点".to_string());
    app.selection_state.preferred_node = Some("n-missing".to_string());
    app.selection_state.pending_selection = Some(PendingSelection::Node("n-missing".to_string()));
    app.sync_preferred_node();
    assert!(app.selection_state.preferred_node.is_none());
    assert!(app.selection_state.pending_selection.is_none());
    assert_eq!(
        app.ui_state.message.as_deref(),
        Some(app.text().msg_preferred_missing)
    );
    app.logger.flush();
    let logs = std::fs::read_to_string(app.logger.current_file()).unwrap();
    assert!(
        logs.contains("manual node removed from subscription: n-missing"),
        "{logs}"
    );
}

#[test]
fn subscription_apply_reason_prefers_idle_then_degraded_then_deadline() {
    let recent = Duration::from_secs(1);
    assert_eq!(
        subscription_apply_reason(true, true, recent),
        Some(SubscriptionApplyReason::Idle)
    );
    assert_eq!(
        subscription_apply_reason(false, true, recent),
        Some(SubscriptionApplyReason::HealthDegraded)
    );
    assert_eq!(
        subscription_apply_reason(
            false,
            false,
            REFRESH_APPLY_MAX_DEFER - Duration::from_secs(1),
        ),
        None
    );
    assert_eq!(
        subscription_apply_reason(false, false, REFRESH_APPLY_MAX_DEFER),
        Some(SubscriptionApplyReason::MaxDefer)
    );
}

#[tokio::test]
async fn invalidating_health_tasks_clears_degraded_timestamp() {
    let (mut app, _dir) = test_app().await;
    app.health.last_failure_at = Some(Instant::now());
    app.health.last_failure_tag = Some("n1".to_string());
    app.invalidate_health_tasks();
    assert!(app.health.last_failure_at.is_none());
    assert!(app.health.last_failure_tag.is_none());
}

#[tokio::test]
async fn subscription_apply_tracks_tag_diff_and_clears_when_unchanged() {
    let (mut app, _dir) = test_app().await;
    app.config.keywords_exclude = vec!["B".to_string()];
    let nodes = vec![tagged_node("A", "n1"), tagged_node("B", "n2")];
    app.metrics_state.nodes = nodes.clone();
    set_latest_subscription_nodes(&mut app, nodes);
    set_runtime_topology(&mut app, &["n1"], &["n1"]);
    app.note_subscription_apply();
    let pending = app
        .subscription_state
        .pending_refresh_apply
        .as_ref()
        .expect("pending diff");
    assert_eq!((pending.diff.added, pending.diff.removed), (1, 0));
    assert!(!pending.diff.auto_changed);

    app.metrics_state.nodes = vec![tagged_node("A", "n1")];
    set_latest_subscription_nodes(&mut app, vec![tagged_node("A", "n1")]);
    app.note_subscription_apply();
    assert!(app.subscription_state.pending_refresh_apply.is_none());
}

#[tokio::test]
async fn auto_candidate_change_triggers_apply_even_when_tags_match() {
    let (mut app, _dir) = test_app().await;
    app.config.keywords_include = vec!["香港".to_string()];
    let nodes = vec![tagged_node("香港 A", "n1"), tagged_node("日本 B", "n2")];
    app.metrics_state.nodes = nodes.clone();
    set_latest_subscription_nodes(&mut app, nodes);
    set_runtime_topology(&mut app, &["n1", "n2"], &["n1", "n2"]);

    app.note_subscription_apply();
    let pending = app
        .subscription_state
        .pending_refresh_apply
        .as_ref()
        .expect("auto candidate diff");
    assert_eq!((pending.diff.added, pending.diff.removed), (0, 0));
    assert!(pending.diff.auto_changed);
}

#[tokio::test]
async fn unchanged_subscription_refresh_skips_the_restart() {
    let (mut app, _dir) = test_app().await;
    app.metrics_state.nodes = vec![tagged_node("A", "n1")];
    set_latest_subscription_nodes(&mut app, vec![tagged_node("A", "n1")]);
    set_runtime_topology(&mut app, &["n1"], &["n1"]);
    app.subscription_state.pending_restart_subscription = Some("s-1".to_string());
    app.restart_after_pending_subscription();
    assert!(app
        .subscription_state
        .pending_restart_subscription
        .is_none());
    assert!(!app.proxy_runtime.restart_phase.in_progress());
}

#[tokio::test]
async fn reconcile_clears_the_pending_apply_after_a_matching_start() {
    let (mut app, _dir) = test_app().await;
    app.metrics_state.nodes = vec![tagged_node("A", "n1")];
    set_latest_subscription_nodes(&mut app, vec![tagged_node("A", "n1")]);
    set_runtime_topology(&mut app, &["n1"], &["n1"]);
    app.subscription_state.pending_refresh_apply = Some(PendingRefreshApply {
        diff: SubscriptionDiff {
            added: 1,
            removed: 0,
            auto_changed: false,
        },
        since: Instant::now(),
        wait_logged: false,
    });
    app.reconcile_subscription_apply_after_start();
    assert!(app.subscription_state.pending_refresh_apply.is_none());
}

#[tokio::test]
async fn pending_apply_is_dropped_when_the_proxy_is_not_running() {
    let (mut app, _dir) = test_app().await;
    app.metrics_state.nodes = vec![tagged_node("A", "n1")];
    set_latest_subscription_nodes(&mut app, vec![tagged_node("A", "n1")]);
    set_runtime_topology(&mut app, &["n1", "n2"], &["n1"]);
    app.note_subscription_apply();
    assert!(app.subscription_state.pending_refresh_apply.is_some());
    app.maybe_apply_subscription_changes();
    assert!(app.subscription_state.pending_refresh_apply.is_none());
}

#[tokio::test]
async fn single_refresh_clears_backoff_only_when_no_errors_remain() {
    let (mut app, _dir) = test_app().await;
    let config = |id: &str| SubscriptionConfig {
        id: id.to_string(),
        name: id.to_string(),
        url: "https://example.com/sub".to_string(),
        enabled: true,
    };
    let mut healthy = empty_runtime(config("a"));
    healthy.error = None;
    let mut failed = empty_runtime(config("b"));
    failed.error = Some("timeout".to_string());
    app.subscription_state.subscriptions = vec![healthy, failed];
    app.subscription_state.subscription_refresh_retry_at = Some(Instant::now());
    app.subscription_state.subscription_refresh_backoff = Duration::from_secs(600);

    app.clear_refresh_retry_if_healthy();
    assert!(app
        .subscription_state
        .subscription_refresh_retry_at
        .is_some());

    app.subscription_state.subscriptions[1].error = None;
    app.clear_refresh_retry_if_healthy();
    assert!(app
        .subscription_state
        .subscription_refresh_retry_at
        .is_none());
    assert_eq!(
        app.subscription_state.subscription_refresh_backoff,
        SUBSCRIPTION_REFRESH_MIN_BACKOFF
    );
}

#[tokio::test]
async fn recompute_nodes_preserves_selection_and_prunes_removed_state() {
    let (mut app, _dir) = test_app().await;
    let subscription = SubscriptionConfig {
        id: "s-1".to_string(),
        name: "test".to_string(),
        url: "https://example.com/sub".to_string(),
        enabled: true,
    };
    let mut runtime = empty_runtime(subscription);
    runtime.nodes = vec![tagged_node("A", "n1"), tagged_node("B", "n2")];
    app.subscription_state.subscriptions = vec![runtime];
    app.metrics_state.nodes = vec![tagged_node("A", "n1"), tagged_node("B", "n2")];
    app.ui_state.page = Page::Nodes;
    app.ui_state.selected = 1;
    app.metrics_state.node_delays.insert("n1".to_string(), 10);
    app.metrics_state.node_delays.insert("n2".to_string(), 20);
    app.health.quality.record_success("n2", 20);

    app.subscription_state.subscriptions[0].nodes = vec![tagged_node("A", "n1")];
    app.recompute_nodes();

    assert_eq!(app.metrics_state.nodes.len(), 1);
    assert_eq!(app.ui_state.selected, 0);
    assert!(!app.metrics_state.node_delays.contains_key("n2"));
    assert_eq!(app.health.quality.score("n2", Some(42)), 42.0);
}

#[tokio::test]
async fn auto_start_without_nodes_reports_and_clears_the_pending_flag() {
    let (mut app, _dir) = test_app().await;
    app.handle_event(AppEvent::AutoStart).await;
    assert!(!app.selection_state.pending_auto_start);
    assert_eq!(
        app.ui_state.last_error.as_deref(),
        Some(app.text().no_nodes)
    );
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
async fn probe_targets_keep_the_primary_and_dedup_the_fallback() {
    let (mut app, _dir) = test_app().await;
    app.config.test_url = FALLBACK_TEST_URL.to_string();
    assert_eq!(app.probe_targets(), vec![FALLBACK_TEST_URL.to_string()]);

    app.config.test_url = "https://example.com/generate_204".to_string();
    assert_eq!(
        app.probe_targets(),
        vec![
            "https://example.com/generate_204".to_string(),
            FALLBACK_TEST_URL.to_string()
        ]
    );
}

#[tokio::test]
async fn switch_budget_pauses_health_failover_and_resets_the_window() {
    let (mut app, _dir) = test_app().await;
    for _ in 0..AUTO_SWITCH_BUDGET {
        app.record_auto_switch();
    }
    assert!(!app.switch_budget_available());
    assert!(app.health.auto_switch_times.is_empty());
    assert!(app.health.pause_until.is_some_and(|at| at > Instant::now()));
}

#[tokio::test]
async fn help_returns_to_the_previous_page() {
    let (mut app, _dir) = test_app().await;
    app.ui_state.page = Page::Logs;

    app.handle_key(key(KeyCode::Char('?')));
    assert_eq!(app.ui_state.page, Page::Help);
    assert_eq!(app.view().tab_page, Page::Logs);
    app.handle_key(key(KeyCode::Esc));
    assert_eq!(app.ui_state.page, Page::Logs);

    app.handle_key(key(KeyCode::Char('?')));
    assert_eq!(app.ui_state.page, Page::Help);
    app.handle_key(key(KeyCode::Char('?')));
    assert_eq!(app.ui_state.page, Page::Logs);
}

#[tokio::test]
async fn help_scrolls_with_jk_and_clamps_at_bottom() {
    let (mut app, _dir) = test_app().await;
    app.ui_state.page = Page::Logs;
    app.handle_key(key(KeyCode::Char('?')));
    app.ui_state.help_max_scroll = 5;

    app.handle_key(key(KeyCode::Char('j')));
    assert_eq!(app.ui_state.help_scroll, 1);
    app.handle_key(key(KeyCode::Down));
    assert_eq!(app.ui_state.help_scroll, 2);
    app.handle_key(key(KeyCode::Char('k')));
    assert_eq!(app.ui_state.help_scroll, 1);
    app.handle_key(key(KeyCode::Char('g')));
    assert_eq!(app.ui_state.help_scroll, 0);
    app.handle_key(key(KeyCode::Char('G')));
    assert_eq!(app.ui_state.help_scroll, 5);
    for _ in 0..10 {
        app.handle_key(key(KeyCode::Char('j')));
    }
    assert_eq!(app.ui_state.help_scroll, 5);
    app.handle_key(key(KeyCode::Char('k')));
    assert_eq!(app.ui_state.help_scroll, 4);

    app.handle_event(AppEvent::HelpViewport(2)).await;
    assert_eq!(app.ui_state.help_scroll, 2);
}

#[test]
fn line_input_moves_cursor_and_edits_at_position() {
    let mut input = LineInput::new("abcd");
    assert_eq!(input.cursor, 4);
    input.left();
    input.left();
    assert_eq!(input.cursor, 2);
    input.insert('X');
    assert_eq!(input.value, "abXcd");
    assert_eq!(input.cursor, 3);
    input.backspace();
    assert_eq!(input.value, "abcd");
    assert_eq!(input.cursor, 2);
    input.delete();
    assert_eq!(input.value, "abd");
    input.home();
    input.delete();
    assert_eq!(input.value, "bd");
    assert_eq!(input.cursor, 0);
    input.end();
    input.insert('尾');
    assert_eq!(input.value, "bd尾");
    assert_eq!(input.cursor, 3);
    input.left();
    input.insert('中');
    assert_eq!(input.value, "bd中尾");
}

#[tokio::test]
async fn enter_opens_log_detail_and_esc_closes_it() {
    let (mut app, _dir) = test_app().await;
    app.logger.app(LogLevel::Info, "a detailed log line");
    app.ui_state.page = Page::Logs;
    app.ui_state.log_follow = true;
    app.ui_state.selected = app.max_selection().saturating_sub(1);

    app.handle_key(key(KeyCode::Enter));
    assert!(app.log_detail().is_some());
    app.handle_key(key(KeyCode::Esc));
    assert!(app.log_detail().is_none());
}

#[tokio::test]
async fn log_detail_scrolls_and_clamps_to_the_viewport() {
    let (mut app, _dir) = test_app().await;
    for index in 0..20 {
        app.logger
            .app(LogLevel::Info, format!("scrolling line {index}"));
    }
    app.ui_state.page = Page::Logs;
    app.ui_state.log_follow = true;
    app.ui_state.selected = app.max_selection().saturating_sub(1);
    app.handle_key(key(KeyCode::Enter));
    assert!(app.log_detail().is_some());

    app.handle_event(AppEvent::LogDetailViewport(5)).await;
    app.handle_key(key(KeyCode::Char('j')));
    assert_eq!(app.log_detail_scroll(), 1);
    app.handle_key(key(KeyCode::Down));
    assert_eq!(app.log_detail_scroll(), 2);
    app.handle_key(key(KeyCode::Char('k')));
    assert_eq!(app.log_detail_scroll(), 1);
    app.handle_key(key(KeyCode::Char('g')));
    assert_eq!(app.log_detail_scroll(), 0);
    app.handle_key(key(KeyCode::Char('G')));
    assert_eq!(app.log_detail_scroll(), 5);
    app.handle_key(key(KeyCode::Char('j')));
    assert_eq!(app.log_detail_scroll(), 5);
    app.handle_key(key(KeyCode::End));
    assert_eq!(app.log_detail_scroll(), 5);
    app.handle_key(key(KeyCode::Char('k')));
    assert_eq!(app.log_detail_scroll(), 4);
    app.handle_event(AppEvent::LogDetailViewport(2)).await;
    assert_eq!(app.log_detail_scroll(), 2);
    app.handle_key(key(KeyCode::Esc));
    assert!(app.log_detail().is_none());
}

#[tokio::test]
async fn toast_expires_after_ttl() {
    let (mut app, _dir) = test_app().await;
    assert_eq!(TOAST_TTL, Duration::from_secs(3));
    app.notify("saved");
    assert!(app.view().toast.is_some());
    app.ui_state.message_at = Some(Instant::now() - TOAST_TTL - Duration::from_secs(1));
    assert!(app.view().toast.is_none());
}

#[tokio::test]
async fn dashboard_scroll_clamps_to_viewport() {
    let (mut app, _dir) = test_app().await;
    app.ui_state.page = Page::Dashboard;
    app.handle_event(AppEvent::DashboardViewport(3)).await;
    for _ in 0..10 {
        app.handle_key(key(KeyCode::Char('j')));
    }
    assert_eq!(app.ui_state.dashboard_scroll, 3);
    app.handle_key(key(KeyCode::Char('k')));
    assert_eq!(app.ui_state.dashboard_scroll, 2);
    app.handle_key(key(KeyCode::Char('g')));
    assert_eq!(app.ui_state.dashboard_scroll, 0);
    app.handle_key(key(KeyCode::Char('G')));
    assert_eq!(app.ui_state.dashboard_scroll, 3);
    app.handle_event(AppEvent::DashboardViewport(1)).await;
    assert_eq!(app.ui_state.dashboard_scroll, 1);
}

#[tokio::test]
async fn view_roundtrips_through_json() {
    let (mut app, _dir) = test_app().await;
    app.ui_state.page = Page::Nodes;
    app.metrics_state.node_delays.insert("n1".to_string(), 42);
    app.metrics_state.delay_testing.insert("n2".to_string());
    let encoded = serde_json::to_string(&app.view()).unwrap();
    let decoded: View = serde_json::from_str(&encoded).unwrap();
    assert_eq!(decoded.page, app.ui_state.page);
    assert_eq!(decoded.config.port, app.config.port);
    assert_eq!(decoded.node_delays.get("n1"), Some(&42));
    assert!(decoded.delay_testing.contains("n2"));
}

#[tokio::test]
async fn view_does_not_expose_secrets_or_unused_config_fields() {
    let (mut app, _dir) = test_app().await;
    app.ui_state.page = Page::Nodes;
    app.config.allow_lan = true;
    app.config.lan_password = "s3cret".to_string();
    app.config.subscriptions = vec![SubscriptionConfig {
        id: "s1".to_string(),
        name: "sub".to_string(),
        url: "https://example.com/path?token=secret".to_string(),
        enabled: true,
    }];
    app.metrics_state.nodes = vec![node("node")];

    let encoded = serde_json::to_string(&app.view()).unwrap();
    assert!(!encoded.contains("s3cret"), "{encoded}");
    assert!(!encoded.contains("token=secret"), "{encoded}");
    assert!(!encoded.contains("\"lan_password\":"), "{encoded}");
    assert!(!encoded.contains("\"password\":\"secret\""), "{encoded}");
    assert!(!encoded.contains("github_mirrors"), "{encoded}");
    assert!(!encoded.contains("proxy_ip_v4_url"), "{encoded}");
}

#[tokio::test]
async fn metrics_node_delays_feed_the_nodes_view() {
    let (mut app, _dir) = test_app().await;
    let mut snapshot = ProxiesSnapshot::default();
    snapshot.node_delays.insert("n1".to_string(), 42);
    let epoch = app.proxy_runtime.epoch;
    app.handle_event(AppEvent::Proxies { epoch, snapshot })
        .await;
    assert_eq!(app.metrics_state.node_delays.get("n1"), Some(&42));
    assert_eq!(app.view().node_delays.get("n1"), Some(&42));
}

#[tokio::test]
async fn new_connection_ids_only_flag_new_traffic() {
    let (mut app, _dir) = test_app().await;
    let connection = |id: &str| crate::singbox::clash::ConnectionInfo {
        id: id.to_string(),
        ..Default::default()
    };
    let epoch = app.proxy_runtime.epoch;
    app.handle_event(AppEvent::Connections {
        epoch,
        snapshot: ConnectionsSnapshot {
            total_connections: 1,
            connections: vec![connection("a")],
            ..Default::default()
        },
    })
    .await;
    assert!(app.health.fast_probe_pending);

    app.health.fast_probe_pending = false;
    app.handle_event(AppEvent::Connections {
        epoch,
        snapshot: ConnectionsSnapshot {
            total_connections: 1,
            connections: vec![connection("a")],
            ..Default::default()
        },
    })
    .await;
    assert!(!app.health.fast_probe_pending);

    app.handle_event(AppEvent::Connections {
        epoch,
        snapshot: ConnectionsSnapshot {
            total_connections: 2,
            connections: vec![connection("a"), connection("b")],
            ..Default::default()
        },
    })
    .await;
    assert!(app.health.fast_probe_pending);
}

#[tokio::test]
async fn connection_ids_beyond_the_cap_do_not_rearm_fast_probes() {
    let (mut app, _dir) = test_app().await;
    let connections: Vec<_> = (0..=MAX_HEALTH_CONNECTION_IDS)
        .map(|id| crate::singbox::clash::ConnectionInfo {
            id: format!("c{id}"),
            ..Default::default()
        })
        .collect();
    let snapshot = ConnectionsSnapshot {
        total_connections: connections.len(),
        connections,
        ..Default::default()
    };
    let epoch = app.proxy_runtime.epoch;

    app.handle_event(AppEvent::Connections {
        epoch,
        snapshot: snapshot.clone(),
    })
    .await;
    assert!(app.health.fast_probe_pending);

    app.health.fast_probe_pending = false;
    app.handle_event(AppEvent::Connections { epoch, snapshot })
        .await;
    assert!(
        !app.health.fast_probe_pending,
        "connections beyond the id cap must not look new on every poll"
    );
}

#[tokio::test]
async fn nodes_view_payload_stays_bounded_at_the_node_cap() {
    let (mut app, _dir) = test_app().await;
    let base = node("node");
    app.metrics_state.nodes = (0..crate::subscription::MAX_TOTAL_NODES)
        .map(|index| {
            let mut item = base.clone();
            item.tag = format!("n-{index:016x}");
            item.name = format!("node {index}");
            item
        })
        .collect();
    app.ui_state.page = Page::Nodes;
    for item in &app.metrics_state.nodes {
        app.metrics_state.node_delays.insert(item.tag.clone(), 42);
    }

    let view = app.view();
    assert_eq!(view.nodes.len(), crate::subscription::MAX_TOTAL_NODES);
    assert_eq!(view.auto_tags.len(), crate::subscription::MAX_TOTAL_NODES);
    let encoded = serde_json::to_vec(&view).unwrap();
    assert!(
        encoded.len() < 1_500_000,
        "Nodes View payload grew to {} bytes; consider windowing the node list",
        encoded.len()
    );
}

#[tokio::test]
async fn selection_storm_warns_once_per_window() {
    let (mut app, _dir) = test_app().await;
    let now = Instant::now();
    for _ in 0..SELECTION_STORM_THRESHOLD {
        app.record_selection_change(now);
    }
    let warnings = |app: &App| {
        app.logger
            .recent(20)
            .iter()
            .filter(|line| line.message.contains("selection storm"))
            .count()
    };
    assert_eq!(warnings(&app), 1);
    app.record_selection_change(now + Duration::from_secs(1));
    assert_eq!(
        warnings(&app),
        1,
        "cooldown must suppress repeated warnings"
    );
    assert_eq!(
        app.stats.selection_changes_total,
        SELECTION_STORM_THRESHOLD as u64 + 1
    );
}

#[tokio::test]
async fn observe_selection_change_counts_only_transitions() {
    let (mut app, _dir) = test_app().await;
    app.health.last_logged_selection = Some((true, Some("n-old".to_string())));
    app.metrics_state.metrics.selection.selected = Some(crate::singbox::tags::AUTO.to_string());
    app.metrics_state.metrics.selection.auto_now = Some("n-new".to_string());

    app.observe_selection_change(Instant::now());
    assert_eq!(app.stats.selection_changes_total, 1);
    assert_eq!(app.stats.selection_change_times.len(), 1);

    app.observe_selection_change(Instant::now());
    assert_eq!(app.stats.selection_changes_total, 1);
}

fn tagged_node(name: &str, tag: &str) -> Node {
    let mut item = node(name);
    item.tag = tag.to_string();
    item
}

fn health_outcome_for(status: u16) -> HealthOutcome {
    health_outcome(&Err(ClashError::Http(status)))
}

#[test]
fn multi_target_probe_only_fails_when_every_target_fails() {
    assert_eq!(probe_failure_outcome(true, false), HealthOutcome::Failed);
    assert_eq!(
        probe_failure_outcome(true, true),
        HealthOutcome::Unavailable
    );
    assert_eq!(
        probe_failure_outcome(false, true),
        HealthOutcome::Unavailable
    );
    assert_eq!(
        probe_failure_outcome(false, false),
        HealthOutcome::Unavailable
    );
}

#[test]
fn health_probe_outcomes_distinguish_node_and_api_errors() {
    assert_eq!(health_outcome(&Ok(120)), HealthOutcome::Healthy(120));
    assert_eq!(health_outcome(&Ok(0)), HealthOutcome::Failed);
    for status in [408, 500, 502, 503, 504] {
        assert_eq!(health_outcome_for(status), HealthOutcome::Failed);
    }
    for status in [400, 401, 404, 429] {
        assert_eq!(health_outcome_for(status), HealthOutcome::Unavailable);
    }
}

#[test]
fn http_probe_treats_any_response_as_healthy_except_proxy_auth() {
    assert_eq!(
        http_probe_outcome(204, Duration::from_millis(120)),
        HealthOutcome::Healthy(120)
    );
    assert_eq!(
        http_probe_outcome(500, Duration::from_millis(80)),
        HealthOutcome::Healthy(80)
    );
    assert_eq!(
        http_probe_outcome(407, Duration::from_millis(10)),
        HealthOutcome::Unavailable
    );
    assert_eq!(
        http_probe_outcome(204, Duration::ZERO),
        HealthOutcome::Healthy(1)
    );
}

#[test]
fn failover_keeps_auto_mode_and_picks_the_best_quality_manual_node() {
    let healthy = vec![
        ("n-fast".to_string(), 40),
        ("n-slow".to_string(), 120),
        ("n-dead".to_string(), 300),
    ];
    let quality = QualityBook::default();
    assert_eq!(
        choose_recovery_target(Some("auto"), &healthy, &quality),
        Some(RecoveryTarget::Auto)
    );
    assert_eq!(
        choose_recovery_target(Some("n-manual"), &healthy, &quality),
        Some(RecoveryTarget::Node("n-fast".to_string()))
    );
    assert_eq!(choose_recovery_target(Some("auto"), &[], &quality), None);
}

#[tokio::test]
async fn health_probe_failures_are_counted_per_selected_node() {
    let (mut app, _dir) = test_app().await;
    app.proxy_runtime.status = ProxyStatus::Running;
    app.metrics_state.nodes = vec![tagged_node("A", "n1"), tagged_node("B", "n2")];
    set_runtime_topology(&mut app, &["n1", "n2"], &[]);
    app.metrics_state.metrics.selection.selected = Some("n1".to_string());

    let generation = app.health.generation;
    for _ in 0..HEALTH_FAILURE_THRESHOLD {
        app.handle_event(AppEvent::HealthProbe {
            generation,
            tag: "n1".to_string(),
            outcome: HealthOutcome::Failed,
        })
        .await;
    }
    assert_eq!(app.health.failures, HEALTH_FAILURE_THRESHOLD);
    assert_eq!(app.health.failure_tag.as_deref(), Some("n1"));
    assert!(app.health.last_failure_at.is_some());
    assert_eq!(app.health.last_failure_tag.as_deref(), Some("n1"));

    app.handle_event(AppEvent::HealthProbe {
        generation,
        tag: "n1".to_string(),
        outcome: HealthOutcome::Healthy(35),
    })
    .await;
    assert_eq!(app.health.failures, 0);
    assert!(app.health.failure_tag.is_none());
    assert_eq!(app.metrics_state.node_delays.get("n1"), Some(&35));

    app.handle_event(AppEvent::HealthProbe {
        generation,
        tag: "n1".to_string(),
        outcome: HealthOutcome::Failed,
    })
    .await;
    assert_eq!(app.health.failures, 1);
    app.metrics_state.metrics.selection.selected = Some("n2".to_string());
    app.handle_event(AppEvent::HealthProbe {
        generation,
        tag: "n1".to_string(),
        outcome: HealthOutcome::Failed,
    })
    .await;
    assert_eq!(app.health.failures, 0);
}

#[tokio::test]
async fn only_new_proxy_connections_keep_health_probing_active() {
    let (mut app, _dir) = test_app().await;
    let snapshot = ConnectionsSnapshot {
        total_connections: 1,
        connections: vec![crate::singbox::clash::ConnectionInfo {
            id: "c1".to_string(),
            ..Default::default()
        }],
        ..Default::default()
    };
    let epoch = app.proxy_runtime.epoch;
    app.handle_event(AppEvent::Connections {
        epoch,
        snapshot: snapshot.clone(),
    })
    .await;
    let first = app.health.last_activity.expect("first connection");

    app.health.last_activity = Some(Instant::now() - Duration::from_secs(10));
    let stale = app.health.last_activity.unwrap();
    app.handle_event(AppEvent::Connections { epoch, snapshot })
        .await;
    assert_eq!(app.health.last_activity, Some(stale));

    let next = ConnectionsSnapshot {
        total_connections: 1,
        connections: vec![crate::singbox::clash::ConnectionInfo {
            id: "c2".to_string(),
            ..Default::default()
        }],
        ..Default::default()
    };
    app.handle_event(AppEvent::Connections {
        epoch,
        snapshot: next,
    })
    .await;
    assert!(app.health.last_activity.expect("new connection") > stale);
    assert!(app.health.last_activity.expect("new connection") >= first);
}

#[test]
fn daemon_panic_exits_with_an_error() {
    assert!(daemon_exit_result(None).is_ok());
    let error = daemon_exit_result(Some("boom")).unwrap_err();
    assert_eq!(error.kind(), std::io::ErrorKind::Other);
    assert!(error.to_string().contains("boom"));
}

#[tokio::test]
async fn metrics_endpoints_have_independent_freshness_and_epochs() {
    let (mut app, _dir) = test_app().await;
    let epoch = app.proxy_runtime.epoch;
    assert!(!app.metrics_api_fresh());
    app.handle_event(AppEvent::Connections {
        epoch,
        snapshot: ConnectionsSnapshot::default(),
    })
    .await;
    assert!(!app.metrics_api_fresh(), "proxies must still be fresh");

    app.handle_event(AppEvent::Proxies {
        epoch: epoch.wrapping_add(1),
        snapshot: ProxiesSnapshot::default(),
    })
    .await;
    assert!(
        !app.metrics_api_fresh(),
        "stale proxy snapshots are ignored"
    );

    app.handle_event(AppEvent::Proxies {
        epoch,
        snapshot: ProxiesSnapshot::default(),
    })
    .await;
    assert!(app.metrics_api_fresh());
}

#[tokio::test]
async fn connections_cursor_follows_id_and_disappears_with_the_connection() {
    let (mut app, _dir) = test_app().await;
    app.ui_state.page = Page::Connections;
    let connection = |id: &str| crate::singbox::clash::ConnectionInfo {
        id: id.to_string(),
        host: format!("{id}.example.com"),
        destination_port: "443".to_string(),
        ..Default::default()
    };
    let epoch = app.proxy_runtime.epoch;
    app.handle_event(AppEvent::Connections {
        epoch,
        snapshot: ConnectionsSnapshot {
            total_connections: 2,
            connections: vec![connection("a"), connection("b")],
            ..Default::default()
        },
    })
    .await;
    app.ui_state.selected = 1;
    app.remember_cursor();

    app.handle_event(AppEvent::Connections {
        epoch,
        snapshot: ConnectionsSnapshot {
            total_connections: 2,
            connections: vec![connection("b"), connection("a")],
            ..Default::default()
        },
    })
    .await;
    assert_eq!(app.ui_state.selected, 0);
    assert_eq!(connection_cursor(&app), Some("b".to_string()));

    app.handle_event(AppEvent::Connections {
        epoch,
        snapshot: ConnectionsSnapshot {
            total_connections: 1,
            connections: vec![connection("a")],
            ..Default::default()
        },
    })
    .await;
    assert_eq!(connection_cursor(&app), None);
    app.ui_state.message = None;
    app.copy_connection_target();
    assert!(app.ui_state.message.is_none());
}

#[tokio::test]
async fn auto_selection_commits_preferred_state_only_after_success() {
    let (mut app, _dir) = test_app().await;
    app.selection_state.preferred_node = Some("manual".to_string());
    let generation = app
        .selection_state
        .selection_generation
        .load(Ordering::Relaxed);
    app.handle_event(AppEvent::AutoSelected { generation })
        .await;
    assert!(app.selection_state.preferred_node.is_none());
    assert_eq!(
        app.health.pending_switch_reason.as_ref().map(|item| item.0),
        Some("manual")
    );
}

#[tokio::test]
async fn selector_updates_are_serialized_and_stale_requests_are_dropped() {
    use std::sync::atomic::AtomicUsize;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    async fn read_body(socket: &mut tokio::net::TcpStream) -> String {
        let mut data = Vec::new();
        let header_end = loop {
            let mut buffer = [0u8; 1024];
            let read = socket.read(&mut buffer).await.unwrap();
            if read == 0 {
                return String::new();
            }
            data.extend_from_slice(&buffer[..read]);
            if let Some(position) = data.windows(4).position(|window| window == b"\r\n\r\n") {
                break position;
            }
        };
        let header = String::from_utf8_lossy(&data[..header_end]).to_ascii_lowercase();
        let content_length = header
            .lines()
            .find_map(|line| line.strip_prefix("content-length:"))
            .and_then(|value| value.trim().parse::<usize>().ok())
            .unwrap_or(0);
        let body_start = header_end + 4;
        while data.len() < body_start + content_length {
            let mut buffer = [0u8; 1024];
            let read = socket.read(&mut buffer).await.unwrap();
            if read == 0 {
                break;
            }
            data.extend_from_slice(&buffer[..read]);
        }
        String::from_utf8_lossy(&data[body_start..body_start + content_length]).to_string()
    }

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let seen = Arc::new(tokio::sync::Mutex::new(Vec::new()));
    let max_in_flight = Arc::new(AtomicUsize::new(0));
    let in_flight = Arc::new(AtomicUsize::new(0));
    let (seen_task, max_task, in_flight_task) =
        (seen.clone(), max_in_flight.clone(), in_flight.clone());
    tokio::spawn(async move {
        loop {
            let Ok((mut socket, _)) = listener.accept().await else {
                break;
            };
            let seen = seen_task.clone();
            let max_in_flight = max_task.clone();
            let in_flight = in_flight_task.clone();
            tokio::spawn(async move {
                let current = in_flight.fetch_add(1, Ordering::Relaxed) + 1;
                max_in_flight.fetch_max(current, Ordering::Relaxed);
                let body = read_body(&mut socket).await;
                if let Ok(value) = serde_json::from_str::<serde_json::Value>(&body) {
                    if let Some(name) = value.get("name").and_then(serde_json::Value::as_str) {
                        seen.lock().await.push(name.to_string());
                    }
                }
                tokio::time::sleep(Duration::from_millis(100)).await;
                in_flight.fetch_sub(1, Ordering::Relaxed);
                let _ = socket
                    .write_all(b"HTTP/1.1 204 No Content\r\nConnection: close\r\n\r\n")
                    .await;
            });
        }
    });

    let token = Arc::new(AtomicU64::new(2));
    let lock = Arc::new(tokio::sync::Mutex::new(()));
    let (old_token, old_lock) = (token.clone(), lock.clone());
    let old = tokio::spawn(async move {
        select_with_generation(
            ClashClient::new(port, "secret"),
            "old",
            &old_token,
            &old_lock,
            1,
            0,
        )
        .await
    });
    tokio::time::sleep(Duration::from_millis(20)).await;
    let (new_token, new_lock) = (token.clone(), lock.clone());
    let new = tokio::spawn(async move {
        select_with_generation(
            ClashClient::new(port, "secret"),
            "new",
            &new_token,
            &new_lock,
            2,
            0,
        )
        .await
    });

    assert!(old.await.unwrap().is_none());
    assert!(matches!(new.await.unwrap(), Some(Ok(()))));
    assert_eq!(max_in_flight.load(Ordering::Relaxed), 1);
    assert_eq!(seen.lock().await.last().map(String::as_str), Some("new"));
}

#[tokio::test]
async fn pasted_text_is_inserted_into_the_active_form_and_sanitized() {
    let (mut app, _dir) = test_app().await;
    let _rx = attach_client(&mut app, 1, true).await;
    app.ui_state.overlay = Some(Overlay::Edit(EditForm::Subscription(
        SubscriptionForm::new(),
    )));
    if let Some(form) = app.subscription_form_mut() {
        form.focus = 1;
    }

    app.handle_event(AppEvent::Paste(
        "https://example.com/sub?id=1\n\u{202e}extra".to_string(),
    ))
    .await;

    let url = &app
        .subscription_form()
        .expect("subscription form")
        .url
        .value;
    assert_eq!(url, "https://example.com/sub?id=1 extra");
}

#[tokio::test]
async fn view_only_carries_rows_needed_by_the_active_page() {
    let (mut app, _dir) = test_app().await;
    app.subscription_state
        .subscriptions
        .push(empty_runtime(SubscriptionConfig {
            id: "s-1".to_string(),
            name: "example".to_string(),
            url: "https://example.com/sub".to_string(),
            enabled: true,
        }));
    app.binary_state.setup.candidates = vec![InboxCandidate {
        path: std::path::PathBuf::from("/inbox/sing-box.tar.gz"),
        label: "sing-box.tar.gz".to_string(),
        has_checksum: true,
    }];

    let dashboard = app.view();
    assert_eq!(dashboard.subscription_count, 1);
    assert!(dashboard.subscriptions.is_empty());
    assert!(dashboard.setup.candidates.is_empty());

    app.ui_state.page = Page::Subscriptions;
    assert_eq!(app.view().subscriptions.len(), 1);

    app.ui_state.overlay = Some(Overlay::Setup { selected: 0 });
    assert_eq!(app.view().setup.candidates.len(), 1);
}

#[tokio::test]
async fn stale_selection_completions_do_not_change_preferred_node() {
    let (mut app, _dir) = test_app().await;
    let generation = app
        .selection_state
        .selection_generation
        .load(Ordering::Relaxed);
    app.selection_state.preferred_node = Some("manual".to_string());
    app.handle_event(AppEvent::NodeSelected {
        tag: "stale".to_string(),
        generation: generation.wrapping_sub(1),
    })
    .await;
    assert_eq!(
        app.selection_state.preferred_node.as_deref(),
        Some("manual")
    );

    app.handle_event(AppEvent::AutoSelected {
        generation: generation.wrapping_sub(1),
    })
    .await;
    assert_eq!(
        app.selection_state.preferred_node.as_deref(),
        Some("manual")
    );
}

#[tokio::test]
async fn invalidating_health_tasks_aborts_the_recovery_task() {
    let (mut app, _dir) = test_app().await;
    let finished = Arc::new(AtomicBool::new(false));
    let finished_task = finished.clone();
    app.health.recovery_task = Some(tokio::spawn(async move {
        tokio::time::sleep(Duration::from_secs(10)).await;
        finished_task.store(true, Ordering::Relaxed);
    }));
    app.health.recovery_in_flight = true;

    app.invalidate_health_tasks();
    tokio::time::sleep(Duration::from_millis(20)).await;

    assert!(!finished.load(Ordering::Relaxed));
    assert!(app.health.recovery_task.is_none());
    assert!(!app.health.recovery_in_flight);
}

#[tokio::test]
async fn preflight_failure_keeps_the_pending_apply_and_sets_a_cooldown() {
    let (mut app, _dir) = test_app().await;
    app.metrics_state.nodes = vec![tagged_node("A", "n1"), tagged_node("B", "n2")];
    set_runtime_topology(&mut app, &["n1"], &["n1"]);
    app.proxy_runtime.status = ProxyStatus::Running;
    app.note_subscription_apply();
    let since = Instant::now() - Duration::from_secs(120);
    app.subscription_state
        .pending_refresh_apply
        .as_mut()
        .expect("pending apply")
        .since = since;

    app.proxy_runtime.restart_phase = RestartPhase::Preflight {
        id: 7,
        revalidations: 0,
        force: false,
    };
    let plan = app.current_start_plan();
    app.finish_restart_after_preflight(7, plan, Err("check failed".to_string()));

    let pending = app
        .subscription_state
        .pending_refresh_apply
        .as_ref()
        .expect("pending apply restored");
    assert_eq!(pending.since, since);
    assert!(app.subscription_state.apply_retry_at.is_some());
    assert!(!app.proxy_runtime.restart_phase.in_progress());

    app.proxy_runtime.proxy = Some(test_running_proxy(1));
    app.health.last_connections_at = Some(Instant::now());
    app.health.last_proxies_at = Some(Instant::now());
    app.metrics_state.idle_since = Some(Instant::now() - Duration::from_secs(60));
    app.maybe_apply_subscription_changes();
    assert!(
        !app.proxy_runtime.restart_phase.in_progress(),
        "cooldown must block immediate preflight retries"
    );

    app.subscription_state.apply_retry_at = Some(Instant::now() - Duration::from_secs(1));
    app.maybe_apply_subscription_changes();
    assert!(matches!(
        app.proxy_runtime.restart_phase,
        RestartPhase::Preflight { .. }
    ));
    assert!(
        app.subscription_state.pending_refresh_apply.is_some(),
        "pending stays until the restart reconciles it"
    );
}

#[tokio::test]
async fn reconcile_keeps_the_original_pending_since() {
    let (mut app, _dir) = test_app().await;
    app.metrics_state.nodes = vec![tagged_node("A", "n1"), tagged_node("B", "n2")];
    set_latest_subscription_nodes(
        &mut app,
        vec![tagged_node("A", "n1"), tagged_node("B", "n2")],
    );
    set_runtime_topology(&mut app, &["n1"], &["n1"]);
    let since = Instant::now() - Duration::from_secs(300);
    app.subscription_state.pending_refresh_apply = Some(PendingRefreshApply {
        diff: SubscriptionDiff {
            added: 1,
            removed: 0,
            auto_changed: true,
        },
        since,
        wait_logged: true,
    });
    app.reconcile_subscription_apply_after_start();
    let pending = app
        .subscription_state
        .pending_refresh_apply
        .as_ref()
        .expect("pending apply");
    assert_eq!(pending.since, since);
    assert!(pending.wait_logged);
    assert_eq!(pending.diff.added, 1);
    assert!(pending.diff.auto_changed);
}

#[tokio::test]
async fn fallback_restart_success_keeps_the_apply_cooldown() {
    let (mut app, _dir) = test_app().await;
    app.metrics_state.nodes = vec![tagged_node("A", "n1")];
    let fallback = app.current_start_plan();
    app.metrics_state.nodes = vec![tagged_node("B", "n2")];
    let failed = app.current_start_plan();
    let binary = app.paths.binary();
    std::fs::write(&binary, "#!/bin/sh\nsleep 30\n").unwrap();
    crate::fsutil::set_executable(&binary).unwrap();
    set_runtime_topology(&mut app, &["n1"], &["n1"]);
    app.note_subscription_apply();
    assert!(app.subscription_state.pending_refresh_apply.is_some());
    app.proxy_runtime.restart_fallback_plan = Some(fallback);
    let epoch = app.proxy_runtime.epoch;
    app.handle_event(AppEvent::ProxyStarted {
        epoch,
        plan: Box::new(failed),
        result: Err("boom".to_string()),
    })
    .await;
    assert!(app.subscription_state.pending_refresh_apply.is_some());
    assert!(app.subscription_state.apply_retry_at.is_some());
    assert_eq!(app.proxy_runtime.status, ProxyStatus::Starting);
}

#[tokio::test]
async fn subscription_refresh_clears_the_apply_cooldown() {
    let (mut app, _dir) = test_app().await;
    app.subscription_state.apply_retry_at = Some(Instant::now() + Duration::from_secs(3600));
    app.handle_subscriptions_refreshed(1, Vec::new());
    assert!(app.subscription_state.apply_retry_at.is_none());

    app.subscription_state.apply_retry_at = Some(Instant::now() + Duration::from_secs(3600));
    let mut config = app.config.clone();
    config.subscriptions.push(SubscriptionConfig {
        id: "s".to_string(),
        name: "airport".to_string(),
        url: "https://example.com/sub".to_string(),
        enabled: true,
    });
    app.save_config_changes(config).unwrap();
    assert!(app.subscription_state.apply_retry_at.is_none());
}

#[tokio::test]
async fn pending_apply_is_kept_while_a_restart_is_in_progress() {
    let (mut app, _dir) = test_app().await;
    app.metrics_state.nodes = vec![tagged_node("A", "n1"), tagged_node("B", "n2")];
    set_runtime_topology(&mut app, &["n1"], &["n1"]);
    app.proxy_runtime.status = ProxyStatus::Stopping;
    app.proxy_runtime.restart_phase = RestartPhase::Starting;
    let since = Instant::now() - Duration::from_secs(30);
    app.subscription_state.pending_refresh_apply = Some(PendingRefreshApply {
        diff: SubscriptionDiff {
            added: 1,
            removed: 0,
            auto_changed: false,
        },
        since,
        wait_logged: false,
    });

    app.maybe_apply_subscription_changes();

    let pending = app
        .subscription_state
        .pending_refresh_apply
        .as_ref()
        .expect("pending apply survives an in-flight restart");
    assert_eq!(pending.since, since);
}

#[tokio::test]
async fn detached_viewer_input_is_ignored() {
    let (mut app, _dir) = test_app().await;
    let _rx = attach_client(&mut app, 1, true).await;
    app.handle_event(AppEvent::Key(key(KeyCode::Char('L'))))
        .await;
    assert!(matches!(
        app.ui_state.overlay,
        Some(Overlay::LanguagePicker { .. })
    ));
    app.close_overlay();
    app.detach_clients();
    assert!(!app.has_viewer());

    app.handle_event(AppEvent::Key(key(KeyCode::Char('L'))))
        .await;
    assert!(app.ui_state.overlay.is_none());

    app.ui_state.overlay = Some(Overlay::Edit(EditForm::Subscription(
        SubscriptionForm::new(),
    )));
    app.handle_event(AppEvent::Paste("https://example.com/sub".to_string()))
        .await;
    let form = app.subscription_form().expect("subscription form");
    assert!(form.url.value.is_empty());
}

#[tokio::test]
async fn sixth_switch_pauses_health_immediately() {
    let (mut app, _dir) = test_app().await;
    for _ in 0..AUTO_SWITCH_BUDGET.saturating_sub(1) {
        app.record_auto_switch();
    }
    app.record_auto_switch();
    assert!(app.enforce_switch_budget_after_record());
    assert!(app.health.pause_until.is_some());
    assert!(app.health.auto_switch_times.is_empty());
}

#[tokio::test]
async fn health_recovery_does_not_clear_unrelated_errors() {
    let (mut app, _dir) = test_app().await;
    app.ui_state.last_error = Some("subscription failed".to_string());
    app.clear_health_error();
    assert_eq!(
        app.ui_state.last_error.as_deref(),
        Some("subscription failed")
    );
    app.ui_state.last_error = Some(app.text().msg_health_no_nodes.to_string());
    app.clear_health_error();
    assert!(app.ui_state.last_error.is_none());
}

#[tokio::test]
async fn stale_delay_events_do_not_clear_new_test_state() {
    let (mut app, _dir) = test_app().await;
    app.proxy_runtime.epoch = 2;
    app.metrics_state.delay_testing.insert("n1".to_string());
    app.handle_event(AppEvent::NodeDelay {
        epoch: 1,
        tag: "n1".to_string(),
        delay: None,
        failed: true,
        clear_testing: true,
    })
    .await;
    assert!(app.metrics_state.delay_testing.contains("n1"));
}

#[tokio::test]
async fn unavailable_recovery_probes_do_not_report_all_nodes_failed() {
    let (mut app, _dir) = test_app().await;
    app.proxy_runtime.status = ProxyStatus::Running;
    app.recovery_found_no_target(false);
    assert!(app.ui_state.last_error.is_none());
    assert!(app.health.pause_until.is_none());
    assert_eq!(app.stats.recovery_no_healthy, 0);

    app.recovery_found_no_target(true);
    assert_eq!(
        app.ui_state.last_error.as_deref(),
        Some(app.text().msg_health_no_nodes)
    );
    assert_eq!(app.stats.recovery_no_healthy, 1);
}

#[tokio::test]
async fn unavailable_delay_results_do_not_penalize_quality() {
    let (mut app, _dir) = test_app().await;
    app.record_delay_measurement("n1".to_string(), Some(100), false);
    let before = app.health.quality.score("n1", None);
    app.record_delay_measurement("n1".to_string(), None, false);
    assert_eq!(app.health.quality.score("n1", None), before);
    app.record_delay_measurement("n1".to_string(), None, true);
    assert!(app.health.quality.score("n1", None) > before);
}

#[tokio::test]
async fn start_plan_detects_config_and_node_changes() {
    let (mut app, _dir) = test_app().await;
    app.metrics_state.nodes = vec![node("one")];
    let plan = app.current_start_plan();
    assert_eq!(plan, app.current_start_plan());

    app.config.port += 1;
    assert_ne!(plan, app.current_start_plan());
    app.config.port -= 1;
    app.metrics_state.nodes = vec![node("two")];
    assert_ne!(plan, app.current_start_plan());
}

#[tokio::test]
async fn start_plan_ignores_node_display_order() {
    let (mut app, _dir) = test_app().await;
    app.metrics_state.nodes = vec![tagged_node("A", "n1"), tagged_node("B", "n2")];
    let plan = app.current_start_plan();
    app.metrics_state.nodes.reverse();
    assert_eq!(plan, app.current_start_plan());
}

#[tokio::test]
async fn preflight_revalidation_is_bounded() {
    let (mut app, _dir) = test_app().await;
    app.proxy_runtime.status = ProxyStatus::Running;
    app.metrics_state.nodes = vec![node("one")];
    let stale = app.current_start_plan();
    app.metrics_state.nodes = vec![node("two")];
    app.proxy_runtime.restart_phase = RestartPhase::Preflight {
        id: 1,
        revalidations: 0,
        force: false,
    };
    for expected in 1..=MAX_PREFLIGHT_REVALIDATIONS {
        let id = match &app.proxy_runtime.restart_phase {
            RestartPhase::Preflight { id, .. } => *id,
            other => panic!("expected preflight phase, got {other:?}"),
        };
        app.handle_event(AppEvent::PreflightDone {
            id,
            plan: Box::new(stale.clone()),
            result: Ok(()),
        })
        .await;
        match &app.proxy_runtime.restart_phase {
            RestartPhase::Preflight {
                revalidations,
                force,
                ..
            } => {
                assert_eq!(*revalidations, expected);
                assert_eq!(*force, expected >= MAX_PREFLIGHT_REVALIDATIONS);
            }
            other => panic!("expected preflight phase, got {other:?}"),
        }
    }
    let id = match &app.proxy_runtime.restart_phase {
        RestartPhase::Preflight { id, .. } => *id,
        other => panic!("expected preflight phase, got {other:?}"),
    };
    app.handle_event(AppEvent::PreflightDone {
        id,
        plan: Box::new(stale.clone()),
        result: Ok(()),
    })
    .await;
    assert!(matches!(
        app.proxy_runtime.restart_phase,
        RestartPhase::Idle
    ));
}

#[cfg(unix)]
#[tokio::test]
async fn app_starts_and_stops_a_fake_sing_box() {
    use std::os::unix::fs::PermissionsExt;
    use tokio::net::TcpListener;

    if std::process::Command::new("python3")
        .arg("--version")
        .output()
        .map(|output| !output.status.success())
        .unwrap_or(true)
    {
        eprintln!("skipping fake app lifecycle test: python3 is unavailable");
        return;
    }

    async fn wait_for_proxy_event(app: &mut App) -> AppEvent {
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            let remaining = deadline.saturating_duration_since(Instant::now());
            let event = tokio::time::timeout(remaining, app.events_rx.recv())
                .await
                .expect("proxy lifecycle event timed out")
                .expect("app event channel closed");
            if matches!(
                &event,
                AppEvent::ProxyStarted { .. } | AppEvent::ProxyStopped { .. }
            ) {
                return event;
            }
            app.handle_event(event).await;
        }
    }

    let (mut app, _dir) = test_app().await;
    let script = r#"#!/bin/sh
if [ "$1" = version ]; then echo "sing-box version 1.14.4"; exit 0; fi
if [ "$1" = check ]; then exit 0; fi
exec python3 -c 'import json,socket,sys,threading,time
c=json.load(open(sys.argv[1]))
p=[i["listen_port"] for i in c["inbounds"] if i["type"]=="mixed"][0]
clash=int(c["experimental"]["clash_api"]["external_controller"].split(":")[-1])
def serve(port, handler):
 s=socket.socket(); s.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
 s.bind(("127.0.0.1", port)); s.listen(32)
 def loop():
  while True:
   conn,_=s.accept(); threading.Thread(target=handler,args=(conn,),daemon=True).start()
 threading.Thread(target=loop,daemon=True).start()
def mixed(conn):
 try:
  data=conn.recv(8192)
  if data.startswith(b"CONNECT"):
   conn.sendall(b"HTTP/1.1 200 Connection established\r\n\r\n")
  else:
   conn.sendall(b"HTTP/1.1 204 No Content\r\nContent-Length: 0\r\n\r\n")
 except OSError: pass
 finally: conn.close()
def api(conn):
 try:
  conn.recv(8192); body=b"{\"proxies\":{}}"
  conn.sendall(b"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: "+str(len(body)).encode()+b"\r\n\r\n"+body)
 except OSError: pass
 finally: conn.close()
serve(p,mixed); serve(clash,api); time.sleep(30)' "$3"
"#;
    let binary = app.paths.binary();
    std::fs::write(&binary, script).unwrap();
    std::fs::set_permissions(&binary, std::fs::Permissions::from_mode(0o755)).unwrap();
    let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    app.config.port = listener.local_addr().unwrap().port();
    drop(listener);
    app.config.enable_ipv6 = false;
    app.metrics_state.nodes = vec![node("A")];

    app.start_proxy().unwrap();
    let event = wait_for_proxy_event(&mut app).await;
    app.handle_event(event).await;
    assert_eq!(app.proxy_runtime.status, ProxyStatus::Running);
    assert!(app.proxy_runtime.proxy.is_some());

    app.stop_proxy();
    let event = wait_for_proxy_event(&mut app).await;
    app.handle_event(event).await;
    assert_eq!(app.proxy_runtime.status, ProxyStatus::Stopped);
    assert!(app.proxy_runtime.proxy.is_none());
    assert!(matches!(
        app.proxy_runtime.restart_phase,
        RestartPhase::Idle
    ));
}

#[tokio::test]
async fn stale_preflight_completion_is_ignored() {
    let (mut app, _dir) = test_app().await;
    app.proxy_runtime.restart_phase = RestartPhase::Preflight {
        id: 2,
        revalidations: 1,
        force: false,
    };
    let plan = app.current_start_plan();
    app.finish_restart_after_preflight(1, plan, Ok(()));
    assert!(matches!(
        app.proxy_runtime.restart_phase,
        RestartPhase::Preflight { id: 2, .. }
    ));
}

#[tokio::test]
async fn stopping_the_proxy_cancels_preflight_completion() {
    let (mut app, _dir) = test_app().await;
    app.proxy_runtime.restart_phase = RestartPhase::Preflight {
        id: 1,
        revalidations: 0,
        force: false,
    };
    let plan = app.current_start_plan();
    app.stop_proxy();
    app.finish_restart_after_preflight(1, plan, Ok(()));
    assert!(matches!(
        app.proxy_runtime.restart_phase,
        RestartPhase::Idle
    ));
}

#[tokio::test]
async fn stale_proxy_events_keep_current_task_handles() {
    let (mut app, _dir) = test_app().await;
    app.proxy_runtime.epoch = 5;
    app.proxy_runtime.start_task = Some(tokio::spawn(async {}));
    app.proxy_runtime.stop_task = Some(tokio::spawn(async {}));
    app.handle_event(AppEvent::ProxyStarted {
        epoch: 4,
        plan: Box::new(app.current_start_plan()),
        result: Err("stale".to_string()),
    })
    .await;
    app.handle_event(AppEvent::ProxyStopped { epoch: 4 }).await;
    assert!(app.proxy_runtime.start_task.is_some());
    assert!(app.proxy_runtime.stop_task.is_some());

    app.handle_event(AppEvent::ProxyStopped { epoch: 5 }).await;
    assert!(app.proxy_runtime.stop_task.is_none());
    app.proxy_runtime.start_task = Some(tokio::spawn(async {}));
    app.handle_event(AppEvent::ProxyStarted {
        epoch: 5,
        plan: Box::new(app.current_start_plan()),
        result: Err("failed".to_string()),
    })
    .await;
    assert!(app.proxy_runtime.start_task.is_none());
}

#[tokio::test]
async fn proxy_start_failure_restores_previous_plan() {
    let (mut app, _dir) = test_app().await;
    app.metrics_state.nodes = vec![tagged_node("A", "n1")];
    let fallback = app.current_start_plan();
    app.metrics_state.nodes = vec![tagged_node("B", "n2")];
    let failed = app.current_start_plan();
    let binary = app.paths.binary();
    std::fs::write(&binary, "#!/bin/sh\nsleep 30\n").unwrap();
    crate::fsutil::set_executable(&binary).unwrap();
    app.proxy_runtime.restart_fallback_plan = Some(fallback);
    let epoch = app.proxy_runtime.epoch;
    app.handle_event(AppEvent::ProxyStarted {
        epoch,
        plan: Box::new(failed),
        result: Err("boom".to_string()),
    })
    .await;
    assert_eq!(app.proxy_runtime.status, ProxyStatus::Starting);
    assert!(app.proxy_runtime.restart_phase.in_progress());
    assert!(app.proxy_runtime.restart_fallback_plan.is_none());
    assert!(app.proxy_runtime.start_task.is_some());
    assert!(app.proxy_runtime.restart_at.is_none());
}

#[tokio::test]
async fn proxy_start_failure_with_failed_fallback_schedules_restart() {
    let (mut app, _dir) = test_app().await;
    app.metrics_state.nodes = vec![tagged_node("A", "n1")];
    let fallback = app.current_start_plan();
    app.metrics_state.nodes = vec![tagged_node("B", "n2")];
    let failed = app.current_start_plan();
    app.proxy_runtime.restart_fallback_plan = Some(fallback);
    let epoch = app.proxy_runtime.epoch;
    app.handle_event(AppEvent::ProxyStarted {
        epoch,
        plan: Box::new(failed),
        result: Err("boom".to_string()),
    })
    .await;
    assert_eq!(app.proxy_runtime.status, ProxyStatus::Failed);
    assert!(!app.proxy_runtime.restart_phase.in_progress());
    assert!(app.proxy_runtime.restart_at.is_some());
    assert!(matches!(app.ui_state.overlay, Some(Overlay::Setup { .. })));
    assert_eq!(app.ui_state.last_error.as_deref(), Some("boom"));
}

#[tokio::test]
async fn proxy_start_failure_ignores_identical_fallback_plan() {
    let (mut app, _dir) = test_app().await;
    app.metrics_state.nodes = vec![tagged_node("A", "n1")];
    let plan = app.current_start_plan();
    app.proxy_runtime.restart_fallback_plan = Some(plan.clone());
    let epoch = app.proxy_runtime.epoch;
    app.handle_event(AppEvent::ProxyStarted {
        epoch,
        plan: Box::new(plan),
        result: Err("boom".to_string()),
    })
    .await;
    assert_eq!(app.proxy_runtime.status, ProxyStatus::Failed);
    assert!(!app.proxy_runtime.restart_phase.in_progress());
    assert!(app.proxy_runtime.restart_at.is_some());
    assert!(app.ui_state.overlay.is_none());
}

#[tokio::test]
async fn stale_health_probe_events_are_ignored() {
    let (mut app, _dir) = test_app().await;
    app.proxy_runtime.status = ProxyStatus::Running;
    app.metrics_state.nodes = vec![tagged_node("A", "n1")];
    set_runtime_topology(&mut app, &["n1"], &[]);
    app.metrics_state.metrics.selection.selected = Some("n1".to_string());
    let generation = app.health.generation;
    app.invalidate_health_tasks();

    app.handle_event(AppEvent::HealthProbe {
        generation,
        tag: "n1".to_string(),
        outcome: HealthOutcome::Failed,
    })
    .await;
    assert_eq!(app.health.failures, 0);
}

#[tokio::test]
async fn recovery_refresh_compares_candidates_with_the_live_auto_set() {
    let (mut app, _dir) = test_app().await;
    app.proxy_runtime.status = ProxyStatus::Running;
    app.config.keywords_include = vec!["香港".to_string()];
    app.metrics_state.nodes = vec![tagged_node("香港 A", "n1")];
    set_runtime_topology(&mut app, &["n1"], &[]);

    app.finish_recovery_refresh();

    assert_eq!(
        app.ui_state.message.as_deref(),
        Some(app.text().msg_health_new_nodes)
    );
}

#[tokio::test]
async fn recovery_candidates_respect_auto_filter_and_latency_order() {
    let (mut app, _dir) = test_app().await;
    app.proxy_runtime.status = ProxyStatus::Running;
    app.metrics_state.nodes = vec![
        tagged_node("香港 A", "n1"),
        tagged_node("日本 B", "n2"),
        tagged_node("香港 C", "n3"),
    ];
    set_runtime_topology(&mut app, &["n1", "n2", "n3"], &["n1", "n3"]);
    app.config.keywords_include = vec!["香港".to_string()];
    app.metrics_state.node_delays.insert("n2".to_string(), 10);
    app.metrics_state.node_delays.insert("n3".to_string(), 20);

    app.metrics_state.metrics.selection.selected = Some("auto".to_string());
    assert_eq!(app.recovery_candidates("n1"), vec!["n3".to_string()]);
    assert_eq!(app.recovery_candidates("n3"), vec!["n1".to_string()]);

    app.metrics_state.metrics.selection.selected = Some("n1".to_string());
    assert_eq!(
        app.recovery_candidates("n1"),
        vec!["n2".to_string(), "n3".to_string()]
    );
}

#[tokio::test]
async fn no_healthy_nodes_reports_the_failure_without_enabled_subscriptions() {
    let (mut app, _dir) = test_app().await;
    app.proxy_runtime.status = ProxyStatus::Running;
    app.on_no_healthy_nodes();
    assert_eq!(
        app.ui_state.last_error.as_deref(),
        Some(app.text().msg_health_no_nodes)
    );
    assert!(app.ui_state.message.is_some());
    assert!(!app.health.recovery_refresh_pending);
    assert!(app.health.pause_until.is_some_and(|at| at > Instant::now()));
    app.invalidate_health_tasks();
    assert!(app.health.pause_until.is_none());
}

#[tokio::test]
async fn no_node_pause_backs_off_progressively() {
    let (mut app, _dir) = test_app().await;
    app.proxy_runtime.status = ProxyStatus::Running;
    for expected in HEALTH_NO_NODE_BACKOFF_SECS {
        app.on_no_healthy_nodes();
        let remaining = app
            .health
            .pause_until
            .expect("pause")
            .saturating_duration_since(Instant::now())
            .as_secs();
        assert!(
            remaining <= expected && remaining + 1 >= expected,
            "{remaining} vs {expected}"
        );
    }
    app.on_no_healthy_nodes();
    let remaining = app
        .health
        .pause_until
        .expect("pause")
        .saturating_duration_since(Instant::now())
        .as_secs();
    let capped = *HEALTH_NO_NODE_BACKOFF_SECS.last().unwrap();
    assert!(remaining <= capped && remaining + 1 >= capped);
}

#[tokio::test]
async fn healthy_probe_clears_no_node_error_and_backoff() {
    let (mut app, _dir) = test_app().await;
    app.proxy_runtime.status = ProxyStatus::Running;
    app.metrics_state.nodes = vec![tagged_node("A", "n1")];
    set_runtime_topology(&mut app, &["n1"], &["n1"]);
    app.metrics_state.metrics.selection.selected = Some("n1".to_string());
    app.health.no_node_level = 2;
    app.health.pause_until = Some(Instant::now() - Duration::from_secs(1));
    let no_nodes = app.text().msg_health_no_nodes.to_string();
    app.ui_state.last_error = Some(no_nodes);
    let generation = app.health.generation;

    app.handle_event(AppEvent::HealthProbe {
        generation,
        tag: "n1".to_string(),
        outcome: HealthOutcome::Healthy(42),
    })
    .await;

    assert!(app.ui_state.last_error.is_none());
    assert!(app.health.pause_until.is_none());
    assert_eq!(app.health.no_node_level, 0);
}

#[tokio::test]
async fn recovery_applied_requires_current_generation_and_running_proxy() {
    let (mut app, _dir) = test_app().await;
    app.proxy_runtime.status = ProxyStatus::Running;
    app.metrics_state.nodes = vec![tagged_node("A", "n1")];
    app.selection_state.preferred_node = Some("n0".to_string());
    app.health.failures = 3;
    let generation = app
        .selection_state
        .selection_generation
        .load(std::sync::atomic::Ordering::Relaxed);

    let epoch = app.proxy_runtime.epoch;
    app.handle_event(AppEvent::RecoveryApplied {
        epoch,
        target: RecoveryTarget::Node("n1".to_string()),
        trigger: "n0".to_string(),
        generation: generation.wrapping_add(1),
    })
    .await;
    assert_eq!(app.selection_state.preferred_node.as_deref(), Some("n0"));
    assert_eq!(app.health.failures, 3);

    app.handle_event(AppEvent::RecoveryApplied {
        epoch,
        target: RecoveryTarget::Node("n1".to_string()),
        trigger: "n0".to_string(),
        generation,
    })
    .await;
    assert_eq!(app.selection_state.preferred_node.as_deref(), Some("n0"));
    assert_eq!(app.health.failures, 3);
    assert_eq!(app.stats.recovery_selected, 0);
}

#[tokio::test]
async fn subscription_refresh_preserves_health_no_nodes_error() {
    let (mut app, _dir) = test_app().await;
    app.proxy_runtime.status = ProxyStatus::Running;
    app.ui_state.last_error = Some(app.text().msg_health_no_nodes.to_string());
    app.refresh_last_error_from_subscriptions();
    assert_eq!(
        app.ui_state.last_error.as_deref(),
        Some(app.text().msg_health_no_nodes)
    );

    app.ui_state.last_error = Some("stale proxy error".to_string());
    app.refresh_last_error_from_subscriptions();
    assert!(app.ui_state.last_error.is_none());
}

#[tokio::test]
async fn nodes_cursor_survives_reorder_while_away() {
    let (mut app, _dir) = test_app().await;
    app.metrics_state.nodes = vec![
        tagged_node("A", "n1"),
        tagged_node("B", "n2"),
        tagged_node("C", "n3"),
    ];
    app.ui_state.page = Page::Nodes;
    app.ui_state.selected = 2;
    app.switch_page(Page::Dashboard);
    app.metrics_state.nodes.reverse();
    app.switch_page(Page::Nodes);
    assert_eq!(app.metrics_state.nodes[app.ui_state.selected].tag, "n3");
}

#[tokio::test]
async fn page_cursor_restores_a_simple_page_selection() {
    let (mut app, _dir) = test_app().await;
    app.ui_state.page = Page::Settings;
    app.ui_state.selected = 5;
    app.switch_page(Page::Dashboard);
    app.switch_page(Page::Settings);
    assert_eq!(app.ui_state.selected, 5);
}

#[tokio::test]
async fn stale_healthy_probe_does_not_clear_current_health_state() {
    let (mut app, _dir) = test_app().await;
    app.proxy_runtime.status = ProxyStatus::Running;
    app.metrics_state.nodes = vec![tagged_node("A", "n1"), tagged_node("B", "n2")];
    set_runtime_topology(&mut app, &["n1", "n2"], &[]);
    app.metrics_state.metrics.selection.selected = Some("n1".to_string());
    app.health.failures = 3;
    app.health.failure_tag = Some("n1".to_string());
    app.health.pause_until = Some(Instant::now() + Duration::from_secs(60));
    let no_nodes = app.text().msg_health_no_nodes.to_string();
    app.ui_state.last_error = Some(no_nodes.clone());
    let generation = app.health.generation;

    app.handle_event(AppEvent::HealthProbe {
        generation,
        tag: "n2".to_string(),
        outcome: HealthOutcome::Healthy(42),
    })
    .await;

    assert_eq!(app.health.failures, 3);
    assert_eq!(app.health.failure_tag.as_deref(), Some("n1"));
    assert!(app.health.pause_until.is_some());
    assert_eq!(app.ui_state.last_error.as_deref(), Some(no_nodes.as_str()));
    assert_eq!(app.metrics_state.node_delays.get("n2"), Some(&42));
}

#[tokio::test]
async fn invalidate_health_tasks_resets_last_probe() {
    let (mut app, _dir) = test_app().await;
    app.health.last_probe = Some(Instant::now());
    app.invalidate_health_tasks();
    assert!(app.health.last_probe.is_none());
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

#[test]
fn proxy_ip_failure_warnings_are_throttled() {
    assert_eq!(proxy_ip_failure_level(1, false), LogLevel::Warn);
    assert_eq!(proxy_ip_failure_level(2, false), LogLevel::Debug);
    assert_eq!(proxy_ip_failure_level(1, true), LogLevel::Debug);
}

#[test]
fn cached_subscription_age_uses_oldest_enabled_entry() {
    let config = |id: &str, enabled: bool| SubscriptionConfig {
        id: id.to_string(),
        name: id.to_string(),
        url: "https://example.com/sub".to_string(),
        enabled,
    };
    let now = jiff::ZonedDateTime::now();
    let stamp = |minutes: i64| {
        now.checked_sub(jiff::SignedDuration::from_mins(minutes))
            .unwrap()
            .strftime("%Y-%m-%d %H:%M:%S")
            .to_string()
    };
    let mut fresh = empty_runtime(config("a", true));
    fresh.last_updated = Some(stamp(10));
    let mut old = empty_runtime(config("b", true));
    old.last_updated = Some(stamp(120));
    let disabled = empty_runtime(config("c", false));

    assert!(cached_subscription_age(&[fresh.clone()]).unwrap() < SUBSCRIPTION_STARTUP_MAX_AGE);
    assert!(cached_subscription_age(&[fresh.clone(), old]).unwrap() > SUBSCRIPTION_STARTUP_MAX_AGE);
    assert!(
        cached_subscription_age(&[fresh.clone(), disabled]).unwrap() < SUBSCRIPTION_STARTUP_MAX_AGE
    );
    assert!(cached_subscription_age(&[empty_runtime(config("d", true))]).is_none());
    assert!(cached_subscription_age(&[]).is_none());
}

async fn app_with_cached_subscription(last_updated: Option<String>) -> (App, TempDir) {
    let dir = TempDir::new().unwrap();
    let paths = Paths::discover(
        Some(dir.path().join("config.toml")),
        Some(dir.path().join("data")),
    )
    .unwrap();
    paths.ensure().unwrap();
    let mut config = Config::default();
    let subscription = SubscriptionConfig {
        id: "s-1".to_string(),
        name: "test".to_string(),
        url: "https://example.com/sub".to_string(),
        enabled: true,
    };
    config.subscriptions.push(subscription.clone());
    let mut runtime = empty_runtime(subscription);
    runtime.nodes = vec![node("cached")];
    runtime.last_updated = last_updated;
    subscription::cache::save(&paths.subscription_cache(), &[runtime]).unwrap();
    let logger = Logger::new(&paths.logs_dir, LogLevel::Info, LogLevel::Info).unwrap();
    (App::new(config, paths, logger).await, dir)
}

#[tokio::test]
async fn fresh_subscription_cache_skips_startup_refresh() {
    let now = jiff::ZonedDateTime::now()
        .strftime("%Y-%m-%d %H:%M:%S")
        .to_string();
    let (app, _dir) = app_with_cached_subscription(Some(now)).await;
    assert!(!app.subscription_state.refreshing_subscriptions);
    assert!(app.subscription_state.last_subscription_refresh.is_some());

    let old = jiff::ZonedDateTime::now()
        .checked_sub(jiff::SignedDuration::from_hours(2))
        .unwrap()
        .strftime("%Y-%m-%d %H:%M:%S")
        .to_string();
    let (app, _dir) = app_with_cached_subscription(Some(old)).await;
    assert!(app.subscription_state.refreshing_subscriptions);
}

#[tokio::test]
async fn retry_deadline_overrides_the_periodic_refresh_interval() {
    let (mut app, _dir) = test_app().await;
    app.config.subscriptions.push(SubscriptionConfig {
        id: "s-1".to_string(),
        name: "test".to_string(),
        url: "https://example.com/sub".to_string(),
        enabled: true,
    });
    app.subscription_state.last_subscription_refresh = Some(Instant::now());

    app.subscription_state.subscription_refresh_retry_at =
        Some(Instant::now() + Duration::from_secs(60));
    assert!(!app.subscription_refresh_due());

    app.subscription_state.subscription_refresh_retry_at =
        Some(Instant::now() - Duration::from_secs(1));
    assert!(app.subscription_refresh_due());
}

#[tokio::test]
async fn partial_subscription_refresh_does_not_report_full_success() {
    let (mut app, _dir) = test_app().await;
    let healthy = SubscriptionConfig {
        id: "s-1".to_string(),
        name: "healthy".to_string(),
        url: "https://example.com/a".to_string(),
        enabled: true,
    };
    let failed = SubscriptionConfig {
        id: "s-2".to_string(),
        name: "failed".to_string(),
        url: "https://example.com/b".to_string(),
        enabled: true,
    };
    app.config.subscriptions = vec![healthy.clone(), failed.clone()];
    let seq = app.next_subscription_seq();
    for config in &app.config.subscriptions {
        app.subscription_state
            .subscription_refresh_seq
            .insert(config.id.clone(), seq);
    }
    let mut failed_runtime = empty_runtime(failed);
    failed_runtime.error = Some("timeout".to_string());

    app.handle_event(AppEvent::Subscriptions {
        seq,
        runtimes: vec![empty_runtime(healthy), failed_runtime],
    })
    .await;

    assert!(app
        .ui_state
        .message
        .as_deref()
        .is_some_and(|message| message.contains(app.text().msg_subscriptions_partial)));
    assert!(app
        .logger
        .recent(20)
        .iter()
        .any(|line| line.message.contains("1 subscription source(s) failed")));
}

#[tokio::test]
async fn all_failed_subscription_refresh_reports_failure() {
    let (mut app, _dir) = test_app().await;
    let config = SubscriptionConfig {
        id: "s-1".to_string(),
        name: "failed".to_string(),
        url: "https://example.com/sub".to_string(),
        enabled: true,
    };
    app.config.subscriptions = vec![config.clone()];
    let seq = app.next_subscription_seq();
    app.subscription_state
        .subscription_refresh_seq
        .insert(config.id.clone(), seq);
    let mut runtime = empty_runtime(config);
    runtime.error = Some("timeout".to_string());

    app.handle_event(AppEvent::Subscriptions {
        seq,
        runtimes: vec![runtime],
    })
    .await;

    assert_eq!(
        app.ui_state.message.as_deref(),
        Some(app.text().msg_subscriptions_failed)
    );
}

#[tokio::test]
async fn recovery_completion_does_not_depend_on_the_old_trigger_after_put() {
    assert!(recovery_completion_allowed(
        3,
        3,
        7,
        7,
        &ProxyStatus::Running,
        true,
    ));
    assert!(!recovery_completion_allowed(
        2,
        3,
        7,
        7,
        &ProxyStatus::Running,
        true,
    ));
    assert!(!recovery_completion_allowed(
        3,
        3,
        6,
        7,
        &ProxyStatus::Running,
        true,
    ));
    assert!(!recovery_completion_allowed(
        3,
        3,
        7,
        7,
        &ProxyStatus::Failed,
        true,
    ));
    assert!(!recovery_completion_allowed(
        3,
        3,
        7,
        7,
        &ProxyStatus::Running,
        false,
    ));
}

#[tokio::test]
async fn failed_subscription_refresh_schedules_retry() {
    let (mut app, _dir) = test_app().await;
    let config = SubscriptionConfig {
        id: "s-1".to_string(),
        name: "test".to_string(),
        url: "https://example.com/sub".to_string(),
        enabled: true,
    };
    app.config.subscriptions.push(config.clone());
    let previous = Instant::now() - Duration::from_secs(25 * 3600);
    app.subscription_state.last_subscription_refresh = Some(previous);
    let seq = app.next_subscription_seq();
    app.subscription_state
        .subscription_refresh_seq
        .insert(config.id.clone(), seq);
    let mut runtime = empty_runtime(config);
    runtime.error = Some("timeout".to_string());

    app.handle_event(AppEvent::Subscriptions {
        seq,
        runtimes: vec![runtime],
    })
    .await;

    assert_eq!(
        app.subscription_state.last_subscription_refresh,
        Some(previous)
    );
    assert!(app
        .subscription_state
        .subscription_refresh_retry_at
        .is_some());
    assert!(!app.subscription_refresh_due());

    let seq = app.next_subscription_seq();
    app.subscription_state
        .subscription_refresh_seq
        .insert("s-1".to_string(), seq);
    let mut runtime = empty_runtime(app.config.subscriptions[0].clone());
    runtime.nodes = vec![node("fresh")];
    app.handle_event(AppEvent::Subscriptions {
        seq,
        runtimes: vec![runtime],
    })
    .await;
    assert!(app
        .subscription_state
        .subscription_refresh_retry_at
        .is_none());
    assert!(app
        .subscription_state
        .last_subscription_refresh
        .is_some_and(|last| last > previous));
}

#[tokio::test]
async fn view_scopes_heavy_lists_to_the_active_page() {
    let (mut app, _dir) = test_app().await;
    app.metrics_state.nodes = vec![node("one"), node("two")];
    app.metrics_state
        .metrics
        .connections
        .push(crate::singbox::clash::ConnectionInfo {
            id: "c1".to_string(),
            host: "example.com".to_string(),
            destination_ip: String::new(),
            destination_port: "443".to_string(),
            network: "tcp".to_string(),
            upload: 1,
            download: 2,
            duration_secs: None,
        });
    app.metrics_state.metrics.total_connections = 1;

    app.ui_state.page = Page::Dashboard;
    let view = app.view();
    assert_eq!(view.node_count, 2);
    assert!(view.nodes.is_empty());
    assert_eq!(view.metrics.total_connections, 1);
    assert!(view.metrics.connections.is_empty());

    app.ui_state.page = Page::Nodes;
    let view = app.view();
    assert_eq!(view.nodes.len(), 2);

    app.ui_state.page = Page::Connections;
    let view = app.view();
    assert_eq!(view.metrics.connections.len(), 1);
}

#[tokio::test]
async fn auto_candidates_react_to_node_and_keyword_changes() {
    let (mut app, _dir) = test_app().await;
    app.metrics_state.nodes = vec![node("香港 01"), node("日本 02")];
    for (index, item) in app.metrics_state.nodes.iter_mut().enumerate() {
        item.tag = format!("n-{index}");
    }
    assert_eq!(app.auto_candidate_tags().len(), 2);

    app.config.keywords_include = vec!["日本".to_string()];
    assert_eq!(app.auto_candidate_tags(), vec!["n-1".to_string()]);

    app.config.keywords_include.clear();
    app.metrics_state.nodes.push(node("美国 03"));
    assert_eq!(app.auto_candidate_tags().len(), 3);
}

#[tokio::test]
async fn watchdog_restart_runs_preflight_and_backs_off_after_three_trips() {
    let (mut app, _dir) = test_app().await;
    app.proxy_runtime.status = ProxyStatus::Running;
    app.proxy_runtime.epoch = 1;
    app.proxy_runtime.proxy = Some(test_running_proxy(1));

    app.trigger_watchdog_restart("clash api unreachable", Instant::now());
    assert!(app.proxy_runtime.restart_phase.in_progress());
    assert_eq!(app.proxy_runtime.watchdog.trips_for_test(), 1);
    assert!(app.proxy_runtime.watchdog.next_trip_at_for_test().is_none());
    let log = app.logger.recent(1);
    assert!(log[0].message.contains(
        "proxy watchdog: clash api unreachable; restarting sing-box (restart #1, next wait 0s)"
    ));

    for trip in 2..=3u32 {
        app.proxy_runtime.restart_phase = RestartPhase::Idle;
        app.trigger_watchdog_restart("mixed port unreachable", Instant::now());
        assert_eq!(app.proxy_runtime.watchdog.trips_for_test(), trip);
    }
    let log = app.logger.recent(1);
    assert!(log[0].message.contains("restart #3, next wait 300s"));

    app.proxy_runtime.restart_phase = RestartPhase::Idle;
    app.trigger_watchdog_restart("clash api unreachable", Instant::now());
    assert!(!app.proxy_runtime.restart_phase.in_progress());
    assert_eq!(app.proxy_runtime.watchdog.trips_for_test(), 3);

    let later = Instant::now() + Duration::from_secs(301);
    app.trigger_watchdog_restart("clash api unreachable", later);
    assert!(app.proxy_runtime.restart_phase.in_progress());
    assert_eq!(app.proxy_runtime.watchdog.trips_for_test(), 4);
    let log = app.logger.recent(1);
    assert!(log[0].message.contains("restart #4, next wait 900s"));
}

#[tokio::test]
async fn watchdog_port_probe_tracks_failures_after_grace_and_ignores_stale_epochs() {
    let (mut app, _dir) = test_app().await;
    app.proxy_runtime.status = ProxyStatus::Running;
    app.proxy_runtime.epoch = 2;
    app.proxy_runtime.watchdog.arm_grace(Instant::now());

    app.on_watchdog_port_probe(2, false);
    assert!(app
        .proxy_runtime
        .watchdog
        .port_down_since_for_test()
        .is_none());

    app.proxy_runtime.watchdog.skip_grace_for_test();
    app.on_watchdog_port_probe(2, false);
    assert!(app
        .proxy_runtime
        .watchdog
        .port_down_since_for_test()
        .is_some());
    app.on_watchdog_port_probe(1, true);
    assert!(app
        .proxy_runtime
        .watchdog
        .port_down_since_for_test()
        .is_some());
    app.on_watchdog_port_probe(2, true);
    assert!(app
        .proxy_runtime
        .watchdog
        .port_down_since_for_test()
        .is_none());
}

#[tokio::test]
async fn health_probe_reports_unavailable_when_the_local_listener_is_down() {
    let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let port = listener.local_addr().unwrap().port();
    drop(listener);
    let outcome = probe_proxy_outcome(
        port,
        None,
        &["https://example.com/generate_204".to_string()],
    )
    .await;
    assert_eq!(outcome, HealthOutcome::Unavailable);
}

#[tokio::test]
async fn network_change_reset_clears_transient_backoff_but_keeps_switch_budget_pause() {
    let (mut app, _dir) = test_app().await;
    app.proxy_runtime.status = ProxyStatus::Failed;
    app.proxy_runtime.restart_at = Some(Instant::now() + Duration::from_secs(3600));
    app.health.pause_until = Some(Instant::now() + Duration::from_secs(300));
    app.health.no_node_level = 2;
    app.health.last_probe = Some(Instant::now());
    let config = SubscriptionConfig {
        id: "s1".to_string(),
        name: "s1".to_string(),
        url: "https://example.com/sub".to_string(),
        enabled: true,
    };
    let mut runtime = empty_runtime(config);
    runtime.error_kind = Some(subscription::SubscriptionErrorKind::Network);
    app.subscription_state.subscriptions = vec![runtime];
    app.subscription_state.subscription_refresh_retry_at =
        Some(Instant::now() + Duration::from_secs(3600));
    app.subscription_state.subscription_refresh_backoff = Duration::from_secs(3600);

    app.reset_transient_state_for_network_change();

    assert!(app.health.pause_until.is_none());
    assert_eq!(app.health.no_node_level, 0);
    assert!(app.health.fast_probe_pending);
    assert!(app.health.last_probe.is_none());
    assert!(app.health.last_connections_at.is_none());
    assert!(app
        .proxy_runtime
        .restart_at
        .is_some_and(|at| at <= Instant::now()));
    assert!(app
        .subscription_state
        .subscription_refresh_retry_at
        .is_none());
    assert_eq!(
        app.subscription_state.subscription_refresh_backoff,
        SUBSCRIPTION_REFRESH_MIN_BACKOFF
    );

    app.health.switch_budget_paused = true;
    app.health.pause_until = Some(Instant::now() + Duration::from_secs(600));
    app.reset_transient_state_for_network_change();
    assert!(app.health.switch_budget_paused);
    assert!(app.health.pause_until.is_some());
}

#[tokio::test]
async fn delay_sweep_panic_clears_the_testing_set() {
    let (mut app, _dir) = test_app().await;
    app.metrics_state.delay_sweep_running = true;
    app.metrics_state.delay_testing.insert("n-1".to_string());
    app.handle_event(AppEvent::BackgroundPanic {
        task: BackgroundTask::DelaySweep,
        message: "boom".to_string(),
    })
    .await;
    assert!(!app.metrics_state.delay_sweep_running);
    assert!(app.metrics_state.delay_testing.is_empty());
}

#[tokio::test]
async fn metrics_task_restarts_after_it_stops_and_is_throttled() {
    let (mut app, _dir) = test_app().await;
    app.proxy_runtime.status = ProxyStatus::Running;
    app.proxy_runtime.epoch = 1;
    app.proxy_runtime.proxy = Some(test_running_proxy(9));

    app.maybe_restart_metrics_task();
    assert!(app.metrics_state.last_metrics_restart.is_some());
    assert!(app.proxy_runtime.metrics_task.is_some());

    app.proxy_runtime.metrics_task = None;
    app.maybe_restart_metrics_task();
    assert!(app.proxy_runtime.metrics_task.is_none());
    let restarts = app
        .logger
        .recent(20)
        .iter()
        .filter(|line| {
            line.message
                .contains("metrics polling task stopped unexpectedly")
        })
        .count();
    assert_eq!(restarts, 1);
}

#[tokio::test]
async fn publish_view_skips_identical_frames() {
    let (mut app, _dir) = test_app().await;
    let (tx, _rx, mut view_rx) = crate::ipc::ClientTx::test_channel_with_view();
    let (accept, accept_rx) = tokio::sync::oneshot::channel();
    app.handle_event(AppEvent::ClientAttached {
        id: 1,
        viewer: true,
        tx,
        accept,
        revoked: Arc::new(AtomicBool::new(false)),
    })
    .await;
    assert!(accept_rx.await.unwrap());
    assert!(view_rx.has_changed().unwrap());
    view_rx.borrow_and_update();

    app.publish_view();
    assert!(!view_rx.has_changed().unwrap());

    app.ui_state.page = Page::Nodes;
    app.publish_view();
    assert!(view_rx.has_changed().unwrap());
    {
        let current = view_rx.borrow_and_update();
        assert_eq!(current.as_ref().unwrap().page, Page::Nodes);
    }
}

#[tokio::test]
async fn transient_error_notice_does_not_set_persistent_error() {
    let (mut app, _dir) = test_app().await;
    app.handle_event(AppEvent::ErrorNotice("HTTP 504".to_string()))
        .await;
    assert!(app.ui_state.last_error.is_none());
    assert_eq!(app.ui_state.message.as_deref(), Some("HTTP 504"));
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

#[tokio::test]
async fn start_request_while_starting_waits_for_completion() {
    let (mut app, _dir) = test_app().await;
    let mut rx = attach_client(&mut app, 1, false).await;
    app.proxy_runtime.status = ProxyStatus::Starting;
    app.handle_start_request(Some(1));
    assert!(app.selection_state.pending_start.contains(&1));
    assert!(rx.try_recv().is_err());
    app.ack_pending_start(true, "proxy started");
    assert!(matches!(rx.try_recv(), Ok(ServerMsg::Ack { ok: true, .. })));
}

#[tokio::test]
async fn recompute_nodes_exits_last_good_mode_so_plan_sources_match_nodes() {
    let (mut app, _dir) = test_app().await;
    app.startup_lkg_active = true;
    app.metrics_state.nodes = vec![tagged_node("lkg", "n-lkg")];
    set_latest_subscription_nodes(&mut app, vec![tagged_node("latest", "n-latest")]);
    app.recompute_nodes();
    assert!(!app.startup_lkg_active);
    assert_eq!(app.metrics_state.nodes[0].tag, "n-latest");
    let plan = app.current_start_plan();
    let source_tags: Vec<String> = plan
        .sources
        .iter()
        .flat_map(|source| source.nodes.iter().map(|node| node.tag.clone()))
        .collect();
    assert_eq!(source_tags, vec!["n-latest".to_string()]);
    assert_eq!(plan.nodes[0].tag, "n-latest");
}

#[tokio::test]
async fn empty_live_refresh_keeps_last_good_nodes_before_first_start() {
    let (mut app, _dir) = test_app().await;
    app.startup_lkg_active = true;
    app.last_good.loaded = true;
    app.last_good.sources = vec![PlanSource {
        id: "s-1".to_string(),
        url_hash: "hash".to_string(),
        nodes: vec![tagged_node("lkg", "n-lkg")],
    }];
    app.metrics_state.nodes = vec![tagged_node("lkg", "n-lkg")];
    app.recompute_nodes();
    assert!(app.startup_lkg_active);
    assert_eq!(app.metrics_state.nodes[0].tag, "n-lkg");
}

#[tokio::test]
async fn failed_last_good_promotion_keeps_mode_when_no_live_nodes_exist() {
    let (mut app, _dir) = test_app().await;
    app.startup_lkg_active = true;
    app.metrics_state.nodes = vec![tagged_node("lkg", "n-lkg")];
    assert!(!app.promote_latest_cache_after_lkg_failure());
    assert!(app.startup_lkg_active);
    assert_eq!(app.metrics_state.nodes[0].tag, "n-lkg");
}

#[tokio::test]
async fn start_drops_pending_node_missing_from_plan() {
    let (mut app, _dir) = test_app().await;
    std::fs::write(app.paths.binary(), b"").unwrap();
    app.metrics_state.nodes = vec![tagged_node("A", "n1")];
    app.selection_state.preferred_node = Some("n-missing".to_string());
    app.selection_state.pending_selection = Some(PendingSelection::Node("n-missing".to_string()));
    let plan = app.current_start_plan();
    assert!(app.start_proxy_with_plan(plan, None).is_ok());
    assert!(app.selection_state.pending_selection.is_none());
    assert!(app.selection_state.preferred_node.is_none());
    assert!(app.proxy_runtime.topology.contains("n1"));
    if let Some(task) = app.proxy_runtime.start_task.take() {
        task.abort();
    }
}

#[tokio::test]
async fn apply_pending_selection_skips_a_node_missing_from_topology() {
    let (mut app, _dir) = test_app().await;
    app.metrics_state.nodes = vec![tagged_node("A", "n1")];
    set_runtime_topology(&mut app, &["n1"], &["n1"]);
    app.selection_state.preferred_node = Some("n-missing".to_string());
    app.selection_state.pending_selection = Some(PendingSelection::Node("n-missing".to_string()));
    app.apply_pending_selection();
    assert!(app.selection_state.preferred_node.is_none());
    assert!(app.selection_state.pending_selection.is_none());
    assert!(app.proxy_runtime.start_task.is_none());
    assert!(app.ui_state.last_error.is_none());
}

#[tokio::test]
async fn pending_auto_target_prefers_the_running_topology() {
    let (mut app, _dir) = test_app().await;
    app.metrics_state.nodes = vec![tagged_node("A", "n1"), tagged_node("B", "n2")];
    set_runtime_topology(&mut app, &["n1", "n2"], &["n2"]);
    assert_eq!(app.pending_auto_target().as_deref(), Some("n2"));
    set_runtime_topology(&mut app, &["n1", "n2"], &["n2", "n1"]);
    assert_eq!(app.pending_auto_target().as_deref(), Some("auto"));
}

#[tokio::test]
async fn recovery_refresh_pending_survives_a_suspicious_subscription_result() {
    let (mut app, _dir) = test_app().await;
    let subscription = SubscriptionConfig {
        id: "s-1".to_string(),
        name: "airport".to_string(),
        url: "https://example.com/sub".to_string(),
        enabled: true,
    };
    app.config.subscriptions.push(subscription.clone());
    let mut previous = empty_runtime(subscription.clone());
    previous.nodes = (0..10)
        .map(|index| tagged_node(&format!("old{index}"), &format!("n-old{index}")))
        .collect();
    app.subscription_state.subscriptions = vec![previous];
    let mut candidate = empty_runtime(subscription);
    candidate.nodes = vec![tagged_node("new", "n-new")];
    let seq = app.next_subscription_seq();
    app.subscription_state
        .subscription_refresh_seq
        .insert("s-1".to_string(), seq);
    app.health.recovery_refresh_pending = true;

    app.handle_event(AppEvent::Subscriptions {
        seq,
        runtimes: vec![candidate],
    })
    .await;

    assert!(app.subscription_state.suspect_refresh.is_some());
    assert!(app.health.recovery_refresh_pending);
}

#[tokio::test]
async fn log_generation_advances_when_lines_are_added() {
    let (app, _dir) = test_app().await;
    let before = app.logger.generation();
    app.logger.app(LogLevel::Info, "probe line");
    assert_eq!(app.logger.generation(), before.wrapping_add(1));
    app.logger.clear_view();
    assert_eq!(app.logger.generation(), before.wrapping_add(2));
}
