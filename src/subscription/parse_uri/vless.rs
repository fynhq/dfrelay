use super::*;

pub(super) fn parse_vless(uri: &str, source: &str) -> Result<Node, String> {
    let url = Url::parse(uri).map_err(|e| format!("invalid vless URI: {e}"))?;
    let uuid = decode_percent(url.username());
    if uuid.is_empty() {
        return Err("vless missing uuid".to_string());
    }
    ensure_uuid(&uuid)?;
    let server = normalize_host(url.host_str().ok_or("vless missing host")?);
    let port = port_or(url.port(), 443)?;
    let query = query_map(&url);
    let network = query
        .get("type")
        .map(String::as_str)
        .filter(|network| !network.is_empty())
        .unwrap_or("tcp")
        .to_ascii_lowercase();
    ensure_supported_network(&network)?;
    if network == "tcp"
        && query
            .get("headerType")
            .map(|value| value.trim())
            .is_some_and(|value| !value.is_empty() && !value.eq_ignore_ascii_case("none"))
    {
        return Err("vless tcp header obfs is not supported".to_string());
    }
    let security = query.get("security").map(String::as_str).unwrap_or("");
    let tls_enabled = match security.to_ascii_lowercase().as_str() {
        "" | "none" => false,
        "tls" | "reality" | "xtls" => true,
        other => return Err(format!("unsupported vless security: {other}")),
    };
    let sni = query
        .get("sni")
        .map(String::as_str)
        .filter(|s| !s.is_empty());
    let host = query
        .get("host")
        .map(String::as_str)
        .filter(|s| !s.is_empty());
    let path = query
        .get("path")
        .map(String::as_str)
        .filter(|s| !s.is_empty());
    let service_name = query
        .get("serviceName")
        .map(String::as_str)
        .filter(|s| !s.is_empty());
    let flow = query
        .get("flow")
        .map(String::as_str)
        .filter(|s| !s.is_empty());
    if let Some(flow) = flow {
        ensure_vless_flow(flow)?;
    }
    let insecure = bool_query(&query, "allowInsecure");
    let alpn = split_alpn(query.get("alpn"));
    let fingerprint = query
        .get("fp")
        .map(String::as_str)
        .filter(|s| !s.is_empty());

    let reality = if security.eq_ignore_ascii_case("reality") {
        let public_key = query
            .get("pbk")
            .map(String::as_str)
            .filter(|value| !value.is_empty())
            .ok_or("vless reality missing public key")?;
        ensure_reality_public_key(public_key)?;
        let short_id = query.get("sid").map(String::as_str).unwrap_or("");
        ensure_reality_short_id(short_id)?;
        Some((public_key, short_id))
    } else {
        None
    };

    let mut outbound = Map::new();
    outbound.insert("type".into(), json!("vless"));
    outbound.insert("server".into(), json!(server));
    outbound.insert("server_port".into(), json!(port));
    outbound.insert("uuid".into(), json!(uuid));
    if let Some(flow) = flow {
        outbound.insert("flow".into(), json!(flow));
    }
    if let Some(transport) = transport_value(&network, host, path, service_name) {
        outbound.insert("transport".into(), transport);
    }
    if tls_enabled {
        outbound.insert(
            "tls".into(),
            tls_value(true, sni.or(host), insecure, &alpn, fingerprint, reality)?,
        );
    }
    let name = fragment_name(&url, &server, port);
    Ok(Node::new(
        name,
        source.to_string(),
        "vless".to_string(),
        server,
        port,
        Value::Object(outbound),
    ))
}
