use super::helpers::*;
use super::transport::*;
use super::*;

pub(super) fn parse_proxy(proxy: &Mapping, source: &str) -> Result<Node, String> {
    let kind = yaml_str(proxy, "type").ok_or("missing type")?;
    let server = yaml_str(proxy, "server")
        .ok_or("missing server")?
        .to_string();
    if server.is_empty() {
        return Err("missing server".to_string());
    }
    let port = yaml_u16(proxy, "port").ok_or("missing or invalid port")?;
    if port == 0 {
        return Err("invalid port".to_string());
    }
    let name = yaml_str(proxy, "name")
        .unwrap_or(&format!("{server}:{port}"))
        .to_string();
    let network = yaml_str(proxy, "network")
        .filter(|network| !network.is_empty())
        .unwrap_or("tcp")
        .to_ascii_lowercase();
    if matches!(kind, "vmess" | "vless" | "trojan") {
        ensure_supported_network(&network)?;
        if network == "http" {
            return Err("unsupported transport: http (Clash HTTP obfs)".to_string());
        }
        let has_public_key = proxy
            .get("reality-opts")
            .and_then(Value::as_object)
            .and_then(|mapping| mapping.get("public-key"))
            .and_then(Value::as_str)
            .is_some_and(|key| !key.is_empty());
        if proxy.get("reality-opts").is_some() && !has_public_key {
            return Err("reality-opts missing public-key".to_string());
        }
    }

    let (protocol, outbound) = match kind {
        "ss" => {
            if yaml_str(proxy, "plugin").is_some() {
                return Err("shadowsocks plugin is not supported".to_string());
            }
            let cipher = yaml_str(proxy, "cipher").ok_or("ss missing cipher")?;
            ensure_shadowsocks_method(cipher)?;
            let password = yaml_scalar_str(proxy, "password").ok_or("ss missing password")?;
            if cipher.is_empty() || password.is_empty() {
                return Err("ss cipher or password is empty".to_string());
            }
            (
                "shadowsocks",
                json!({
                    "type": "shadowsocks",
                    "server": server,
                    "server_port": port,
                    "method": cipher,
                    "password": password
                }),
            )
        }
        "vmess" => {
            let uuid = yaml_str(proxy, "uuid").ok_or("vmess missing uuid")?;
            if uuid.is_empty() {
                return Err("vmess missing uuid".to_string());
            }
            ensure_uuid(uuid)?;
            let alter_id = yaml_u16(proxy, "alterId").unwrap_or(0);
            let security = yaml_str(proxy, "cipher")
                .filter(|value| !value.is_empty())
                .unwrap_or("auto");
            ensure_vmess_security(security)?;
            let mut value = Map::new();
            value.insert("type".into(), json!("vmess"));
            value.insert("server".into(), json!(server));
            value.insert("server_port".into(), json!(port));
            value.insert("uuid".into(), json!(uuid));
            value.insert("security".into(), json!(security));
            if alter_id > 0 {
                value.insert("alter_id".into(), json!(alter_id));
            }
            attach_transport_tls(proxy, &network, &mut value)?;
            ("vmess", Value::Object(value))
        }
        "vless" => {
            let uuid = yaml_str(proxy, "uuid").ok_or("vless missing uuid")?;
            if uuid.is_empty() {
                return Err("vless missing uuid".to_string());
            }
            ensure_uuid(uuid)?;
            let mut value = Map::new();
            value.insert("type".into(), json!("vless"));
            value.insert("server".into(), json!(server));
            value.insert("server_port".into(), json!(port));
            value.insert("uuid".into(), json!(uuid));
            if let Some(flow) = yaml_str(proxy, "flow").filter(|value| !value.is_empty()) {
                ensure_vless_flow(flow)?;
                value.insert("flow".into(), json!(flow));
            }
            attach_transport_tls(proxy, &network, &mut value)?;
            ("vless", Value::Object(value))
        }
        "trojan" => {
            let password = yaml_str(proxy, "password").ok_or("trojan missing password")?;
            if password.is_empty() {
                return Err("trojan missing password".to_string());
            }
            let mut value = Map::new();
            value.insert("type".into(), json!("trojan"));
            value.insert("server".into(), json!(server));
            value.insert("server_port".into(), json!(port));
            value.insert("password".into(), json!(password));
            attach_transport(proxy, &network, &mut value);
            value.insert("tls".into(), tls_value(proxy, true)?);
            ("trojan", Value::Object(value))
        }
        "hysteria2" | "hy2" => {
            let password = yaml_str(proxy, "password").ok_or("hysteria2 missing password")?;
            if password.is_empty() {
                return Err("hysteria2 missing password".to_string());
            }
            let mut value = Map::new();
            value.insert("type".into(), json!("hysteria2"));
            value.insert("server".into(), json!(server));
            value.insert("server_port".into(), json!(port));
            value.insert("password".into(), json!(password));
            if let Some(obfs) = yaml_str(proxy, "obfs").filter(|value| !value.is_empty()) {
                ensure_hysteria2_obfs(obfs)?;
                let password = hysteria2_obfs_password(yaml_str(proxy, "obfs-password"))?;
                let mut obfs_value = Map::new();
                obfs_value.insert("type".into(), json!(obfs));
                obfs_value.insert("password".into(), json!(password));
                value.insert("obfs".into(), Value::Object(obfs_value));
            }
            if let Some(ports) = yaml_str(proxy, "ports").filter(|value| !value.is_empty()) {
                value.insert("server_ports".into(), json!(parse_port_ranges(ports)?));
            }
            insert_duration(proxy, "hop-interval", "hop_interval", &mut value);
            value.insert("tls".into(), tls_value(proxy, true)?);
            ("hysteria2", Value::Object(value))
        }
        "tuic" => {
            let uuid = yaml_str(proxy, "uuid").ok_or("tuic missing uuid")?;
            let password = yaml_str(proxy, "password").ok_or("tuic missing password")?;
            if uuid.is_empty() || password.is_empty() {
                return Err("tuic missing uuid or password".to_string());
            }
            ensure_uuid(uuid)?;
            let mut value = Map::new();
            value.insert("type".into(), json!("tuic"));
            value.insert("server".into(), json!(server));
            value.insert("server_port".into(), json!(port));
            value.insert("uuid".into(), json!(uuid));
            value.insert("password".into(), json!(password));
            if let Some(congestion) =
                yaml_str(proxy, "congestion-controller").filter(|value| !value.is_empty())
            {
                ensure_tuic_congestion(congestion)?;
                value.insert("congestion_control".into(), json!(congestion));
            }
            if let Some(mode) = yaml_str(proxy, "udp-relay-mode").filter(|value| !value.is_empty())
            {
                ensure_tuic_udp_relay_mode(mode)?;
                value.insert("udp_relay_mode".into(), json!(mode));
            }
            value.insert("tls".into(), tls_value(proxy, true)?);
            ("tuic", Value::Object(value))
        }
        "http" => {
            let mut value = Map::new();
            value.insert("type".into(), json!("http"));
            value.insert("server".into(), json!(server));
            value.insert("server_port".into(), json!(port));
            add_auth(proxy, &mut value);
            if tls_enabled(proxy) {
                value.insert("tls".into(), tls_value(proxy, true)?);
            }
            ("http", Value::Object(value))
        }
        "socks5" | "socks" => {
            if tls_enabled(proxy) {
                return Err("socks5 over TLS is not supported".to_string());
            }
            let mut value = Map::new();
            value.insert("type".into(), json!("socks"));
            value.insert("server".into(), json!(server));
            value.insert("server_port".into(), json!(port));
            add_auth(proxy, &mut value);
            ("socks", Value::Object(value))
        }
        "anytls" => {
            if ["shadow-tls-opts", "restls-opts", "jls-opts"]
                .iter()
                .any(|key| proxy.get(*key).is_some())
            {
                return Err("anytls camouflage variant is not supported".to_string());
            }
            let password = yaml_str(proxy, "password")
                .filter(|password| !password.is_empty())
                .ok_or("anytls missing password")?;
            let mut value = Map::new();
            value.insert("type".into(), json!("anytls"));
            value.insert("server".into(), json!(server));
            value.insert("server_port".into(), json!(port));
            value.insert("password".into(), json!(password));
            insert_duration(
                proxy,
                "idle-session-check-interval",
                "idle_session_check_interval",
                &mut value,
            );
            insert_duration(
                proxy,
                "idle-session-timeout",
                "idle_session_timeout",
                &mut value,
            );
            if let Some(min) = yaml_u64(proxy, "min-idle-session") {
                value.insert("min_idle_session".into(), json!(min));
            }
            value.insert("tls".into(), tls_value(proxy, true)?);
            ("anytls", Value::Object(value))
        }
        other => return Err(format!("unsupported protocol: {other}")),
    };

    Ok(Node::new(
        name,
        source.to_string(),
        protocol.to_string(),
        server,
        port,
        outbound,
    ))
}
