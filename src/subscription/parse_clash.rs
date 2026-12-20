use serde::Deserialize;
use serde_json::{json, Map, Value};

use super::model::Node;
use super::outbound::{
    ensure_hysteria2_obfs, ensure_reality_public_key, ensure_reality_short_id,
    ensure_shadowsocks_method, ensure_supported_network, ensure_tuic_congestion,
    ensure_tuic_udp_relay_mode, ensure_uuid, ensure_vless_flow, ensure_vmess_security,
    hysteria2_obfs_password, parse_port_ranges,
};
use crate::config::is_go_duration;

pub type ClashParseOutput = (Vec<Node>, Vec<(String, String)>);

type Mapping = Map<String, Value>;

// Only the proxies list is materialized; rules, proxy-groups and other large
// sections of a Clash document are skipped without keeping their values.
#[derive(Debug, Default, Deserialize)]
pub(crate) struct ClashDocument {
    #[serde(default)]
    pub(crate) proxies: ProxiesField,
}

// Tracks key presence separately so `proxies: null` still counts as a Clash document.
#[derive(Debug, Default)]
pub(crate) struct ProxiesField {
    present: bool,
    value: Value,
}

impl ProxiesField {
    pub(crate) fn is_present(&self) -> bool {
        self.present
    }

    pub(crate) fn as_array(&self) -> Option<&Vec<Value>> {
        self.value.as_array()
    }
}

impl<'de> Deserialize<'de> for ProxiesField {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        let value = Value::deserialize(deserializer)?;
        Ok(Self {
            present: true,
            value,
        })
    }
}

pub(crate) fn parse_yaml_document(text: &str) -> Result<ClashDocument, String> {
    let options = serde_saphyr::options! { with_snippet: false };
    serde_saphyr::from_str_with_options::<ClashDocument>(text, options).map_err(|err| {
        // Subscription YAML can contain credentials; never echo snippets or scalar values.
        match err.location() {
            Some(location) => format!("line {} column {}", location.line(), location.column()),
            None => "unknown position".to_string(),
        }
    })
}

#[cfg(test)]
pub fn parse_clash(text: &str, source: &str) -> Result<ClashParseOutput, String> {
    let document = parse_yaml_document(text).map_err(|err| format!("invalid YAML: {err}"))?;
    let proxies = document
        .proxies
        .as_array()
        .ok_or("Clash YAML has no proxies list")?;
    parse_clash_proxies(proxies, source)
}

pub(crate) fn parse_clash_proxies(
    proxies: &[Value],
    source: &str,
) -> Result<ClashParseOutput, String> {
    let mut nodes = Vec::new();
    let mut unsupported = Vec::new();
    for proxy in proxies {
        let Some(map) = proxy.as_object() else {
            continue;
        };
        let name = yaml_str(map, "name").unwrap_or("unnamed").to_string();
        match parse_proxy(map, source) {
            Ok(node) => {
                super::push_limited(&mut nodes, node, "nodes", super::MAX_NODES_PER_SOURCE)?
            }
            Err(reason) => super::push_limited(
                &mut unsupported,
                (name, reason),
                "unsupported entries",
                super::MAX_UNSUPPORTED_PER_SOURCE,
            )?,
        }
    }
    Ok((nodes, unsupported))
}

fn parse_proxy(proxy: &Mapping, source: &str) -> Result<Node, String> {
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
            let password = yaml_str(proxy, "password").ok_or("ss missing password")?;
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

fn attach_transport_tls(
    proxy: &Mapping,
    network: &str,
    outbound: &mut Map<String, Value>,
) -> Result<(), String> {
    attach_transport(proxy, network, outbound);
    let enabled = tls_enabled(proxy) || proxy.get("reality-opts").is_some();
    if enabled {
        outbound.insert("tls".into(), tls_value(proxy, enabled)?);
    }
    Ok(())
}

fn attach_transport(proxy: &Mapping, network: &str, outbound: &mut Map<String, Value>) {
    match network {
        "ws" => {
            let mut transport = Map::new();
            transport.insert("type".into(), json!("ws"));
            if let Some(opts) = proxy.get("ws-opts") {
                if let Some(path) = opts
                    .as_object()
                    .and_then(|mapping| mapping.get("path"))
                    .and_then(Value::as_str)
                {
                    transport.insert("path".into(), json!(path));
                }
                if let Some(headers) = opts
                    .as_object()
                    .and_then(|mapping| mapping.get("headers"))
                    .and_then(Value::as_object)
                {
                    let mut header_map = Map::new();
                    for (key, value) in headers {
                        if let Some(value) = value.as_str() {
                            header_map.insert(key.clone(), json!(value));
                        }
                    }
                    if !header_map.is_empty() {
                        transport.insert("headers".into(), Value::Object(header_map));
                    }
                }
            }
            outbound.insert("transport".into(), Value::Object(transport));
        }
        "grpc" => {
            let mut transport = Map::new();
            transport.insert("type".into(), json!("grpc"));
            if let Some(service_name) = proxy
                .get("grpc-opts")
                .and_then(Value::as_object)
                .and_then(|mapping| mapping.get("grpc-service-name"))
                .and_then(Value::as_str)
            {
                transport.insert("service_name".into(), json!(service_name));
            }
            outbound.insert("transport".into(), Value::Object(transport));
        }
        "h2" | "http" => {
            let mut transport = Map::new();
            transport.insert("type".into(), json!("http"));
            if let Some(opts) = proxy.get("h2-opts") {
                if let Some(host) = opts.as_object().and_then(|mapping| mapping.get("host")) {
                    transport.insert("host".into(), host.clone());
                }
                if let Some(path) = opts
                    .as_object()
                    .and_then(|mapping| mapping.get("path"))
                    .and_then(Value::as_str)
                {
                    transport.insert("path".into(), json!(path));
                }
            }
            outbound.insert("transport".into(), Value::Object(transport));
        }
        _ => {}
    }
}

fn tls_enabled(proxy: &Mapping) -> bool {
    match proxy.get("tls") {
        Some(Value::Bool(value)) => *value,
        Some(Value::String(value)) => super::outbound::tls_string_enabled(Some(value.as_str())),
        _ => false,
    }
}

fn tls_value(proxy: &Mapping, enabled: bool) -> Result<Value, String> {
    let server_name = yaml_str(proxy, "servername")
        .or_else(|| yaml_str(proxy, "sni"))
        .or_else(|| yaml_str(proxy, "host"));
    let insecure = yaml_bool(proxy, "skip-cert-verify")
        .unwrap_or(false)
        .then_some(true);
    let alpn = match proxy.get("alpn") {
        Some(Value::String(value)) => super::outbound::split_alpn_list(value),
        Some(Value::Array(values)) => values
            .iter()
            .filter_map(Value::as_str)
            .map(str::to_string)
            .collect(),
        _ => Vec::new(),
    };
    let fingerprint = yaml_str(proxy, "client-fingerprint");
    let reality = match proxy.get("reality-opts") {
        Some(reality) => {
            let mapping = reality.as_object().ok_or("reality-opts is not a mapping")?;
            let public_key = mapping
                .get("public-key")
                .and_then(Value::as_str)
                .filter(|value| !value.is_empty())
                .ok_or("reality-opts missing public-key")?;
            ensure_reality_public_key(public_key)?;
            let short_id = mapping
                .get("short-id")
                .and_then(Value::as_str)
                .unwrap_or("");
            ensure_reality_short_id(short_id)?;
            Some((public_key, short_id))
        }
        None => None,
    };
    super::outbound::tls_value(enabled, server_name, insecure, &alpn, fingerprint, reality)
}

fn add_auth(proxy: &Mapping, outbound: &mut Map<String, Value>) {
    if let Some(username) = yaml_str(proxy, "username") {
        outbound.insert("username".into(), json!(username));
    }
    if let Some(password) = yaml_str(proxy, "password") {
        outbound.insert("password".into(), json!(password));
    }
}

fn yaml_str<'a>(map: &'a Mapping, key: &str) -> Option<&'a str> {
    map.get(key).and_then(Value::as_str)
}

fn yaml_u16(map: &Mapping, key: &str) -> Option<u16> {
    map.get(key)
        .and_then(Value::as_u64)
        .and_then(|value| u16::try_from(value).ok())
}

fn yaml_u64(map: &Mapping, key: &str) -> Option<u64> {
    map.get(key).and_then(Value::as_u64)
}

fn insert_duration(
    proxy: &Mapping,
    clash_key: &str,
    sing_key: &str,
    outbound: &mut Map<String, Value>,
) {
    let Some(value) = proxy.get(clash_key) else {
        return;
    };
    let duration = match value {
        Value::Number(number) => number
            .as_u64()
            .filter(|seconds| *seconds > 0)
            .map(|seconds| format!("{seconds}s")),
        Value::String(text) => {
            let text = text.trim();
            is_go_duration(text).then(|| text.to_string())
        }
        _ => None,
    };
    if let Some(duration) = duration {
        outbound.insert(sing_key.to_string(), json!(duration));
    }
}

fn yaml_bool(map: &Mapping, key: &str) -> Option<bool> {
    map.get(key).and_then(Value::as_bool)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_common_clash_proxies() {
        let yaml = r#"
proxies:
  - name: "香港 SS"
    type: ss
    server: example.com
    port: 443
    cipher: aes-128-gcm
    password: secret
  - name: "日本 VMess"
    type: vmess
    server: 2001:db8::1
    port: 443
    uuid: 11111111-1111-1111-1111-111111111111
    alterId: 0
    cipher: auto
    tls: true
    network: ws
    servername: cdn.example.com
    ws-opts:
      path: /ws
      headers:
        Host: cdn.example.com
  - name: "美国 Trojan"
    type: trojan
    server: example.net
    port: 443
    password: pass
    sni: example.net
"#;
        let (nodes, unsupported) = parse_clash(yaml, "test").unwrap();
        assert_eq!(unsupported.len(), 0);
        assert_eq!(nodes.len(), 3);
        assert_eq!(nodes[0].protocol, "shadowsocks");
        assert_eq!(nodes[1].server, "2001:db8::1");
        assert_eq!(nodes[1].outbound.value()["transport"]["type"], "ws");
        assert_eq!(
            nodes[1].outbound.value()["tls"]["server_name"],
            "cdn.example.com"
        );
        assert_eq!(nodes[2].outbound.value()["type"], "trojan");
    }

    #[test]
    fn skips_unsupported_protocol_enums() {
        let yaml = r#"
proxies:
  - name: legacy-cipher
    type: ss
    server: example.com
    port: 443
    cipher: rc4-md5
    password: secret
  - name: bad-vmess-security
    type: vmess
    server: example.com
    port: 443
    uuid: 11111111-1111-1111-1111-111111111111
    cipher: rc4
  - name: bad-vless-flow
    type: vless
    server: example.com
    port: 443
    uuid: 11111111-1111-1111-1111-111111111111
    flow: xtls-rprx-origin
  - name: bad-hy2-obfs
    type: hysteria2
    server: example.com
    port: 443
    password: secret
    obfs: unknown
"#;
        let (nodes, unsupported) = parse_clash(yaml, "test").unwrap();
        assert!(nodes.is_empty());
        assert_eq!(unsupported.len(), 4);
        assert!(unsupported
            .iter()
            .any(|(_, reason)| reason.contains("cipher")));
        assert!(unsupported
            .iter()
            .any(|(_, reason)| reason.contains("vmess security")));
        assert!(unsupported
            .iter()
            .any(|(_, reason)| reason.contains("vless flow")));
        assert!(unsupported
            .iter()
            .any(|(_, reason)| reason.contains("hysteria2 obfs")));
    }

    #[test]
    fn skips_shadowsocks_plugin() {
        let yaml = r#"
proxies:
  - name: plugin
    type: ss
    server: example.com
    port: 443
    cipher: aes-128-gcm
    password: secret
    plugin: obfs
"#;
        let (nodes, unsupported) = parse_clash(yaml, "test").unwrap();
        assert!(nodes.is_empty());
        assert_eq!(unsupported.len(), 1);
    }

    #[test]
    fn rejects_zero_ports_and_empty_credentials() {
        let yaml = r#"
proxies:
  - name: zero
    type: ss
    server: example.com
    port: 0
    cipher: aes-128-gcm
    password: secret
  - name: empty-password
    type: ss
    server: example.com
    port: 443
    cipher: aes-128-gcm
    password: ""
"#;
        let (nodes, unsupported) = parse_clash(yaml, "test").unwrap();
        assert!(nodes.is_empty());
        assert_eq!(unsupported.len(), 2);
        assert!(unsupported
            .iter()
            .any(|(_, reason)| reason.contains("port")));
        assert!(unsupported
            .iter()
            .any(|(_, reason)| reason.contains("empty")));
    }

    #[test]
    fn reports_unsupported_type() {
        let yaml = r#"
proxies:
  - name: wg
    type: wireguard
    server: example.com
    port: 51820
"#;
        let (nodes, unsupported) = parse_clash(yaml, "test").unwrap();
        assert!(nodes.is_empty());
        assert!(unsupported[0].1.contains("wireguard"));
    }

    #[test]
    fn parses_anytls_with_tls_and_session_tuning() {
        let yaml = r#"
proxies:
  - name: "anytls node"
    type: anytls
    server: example.com
    port: 8443
    password: secret
    sni: cdn.example.com
    alpn: [h2, http/1.1]
    skip-cert-verify: true
    client-fingerprint: chrome
    idle-session-check-interval: 30
    idle-session-timeout: 1m
    min-idle-session: 2
"#;
        let (nodes, unsupported) = parse_clash(yaml, "test").unwrap();
        assert!(unsupported.is_empty());
        assert_eq!(nodes.len(), 1);
        let outbound = nodes[0].outbound.value();
        assert_eq!(nodes[0].protocol, "anytls");
        assert_eq!(outbound["type"], "anytls");
        assert_eq!(outbound["server_port"], 8443);
        assert_eq!(outbound["password"], "secret");
        assert_eq!(outbound["tls"]["enabled"], true);
        assert_eq!(outbound["tls"]["server_name"], "cdn.example.com");
        assert_eq!(outbound["tls"]["insecure"], true);
        assert_eq!(outbound["tls"]["utls"]["fingerprint"], "chrome");
        assert_eq!(outbound["idle_session_check_interval"], "30s");
        assert_eq!(outbound["idle_session_timeout"], "1m");
        assert_eq!(outbound["min_idle_session"], 2);
    }

    #[test]
    fn anytls_drops_invalid_duration_and_requires_password() {
        let yaml = r#"
proxies:
  - name: "bad duration"
    type: anytls
    server: example.com
    port: 443
    password: secret
    idle-session-timeout: soon
  - name: "no password"
    type: anytls
    server: example.com
    port: 443
  - name: "empty password"
    type: anytls
    server: example.com
    port: 443
    password: ""
  - name: "camouflage"
    type: anytls
    server: example.com
    port: 443
    password: secret
    shadow-tls-opts:
      version: 3
      password: pass
"#;
        let (nodes, unsupported) = parse_clash(yaml, "test").unwrap();
        assert_eq!(nodes.len(), 1);
        assert_eq!(nodes[0].outbound.value()["tls"]["enabled"], true);
        assert!(nodes[0]
            .outbound
            .value()
            .get("idle_session_timeout")
            .is_none());
        assert_eq!(unsupported.len(), 3);
        assert!(unsupported[0].1.contains("missing password"));
        assert!(unsupported[1].1.contains("missing password"));
        assert!(unsupported[2].1.contains("camouflage"));
    }

    #[test]
    fn go_duration_validation() {
        for valid in [
            "30s", "1m", "1h30m", "500ms", "1.5s", ".5s", "250us", "100ns",
        ] {
            assert!(
                crate::config::is_go_duration(valid),
                "{valid} should be valid"
            );
        }
        for invalid in ["", "soon", "30", "s", "1d", "-5s", "1x", "1m3", "1.s"] {
            assert!(
                !crate::config::is_go_duration(invalid),
                "{invalid} should be invalid"
            );
        }
    }

    #[test]
    fn parses_yaml_1_1_boolean_words() {
        let yaml = r#"
proxies:
  - name: booleans
    type: http
    server: example.com
    port: 443
    tls: yes
    skip-cert-verify: yes
"#;
        let (nodes, unsupported) = parse_clash(yaml, "test").unwrap();
        assert!(unsupported.is_empty());
        assert_eq!(nodes[0].outbound.value()["tls"]["enabled"], true);
        assert_eq!(nodes[0].outbound.value()["tls"]["insecure"], true);
    }

    #[test]
    fn maps_http_tls_and_rejects_unknown_transport() {
        let yaml = r#"
proxies:
  - name: secure http
    type: http
    server: example.com
    port: 443
    tls: true
    skip-cert-verify: true
    servername: proxy.example.com
  - name: bad transport
    type: vless
    server: example.com
    port: 443
    uuid: 11111111-1111-1111-1111-111111111111
    network: kcp
"#;
        let (nodes, unsupported) = parse_clash(yaml, "test").unwrap();
        assert_eq!(nodes.len(), 1);
        assert_eq!(nodes[0].outbound.value()["tls"]["enabled"], true);
        assert_eq!(nodes[0].outbound.value()["tls"]["insecure"], true);
        assert_eq!(
            nodes[0].outbound.value()["tls"]["server_name"],
            "proxy.example.com"
        );
        assert_eq!(unsupported.len(), 1);
        assert!(unsupported[0].1.contains("unsupported transport"));
    }

    #[test]
    fn clash_rejects_too_many_nodes() {
        let mut yaml = String::from("proxies:\n");
        for index in 1..=super::super::MAX_NODES_PER_SOURCE + 1 {
            yaml.push_str(&format!(
                "  - name: n{index}\n    type: ss\n    server: example.com\n    port: {index}\n    cipher: aes-128-gcm\n    password: p\n"
            ));
        }
        let err = parse_clash(&yaml, "test").unwrap_err();
        assert!(err.contains("more than"), "{err}");
    }

    #[test]
    fn clash_rejects_http_obfs_but_keeps_h2() {
        let yaml = r#"
proxies:
  - name: http obfs
    type: vmess
    server: example.com
    port: 443
    uuid: 11111111-1111-1111-1111-111111111111
    network: http
    http-opts:
      path: /obfs
  - name: h2
    type: vmess
    server: example.com
    port: 443
    uuid: 11111111-1111-1111-1111-111111111111
    network: h2
    h2-opts:
      host: cdn.example.com
      path: /h2
"#;
        let (nodes, unsupported) = parse_clash(yaml, "test").unwrap();
        assert_eq!(nodes.len(), 1);
        assert_eq!(nodes[0].outbound.value()["transport"]["type"], "http");
        assert_eq!(unsupported.len(), 1);
        assert!(
            unsupported[0].1.contains("Clash HTTP obfs"),
            "{}",
            unsupported[0].1
        );
    }

    #[test]
    fn clash_normalizes_uppercase_network() {
        let yaml = r#"
proxies:
  - name: upper ws
    type: vmess
    server: example.com
    port: 443
    uuid: 11111111-1111-1111-1111-111111111111
    network: WS
    ws-opts:
      path: /ws
"#;
        let (nodes, unsupported) = parse_clash(yaml, "test").unwrap();
        assert_eq!(unsupported.len(), 0);
        assert_eq!(nodes[0].outbound.value()["transport"]["type"], "ws");
    }

    #[test]
    fn clash_rejects_reality_without_public_key() {
        let yaml = r#"
proxies:
  - name: missing key
    type: vless
    server: example.com
    port: 443
    uuid: 11111111-1111-1111-1111-111111111111
    tls: true
    reality-opts:
      short-id: "1234"
  - name: with key
    type: vless
    server: example.com
    port: 443
    uuid: 11111111-1111-1111-1111-111111111111
    tls: true
    servername: example.com
    reality-opts:
      public-key: MDEyMzQ1Njc4OWFiY2RlZjAxMjM0NTY3ODlhYmNkZWY
      short-id: "1234"
"#;
        let (nodes, unsupported) = parse_clash(yaml, "test").unwrap();
        assert_eq!(nodes.len(), 1);
        assert_eq!(
            nodes[0].outbound.value()["tls"]["reality"]["public_key"],
            "MDEyMzQ1Njc4OWFiY2RlZjAxMjM0NTY3ODlhYmNkZWY"
        );
        assert_eq!(unsupported.len(), 1);
        assert!(
            unsupported[0].1.contains("public-key"),
            "{}",
            unsupported[0].1
        );
    }

    #[test]
    fn clash_reality_defaults_fingerprint_to_chrome() {
        let yaml = r#"
proxies:
  - name: no fp
    type: vless
    server: example.com
    port: 443
    uuid: 11111111-1111-1111-1111-111111111111
    tls: true
    reality-opts:
      public-key: MDEyMzQ1Njc4OWFiY2RlZjAxMjM0NTY3ODlhYmNkZWY
  - name: legacy fp
    type: vless
    server: example.com
    port: 443
    uuid: 11111111-1111-1111-1111-111111111111
    tls: true
    client-fingerprint: chrome_pq
    reality-opts:
      public-key: MDEyMzQ1Njc4OWFiY2RlZjAxMjM0NTY3ODlhYmNkZWY
"#;
        let (nodes, unsupported) = parse_clash(yaml, "test").unwrap();
        assert_eq!(unsupported.len(), 0);
        assert_eq!(nodes.len(), 2);
        for node in &nodes {
            assert_eq!(
                node.outbound.value()["tls"]["utls"]["fingerprint"],
                "chrome"
            );
        }
    }

    #[test]
    fn clash_rejects_invalid_reality_key_and_uuid() {
        let yaml = r#"
proxies:
  - name: bad key
    type: vless
    server: example.com
    port: 443
    uuid: 11111111-1111-1111-1111-111111111111
    tls: true
    reality-opts:
      public-key: abc
  - name: bad uuid
    type: vmess
    server: example.com
    port: 443
    uuid: uuid
    cipher: auto
"#;
        let (nodes, unsupported) = parse_clash(yaml, "test").unwrap();
        assert!(nodes.is_empty());
        assert_eq!(unsupported.len(), 2);
        assert!(unsupported[0].1.contains("public key"));
        assert!(unsupported[1].1.contains("uuid"));
    }

    #[test]
    fn clash_hysteria2_maps_ports_and_hop_interval() {
        let yaml = r#"
proxies:
  - name: hopping
    type: hysteria2
    server: example.com
    port: 443
    password: secret
    ports: "443,8443-9000"
    hop-interval: 15
"#;
        let (nodes, unsupported) = parse_clash(yaml, "test").unwrap();
        assert_eq!(unsupported.len(), 0);
        let outbound = nodes[0].outbound.value();
        assert_eq!(outbound["server_ports"][0], "443:443");
        assert_eq!(outbound["server_ports"][1], "8443:9000");
        assert_eq!(outbound["hop_interval"], "15s");
    }

    #[test]
    fn clash_hysteria2_obfs_requires_a_password() {
        let yaml = r#"
proxies:
  - name: h
    type: hysteria2
    server: example.com
    port: 443
    password: secret
    obfs: salamander
"#;
        let (nodes, unsupported) = parse_clash(yaml, "test").unwrap();
        assert!(nodes.is_empty());
        assert_eq!(unsupported.len(), 1);
        assert!(
            unsupported[0].1.contains("obfs-password"),
            "{:?}",
            unsupported
        );
    }

    #[test]
    fn clash_socks5_with_tls_is_rejected() {
        let yaml = r#"
proxies:
  - name: s
    type: socks5
    server: example.com
    port: 1080
    tls: true
    username: user
    password: pass
"#;
        let (nodes, unsupported) = parse_clash(yaml, "test").unwrap();
        assert!(nodes.is_empty());
        assert_eq!(unsupported.len(), 1);
        assert!(unsupported[0].1.contains("TLS"), "{:?}", unsupported);
    }
}
