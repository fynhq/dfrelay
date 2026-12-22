use super::*;

pub(super) fn parse_vmess(uri: &str, source: &str) -> Result<Node, String> {
    let rest = strip_uri_scheme(uri, "vmess")?;
    let decoded = decode_base64_text(rest).ok_or("invalid vmess base64 payload")?;
    let value: Value =
        serde_json::from_str(&decoded).map_err(|e| format!("invalid vmess JSON: {e}"))?;
    let object = value.as_object().ok_or("vmess payload is not an object")?;

    let server = normalize_host(string_field(object, "add").ok_or("vmess missing add")?);
    if server.is_empty() {
        return Err("vmess missing add".to_string());
    }
    let port = number_field(object, "port").ok_or("vmess missing port")?;
    if port == 0 {
        return Err("vmess invalid port".to_string());
    }
    let uuid = string_field(object, "id").ok_or("vmess missing id")?;
    if uuid.is_empty() {
        return Err("vmess missing id".to_string());
    }
    ensure_uuid(uuid)?;
    let name = string_field(object, "ps")
        .map(str::to_string)
        .unwrap_or_else(|| format!("{server}:{port}"));
    let alter_id = number_field(object, "aid").unwrap_or(0);
    let security = string_field(object, "scy")
        .filter(|value| !value.is_empty())
        .unwrap_or("auto");
    ensure_vmess_security(security)?;
    let network = string_field(object, "net")
        .filter(|network| !network.is_empty())
        .unwrap_or("tcp")
        .to_ascii_lowercase();
    ensure_supported_network(&network)?;
    if network == "tcp"
        && string_field(object, "type")
            .map(str::trim)
            .is_some_and(|value| !value.is_empty() && !value.eq_ignore_ascii_case("none"))
    {
        return Err("vmess tcp header obfs is not supported".to_string());
    }
    let tls_enabled = super::super::outbound::tls_string_enabled(string_field(object, "tls"));
    let sni = string_field(object, "sni").filter(|s| !s.is_empty());
    let host = string_field(object, "host").filter(|s| !s.is_empty());
    let path = string_field(object, "path").filter(|s| !s.is_empty());
    let fingerprint = string_field(object, "fp").filter(|s| !s.is_empty());
    let alpn = string_field(object, "alpn")
        .map(super::super::outbound::split_alpn_list)
        .unwrap_or_default();
    let insecure = bool_field(object, "allowInsecure");

    let mut outbound = Map::new();
    outbound.insert("type".into(), json!("vmess"));
    outbound.insert("server".into(), json!(server));
    outbound.insert("server_port".into(), json!(port));
    outbound.insert("uuid".into(), json!(uuid));
    outbound.insert("security".into(), json!(security));
    if alter_id > 0 {
        outbound.insert("alter_id".into(), json!(alter_id));
    }
    if let Some(transport) = transport_value(&network, host, path, None) {
        outbound.insert("transport".into(), transport);
    }
    if tls_enabled {
        outbound.insert(
            "tls".into(),
            tls_value(true, sni.or(host), insecure, &alpn, fingerprint, None)?,
        );
    }

    Ok(Node::new(
        name,
        source.to_string(),
        "vmess".to_string(),
        server.to_string(),
        port,
        Value::Object(outbound),
    ))
}
