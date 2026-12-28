use super::*;

pub(super) fn parse_trojan(uri: &str, source: &str) -> Result<Node, String> {
    let url = Url::parse(uri).map_err(|e| format!("invalid trojan URI: {e}"))?;
    let password = single_secret(&url);
    if password.is_empty() {
        return Err("trojan missing password".to_string());
    }
    let server = normalize_host(url.host_str().ok_or("trojan missing host")?);
    let port = port_or(url.port(), 443)?;
    let query = query_map(&url);
    let network = query
        .get("type")
        .map(String::as_str)
        .filter(|network| !network.is_empty())
        .unwrap_or("tcp")
        .to_ascii_lowercase();
    ensure_supported_network(&network)?;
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
    let sni = query
        .get("sni")
        .map(String::as_str)
        .filter(|s| !s.is_empty());
    let insecure = bool_query(&query, "allowInsecure");
    let alpn = split_alpn(query.get("alpn"));
    let fingerprint = query
        .get("fp")
        .map(String::as_str)
        .filter(|s| !s.is_empty());

    let mut outbound = Map::new();
    outbound.insert("type".into(), json!("trojan"));
    outbound.insert("server".into(), json!(server));
    outbound.insert("server_port".into(), json!(port));
    outbound.insert("password".into(), json!(password));
    if let Some(transport) = transport_value(&network, host, path, service_name) {
        outbound.insert("transport".into(), transport);
    }
    outbound.insert(
        "tls".into(),
        tls_value(true, sni.or(host), insecure, &alpn, fingerprint, None)?,
    );

    let name = fragment_name(&url, &server, port);
    Ok(Node::new(
        name,
        source.to_string(),
        "trojan".to_string(),
        server,
        port,
        Value::Object(outbound),
    ))
}
