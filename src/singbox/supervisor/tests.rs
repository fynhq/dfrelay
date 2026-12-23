use super::*;
#[cfg(unix)]
use std::process::Command as StdCommand;

#[test]
fn secret_is_32_hex_chars() {
    let secret = random_secret();
    assert_eq!(secret.len(), 32);
    assert!(secret.chars().all(|c| c.is_ascii_hexdigit()));
}

#[test]
fn parses_mixed_proxy_connect_status() {
    assert_eq!(
        parse_proxy_status(b"HTTP/1.1 200 Connection established\r\n\r\n").unwrap(),
        200
    );
    assert_eq!(
        parse_proxy_status(b"HTTP/1.1 502 Bad Gateway\r\n\r\n").unwrap(),
        502
    );
    assert!(parse_proxy_status(b"garbage").is_err());
}

#[cfg(unix)]
#[tokio::test]
async fn malformed_child_state_is_removed_without_signalling() {
    use tempfile::TempDir;
    let dir = TempDir::new().unwrap();
    let paths = test_paths(dir.path());
    paths.ensure().unwrap();
    std::fs::write(paths.child_state(), b"not json").unwrap();
    let logger = Logger::new(&paths.logs_dir, LogLevel::Info, LogLevel::Info).unwrap();
    cleanup_orphan(&paths, &logger).await;
    assert!(!paths.child_state().exists());
}

#[test]
fn clash_port_is_allocated() {
    let port = allocate_clash_port(12000).unwrap();
    assert!(port > 0);
    assert_ne!(port, 12000);
}

#[cfg(unix)]
#[tokio::test]
async fn preflight_checks_the_generated_config() {
    use std::fs;
    use std::os::unix::fs::PermissionsExt;
    use tempfile::TempDir;

    let dir = TempDir::new().unwrap();
    let paths = Paths {
        config_file: dir.path().join("config.toml"),
        data_dir: dir.path().to_path_buf(),
        bin_dir: dir.path().join("bin"),
        cache_dir: dir.path().join("cache"),
        runtime_dir: dir.path().join("runtime"),
        logs_dir: dir.path().join("logs"),
        inbox_dir: dir.path().join("inbox"),
    };
    paths.ensure().unwrap();
    let binary = paths.binary();
    fs::write(&binary, "#!/bin/sh\nexit 0\n").unwrap();
    fs::set_permissions(&binary, fs::Permissions::from_mode(0o755)).unwrap();

    let node = Node::new(
        "node".to_string(),
        "test".to_string(),
        "shadowsocks".to_string(),
        "example.com".to_string(),
        443,
        serde_json::json!({
            "type": "shadowsocks",
            "server": "example.com",
            "server_port": 443,
            "method": "aes-128-gcm",
            "password": "secret"
        }),
    );
    let config = Config::default();
    assert!(
        preflight(&paths, &config, std::slice::from_ref(&node), None)
            .await
            .is_ok()
    );

    fs::write(&binary, "#!/bin/sh\nexit 1\n").unwrap();
    fs::set_permissions(&binary, fs::Permissions::from_mode(0o755)).unwrap();
    assert!(matches!(
        preflight(&paths, &config, &[node], None).await,
        Err(SupervisorError::Check(_))
    ));
}

#[cfg(unix)]
fn test_paths(dir: &Path) -> Paths {
    Paths {
        config_file: dir.join("config.toml"),
        data_dir: dir.to_path_buf(),
        bin_dir: dir.join("bin"),
        cache_dir: dir.join("cache"),
        runtime_dir: dir.join("runtime"),
        logs_dir: dir.join("logs"),
        inbox_dir: dir.join("inbox"),
    }
}

#[cfg(unix)]
fn test_node() -> Node {
    Node::new(
        "node".to_string(),
        "test".to_string(),
        "shadowsocks".to_string(),
        "example.com".to_string(),
        443,
        serde_json::json!({
            "type": "shadowsocks",
            "server": "example.com",
            "server_port": 443,
            "method": "aes-128-gcm",
            "password": "secret"
        }),
    )
}

#[cfg(unix)]
fn free_port() -> u16 {
    TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
        .unwrap()
        .local_addr()
        .unwrap()
        .port()
}

#[cfg(unix)]
fn fake_server_script() -> &'static str {
    r#"#!/bin/sh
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
"#
}

#[cfg(unix)]
fn install_fake_binary(paths: &Paths, script: &str) {
    use std::fs;
    use std::os::unix::fs::PermissionsExt;

    fs::write(paths.binary(), script).unwrap();
    fs::set_permissions(paths.binary(), fs::Permissions::from_mode(0o755)).unwrap();
}

#[cfg(unix)]
#[tokio::test]
async fn starts_and_stops_a_fake_sing_box() {
    let has_python = StdCommand::new("python3")
        .arg("--version")
        .output()
        .map(|output| output.status.success())
        .unwrap_or(false);
    if !has_python {
        eprintln!("skipping fake sing-box lifecycle test: python3 is unavailable");
        return;
    }

    let dir = tempfile::TempDir::new().unwrap();
    let paths = test_paths(dir.path());
    paths.ensure().unwrap();
    install_fake_binary(&paths, fake_server_script());
    let port = free_port();
    let config = Config {
        port,
        enable_ipv6: false,
        ..Config::default()
    };
    let logger = Logger::new(&paths.logs_dir, LogLevel::Info, LogLevel::Info).unwrap();

    let mut proxy = start(&paths, &config, &[test_node()], &logger, None)
        .await
        .unwrap();
    assert_eq!(proxy.port, port);
    assert_eq!(proxy.listen_v4, "127.0.0.1");
    assert!(!proxy.ipv6);
    assert!(proxy.pid > 0);
    assert!(paths.runtime_config().is_file());

    assert_eq!(stop(&mut proxy, &logger).await, StopOutcome::Confirmed);
}

#[cfg(unix)]
#[test]
fn child_signal_without_verified_identity_refuses_to_signal() {
    let mut child = StdCommand::new("sleep").arg("30").spawn().unwrap();
    let pid = child.id();
    let signal = ChildSignal {
        pid,
        #[cfg(target_os = "linux")]
        pidfd: -1,
        start_time: None,
    };

    let err = signal.terminate().unwrap_err();

    assert_eq!(err.kind(), std::io::ErrorKind::PermissionDenied);
    assert!(child.try_wait().unwrap().is_none());
    let _ = child.kill();
    let _ = child.wait();
}

#[cfg(unix)]
#[tokio::test]
async fn occupied_proxy_port_is_reported_before_spawn() {
    let dir = tempfile::TempDir::new().unwrap();
    let paths = test_paths(dir.path());
    paths.ensure().unwrap();
    install_fake_binary(&paths, "#!/bin/sh\nexit 0\n");
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let port = listener.local_addr().unwrap().port();
    let config = Config {
        port,
        enable_ipv6: false,
        ..Config::default()
    };

    let logger = Logger::new(&paths.logs_dir, LogLevel::Info, LogLevel::Info).unwrap();
    let result = start(&paths, &config, &[test_node()], &logger, None).await;

    assert!(matches!(
        result,
        Err(SupervisorError::Port { port: reported, .. }) if reported == port
    ));
    drop(listener);
}
