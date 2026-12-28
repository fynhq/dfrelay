use super::*;

pub(super) fn build_generated(
    paths: &Paths,
    config: &Config,
    nodes: &[Node],
    ipv6_available: bool,
    preferred: Option<&str>,
) -> Result<(serde_json::Value, u16, String), SupervisorError> {
    let clash_port = allocate_clash_port(config.port)?;
    let secret = random_secret();
    let generated = config_gen::generate_with_selection(
        config,
        nodes,
        ipv6_available,
        clash_port,
        &secret,
        &paths.cache_file(),
        preferred,
    )?;
    Ok((generated, clash_port, secret))
}

pub(super) fn write_candidate(
    paths: &Paths,
    generated: &serde_json::Value,
    suffix: &str,
) -> Result<std::path::PathBuf, SupervisorError> {
    fsutil::ensure_owned_private_dir(&paths.runtime_dir)?;
    let candidate = paths.runtime_config().with_extension(suffix);
    let mut file = fsutil::open_private_file(&candidate, false)?;
    {
        let mut writer = BufWriter::new(&mut file);
        serde_json::to_writer_pretty(&mut writer, generated)?;
        writer.flush()?;
    }
    file.sync_all()?;
    Ok(candidate)
}

pub(super) async fn check_config(binary: &Path, config: &Path) -> Result<(), SupervisorError> {
    crate::singbox::binary::run_cli_check(binary, config, crate::singbox::binary::CHECK_TIMEOUT)
        .await
        .map_err(SupervisorError::Check)
}

pub(super) fn remove_child_state(path: Option<&Path>) {
    if let Some(path) = path {
        let _ = std::fs::remove_file(path);
    }
}

pub(super) async fn wait_clash_ready(clash: &ClashApiInfo) -> Result<ClashClient, SupervisorError> {
    let client = ClashClient::new(clash.port, clash.secret.clone());
    let deadline = tokio::time::Instant::now() + CLASH_READY_TIMEOUT;
    loop {
        let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
        if remaining.is_zero() {
            return Err(SupervisorError::Health(
                "Clash API did not become ready".to_string(),
            ));
        }
        let attempt =
            tokio::time::timeout(remaining.min(Duration::from_secs(2)), client.proxies()).await;
        if matches!(attempt, Ok(Ok(_))) {
            return Ok(client);
        }
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
}

pub(super) async fn verify_egress(
    port: u16,
    auth: Option<&(String, String)>,
    targets: &[String],
) -> Result<bool, String> {
    let mut seen = std::collections::HashSet::new();
    for target in targets {
        if !seen.insert(target.as_str()) {
            continue;
        }
        match proxy_connect_probe(port, auth, target).await {
            Ok(true) => return Ok(true),
            Ok(false) => {}
            Err(err) if err.contains("authentication") => return Err(err),
            Err(_) => {}
        }
    }
    Ok(false)
}

pub(super) async fn proxy_connect_probe(
    port: u16,
    auth: Option<&(String, String)>,
    target: &str,
) -> Result<bool, String> {
    let url = url::Url::parse(target).map_err(|_| "invalid canary URL".to_string())?;
    let host = url
        .host_str()
        .ok_or_else(|| "canary URL has no host".to_string())?;
    let target_port = url
        .port_or_known_default()
        .ok_or_else(|| "canary URL has no port".to_string())?;
    let authority = if host.contains(':') {
        format!("[{host}]:{target_port}")
    } else {
        format!("{host}:{target_port}")
    };
    let mut request =
        format!("CONNECT {authority} HTTP/1.1\r\nHost: {authority}\r\nUser-Agent: dfrelay\r\n");
    if let Some((username, password)) = auth {
        let credentials = base64::engine::general_purpose::STANDARD
            .encode(format!("{username}:{password}").as_bytes());
        request.push_str(&format!("Proxy-Authorization: Basic {credentials}\r\n"));
    }
    request.push_str("\r\n");

    let mut stream = tokio::time::timeout(
        EGRESS_CONNECT_TIMEOUT,
        tokio::net::TcpStream::connect((Ipv4Addr::LOCALHOST, port)),
    )
    .await
    .map_err(|_| "mixed proxy connect timed out".to_string())?
    .map_err(|err| format!("mixed proxy connect failed: {err}"))?;
    stream
        .write_all(request.as_bytes())
        .await
        .map_err(|err| format!("mixed proxy write failed: {err}"))?;

    let status = tokio::time::timeout(EGRESS_RESPONSE_TIMEOUT, async {
        let mut buffer = Vec::with_capacity(1024);
        let mut chunk = [0u8; 512];
        loop {
            let read = stream
                .read(&mut chunk)
                .await
                .map_err(|err| format!("mixed proxy read failed: {err}"))?;
            if read == 0 {
                break;
            }
            buffer.extend_from_slice(&chunk[..read]);
            if buffer.windows(4).any(|window| window == b"\r\n\r\n") || buffer.len() >= 8192 {
                break;
            }
        }
        parse_proxy_status(&buffer)
    })
    .await
    .map_err(|_| "mixed proxy response timed out".to_string())??;
    if status == 407 {
        return Err("mixed proxy authentication failed".to_string());
    }
    Ok(status == 200)
}

pub(super) fn parse_proxy_status(response: &[u8]) -> Result<u16, String> {
    let text = std::str::from_utf8(response).map_err(|_| "invalid proxy response".to_string())?;
    let line = text
        .lines()
        .next()
        .ok_or_else(|| "empty proxy response".to_string())?;
    let mut parts = line.split_whitespace();
    let protocol = parts.next().unwrap_or_default();
    if !protocol.starts_with("HTTP/") {
        return Err("invalid proxy status line".to_string());
    }
    parts
        .next()
        .and_then(|value| value.parse::<u16>().ok())
        .ok_or_else(|| "proxy status code missing".to_string())
}

pub(super) async fn wait_healthy(port: u16, child: &mut Child) -> Result<(), SupervisorError> {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    loop {
        if let Ok(Some(status)) = child.try_wait() {
            return Err(SupervisorError::Health(format!(
                "exited early with {status}"
            )));
        }
        let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
        if remaining.is_zero() {
            break;
        }
        let attempt = tokio::time::timeout(
            remaining.min(Duration::from_millis(300)),
            tokio::net::TcpStream::connect((Ipv4Addr::LOCALHOST, port)),
        )
        .await;
        if matches!(attempt, Ok(Ok(_))) {
            return Ok(());
        }
        let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
        if remaining.is_zero() {
            break;
        }
        tokio::time::sleep(remaining.min(Duration::from_millis(250))).await;
    }
    Err(SupervisorError::Health(
        "mixed port did not become reachable".to_string(),
    ))
}

pub(super) fn allocate_clash_port(proxy_port: u16) -> Result<u16, SupervisorError> {
    for _ in 0..10 {
        let listener =
            TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).map_err(|err| SupervisorError::Port {
                port: 0,
                reason: err.to_string(),
            })?;
        let port = listener
            .local_addr()
            .map_err(|err| SupervisorError::Port {
                port: 0,
                reason: err.to_string(),
            })?
            .port();
        if port != proxy_port {
            return Ok(port);
        }
    }
    Err(SupervisorError::Port {
        port: 0,
        reason: "could not allocate clash api port".to_string(),
    })
}

pub(super) fn random_secret() -> String {
    let mut bytes = [0u8; 16];
    let rng = SystemRandom::new();
    rng.fill(&mut bytes).expect("system RNG");
    crate::hex::encode(&bytes)
}
