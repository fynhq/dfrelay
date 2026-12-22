use super::*;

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
async fn unregistered_control_requests_are_ignored() {
    let (mut app, _dir) = test_app().await;
    app.handle_event(AppEvent::ShutdownRequest { client_id: 99 })
        .await;
    assert!(!app.should_quit);
    app.handle_event(AppEvent::StartProxyRequest { client_id: 99 })
        .await;
    assert_eq!(app.proxy_runtime.status, ProxyStatus::Stopped);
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
