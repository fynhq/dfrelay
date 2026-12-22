use super::*;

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

#[test]
fn daemon_panic_exits_with_an_error() {
    assert!(daemon_exit_result(None).is_ok());
    let error = daemon_exit_result(Some("boom")).unwrap_err();
    assert_eq!(error.kind(), std::io::ErrorKind::Other);
    assert!(error.to_string().contains("boom"));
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
