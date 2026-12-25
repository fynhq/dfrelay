use super::*;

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
    let id = config.id.clone();
    app.handle_event(AppEvent::SubscriptionUpdated {
        seq: 7,
        id,
        result: Ok(empty_runtime(config)),
    })
    .await;
    assert!(app
        .subscription_state
        .pending_restart_subscription
        .is_none());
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
    app.handle_subscriptions_refreshed(1, Ok(Vec::new()));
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
        result: Ok(vec![empty_runtime(healthy), failed_runtime]),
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
    assert!(app.logger.recent(20).iter().any(|line| line
        .message
        .contains("subscription failed refresh failed: timeout")));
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
        result: Ok(vec![runtime]),
    })
    .await;

    assert_eq!(
        app.ui_state.message.as_deref(),
        Some(app.text().msg_subscriptions_failed)
    );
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
        result: Ok(vec![runtime]),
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
        result: Ok(vec![runtime]),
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
