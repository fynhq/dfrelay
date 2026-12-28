use super::*;

pub(super) fn parse_hysteria2(uri: &str, source: &str) -> Result<Node, String> {
    let (uri, authority_ports) = split_hysteria2_ports(uri)?;
    let url = Url::parse(&uri).map_err(|e| format!("invalid hysteria2 URI: {e}"))?;
    let password = single_secret(&url);
    if password.is_empty() {
        return Err("hysteria2 missing password".to_string());
    }
    let server = normalize_host(url.host_str().ok_or("hysteria2 missing host")?);
    let port = port_or(url.port(), 443)?;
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
    let obfs = query
        .get("obfs")
        .map(String::as_str)
        .filter(|s| !s.is_empty());
    if let Some(obfs) = obfs {
        ensure_hysteria2_obfs(obfs)?;
    }
    let server_ports = match query
        .get("mport")
        .map(String::as_str)
        .filter(|value| !value.is_empty())
        .or(authority_ports.as_deref())
    {
        Some(value) => Some(parse_port_ranges(value)?),
        None => None,
    };

    let mut outbound = Map::new();
    outbound.insert("type".into(), json!("hysteria2"));
    outbound.insert("server".into(), json!(server));
    outbound.insert("server_port".into(), json!(port));
    outbound.insert("password".into(), json!(password));
    if let Some(server_ports) = server_ports {
        outbound.insert("server_ports".into(), json!(server_ports));
    }
    if let Some(obfs) = obfs {
        let obfs_password =
            hysteria2_obfs_password(query.get("obfs-password").map(String::as_str))?;
        let mut obfs_value = Map::new();
        obfs_value.insert("type".into(), json!(obfs));
        obfs_value.insert("password".into(), json!(obfs_password));
        outbound.insert("obfs".into(), Value::Object(obfs_value));
    }
    outbound.insert(
        "tls".into(),
        tls_value(true, sni, insecure, &alpn, fingerprint, None)?,
    );

    let name = fragment_name(&url, &server, port);
    Ok(Node::new(
        name,
        source.to_string(),
        "hysteria2".to_string(),
        server,
        port,
        Value::Object(outbound),
    ))
}

pub(super) fn parse_tuic(uri: &str, source: &str) -> Result<Node, String> {
    let url = Url::parse(uri).map_err(|e| format!("invalid tuic URI: {e}"))?;
    let uuid = decode_percent(url.username());
    let password = url.password().map(decode_percent).unwrap_or_default();
    if uuid.is_empty() || password.is_empty() {
        return Err("tuic missing uuid or password".to_string());
    }
    ensure_uuid(&uuid)?;
    let server = normalize_host(url.host_str().ok_or("tuic missing host")?);
    let port = port_or(url.port(), 443)?;
    let query = query_map(&url);
    let sni = query
        .get("sni")
        .map(String::as_str)
        .filter(|s| !s.is_empty());
    let insecure = bool_query(&query, "allowInsecure") || bool_query(&query, "insecure");
    let alpn = split_alpn(query.get("alpn"));
    let fingerprint = query
        .get("fp")
        .map(String::as_str)
        .filter(|s| !s.is_empty());

    let mut outbound = Map::new();
    outbound.insert("type".into(), json!("tuic"));
    outbound.insert("server".into(), json!(server));
    outbound.insert("server_port".into(), json!(port));
    outbound.insert("uuid".into(), json!(uuid));
    outbound.insert("password".into(), json!(password));
    if let Some(congestion) = query.get("congestion_control") {
        ensure_tuic_congestion(congestion)?;
        outbound.insert("congestion_control".into(), json!(congestion));
    }
    if let Some(mode) = query.get("udp_relay_mode") {
        ensure_tuic_udp_relay_mode(mode)?;
        outbound.insert("udp_relay_mode".into(), json!(mode));
    }
    outbound.insert(
        "tls".into(),
        tls_value(true, sni, insecure, &alpn, fingerprint, None)?,
    );

    let name = fragment_name(&url, &server, port);
    Ok(Node::new(
        name,
        source.to_string(),
        "tuic".to_string(),
        server,
        port,
        Value::Object(outbound),
    ))
}

// Port-hopping authorities like host:443,8443-9000 are not valid URLs; rewrite to the
// first port and keep the list for server_ports.
fn split_hysteria2_ports(uri: &str) -> Result<(String, Option<String>), String> {
    let unchanged = || (uri.to_string(), None);
    let Some((scheme, rest)) = uri.split_once("://") else {
        return Ok(unchanged());
    };
    let authority_end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let authority = &rest[..authority_end];
    let (userinfo, hostport) = match authority.rsplit_once('@') {
        Some((userinfo, hostport)) => (Some(userinfo), hostport),
        None => (None, authority),
    };
    let Some((host, port_part)) = hostport.rsplit_once(':') else {
        return Ok(unchanged());
    };
    if host.starts_with('[') {
        if !host.ends_with(']') {
            return Ok(unchanged());
        }
    } else if host.contains(':') {
        return Ok(unchanged());
    }
    if port_part.is_empty() || port_part.parse::<u16>().is_ok() {
        return Ok(unchanged());
    }
    if !port_part.contains([',', '-', ':']) {
        return Ok(unchanged());
    }
    let ranges = parse_port_ranges(port_part)?;
    let first = ranges[0].split(':').next().unwrap_or(&ranges[0]);
    let mut rebuilt = format!("{scheme}://");
    if let Some(userinfo) = userinfo {
        rebuilt.push_str(userinfo);
        rebuilt.push('@');
    }
    rebuilt.push_str(host);
    rebuilt.push(':');
    rebuilt.push_str(first);
    rebuilt.push_str(&rest[authority_end..]);
    Ok((rebuilt, Some(port_part.to_string())))
}
