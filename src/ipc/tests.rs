use super::server::*;
use super::*;
use crate::app::AppEvent;
use crate::state::ProxyStatus;
use crate::view::DataPlaneStatus;
use std::path::PathBuf;
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::net::{UnixListener, UnixStream};

fn status_base() -> DaemonStatus {
    DaemonStatus {
        schema_version: crate::view::status_schema_version(),
        daemon_running: true,
        pid: 0,
        managed: false,
        service: None,
        proxy: ProxyStatus::Stopped,
        uptime_secs: 0,
        daemon_uptime_secs: 0,
        listen: String::new(),
        current_node: None,
        version: String::new(),
        data_plane: DataPlaneStatus::Down,
        active_plan_verified: false,
        last_canary_age_secs: None,
        last_good_saved_at: None,
        last_good_error: None,
        last_good_nodes: 0,
        last_good_subscriptions: 0,
        restart_attempts: 0,
        restart_degraded: false,
        next_restart_in_secs: None,
        next_subscription_retry_in_secs: None,
        subscription_suspect: false,
        emergency_all: false,
        last_error: None,
        subscriptions: Vec::new(),
        pending_subscription_apply: None,
    }
}

#[test]
fn status_protocol_roundtrip() {
    let line = serde_json::to_string(&ClientMsg::Status).unwrap();
    assert!(matches!(
        serde_json::from_str::<ClientMsg>(&line).unwrap(),
        ClientMsg::Status
    ));

    let status = DaemonStatus {
        pid: 42,
        managed: true,
        proxy: ProxyStatus::Running,
        uptime_secs: 61,
        listen: "127.0.0.1:12000".into(),
        current_node: Some("node".into()),
        version: "1.0.0".into(),
        ..status_base()
    };
    let line = serde_json::to_string(&ServerMsg::Status(Box::new(status))).unwrap();
    let Ok(ServerMsg::Status(status)) = serde_json::from_str::<ServerMsg>(&line) else {
        panic!("expected status response");
    };
    assert_eq!(status.pid, 42);
    assert!(status.managed);
    assert_eq!(status.proxy, ProxyStatus::Running);
}

#[test]
fn key_codes_roundtrip() {
    for code in [
        KeyCode::Char('q'),
        KeyCode::Enter,
        KeyCode::Esc,
        KeyCode::Tab,
        KeyCode::BackTab,
        KeyCode::Up,
        KeyCode::Left,
    ] {
        let input = InputCode::from_key_code(code).unwrap();
        let event = input.to_key_event(true, false);
        assert_eq!(event.code, code);
        assert!(event.modifiers.contains(KeyModifiers::CONTROL));
    }
    assert!(InputCode::from_key_code(KeyCode::F(1)).is_none());
}

#[test]
fn hello_carries_the_protocol_version() {
    let line = serde_json::to_string(&ClientMsg::Hello {
        viewer: true,
        version: PROTOCOL_VERSION,
    })
    .unwrap();
    let parsed: ClientMsg = serde_json::from_str(&line).unwrap();
    match parsed {
        ClientMsg::Hello { viewer, version } => {
            assert!(viewer);
            assert_eq!(version, PROTOCOL_VERSION);
        }
        _ => panic!("expected hello"),
    }
}

#[test]
fn input_and_control_messages_use_separate_rate_buckets() {
    assert_eq!(
        rate_bucket(&ClientMsg::Key {
            code: InputCode::Char('a'),
            ctrl: false,
            alt: false,
        }),
        RateBucket::Input
    );
    assert_eq!(
        rate_bucket(&ClientMsg::Paste {
            text: "x".to_string()
        }),
        RateBucket::Input
    );
    assert_eq!(
        rate_bucket(&ClientMsg::DashboardViewport { max_scroll: 1 }),
        RateBucket::Control
    );
    assert_eq!(rate_bucket(&ClientMsg::Status), RateBucket::Control);
}

#[test]
fn paste_message_serializes() {
    let message = ClientMsg::Paste {
        text: "https://example.com/sub?id=1".to_string(),
    };
    let line = serde_json::to_string(&message).unwrap();
    let parsed: ClientMsg = serde_json::from_str(&line).unwrap();
    assert!(matches!(
        parsed,
        ClientMsg::Paste { text } if text == "https://example.com/sub?id=1"
    ));
}

#[test]
fn protocol_serializes() {
    let message = ClientMsg::Key {
        code: InputCode::Char('j'),
        ctrl: false,
        alt: false,
    };
    let line = serde_json::to_string(&message).unwrap();
    let parsed: ClientMsg = serde_json::from_str(&line).unwrap();
    assert!(matches!(
        parsed,
        ClientMsg::Key {
            code: InputCode::Char('j'),
            ..
        }
    ));
}

#[cfg(unix)]
#[tokio::test]
async fn rejects_control_socket_paths_that_are_too_long() {
    let dir = tempfile::TempDir::new().unwrap();
    let socket = dir.path().join("x".repeat(120));
    let err = bind_listener(&socket).await.unwrap_err();
    assert!(err.to_string().contains("too long"), "{err}");
}

#[test]
fn daemon_lock_rejects_a_second_owner() {
    let dir = tempfile::TempDir::new().unwrap();
    let first = acquire_daemon_lock(dir.path()).unwrap();
    let err = acquire_daemon_lock(dir.path()).unwrap_err();
    assert_eq!(err.kind(), io::ErrorKind::WouldBlock);
    drop(first);
    assert!(acquire_daemon_lock(dir.path()).is_ok());
}

#[cfg(unix)]
#[tokio::test]
async fn bind_listener_does_not_delete_a_regular_file() {
    let dir = tempfile::TempDir::new().unwrap();
    let socket = dir.path().join("dfr.sock");
    std::fs::write(&socket, b"user data").unwrap();
    let err = bind_listener(&socket).await.unwrap_err();
    assert_eq!(err.kind(), io::ErrorKind::AddrInUse);
    assert_eq!(std::fs::read(&socket).unwrap(), b"user data");
}

#[cfg(unix)]
#[tokio::test]
async fn bind_listener_replaces_a_dead_socket() {
    let dir = tempfile::TempDir::new().unwrap();
    let socket = dir.path().join("dfr.sock");
    let stale = std::os::unix::net::UnixListener::bind(&socket).unwrap();
    drop(stale);
    assert!(bind_listener(&socket).await.is_ok());
}

#[test]
fn help_viewport_and_copy_roundtrip() {
    let line = serde_json::to_string(&ClientMsg::HelpViewport { max_scroll: 12 }).unwrap();
    let parsed: ClientMsg = serde_json::from_str(&line).unwrap();
    assert!(matches!(parsed, ClientMsg::HelpViewport { max_scroll: 12 }));

    let line = serde_json::to_string(&ClientMsg::DashboardViewport { max_scroll: 7 }).unwrap();
    let parsed: ClientMsg = serde_json::from_str(&line).unwrap();
    assert!(matches!(
        parsed,
        ClientMsg::DashboardViewport { max_scroll: 7 }
    ));

    let line = serde_json::to_string(&ClientMsg::LogDetailViewport { max_scroll: 5 }).unwrap();
    let parsed: ClientMsg = serde_json::from_str(&line).unwrap();
    assert!(matches!(
        parsed,
        ClientMsg::LogDetailViewport { max_scroll: 5 }
    ));

    let line = serde_json::to_string(&ServerMsg::Copy {
        text: "/tmp/a".into(),
    })
    .unwrap();
    let parsed: ServerMsg = serde_json::from_str(&line).unwrap();
    assert!(matches!(parsed, ServerMsg::Copy { text } if text == "/tmp/a"));
}

#[test]
fn event_queue_pressure_defers_client_input_at_the_soft_limit() {
    let pressure = EventQueuePressure::new();
    pressure.update(EVENT_QUEUE_SOFT_LIMIT - 1);
    assert!(!pressure.should_defer_input());
    pressure.update(EVENT_QUEUE_SOFT_LIMIT);
    assert!(pressure.should_defer_input());
}

#[cfg(unix)]
async fn test_listener() -> (tempfile::TempDir, PathBuf, mpsc::Receiver<AppEvent>) {
    let dir = tempfile::TempDir::new().unwrap();
    let path = dir.path().join("control.sock");
    let listener = UnixListener::bind(&path).unwrap();
    let (tx, rx) = mpsc::channel(64);
    spawn_listener(listener, tx, Arc::new(EventQueuePressure::new()));
    (dir, path, rx)
}

#[cfg(unix)]
async fn next_event(rx: &mut mpsc::Receiver<AppEvent>) -> AppEvent {
    tokio::time::timeout(Duration::from_secs(2), rx.recv())
        .await
        .expect("daemon event timeout")
        .expect("daemon event channel closed")
}

#[cfg(unix)]
async fn hello(write: &mut OwnedWriteHalf, viewer: bool, version: u32) {
    send(write, &ClientMsg::Hello { viewer, version })
        .await
        .unwrap();
}

#[cfg(unix)]
async fn read_line(
    lines: &mut tokio::io::Lines<BufReader<tokio::net::unix::OwnedReadHalf>>,
) -> String {
    tokio::time::timeout(Duration::from_secs(2), lines.next_line())
        .await
        .expect("server response timeout")
        .expect("server read failed")
        .expect("server closed the connection")
}

#[cfg(unix)]
#[tokio::test]
async fn viewer_hello_forwards_keys_and_copy() {
    let (_dir, path, mut events) = test_listener().await;
    let stream = UnixStream::connect(&path).await.unwrap();
    let (read, mut write) = stream.into_split();
    let mut lines = BufReader::new(read).lines();
    hello(&mut write, true, PROTOCOL_VERSION).await;

    let (id, tx, accept) = match next_event(&mut events).await {
        AppEvent::ClientAttached {
            id,
            viewer,
            tx,
            accept,
            ..
        } => {
            assert!(viewer);
            (id, tx, accept)
        }
        _ => panic!("expected ClientAttached"),
    };
    accept.send(true).unwrap();

    tx.send(ServerMsg::Copy {
        text: "copied".into(),
    })
    .unwrap();
    let line = read_line(&mut lines).await;
    assert!(matches!(
        serde_json::from_str::<ServerMsg>(&line).unwrap(),
        ServerMsg::Copy { text } if text == "copied"
    ));

    send(
        &mut write,
        &ClientMsg::Key {
            code: InputCode::Char('j'),
            ctrl: false,
            alt: false,
        },
    )
    .await
    .unwrap();
    match next_event(&mut events).await {
        AppEvent::Key(key) => assert_eq!(key.code, KeyCode::Char('j')),
        _ => panic!("expected Key event"),
    }

    send(&mut write, &ClientMsg::Shutdown).await.unwrap();
    match next_event(&mut events).await {
        AppEvent::ShutdownRequest { client_id } => assert_eq!(client_id, id),
        _ => panic!("expected ShutdownRequest"),
    }

    drop(write);
    drop(lines);
    match next_event(&mut events).await {
        AppEvent::ClientDetached(detached) => assert_eq!(detached, id),
        _ => panic!("expected ClientDetached"),
    }
}

#[cfg(unix)]
#[tokio::test]
async fn second_viewer_is_rejected_with_busy() {
    let (_dir, path, mut events) = test_listener().await;
    let first = UnixStream::connect(&path).await.unwrap();
    let (first_read, mut first_write) = first.into_split();
    let first_lines = BufReader::new(first_read).lines();
    hello(&mut first_write, true, PROTOCOL_VERSION).await;
    let (first_id, _first_tx, accept) = match next_event(&mut events).await {
        AppEvent::ClientAttached { id, tx, accept, .. } => (id, tx, accept),
        _ => panic!("expected first ClientAttached"),
    };
    accept.send(true).unwrap();

    let second = UnixStream::connect(&path).await.unwrap();
    let (second_read, mut second_write) = second.into_split();
    let mut second_lines = BufReader::new(second_read).lines();
    hello(&mut second_write, true, PROTOCOL_VERSION).await;
    let (second_id, second_tx, accept) = match next_event(&mut events).await {
        AppEvent::ClientAttached { id, tx, accept, .. } => (id, tx, accept),
        _ => panic!("expected second ClientAttached"),
    };
    accept.send(false).unwrap();
    second_tx.send(ServerMsg::Busy).unwrap();
    let line = read_line(&mut second_lines).await;
    assert!(matches!(
        serde_json::from_str::<ServerMsg>(&line).unwrap(),
        ServerMsg::Busy
    ));
    assert_ne!(first_id, second_id);

    drop(first_write);
    drop(first_lines);
    loop {
        match next_event(&mut events).await {
            AppEvent::ClientDetached(id) if id == first_id => break,
            AppEvent::ClientDetached(id) => assert_eq!(id, second_id),
            _ => panic!("expected first ClientDetached"),
        }
    }
}

#[cfg(unix)]
#[tokio::test]
async fn control_messages_preserve_order_and_count() {
    let (client, server) = UnixStream::pair().unwrap();
    let (server_read, server_write) = server.into_split();
    let (control, control_rx) = mpsc::unbounded_channel();
    let (view, view_rx) = watch::channel(None);
    let tx = ClientTx { control, view };
    let (events_tx, _events_rx) = mpsc::channel(64);
    let writer = tokio::spawn(write_client(
        server_write,
        control_rx,
        view_rx,
        events_tx.clone(),
        7,
    ));
    let (client_read, _client_write) = client.into_split();
    let mut lines = BufReader::new(client_read).lines();

    for index in 0..64 {
        tx.send(ServerMsg::Copy {
            text: format!("copy-{index}"),
        })
        .unwrap();
    }
    tx.send(ServerMsg::Detach).unwrap();
    for index in 0..64 {
        let line = read_line(&mut lines).await;
        assert!(matches!(
            serde_json::from_str::<ServerMsg>(&line).unwrap(),
            ServerMsg::Copy { text } if text == format!("copy-{index}")
        ));
    }
    let line = read_line(&mut lines).await;
    assert!(matches!(
        serde_json::from_str::<ServerMsg>(&line).unwrap(),
        ServerMsg::Detach
    ));
    drop(tx);
    writer.await.unwrap();
    drop(server_read);
}

#[cfg(unix)]
#[tokio::test]
async fn rejected_accept_requests_detach() {
    let (_dir, path, mut events) = test_listener().await;
    let stream = UnixStream::connect(&path).await.unwrap();
    let (read, mut write) = stream.into_split();
    let _lines = BufReader::new(read).lines();
    hello(&mut write, true, PROTOCOL_VERSION).await;

    let (id, _tx, accept) = match next_event(&mut events).await {
        AppEvent::ClientAttached { id, tx, accept, .. } => (id, tx, accept),
        _ => panic!("expected ClientAttached"),
    };
    drop(accept);
    match next_event(&mut events).await {
        AppEvent::ClientDetached(detached) => assert_eq!(detached, id),
        _ => panic!("expected ClientDetached"),
    }
}

#[cfg(unix)]
#[tokio::test]
async fn revoked_viewer_stops_forwarding_input() {
    let (_dir, path, mut events) = test_listener().await;
    let stream = UnixStream::connect(&path).await.unwrap();
    let (read, mut write) = stream.into_split();
    let _lines = BufReader::new(read).lines();
    hello(&mut write, true, PROTOCOL_VERSION).await;
    let (id, _tx, accept, revoked) = match next_event(&mut events).await {
        AppEvent::ClientAttached {
            id,
            tx,
            accept,
            revoked,
            ..
        } => (id, tx, accept, revoked),
        _ => panic!("expected ClientAttached"),
    };
    accept.send(true).unwrap();
    revoked.store(true, Ordering::Relaxed);
    send(
        &mut write,
        &ClientMsg::Key {
            code: InputCode::Char('j'),
            ctrl: false,
            alt: false,
        },
    )
    .await
    .unwrap();
    match next_event(&mut events).await {
        AppEvent::ClientDetached(detached) => assert_eq!(detached, id),
        AppEvent::Key(_) => panic!("revoked viewer input must not be forwarded"),
        _ => panic!("expected ClientDetached"),
    }
}

#[cfg(unix)]
#[tokio::test]
async fn control_messages_survive_input_rate_limiting() {
    let (_dir, path, mut events) = test_listener().await;
    let stream = UnixStream::connect(&path).await.unwrap();
    let (read, mut write) = stream.into_split();
    let _lines = BufReader::new(read).lines();
    hello(&mut write, false, PROTOCOL_VERSION).await;
    let (_id, _tx, accept) = match next_event(&mut events).await {
        AppEvent::ClientAttached { id, tx, accept, .. } => (id, tx, accept),
        _ => panic!("expected ClientAttached"),
    };
    accept.send(true).unwrap();
    let key = serde_json::to_string(&ClientMsg::Key {
        code: InputCode::Char('j'),
        ctrl: false,
        alt: false,
    })
    .unwrap();
    let mut batch = String::new();
    for _ in 0..(MAX_TOTAL_INBOUND_MESSAGES_PER_SECOND + 5) {
        batch.push_str(&key);
        batch.push('\n');
    }
    batch.push_str(&serde_json::to_string(&ClientMsg::Status).unwrap());
    batch.push('\n');
    write.write_all(batch.as_bytes()).await.unwrap();
    loop {
        if let AppEvent::StatusRequest { .. } = next_event(&mut events).await {
            break;
        }
    }
}

#[cfg(unix)]
#[tokio::test]
async fn control_client_receives_status() {
    let (_dir, path, mut events) = test_listener().await;
    let stream = UnixStream::connect(&path).await.unwrap();
    let (read, mut write) = stream.into_split();
    let mut lines = BufReader::new(read).lines();
    hello(&mut write, false, PROTOCOL_VERSION).await;

    let (id, tx, accept) = match next_event(&mut events).await {
        AppEvent::ClientAttached {
            id,
            viewer,
            tx,
            accept,
            ..
        } => {
            assert!(!viewer);
            (id, tx, accept)
        }
        _ => panic!("expected ClientAttached"),
    };
    accept.send(true).unwrap();
    send(&mut write, &ClientMsg::Status).await.unwrap();
    match next_event(&mut events).await {
        AppEvent::StatusRequest { client_id } => assert_eq!(client_id, id),
        _ => panic!("expected StatusRequest"),
    }

    tx.send(ServerMsg::Status(Box::new(DaemonStatus {
        pid: 42,
        proxy: ProxyStatus::Running,
        uptime_secs: 1,
        listen: "127.0.0.1:12000".into(),
        current_node: Some("node".into()),
        version: "1.0.0".into(),
        ..status_base()
    })))
    .unwrap();
    let line = read_line(&mut lines).await;
    match serde_json::from_str::<ServerMsg>(&line).unwrap() {
        ServerMsg::Status(status) => {
            assert_eq!(status.pid, 42);
            assert_eq!(status.proxy, ProxyStatus::Running);
        }
        _ => panic!("expected Status response"),
    }
}

#[cfg(unix)]
async fn expect_incompatible(
    lines: &mut tokio::io::Lines<BufReader<tokio::net::unix::OwnedReadHalf>>,
    got: u32,
) {
    let line = read_line(lines).await;
    match serde_json::from_str::<ServerMsg>(&line).unwrap() {
        ServerMsg::Incompatible {
            expected,
            got: actual,
        } => {
            assert_eq!(expected, PROTOCOL_VERSION);
            assert_eq!(actual, got);
        }
        _ => panic!("expected Incompatible message"),
    }
    assert!(
        tokio::time::timeout(Duration::from_secs(1), lines.next_line())
            .await
            .unwrap()
            .unwrap()
            .is_none(),
        "incompatible client must be disconnected"
    );
}

#[cfg(unix)]
#[tokio::test]
async fn hello_version_mismatch_is_rejected() {
    let (_dir, path, mut events) = test_listener().await;
    let stream = UnixStream::connect(&path).await.unwrap();
    let (read, mut write) = stream.into_split();
    let mut lines = BufReader::new(read).lines();
    hello(&mut write, true, PROTOCOL_VERSION + 1).await;

    expect_incompatible(&mut lines, PROTOCOL_VERSION + 1).await;
    assert!(
        tokio::time::timeout(Duration::from_millis(300), events.recv())
            .await
            .is_err(),
        "incompatible client must not be accepted"
    );
}

#[cfg(unix)]
#[tokio::test]
async fn missing_hello_version_is_rejected() {
    let (_dir, path, mut events) = test_listener().await;
    let stream = UnixStream::connect(&path).await.unwrap();
    let (read, mut write) = stream.into_split();
    let mut lines = BufReader::new(read).lines();
    write
        .write_all(b"{\"Hello\":{\"viewer\":true}}\n")
        .await
        .unwrap();

    expect_incompatible(&mut lines, 0).await;
    assert!(
        tokio::time::timeout(Duration::from_millis(300), events.recv())
            .await
            .is_err(),
        "client without a protocol version must not be accepted"
    );
}

#[test]
fn incompatible_error_labels_daemon_and_client_versions() {
    let err = incompatible_error(7, 5);
    let message = err.to_string();
    assert!(message.contains("daemon protocol 7"), "{message}");
    assert!(message.contains("client protocol 5"), "{message}");
    assert_eq!(protocol_mismatch(&err), Some(7));
    assert_eq!(protocol_mismatch(&io::Error::other("other")), None);
}

#[cfg(unix)]
#[tokio::test]
async fn shutdown_incompatible_speaks_the_daemon_protocol() {
    let dir = tempfile::TempDir::new().unwrap();
    let path = dir.path().join("control.sock");
    let listener = UnixListener::bind(&path).unwrap();
    let server_path = path.clone();
    let server = tokio::spawn(async move {
        let (stream, _) = listener.accept().await.unwrap();
        let (read, mut write) = stream.into_split();
        let mut lines = BufReader::new(read).lines();
        let line = lines.next_line().await.unwrap().unwrap();
        let ClientMsg::Hello { version, .. } = serde_json::from_str(&line).unwrap() else {
            panic!("first message must be Hello");
        };
        assert_eq!(version, PROTOCOL_VERSION);
        let reply = serde_json::to_string(&ServerMsg::Incompatible {
            expected: 3,
            got: PROTOCOL_VERSION,
        })
        .unwrap();
        write
            .write_all(format!("{reply}\n").as_bytes())
            .await
            .unwrap();
        drop(lines);
        drop(write);

        let (stream, _) = listener.accept().await.unwrap();
        let (read, mut write) = stream.into_split();
        let mut lines = BufReader::new(read).lines();
        let line = lines.next_line().await.unwrap().unwrap();
        let ClientMsg::Hello { version, .. } = serde_json::from_str(&line).unwrap() else {
            panic!("first message must be Hello");
        };
        assert_eq!(version, 3, "compat hello must use the daemon protocol");
        let line = lines.next_line().await.unwrap().unwrap();
        assert!(matches!(
            serde_json::from_str::<ClientMsg>(&line).unwrap(),
            ClientMsg::Shutdown
        ));
        let ack = serde_json::to_string(&ServerMsg::Ack {
            ok: true,
            message: "stopping".into(),
        })
        .unwrap();
        write
            .write_all(format!("{ack}\n").as_bytes())
            .await
            .unwrap();
        drop(lines);
        drop(write);
        drop(listener);
        std::fs::remove_file(&server_path).unwrap();
    });

    let err = control_status(&path).await.unwrap_err();
    assert_eq!(protocol_mismatch(&err), Some(3));

    shutdown_incompatible(&path, 3).await.unwrap();
    server.await.unwrap();
}

#[cfg(unix)]
#[tokio::test]
async fn shutdown_incompatible_rejects_the_current_protocol() {
    let dir = tempfile::TempDir::new().unwrap();
    let err = shutdown_incompatible(&dir.path().join("missing.sock"), PROTOCOL_VERSION)
        .await
        .unwrap_err();
    assert_eq!(err.kind(), io::ErrorKind::InvalidInput);
}
