use super::*;

#[tokio::test]
async fn subscription_view_exposes_userinfo_snapshot() {
    let (mut app, _dir) = test_app().await;
    let config = SubscriptionConfig {
        id: "sub".to_string(),
        name: "sub".to_string(),
        url: "https://example.com/sub".to_string(),
        enabled: true,
    };
    app.config.subscriptions = vec![config.clone()];
    app.ui_state.page = Page::Subscriptions;
    let userinfo = crate::subscription::SubscriptionUserinfo {
        upload: Some(1024),
        download: Some(2048),
        total: Some(10 * 1024 * 1024),
        expire: Some(1_893_499_200),
    };
    let mut runtime = empty_runtime(config);
    runtime.userinfo = Some(userinfo);
    app.subscription_state.subscriptions = vec![runtime];
    let view = app.view();
    assert_eq!(view.subscriptions.len(), 1);
    assert_eq!(view.subscriptions[0].userinfo, Some(userinfo));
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
        id: config.id.clone(),
        result: Ok(stale),
    })
    .await;
    assert!(app.subscription_state.subscriptions.is_empty());

    let mut fresh = empty_runtime(config);
    fresh.nodes = vec![node("fresh")];
    let id = app.config.subscriptions[0].id.clone();
    app.handle_event(AppEvent::SubscriptionUpdated {
        seq: app.subscription_state.subscription_seq,
        id,
        result: Ok(fresh),
    })
    .await;
    assert_eq!(app.subscription_state.subscriptions.len(), 1);
    assert_eq!(app.metrics_state.nodes[0].name, "fresh");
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
    let id = config_b.id.clone();
    app.handle_event(AppEvent::SubscriptionUpdated {
        seq,
        id,
        result: Ok(empty_runtime(config_b)),
    })
    .await;
    assert!(app
        .ui_state
        .last_error
        .as_deref()
        .is_some_and(|error| error.contains("a: HTTP 500")));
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
        result: Ok(vec![candidate]),
    })
    .await;

    assert!(app.subscription_state.suspect_refresh.is_some());
    assert!(app.health.recovery_refresh_pending);
}
