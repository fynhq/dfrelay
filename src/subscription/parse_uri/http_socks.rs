use super::*;

pub(super) fn parse_http(uri: &str, source: &str) -> Result<Node, String> {
    let url = Url::parse(uri).map_err(|e| format!("invalid http URI: {e}"))?;
    let tls = url.scheme().eq_ignore_ascii_case("https");
    let server = normalize_host(url.host_str().ok_or("http missing host")?);
    let port = port_or(url.port_or_known_default(), if tls { 443 } else { 80 })?;
    let query = query_map(&url);
    let sni = query
        .get("sni")
        .map(String::as_str)
        .filter(|s| !s.is_empty());
    let insecure = bool_query(&query, "insecure") || bool_query(&query, "allowInsecure");
    let alpn = split_alpn(query.get("alpn"));
    let fingerprint = query
        .get("fp")
        .map(String::as_str)
        .filter(|s| !s.is_empty());
    let mut outbound = Map::new();
    outbound.insert("type".into(), json!("http"));
    outbound.insert("server".into(), json!(server));
    outbound.insert("server_port".into(), json!(port));
    let username = decode_percent(url.username());
    if !username.is_empty() {
        outbound.insert("username".into(), json!(username));
        if let Some(password) = url.password() {
            outbound.insert("password".into(), json!(decode_percent(password)));
        }
    }
    if tls {
        outbound.insert(
            "tls".into(),
            tls_value(true, sni, insecure, &alpn, fingerprint, None)?,
        );
    }
    let name = fragment_name(&url, &server, port);
    Ok(Node::new(
        name,
        source.to_string(),
        "http".to_string(),
        server,
        port,
        Value::Object(outbound),
    ))
}

pub(super) fn parse_socks(uri: &str, source: &str) -> Result<Node, String> {
    let url = Url::parse(uri).map_err(|e| format!("invalid socks URI: {e}"))?;
    let query = query_map(&url);
    if bool_query(&query, "tls") {
        return Err("socks5 over TLS is not supported".to_string());
    }
    let server = normalize_host(url.host_str().ok_or("socks missing host")?);
    let port = port_or(url.port(), 1080)?;
    let mut outbound = Map::new();
    outbound.insert("type".into(), json!("socks"));
    outbound.insert("server".into(), json!(server));
    outbound.insert("server_port".into(), json!(port));
    let username = decode_percent(url.username());
    if !username.is_empty() {
        outbound.insert("username".into(), json!(username));
        if let Some(password) = url.password() {
            outbound.insert("password".into(), json!(decode_percent(password)));
        }
    }
    let name = fragment_name(&url, &server, port);
    Ok(Node::new(
        name,
        source.to_string(),
        "socks".to_string(),
        server,
        port,
        Value::Object(outbound),
    ))
}
