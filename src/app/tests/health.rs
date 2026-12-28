use super::*;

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
        sampled_at: Instant::now(),
        seq: 1,
        snapshot: snapshot.clone(),
    })
    .await;
    let first = app.health.last_activity.expect("first connection");

    app.health.last_activity = Some(Instant::now() - Duration::from_secs(10));
    let stale = app.health.last_activity.unwrap();
    app.handle_event(AppEvent::Connections {
        epoch,
        sampled_at: Instant::now(),
        seq: 2,
        snapshot,
    })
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
        sampled_at: Instant::now(),
        seq: 3,
        snapshot: next,
    })
    .await;
    assert!(app.health.last_activity.expect("new connection") > stale);
    assert!(app.health.last_activity.expect("new connection") >= first);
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

fn recovery_attempt(app: &App, phase: RecoveryPhase, trigger: &str) -> RecoveryAttempt {
    RecoveryAttempt {
        id: app.health.recovery_seq.wrapping_add(1),
        epoch: app.proxy_runtime.epoch,
        generation: app.health.generation,
        trigger: trigger.to_string(),
        started_at: Instant::now(),
        phase,
    }
}

#[tokio::test]
async fn recovery_put_waits_for_fresh_proxies_confirmation() {
    let (mut app, _dir) = test_app().await;
    app.proxy_runtime.status = ProxyStatus::Running;
    app.proxy_runtime.proxy = Some(test_running_proxy(1));
    app.metrics_state.nodes = vec![tagged_node("A", "n0"), tagged_node("B", "n1")];
    set_runtime_topology(&mut app, &["n0", "n1"], &["n0", "n1"]);
    app.metrics_state.metrics.selection.selected = Some("n0".to_string());
    app.selection_state.preferred_node = Some("n0".to_string());
    app.health.failures = 3;
    app.health.failure_tag = Some("n0".to_string());
    let selection_generation = app
        .selection_state
        .selection_generation
        .load(Ordering::Relaxed);
    let attempt = recovery_attempt(
        &app,
        RecoveryPhase::Applying {
            target: RecoveryTarget::Node("n1".to_string()),
            selection_generation,
        },
        "n0",
    );
    let attempt_id = attempt.id;
    let generation = attempt.generation;
    app.health.recovery_seq = attempt.id;
    app.health.recovery_attempt = Some(attempt);

    app.handle_event(AppEvent::RecoveryPutDone {
        attempt: attempt_id.wrapping_add(1),
        epoch: app.proxy_runtime.epoch,
        generation,
        selection_generation,
        target: RecoveryTarget::Node("n1".to_string()),
        trigger: "n0".to_string(),
        result: Ok(()),
    })
    .await;
    assert!(matches!(
        app.health.recovery_attempt.as_ref().map(|item| &item.phase),
        Some(RecoveryPhase::Applying { .. })
    ));

    app.handle_event(AppEvent::RecoveryPutDone {
        attempt: attempt_id,
        epoch: app.proxy_runtime.epoch,
        generation,
        selection_generation,
        target: RecoveryTarget::Node("n1".to_string()),
        trigger: "n0".to_string(),
        result: Ok(()),
    })
    .await;
    let Some(RecoveryAttempt {
        phase: RecoveryPhase::AwaitingConfirm { proposed_at, .. },
        ..
    }) = app.health.recovery_attempt.as_ref()
    else {
        panic!("PUT success must only move the attempt to AwaitingConfirm");
    };
    let proposed_at = *proposed_at;
    assert!(app.health.recovery_task.is_some());
    assert_eq!(app.selection_state.preferred_node.as_deref(), Some("n0"));
    assert_eq!(app.health.failures, 3);
    assert_eq!(app.stats.recovery_selected, 0);
    assert!(app.health.auto_switch_times.is_empty());

    let selection = crate::singbox::clash::ProxySelection {
        selected: Some("n1".to_string()),
        auto_now: None,
        auto_delay: None,
    };
    app.handle_event(AppEvent::Proxies {
        epoch: app.proxy_runtime.epoch,
        sampled_at: proposed_at - Duration::from_millis(1),
        seq: 1,
        snapshot: ProxiesSnapshot {
            selection: selection.clone(),
            node_delays: Default::default(),
        },
    })
    .await;
    assert_eq!(app.stats.recovery_selected, 0);
    assert!(app.health.recovery_attempt.is_some());

    app.handle_event(AppEvent::Proxies {
        epoch: app.proxy_runtime.epoch,
        sampled_at: proposed_at,
        seq: 2,
        snapshot: ProxiesSnapshot {
            selection,
            node_delays: Default::default(),
        },
    })
    .await;
    assert!(app.health.recovery_attempt.is_none());
    assert_eq!(app.selection_state.preferred_node.as_deref(), Some("n1"));
    assert_eq!(app.health.failures, 0);
    assert!(app.health.failure_tag.is_none());
    assert_eq!(app.stats.recovery_selected, 1);
    assert_eq!(app.health.auto_switch_times.len(), 1);
    assert_eq!(
        app.health.pending_switch_reason.as_ref().map(|item| item.0),
        Some("recovery")
    );
}

#[tokio::test]
async fn auto_recovery_requires_a_changed_auto_member() {
    let (mut app, _dir) = test_app().await;
    app.proxy_runtime.status = ProxyStatus::Running;
    app.proxy_runtime.proxy = Some(test_running_proxy(1));
    app.metrics_state.nodes = vec![
        tagged_node("A", "n0"),
        tagged_node("B", "n1"),
        tagged_node("C", "n2"),
    ];
    set_runtime_topology(&mut app, &["n0", "n1", "n2"], &["n0", "n1"]);
    app.metrics_state.metrics.selection.selected = Some("auto".to_string());
    app.metrics_state.metrics.selection.auto_now = Some("n0".to_string());
    app.selection_state.preferred_node = Some("stale".to_string());
    let selection_generation = app
        .selection_state
        .selection_generation
        .load(Ordering::Relaxed);
    let proposed_at = Instant::now();
    let mut attempt = recovery_attempt(
        &app,
        RecoveryPhase::AwaitingConfirm {
            target: RecoveryTarget::Auto,
            selection_generation,
            proposed_at,
            deadline: proposed_at + RECOVERY_CONFIRM_TIMEOUT,
        },
        "n0",
    );
    attempt.id = 7;
    app.health.recovery_attempt = Some(attempt);

    for auto_now in ["n0", "auto", "n2"] {
        let selection = crate::singbox::clash::ProxySelection {
            selected: Some("auto".to_string()),
            auto_now: Some(auto_now.to_string()),
            auto_delay: Some(20),
        };
        assert!(!app.confirm_recovery_from_proxies(proposed_at, &selection));
        assert_eq!(app.stats.recovery_selected, 0);
    }

    let selection = crate::singbox::clash::ProxySelection {
        selected: Some("auto".to_string()),
        auto_now: Some("n1".to_string()),
        auto_delay: Some(20),
    };
    assert!(app.confirm_recovery_from_proxies(proposed_at, &selection));
    assert!(app.selection_state.preferred_node.is_none());
    assert_eq!(app.stats.recovery_selected, 1);
    assert!(app.health.recovery_attempt.is_none());
    assert!(!app.confirm_recovery_from_proxies(proposed_at, &selection));
    assert_eq!(app.stats.recovery_selected, 1);
}

#[tokio::test]
async fn recovery_put_failure_and_timeout_abort_without_committing() {
    let (mut app, _dir) = test_app().await;
    app.proxy_runtime.status = ProxyStatus::Running;
    app.proxy_runtime.proxy = Some(test_running_proxy(1));
    app.metrics_state.nodes = vec![tagged_node("A", "n0"), tagged_node("B", "n1")];
    set_runtime_topology(&mut app, &["n0", "n1"], &["n0", "n1"]);
    app.metrics_state.metrics.selection.selected = Some("n0".to_string());
    app.selection_state.preferred_node = Some("n0".to_string());
    app.health.failures = 3;
    app.health.failure_tag = Some("n0".to_string());
    let selection_generation = app
        .selection_state
        .selection_generation
        .load(Ordering::Relaxed);
    let mut attempt = recovery_attempt(
        &app,
        RecoveryPhase::Applying {
            target: RecoveryTarget::Node("n1".to_string()),
            selection_generation,
        },
        "n0",
    );
    attempt.id = 9;
    let generation = attempt.generation;
    app.health.recovery_attempt = Some(attempt);

    app.handle_event(AppEvent::RecoveryPutDone {
        attempt: 9,
        epoch: app.proxy_runtime.epoch,
        generation,
        selection_generation,
        target: RecoveryTarget::Node("n1".to_string()),
        trigger: "n0".to_string(),
        result: Err("timeout".to_string()),
    })
    .await;
    assert!(app.health.recovery_attempt.is_none());
    assert_eq!(app.stats.recovery_aborted, 1);
    assert_eq!(app.stats.recovery_selected, 0);
    assert_eq!(app.selection_state.preferred_node.as_deref(), Some("n0"));
    assert_eq!(app.health.failures, 3);
    assert!(app.health.auto_switch_times.is_empty());

    let proposed_at = Instant::now();
    let deadline = proposed_at + RECOVERY_CONFIRM_TIMEOUT;
    let mut attempt = recovery_attempt(
        &app,
        RecoveryPhase::AwaitingConfirm {
            target: RecoveryTarget::Node("n1".to_string()),
            selection_generation,
            proposed_at,
            deadline,
        },
        "n0",
    );
    attempt.id = 10;
    app.health.recovery_attempt = Some(attempt);
    assert!(!app.check_recovery_timeout(deadline - Duration::from_millis(1)));
    assert!(app.health.recovery_attempt.is_some());
    assert!(app.check_recovery_timeout(deadline));
    assert!(app.health.recovery_attempt.is_none());
    assert_eq!(app.stats.recovery_aborted, 2);
    assert_eq!(app.stats.recovery_selected, 0);
    assert_eq!(app.selection_state.preferred_node.as_deref(), Some("n0"));
    assert_eq!(app.health.failures, 3);
    assert!(app.health.auto_switch_times.is_empty());
}

#[tokio::test]
async fn recovery_probe_failure_is_typed_and_aborts_without_committing() {
    let (mut app, _dir) = test_app().await;
    app.proxy_runtime.status = ProxyStatus::Running;
    app.proxy_runtime.proxy = Some(test_running_proxy(1));
    let mut attempt = recovery_attempt(&app, RecoveryPhase::Probing, "n0");
    attempt.id = 11;
    let generation = attempt.generation;
    app.health.recovery_attempt = Some(attempt);
    app.health.failures = 3;

    app.handle_event(AppEvent::RecoveryProbe {
        attempt: 11,
        epoch: app.proxy_runtime.epoch,
        generation,
        trigger: "n0".to_string(),
        result: Err("probe panicked".to_string()),
    })
    .await;
    assert!(app.health.recovery_attempt.is_none());
    assert_eq!(app.stats.recovery_aborted, 1);
    assert_eq!(app.stats.recovery_selected, 0);
    assert_eq!(app.health.failures, 3);
    assert!(app.logger.recent(20).iter().any(|line| line
        .message
        .contains("health failover probe failed: probe panicked")));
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
async fn recovery_confirmation_rejects_stale_runtime_identity() {
    let (mut app, _dir) = test_app().await;
    app.proxy_runtime.status = ProxyStatus::Running;
    app.proxy_runtime.proxy = Some(test_running_proxy(1));
    app.metrics_state.nodes = vec![tagged_node("B", "n1")];
    set_runtime_topology(&mut app, &["n1"], &["n1"]);
    let proposed_at = Instant::now();
    let deadline = proposed_at + RECOVERY_CONFIRM_TIMEOUT;
    let mut attempt = recovery_attempt(
        &app,
        RecoveryPhase::AwaitingConfirm {
            target: RecoveryTarget::Node("n1".to_string()),
            selection_generation: app
                .selection_state
                .selection_generation
                .load(Ordering::Relaxed),
            proposed_at,
            deadline,
        },
        "n0",
    );
    attempt.generation = app.health.generation.wrapping_sub(1);
    app.health.recovery_attempt = Some(attempt);
    let selection = crate::singbox::clash::ProxySelection {
        selected: Some("n1".to_string()),
        auto_now: None,
        auto_delay: None,
    };
    assert!(!app.confirm_recovery_from_proxies(proposed_at, &selection));
    assert_eq!(app.stats.recovery_selected, 0);
    assert!(app.health.recovery_attempt.is_some());
}

#[tokio::test]
async fn auto_recovery_trigger_recheck_treats_healthy_trigger_as_recovered() {
    let (mut app, _dir) = test_app().await;
    app.proxy_runtime.status = ProxyStatus::Running;
    app.proxy_runtime.proxy = Some(test_running_proxy(1));
    app.metrics_state.nodes = vec![tagged_node("A", "n0"), tagged_node("B", "n1")];
    set_runtime_topology(&mut app, &["n0", "n1"], &["n0", "n1"]);
    app.metrics_state.metrics.selection.selected = Some("auto".to_string());
    app.metrics_state.metrics.selection.auto_now = Some("n0".to_string());
    app.health.failures = HEALTH_FAILURE_THRESHOLD;
    app.health.failure_tag = Some("n0".to_string());
    let mut attempt = recovery_attempt(&app, RecoveryPhase::Probing, "n0");
    attempt.id = 21;
    app.health.recovery_seq = attempt.id;
    let generation = attempt.generation;
    app.health.recovery_attempt = Some(attempt);

    app.handle_event(AppEvent::RecoveryProbe {
        attempt: 21,
        epoch: app.proxy_runtime.epoch,
        generation,
        trigger: "n0".to_string(),
        result: Ok(RecoveryProbeData {
            healthy: vec![("n1".to_string(), 120)],
            had_node_failure: true,
            trigger_recovered: Some(45),
        }),
    })
    .await;

    assert!(app.health.recovery_attempt.is_none());
    assert_eq!(app.health.failures, 0);
    assert!(app.health.failure_tag.is_none());
    assert_eq!(app.metrics_state.node_delays.get("n0"), Some(&45));
    assert_eq!(app.stats.recovery_selected, 0);
    assert_eq!(app.stats.recovery_aborted, 1);
    assert!(app.health.auto_switch_times.is_empty());
    assert!(app
        .logger
        .recent(20)
        .iter()
        .any(|line| line.message.contains("recovered during recovery probes")));
}

#[tokio::test]
async fn recovery_confirm_probe_recovers_when_original_node_responds() {
    let (mut app, _dir) = test_app().await;
    app.proxy_runtime.status = ProxyStatus::Running;
    app.proxy_runtime.proxy = Some(test_running_proxy(1));
    app.metrics_state.nodes = vec![tagged_node("A", "n0"), tagged_node("B", "n1")];
    set_runtime_topology(&mut app, &["n0", "n1"], &["n0", "n1"]);
    app.metrics_state.metrics.selection.selected = Some("auto".to_string());
    app.metrics_state.metrics.selection.auto_now = Some("n0".to_string());
    app.health.failures = HEALTH_FAILURE_THRESHOLD;
    app.health.failure_tag = Some("n0".to_string());
    let selection_generation = app
        .selection_state
        .selection_generation
        .load(Ordering::Relaxed);
    let proposed_at = Instant::now();
    let mut attempt = recovery_attempt(
        &app,
        RecoveryPhase::AwaitingConfirm {
            target: RecoveryTarget::Auto,
            selection_generation,
            proposed_at,
            deadline: proposed_at + RECOVERY_CONFIRM_TIMEOUT,
        },
        "n0",
    );
    attempt.id = 22;
    let generation = attempt.generation;
    app.health.recovery_attempt = Some(attempt);
    app.health.last_proxies_at = Some(Instant::now());

    app.handle_event(AppEvent::RecoveryConfirmProbe {
        attempt: 22,
        epoch: app.proxy_runtime.epoch,
        generation,
        selection_generation,
        target: RecoveryTarget::Auto,
        trigger: "n0".to_string(),
        outcome: HealthOutcome::Healthy(88),
    })
    .await;

    assert!(app.health.recovery_attempt.is_none());
    assert_eq!(app.health.failures, 0);
    assert!(app.health.failure_tag.is_none());
    assert_eq!(app.metrics_state.node_delays.get("n0"), Some(&88));
    assert_eq!(app.stats.recovery_selected, 0);
    assert_eq!(app.stats.recovery_aborted, 1);
    assert!(app.health.auto_switch_times.is_empty());
    assert!(app.logger.recent(20).iter().any(|line| line
        .message
        .contains("recovered while awaiting confirmation")));
}

#[tokio::test]
async fn recovery_confirm_probe_commits_a_healthy_switch() {
    let (mut app, _dir) = test_app().await;
    app.proxy_runtime.status = ProxyStatus::Running;
    app.proxy_runtime.proxy = Some(test_running_proxy(1));
    app.metrics_state.nodes = vec![tagged_node("A", "n0"), tagged_node("B", "n1")];
    set_runtime_topology(&mut app, &["n0", "n1"], &["n0", "n1"]);
    app.metrics_state.metrics.selection.selected = Some("auto".to_string());
    app.metrics_state.metrics.selection.auto_now = Some("n1".to_string());
    app.selection_state.preferred_node = Some("n0".to_string());
    app.health.failures = HEALTH_FAILURE_THRESHOLD;
    app.health.failure_tag = Some("n0".to_string());
    let selection_generation = app
        .selection_state
        .selection_generation
        .load(Ordering::Relaxed);
    let proposed_at = Instant::now();
    let mut attempt = recovery_attempt(
        &app,
        RecoveryPhase::AwaitingConfirm {
            target: RecoveryTarget::Auto,
            selection_generation,
            proposed_at,
            deadline: proposed_at + RECOVERY_CONFIRM_TIMEOUT,
        },
        "n0",
    );
    attempt.id = 23;
    let generation = attempt.generation;
    app.health.recovery_attempt = Some(attempt);
    app.health.last_proxies_at = Some(Instant::now());

    app.handle_event(AppEvent::RecoveryConfirmProbe {
        attempt: 23,
        epoch: app.proxy_runtime.epoch,
        generation,
        selection_generation,
        target: RecoveryTarget::Auto,
        trigger: "n0".to_string(),
        outcome: HealthOutcome::Healthy(77),
    })
    .await;

    assert!(app.health.recovery_attempt.is_none());
    assert!(app.health.recovery_task.is_none());
    assert_eq!(app.health.failures, 0);
    assert!(app.health.failure_tag.is_none());
    assert_eq!(app.metrics_state.node_delays.get("n1"), Some(&77));
    assert_eq!(app.stats.recovery_selected, 1);
    assert_eq!(app.health.auto_switch_times.len(), 1);
    assert!(app.selection_state.preferred_node.is_none());
    assert_eq!(
        app.health.pending_switch_reason.as_ref().map(|item| item.0),
        Some("recovery")
    );
    assert!(app
        .logger
        .recent(20)
        .iter()
        .any(|line| line.message.contains("health failover: n0 -> auto")));
}

#[tokio::test]
async fn recovery_confirm_probe_ignores_failures_and_stale_identity() {
    let (mut app, _dir) = test_app().await;
    app.proxy_runtime.status = ProxyStatus::Running;
    app.proxy_runtime.proxy = Some(test_running_proxy(1));
    app.metrics_state.nodes = vec![tagged_node("A", "n0"), tagged_node("B", "n1")];
    set_runtime_topology(&mut app, &["n0", "n1"], &["n0", "n1"]);
    app.metrics_state.metrics.selection.selected = Some("auto".to_string());
    app.metrics_state.metrics.selection.auto_now = Some("n1".to_string());
    let selection_generation = app
        .selection_state
        .selection_generation
        .load(Ordering::Relaxed);
    let proposed_at = Instant::now();
    let mut attempt = recovery_attempt(
        &app,
        RecoveryPhase::AwaitingConfirm {
            target: RecoveryTarget::Auto,
            selection_generation,
            proposed_at,
            deadline: proposed_at + RECOVERY_CONFIRM_TIMEOUT,
        },
        "n0",
    );
    attempt.id = 24;
    let generation = attempt.generation;
    app.health.recovery_attempt = Some(attempt);

    for (attempt_id, selection_generation, outcome) in [
        (24, selection_generation, HealthOutcome::Failed),
        (24, selection_generation + 1, HealthOutcome::Healthy(50)),
        (99, selection_generation, HealthOutcome::Healthy(50)),
    ] {
        app.handle_event(AppEvent::RecoveryConfirmProbe {
            attempt: attempt_id,
            epoch: app.proxy_runtime.epoch,
            generation,
            selection_generation,
            target: RecoveryTarget::Auto,
            trigger: "n0".to_string(),
            outcome,
        })
        .await;
        assert!(app.health.recovery_attempt.is_some());
        assert_eq!(app.stats.recovery_selected, 0);
    }
}
