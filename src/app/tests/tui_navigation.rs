use super::*;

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
        sampled_at: Instant::now(),
        seq: 1,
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
        sampled_at: Instant::now(),
        seq: 2,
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
        sampled_at: Instant::now(),
        seq: 3,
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
async fn log_generation_advances_when_lines_are_added() {
    let (app, _dir) = test_app().await;
    let before = app.logger.generation();
    app.logger.app(LogLevel::Info, "probe line");
    assert_eq!(app.logger.generation(), before.wrapping_add(1));
    app.logger.clear_view();
    assert_eq!(app.logger.generation(), before.wrapping_add(2));
}
