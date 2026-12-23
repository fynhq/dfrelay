use super::*;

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
        sampled_at: Instant::now(),
        seq: 1,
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
        sampled_at: Instant::now(),
        seq: 2,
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
        sampled_at: Instant::now(),
        seq: 3,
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
        sampled_at: Instant::now(),
        seq: 1,
        snapshot: snapshot.clone(),
    })
    .await;
    assert!(app.health.fast_probe_pending);

    app.health.fast_probe_pending = false;
    app.handle_event(AppEvent::Connections {
        epoch,
        sampled_at: Instant::now(),
        seq: 2,
        snapshot,
    })
    .await;
    assert!(
        !app.health.fast_probe_pending,
        "connections beyond the id cap must not look new on every poll"
    );
}

#[tokio::test]
async fn metrics_endpoints_have_independent_freshness_and_epochs() {
    let (mut app, _dir) = test_app().await;
    let epoch = app.proxy_runtime.epoch;
    assert!(!app.metrics_api_fresh());
    app.handle_event(AppEvent::Connections {
        epoch,
        sampled_at: Instant::now(),
        seq: 1,
        snapshot: ConnectionsSnapshot::default(),
    })
    .await;
    assert!(!app.metrics_api_fresh(), "proxies must still be fresh");

    app.handle_event(AppEvent::Proxies {
        epoch: epoch.wrapping_add(1),
        sampled_at: Instant::now(),
        seq: 2,
        snapshot: ProxiesSnapshot::default(),
    })
    .await;
    assert!(
        !app.metrics_api_fresh(),
        "stale proxy snapshots are ignored"
    );

    app.handle_event(AppEvent::Proxies {
        epoch,
        sampled_at: Instant::now(),
        seq: 3,
        snapshot: ProxiesSnapshot::default(),
    })
    .await;
    assert!(app.metrics_api_fresh());
}

#[tokio::test]
async fn metrics_handlers_reject_stale_sequence_and_ignore_event_delivery_time() {
    let (mut app, _dir) = test_app().await;
    let epoch = app.proxy_runtime.epoch;
    let sampled_at = Instant::now() - Duration::from_secs(20);
    let mut first = ConnectionsSnapshot::default();
    first.upload_total = 100;
    app.handle_event(AppEvent::Connections {
        epoch,
        sampled_at,
        seq: 5,
        snapshot: first,
    })
    .await;
    assert_eq!(app.metrics_state.metrics.upload_total, 100);
    assert_eq!(app.health.last_connections_at, Some(sampled_at));

    for (event_epoch, seq) in [(epoch, 5), (epoch, 4), (epoch.wrapping_add(1), 6)] {
        let mut snapshot = ConnectionsSnapshot::default();
        snapshot.upload_total = 200;
        app.handle_event(AppEvent::Connections {
            epoch: event_epoch,
            sampled_at: Instant::now(),
            seq,
            snapshot,
        })
        .await;
    }
    assert_eq!(app.metrics_state.metrics.upload_total, 100);
    assert_eq!(app.metrics_state.last_connections_seq, 5);

    let proxies_at = Instant::now() - Duration::from_secs(20);
    app.handle_event(AppEvent::Proxies {
        epoch,
        sampled_at: proxies_at,
        seq: 5,
        snapshot: ProxiesSnapshot::default(),
    })
    .await;
    assert_eq!(app.health.last_proxies_at, Some(proxies_at));
    assert!(
        !app.metrics_api_fresh(),
        "freshness must use the pre-request sample timestamp"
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
    app.health.recovery_attempt = Some(RecoveryAttempt {
        id: 1,
        epoch: app.proxy_runtime.epoch,
        generation: app.health.generation,
        trigger: "n0".to_string(),
        started_at: Instant::now(),
        phase: RecoveryPhase::Probing,
    });

    app.invalidate_health_tasks();
    tokio::time::sleep(Duration::from_millis(20)).await;

    assert!(!finished.load(Ordering::Relaxed));
    assert!(app.health.recovery_task.is_none());
    assert!(app.health.recovery_attempt.is_none());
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
async fn invalidate_health_tasks_resets_last_probe() {
    let (mut app, _dir) = test_app().await;
    app.health.last_probe = Some(Instant::now());
    app.invalidate_health_tasks();
    assert!(app.health.last_probe.is_none());
}

#[test]
fn proxy_ip_failure_warnings_are_throttled() {
    assert_eq!(proxy_ip_failure_level(1, false), LogLevel::Warn);
    assert_eq!(proxy_ip_failure_level(2, false), LogLevel::Debug);
    assert_eq!(proxy_ip_failure_level(1, true), LogLevel::Debug);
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

    app.on_watchdog_port_probe(2, Ok(false));
    assert!(app
        .proxy_runtime
        .watchdog
        .port_down_since_for_test()
        .is_none());

    app.proxy_runtime.watchdog.skip_grace_for_test();
    app.on_watchdog_port_probe(2, Err("probe panicked".to_string()));
    assert!(app
        .proxy_runtime
        .watchdog
        .port_down_since_for_test()
        .is_none());
    assert!(app.logger.recent(20).iter().any(|line| line
        .message
        .contains("watchdog port probe failed: probe panicked")));
    app.on_watchdog_port_probe(2, Ok(false));
    assert!(app
        .proxy_runtime
        .watchdog
        .port_down_since_for_test()
        .is_some());
    app.on_watchdog_port_probe(1, Ok(true));
    assert!(app
        .proxy_runtime
        .watchdog
        .port_down_since_for_test()
        .is_some());
    app.on_watchdog_port_probe(2, Ok(true));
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
async fn background_panic_scaffold_tracks_errors_without_mutating_task_state() {
    let (mut app, _dir) = test_app().await;
    app.metrics_state.delay_sweep_running = true;
    app.metrics_state.delay_testing.insert("n-1".to_string());
    app.handle_event(AppEvent::BackgroundPanic {
        task: BackgroundTask::DelaySweep,
        message: "boom".to_string(),
    })
    .await;
    assert!(app.metrics_state.delay_sweep_running);
    assert!(app.metrics_state.delay_testing.contains("n-1"));
    assert_eq!(
        app.ui_state.last_error.as_deref(),
        Some("background task failed: boom")
    );
    app.handle_event(AppEvent::ErrorNotice("worker panicked".to_string()))
        .await;
    assert!(app.metrics_state.delay_sweep_running);
    app.handle_event(AppEvent::NodeDelaySweepDone {
        epoch: app.proxy_runtime.epoch,
    })
    .await;
    assert!(!app.metrics_state.delay_sweep_running);
    assert!(app.metrics_state.delay_testing.is_empty());
}

#[tokio::test]
async fn metrics_tasks_restart_after_either_stream_stops_and_are_throttled() {
    let (mut app, _dir) = test_app().await;
    app.proxy_runtime.status = ProxyStatus::Running;
    app.proxy_runtime.epoch = 1;
    app.proxy_runtime.proxy = Some(test_running_proxy(9));

    app.maybe_restart_metrics_task();
    assert!(app.metrics_state.last_metrics_restart.is_some());
    assert!(app.proxy_runtime.metrics_connections_task.is_some());
    assert!(app.proxy_runtime.metrics_proxies_task.is_some());

    if let Some(task) = app.proxy_runtime.metrics_connections_task.take() {
        task.abort();
    }
    app.maybe_restart_metrics_task();
    assert!(app.proxy_runtime.metrics_connections_task.is_none());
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

    app.metrics_state.last_metrics_restart =
        Some(Instant::now() - METRICS_RESTART_MIN_INTERVAL - Duration::from_secs(1));
    app.maybe_restart_metrics_task();
    assert!(app.proxy_runtime.metrics_connections_task.is_some());
    assert!(app.proxy_runtime.metrics_proxies_task.is_some());
    app.abort_metrics_tasks();
}
