use super::*;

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
    app.handle_event(AppEvent::Proxies {
        epoch,
        sampled_at: Instant::now(),
        seq: 1,
        snapshot,
    })
    .await;
    assert_eq!(app.metrics_state.node_delays.get("n1"), Some(&42));
    assert_eq!(app.view().node_delays.get("n1"), Some(&42));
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
