use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::model::{Node, Outbound};
use super::outbound::{
    ensure_hysteria2_obfs, ensure_reality_public_key, ensure_reality_short_id,
    ensure_shadowsocks_method, ensure_singbox_transport_type, ensure_tuic_congestion,
    ensure_tuic_udp_relay_mode, ensure_utls_fingerprint, ensure_uuid, ensure_vless_flow,
    ensure_vmess_security, hysteria2_obfs_password,
};
use super::parse_clash::{parse_clash_proxies, parse_yaml_document};
use super::parse_uri::{decode_base64_text, parse_uri_list};

const MAX_YAML_ALIASES: usize = 0;

// Heuristic text-level guard: counts `*` at YAML node starts before parsing.
// It intentionally errs on the side of rejecting (fail-safe) for unusual block
// scalar content that starts a line with `*`.
fn count_yaml_aliases(text: &str) -> usize {
    let mut count = 0usize;
    let mut at_node_start = true;
    let mut after_space = true;
    let mut in_single = false;
    let mut in_double = false;
    let mut in_comment = false;
    let mut escaped = false;
    for ch in text.chars() {
        if in_comment {
            if ch == '\n' {
                in_comment = false;
                at_node_start = true;
                after_space = true;
            }
            continue;
        }
        if in_single {
            if ch == '\'' {
                in_single = false;
            }
            continue;
        }
        if in_double {
            if escaped {
                escaped = false;
            } else if ch == '\\' {
                escaped = true;
            } else if ch == '"' {
                in_double = false;
            }
            continue;
        }
        match ch {
            '\n' => {
                at_node_start = true;
                after_space = true;
            }
            '#' if at_node_start || after_space => {
                in_comment = true;
            }
            '\'' if at_node_start => {
                in_single = true;
                at_node_start = false;
                after_space = false;
            }
            '"' if at_node_start => {
                in_double = true;
                at_node_start = false;
                after_space = false;
            }
            '*' if at_node_start => {
                count += 1;
                at_node_start = false;
                after_space = false;
            }
            '[' | '{' | ',' | '?' => {
                at_node_start = true;
                after_space = true;
            }
            ':' => {
                at_node_start = true;
                after_space = true;
            }
            '-' if at_node_start => {
                at_node_start = true;
                after_space = true;
            }
            ' ' | '\t' => {
                after_space = true;
            }
            _ => {
                at_node_start = false;
                after_space = false;
            }
        }
    }
    count
}

fn looks_like_clash(text: &str) -> bool {
    text.lines()
        .any(|line| line.trim_start().starts_with("proxies:"))
}

fn text_prefix(input: &str, max_bytes: usize) -> &str {
    if input.len() <= max_bytes {
        return input;
    }
    let mut end = max_bytes;
    while end > 0 && !input.is_char_boundary(end) {
        end -= 1;
    }
    &input[..end]
}

fn contains_ascii_case_insensitive(haystack: &str, needle: &str) -> bool {
    let needle = needle.as_bytes();
    haystack
        .as_bytes()
        .windows(needle.len())
        .any(|window| window.eq_ignore_ascii_case(needle))
}

fn ensure_alias_budget(text: &str) -> Result<(), String> {
    let aliases = count_yaml_aliases(text);
    if aliases > MAX_YAML_ALIASES {
        return Err(format!(
            "subscription uses YAML aliasing ({aliases} aliases); rejected to prevent memory exhaustion"
        ));
    }
    Ok(())
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UnsupportedNode {
    pub name: String,
    pub reason: String,
}

#[derive(Debug, Clone)]
pub struct ParseOutcome {
    pub nodes: Vec<Node>,
    pub unsupported: Vec<UnsupportedNode>,
}

fn outcome_from_parts(nodes: Vec<Node>, unsupported: Vec<(String, String)>) -> ParseOutcome {
    ParseOutcome {
        nodes,
        unsupported: unsupported
            .into_iter()
            .map(|(name, reason)| UnsupportedNode { name, reason })
            .collect(),
    }
}

pub fn detect_and_parse(body: &str, source: &str) -> Result<ParseOutcome, String> {
    detect_and_parse_inner(body, source, true)
}

fn detect_and_parse_inner(
    body: &str,
    source: &str,
    allow_base64: bool,
) -> Result<ParseOutcome, String> {
    let trimmed = body.trim_start_matches('\u{feff}').trim();
    if trimmed.is_empty() {
        return Err("empty subscription body".to_string());
    }
    let prefix = text_prefix(trimmed, 1024);
    if prefix
        .get(..9)
        .is_some_and(|head| head.eq_ignore_ascii_case("<!doctype"))
        || contains_ascii_case_insensitive(prefix, "<html")
    {
        return Err("subscription returned an HTML page; check URL or User-Agent".to_string());
    }

    if trimmed.starts_with('{') || trimmed.starts_with('[') {
        if let Some(outcome) = parse_sing_box_body(trimmed, source)? {
            return Ok(outcome);
        }
    }

    // SECURITY: cap YAML aliases before parsing; alias expansion is a DoS vector.
    let alias_error = ensure_alias_budget(trimmed).err();
    let mut yaml_error = None;
    if alias_error.is_none() {
        match parse_yaml_document(trimmed) {
            Ok(document) => {
                if document.proxies.is_present() {
                    let Some(proxies) = document.proxies.as_array() else {
                        return Err("Clash YAML has no proxies list".to_string());
                    };
                    let (nodes, unsupported) = parse_clash_proxies(proxies, source)?;
                    return Ok(outcome_from_parts(nodes, unsupported));
                }
            }
            Err(err) => yaml_error = Some(err.to_string()),
        }
    }

    if let Some(err) = yaml_error {
        if looks_like_clash(trimmed) {
            return Err(format!("invalid Clash YAML: {err}"));
        }
    }

    if let Some(message) = alias_error {
        return Err(message);
    }

    if allow_base64 {
        if let Some(decoded) = decode_base64_text(trimmed) {
            let decoded_trimmed = decoded.trim_start_matches('\u{feff}').trim();
            if decoded_trimmed != trimmed
                && (decoded_trimmed.starts_with('{') || decoded_trimmed.starts_with('['))
            {
                if let Some(outcome) = parse_sing_box_body(decoded_trimmed, source)? {
                    return Ok(outcome);
                }
            }
            if decoded.contains("://") {
                let (nodes, unsupported) = parse_uri_list(&decoded, source)?;
                if !nodes.is_empty() || !unsupported.is_empty() {
                    return Ok(outcome_from_parts(nodes, unsupported));
                }
            }
            if decoded_trimmed != trimmed && looks_like_clash(decoded_trimmed) {
                return detect_and_parse_inner(decoded_trimmed, source, false);
            }
        }
    }

    if trimmed.contains("://") {
        let (nodes, unsupported) = parse_uri_list(trimmed, source)?;
        if !nodes.is_empty() || !unsupported.is_empty() {
            return Ok(outcome_from_parts(nodes, unsupported));
        }
    }

    Err("unrecognized subscription format".to_string())
}

fn validate_sing_box_node(
    object: &serde_json::Map<String, Value>,
    kind: &str,
) -> Result<(), String> {
    validate_sing_box_fields(object, kind)?;
    let require = |field: &str| -> Result<&str, String> {
        object
            .get(field)
            .and_then(Value::as_str)
            .filter(|value| !value.is_empty())
            .ok_or_else(|| format!("{kind} missing {field}"))
    };
    match kind {
        "shadowsocks" => {
            let method = require("method")?;
            ensure_shadowsocks_method(method)?;
            require("password")?;
        }
        "vmess" => {
            ensure_uuid(require("uuid")?)?;
            if let Some(security) = object
                .get("security")
                .and_then(Value::as_str)
                .filter(|value| !value.is_empty())
            {
                ensure_vmess_security(security)?;
            }
            if let Some(alter_id) = object.get("alter_id") {
                if alter_id.as_u64().is_none() {
                    return Err(format!("{kind} alter_id must be a non-negative integer"));
                }
            }
        }
        "vless" => {
            ensure_uuid(require("uuid")?)?;
            if let Some(flow) = object
                .get("flow")
                .and_then(Value::as_str)
                .filter(|value| !value.is_empty())
            {
                ensure_vless_flow(flow)?;
            }
        }
        "trojan" | "hysteria2" | "anytls" => {
            require("password")?;
            if kind == "hysteria2" {
                if let Some(obfs) = object.get("obfs") {
                    let obfs = obfs
                        .as_object()
                        .ok_or_else(|| format!("{kind} obfs must be an object"))?;
                    let obfs_type = obfs
                        .get("type")
                        .and_then(Value::as_str)
                        .filter(|value| !value.is_empty())
                        .ok_or_else(|| format!("{kind} obfs missing type"))?;
                    ensure_hysteria2_obfs(obfs_type)?;
                    hysteria2_obfs_password(obfs.get("password").and_then(Value::as_str))?;
                }
            }
        }
        "tuic" => {
            ensure_uuid(require("uuid")?)?;
            require("password")?;
            if let Some(congestion) = object
                .get("congestion_control")
                .and_then(Value::as_str)
                .filter(|value| !value.is_empty())
            {
                ensure_tuic_congestion(congestion)?;
            }
            if let Some(mode) = object
                .get("udp_relay_mode")
                .and_then(Value::as_str)
                .filter(|value| !value.is_empty())
            {
                ensure_tuic_udp_relay_mode(mode)?;
            }
        }
        "shadowtls" => {
            return Err("shadowtls requires a shadowsocks detour; not supported".to_string());
        }
        "ssh" => {
            require("user")?;
        }
        "http" | "socks" | "hysteria" | "tor" => {}
        other => return Err(format!("unsupported protocol: {other}")),
    }
    validate_nested_fields(object, kind)?;
    Ok(())
}

/// Rejects outbound fields that can execute helpers or read arbitrary local
/// files. Sing-box JSON is passed through to the generated config, so the
/// URI/Clash parser restrictions must hold here as well.
fn validate_sing_box_fields(
    object: &serde_json::Map<String, Value>,
    kind: &str,
) -> Result<(), String> {
    for field in ["plugin", "plugin_opts"] {
        if object.contains_key(field) {
            return Err(format!("{kind} {field} is not supported"));
        }
    }
    if kind == "ssh" && object.contains_key("private_key_path") {
        return Err(format!("{kind} private_key_path is not supported"));
    }
    if let Some(tls) = object.get("tls").and_then(Value::as_object) {
        for field in [
            "certificate_path",
            "client_certificate_path",
            "client_key_path",
        ] {
            if tls.contains_key(field) {
                return Err(format!("{kind} tls.{field} is not supported"));
            }
        }
    }
    Ok(())
}

fn validate_nested_fields(
    object: &serde_json::Map<String, Value>,
    kind: &str,
) -> Result<(), String> {
    if let Some(tls) = object.get("tls") {
        let tls = tls
            .as_object()
            .ok_or_else(|| format!("{kind} tls must be an object"))?;
        if let Some(server_name) = tls.get("server_name") {
            require_non_empty_string(server_name, kind, "tls.server_name")?;
        }
        if let Some(alpn) = tls.get("alpn") {
            let alpn = alpn
                .as_array()
                .ok_or_else(|| format!("{kind} tls.alpn must be an array"))?;
            if alpn.is_empty() {
                return Err(format!("{kind} tls.alpn must not be empty"));
            }
            for value in alpn {
                require_non_empty_string(value, kind, "tls.alpn entry")?;
            }
        }
        let mut utls_fingerprint = None;
        if let Some(utls) = tls.get("utls") {
            let utls = utls
                .as_object()
                .ok_or_else(|| format!("{kind} tls.utls must be an object"))?;
            if let Some(fingerprint) = utls.get("fingerprint") {
                let fingerprint =
                    require_non_empty_string(fingerprint, kind, "tls.utls.fingerprint")?;
                ensure_utls_fingerprint(fingerprint)?;
                utls_fingerprint = Some(fingerprint);
            }
        }
        if let Some(reality) = tls.get("reality") {
            let reality = reality
                .as_object()
                .ok_or_else(|| format!("{kind} tls.reality must be an object"))?;
            let public_key = reality
                .get("public_key")
                .ok_or_else(|| format!("{kind} tls.reality missing public_key"))?;
            let public_key = require_non_empty_string(public_key, kind, "tls.reality.public_key")?;
            ensure_reality_public_key(public_key)?;
            if let Some(short_id) = reality.get("short_id") {
                let short_id = require_string(short_id, kind, "tls.reality.short_id")?;
                ensure_reality_short_id(short_id)?;
            }
            if utls_fingerprint.is_none() {
                return Err(format!(
                    "{kind} tls.reality requires a supported utls fingerprint"
                ));
            }
        }
    }
    if let Some(transport) = object.get("transport") {
        let transport = transport
            .as_object()
            .ok_or_else(|| format!("{kind} transport must be an object"))?;
        let transport_type = transport
            .get("type")
            .ok_or_else(|| format!("{kind} transport missing type"))?;
        let transport_type = require_non_empty_string(transport_type, kind, "transport.type")?;
        ensure_singbox_transport_type(transport_type)?;
        for field in ["path", "service_name"] {
            if let Some(value) = transport.get(field) {
                require_non_empty_string(value, kind, &format!("transport.{field}"))?;
            }
        }
        if let Some(host) = transport.get("host") {
            match host {
                Value::String(host) if !host.trim().is_empty() => {}
                Value::Array(hosts) if !hosts.is_empty() => {
                    for host in hosts {
                        require_non_empty_string(host, kind, "transport.host entry")?;
                    }
                }
                _ => {
                    return Err(format!(
                        "{kind} transport.host must be a non-empty string or array"
                    ))
                }
            }
        }
        if let Some(headers) = transport.get("headers") {
            let headers = headers
                .as_object()
                .ok_or_else(|| format!("{kind} transport.headers must be an object"))?;
            for (name, value) in headers {
                if !value.is_string() {
                    return Err(format!("{kind} transport.headers.{name} must be a string"));
                }
            }
        }
    }
    Ok(())
}

fn require_non_empty_string<'a>(
    value: &'a Value,
    kind: &str,
    field: &str,
) -> Result<&'a str, String> {
    let value = require_string(value, kind, field)?;
    if value.trim().is_empty() {
        return Err(format!("{kind} {field} must not be empty"));
    }
    Ok(value)
}

fn require_string<'a>(value: &'a Value, kind: &str, field: &str) -> Result<&'a str, String> {
    value
        .as_str()
        .ok_or_else(|| format!("{kind} {field} must be a string"))
}

fn parse_sing_box_body(text: &str, source: &str) -> Result<Option<ParseOutcome>, String> {
    #[derive(Deserialize)]
    struct Document {
        #[serde(default)]
        outbounds: Option<Value>,
    }

    if text.starts_with('{') {
        let Ok(document) = serde_json::from_str::<Document>(text) else {
            return Ok(None);
        };
        let Some(outbounds) = document.outbounds.as_ref().and_then(Value::as_array) else {
            return Ok(None);
        };
        return parse_sing_box_outbounds(outbounds, source);
    }
    let Ok(outbounds) = serde_json::from_str::<Vec<Value>>(text) else {
        return Ok(None);
    };
    parse_sing_box_outbounds(&outbounds, source)
}

fn parse_sing_box_outbounds(
    outbounds: &[Value],
    source: &str,
) -> Result<Option<ParseOutcome>, String> {
    let mut nodes = Vec::new();
    let mut unsupported = Vec::new();
    for outbound in outbounds {
        let Some(object) = outbound.as_object() else {
            continue;
        };
        let Some(kind) = object.get("type").and_then(Value::as_str) else {
            continue;
        };
        let name = object
            .get("tag")
            .and_then(Value::as_str)
            .unwrap_or(kind)
            .to_string();
        if matches!(kind, "direct" | "block" | "selector" | "urltest" | "dns") {
            continue;
        }
        let (Some(server), Some(port)) = (
            object
                .get("server")
                .and_then(Value::as_str)
                .filter(|server| !server.trim().is_empty()),
            object.get("server_port").and_then(Value::as_u64),
        ) else {
            super::push_limited(
                &mut unsupported,
                UnsupportedNode {
                    name,
                    reason: "missing server or server_port".to_string(),
                },
                "unsupported entries",
                super::MAX_UNSUPPORTED_PER_SOURCE,
            )?;
            continue;
        };
        let port = match u16::try_from(port) {
            Ok(port) if port > 0 => port,
            _ => {
                super::push_limited(
                    &mut unsupported,
                    UnsupportedNode {
                        name,
                        reason: "invalid server_port".to_string(),
                    },
                    "unsupported entries",
                    super::MAX_UNSUPPORTED_PER_SOURCE,
                )?;
                continue;
            }
        };
        if let Err(reason) = validate_sing_box_node(object, kind) {
            super::push_limited(
                &mut unsupported,
                UnsupportedNode { name, reason },
                "unsupported entries",
                super::MAX_UNSUPPORTED_PER_SOURCE,
            )?;
            continue;
        }
        let mut outbound = outbound.clone();
        if let Some(object) = outbound.as_object_mut() {
            object.remove("tag");
        }
        strip_detour(&mut outbound);
        super::push_limited(
            &mut nodes,
            Node::new(
                name,
                source.to_string(),
                kind.to_string(),
                server.to_string(),
                port,
                outbound,
            ),
            "nodes",
            super::MAX_NODES_PER_SOURCE,
        )?;
    }
    if nodes.is_empty() && unsupported.is_empty() {
        return Ok(None);
    }
    Ok(Some(ParseOutcome { nodes, unsupported }))
}

/// Re-validates a node loaded from the on-disk cache against the current
/// parser rules and rebuilds its tag/sanitized fields.
pub fn revalidate_cached_node(node: &Node) -> Option<Node> {
    let tag = crate::text::sanitize_owned(node.tag.clone());
    if tag.is_empty() {
        return None;
    }
    let mut value = node.outbound.value();
    let (kind, server, port) = {
        let object = value.as_object_mut()?;
        let kind = object
            .get("type")
            .and_then(Value::as_str)
            .map(str::to_string)?;
        if kind != node.protocol {
            return None;
        }
        let server = object
            .get("server")
            .and_then(Value::as_str)
            .map(str::to_string)?;
        let port = object
            .get("server_port")
            .and_then(Value::as_u64)
            .and_then(|port| u16::try_from(port).ok())?;
        if server != node.server || port != node.port {
            return None;
        }
        validate_sing_box_node(object, &kind).ok()?;
        object.remove("tag");
        (kind, server, port)
    };
    strip_detour(&mut value);
    if let Some(object) = value.as_object_mut() {
        object.insert("tag".to_string(), Value::String(tag.clone()));
    }
    Some(Node {
        tag,
        name: crate::text::sanitize_owned(node.name.clone()),
        source: crate::text::sanitize_owned(node.source.clone()),
        protocol: kind,
        server,
        port,
        outbound: Outbound::from_value(&value),
    })
}

fn strip_detour(value: &mut Value) {
    match value {
        Value::Object(object) => {
            object.remove("detour");
            for nested in object.values_mut() {
                strip_detour(nested);
            }
        }
        Value::Array(items) => {
            for item in items {
                strip_detour(item);
            }
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use base64::engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD};
    use base64::Engine;

    #[test]
    fn detects_clash_yaml() {
        let outcome = detect_and_parse(
            "proxies:\n  - name: a\n    type: ss\n    server: example.com\n    port: 443\n    cipher: aes-128-gcm\n    password: p\n",
            "test",
        )
        .unwrap();
        assert_eq!(outcome.nodes.len(), 1);
    }

    #[test]
    fn clash_ignores_unrelated_sections() {
        let outcome = detect_and_parse(
            "proxies:\n  - name: a\n    type: ss\n    server: example.com\n    port: 443\n    cipher: aes-128-gcm\n    password: p\nproxy-groups:\n  - name: auto\n    type: url-test\n    proxies: [a]\nrules:\n  - DOMAIN-SUFFIX,example.com,DIRECT\n",
            "test",
        )
        .unwrap();
        assert_eq!(outcome.nodes.len(), 1);
    }

    #[test]
    fn clash_with_null_proxies_still_errors() {
        let err = detect_and_parse("proxies:\nrules:\n  - MATCH,DIRECT\n", "test").unwrap_err();
        assert!(err.contains("no proxies list"), "{err}");
    }

    #[test]
    fn sing_box_json_ignores_route_and_dns() {
        let body = serde_json::json!({
            "outbounds": [{
                "type": "shadowsocks",
                "tag": "a",
                "server": "example.com",
                "server_port": 443,
                "method": "aes-128-gcm",
                "password": "p"
            }],
            "route": {"rules": [{"domain_suffix": ["example.com"], "outbound": "a"}]},
            "dns": {"servers": [{"tag": "dns", "address": "1.1.1.1"}]}
        })
        .to_string();
        let outcome = detect_and_parse(&body, "test").unwrap();
        assert_eq!(outcome.nodes.len(), 1);
    }

    #[test]
    fn detects_base64_uri_list() {
        let uri = "ss://YWVzLTEyOC1nY206c2VjcmV0@example.com:443#a";
        let body = STANDARD.encode(format!("{uri}\nwireguard://bad"));
        let outcome = detect_and_parse(&body, "test").unwrap();
        assert_eq!(outcome.nodes.len(), 1);
        assert_eq!(outcome.unsupported.len(), 1);
    }

    #[test]
    fn detects_sing_box_json() {
        let body = serde_json::json!({
            "outbounds": [{
                "type": "shadowsocks", "tag": "n1", "server": "example.com",
                "server_port": 443, "method": "aes-128-gcm", "password": "p"
            }]
        })
        .to_string();
        let outcome = detect_and_parse(&body, "test").unwrap();
        assert_eq!(outcome.nodes.len(), 1);
    }

    #[test]
    fn rejects_standalone_shadowtls_and_invalid_uuid() {
        let body = serde_json::json!({
            "outbounds": [
                { "type": "shadowtls", "tag": "st", "server": "example.com",
                  "server_port": 443, "password": "p" },
                { "type": "vless", "tag": "bad", "server": "example.com",
                  "server_port": 443, "uuid": "u" }
            ]
        })
        .to_string();
        let outcome = detect_and_parse(&body, "test").unwrap();
        assert!(outcome.nodes.is_empty());
        assert_eq!(outcome.unsupported.len(), 2);
        assert!(outcome.unsupported[0].reason.contains("shadowtls"));
        assert!(outcome.unsupported[1].reason.contains("uuid"));
    }

    #[test]
    fn strips_nested_dial_detour() {
        let body = serde_json::json!({
            "outbounds": [{
                "type": "vless", "tag": "n1", "server": "example.com",
                "server_port": 443, "uuid": "11111111-1111-1111-1111-111111111111",
                "dial": { "detour": "direct", "bind_interface": "eth0" }
            }]
        })
        .to_string();
        let outcome = detect_and_parse(&body, "test").unwrap();
        let outbound = outcome.nodes[0].outbound.value();
        assert!(outbound["dial"].get("detour").is_none());
        assert_eq!(outbound["dial"]["bind_interface"], "eth0");
    }

    #[test]
    fn rejects_malformed_sing_box_transport_but_keeps_siblings() {
        let body = serde_json::json!({
            "outbounds": [
                {
                    "type": "vless", "tag": "bad", "server": "example.com",
                    "server_port": 443,
                    "uuid": "11111111-1111-1111-1111-111111111111",
                    "tls": { "enabled": true, "reality": { "short_id": "01" } }
                },
                {
                    "type": "shadowsocks", "tag": "good", "server": "example.com",
                    "server_port": 443, "method": "aes-128-gcm", "password": "p"
                },
                {
                    "type": "vless", "tag": "empty-server", "server": "  ",
                    "server_port": 443,
                    "uuid": "11111111-1111-1111-1111-111111111111"
                }
            ]
        })
        .to_string();
        let outcome = detect_and_parse(&body, "test").unwrap();
        assert_eq!(outcome.nodes.len(), 1);
        assert_eq!(outcome.nodes[0].name, "good");
        assert_eq!(outcome.unsupported.len(), 2);
        assert!(outcome
            .unsupported
            .iter()
            .any(|node| node.reason.contains("public_key")));
        assert!(outcome
            .unsupported
            .iter()
            .any(|node| node.reason.contains("server")));
    }

    #[test]
    fn rejects_unsupported_sing_box_enums() {
        let body = serde_json::json!({
            "outbounds": [{
                "type": "shadowsocks", "tag": "bad", "server": "example.com",
                "server_port": 443, "method": "rc4-md5", "password": "p"
            }]
        })
        .to_string();
        let outcome = detect_and_parse(&body, "test").unwrap();
        assert!(outcome.nodes.is_empty());
        assert_eq!(outcome.unsupported.len(), 1);
        assert!(outcome.unsupported[0].reason.contains("cipher"));
    }

    #[test]
    fn rejects_html() {
        let err = detect_and_parse("<html>login</html>", "test").unwrap_err();
        assert!(err.contains("HTML"));

        let err = detect_and_parse("<!DOCTYPE html><HTML><body>login</body>", "test").unwrap_err();
        assert!(err.contains("HTML"));
    }

    #[test]
    fn rejects_unknown_content() {
        assert!(detect_and_parse("hello world", "test").is_err());
    }

    #[test]
    fn reports_yaml_errors_for_clash_like_bodies() {
        let err = detect_and_parse("proxies:\n  - name: [broken\n", "test").unwrap_err();
        assert!(err.contains("invalid Clash YAML"), "{err}");
    }

    #[test]
    fn yaml_errors_do_not_echo_subscription_secrets() {
        let body = "proxies:\n  - name: n\n    type: ss\n    server: example.com\n    port: 443\n    cipher: aes-128-gcm\n    password: supersecret\n    broken: [\n";
        let err = detect_and_parse(body, "test").unwrap_err();
        assert!(err.contains("invalid Clash YAML"), "{err}");
        assert!(err.contains("line "), "{err}");
        assert!(!err.contains("supersecret"), "{err}");
    }

    #[test]
    fn rejects_duplicate_yaml_keys() {
        let body = "proxies:\n  - name: n\n    type: ss\n    server: example.com\n    port: 443\n    cipher: aes-128-gcm\n    password: p\n    password: q\n";
        let err = detect_and_parse(body, "test").unwrap_err();
        assert!(err.contains("invalid Clash YAML"), "{err}");
    }

    #[test]
    fn tolerates_non_string_yaml_keys_outside_proxies() {
        let body = "proxies:\n  - name: n\n    type: ss\n    server: example.com\n    port: 443\n    cipher: aes-128-gcm\n    password: p\n1: ignored\n";
        let outcome = detect_and_parse(body, "test").unwrap();
        assert_eq!(outcome.nodes.len(), 1);
    }

    #[test]
    fn reports_unsupported_or_incomplete_sing_box_nodes() {
        let body = serde_json::json!({
            "outbounds": [
                {
                    "type": "wireguard", "tag": "wg", "server": "example.com",
                    "server_port": 51820
                },
                {
                    "type": "shadowsocks", "tag": "ss", "server": "example.com",
                    "server_port": 443, "password": "p"
                },
                {
                    "type": "shadowsocks", "tag": "good", "server": "example.com",
                    "server_port": 443, "method": "aes-128-gcm", "password": "p"
                }
            ]
        })
        .to_string();
        let outcome = detect_and_parse(&body, "test").unwrap();
        assert_eq!(outcome.nodes.len(), 1);
        assert_eq!(outcome.unsupported.len(), 2);
        assert!(outcome
            .unsupported
            .iter()
            .any(|item| item.reason.contains("wireguard")));
        assert!(outcome
            .unsupported
            .iter()
            .any(|item| item.reason.contains("missing method")));
    }

    #[test]
    fn counts_aliases_at_node_boundaries() {
        assert_eq!(count_yaml_aliases("a: *x\nb: *y"), 2);
        assert_eq!(count_yaml_aliases("name: \"a*b*c\""), 0);
        assert_eq!(count_yaml_aliases("name: 'a*b'"), 0);
        assert_eq!(count_yaml_aliases("password: a*b"), 0);
        assert_eq!(count_yaml_aliases("# don't\nb: *x"), 1);
        assert_eq!(count_yaml_aliases("name: Bob's node\nb: *x"), 1);
        assert_eq!(count_yaml_aliases("# ****"), 0);
        assert_eq!(count_yaml_aliases("a: &a [x, x]\nb: [*a]"), 1);
        assert_eq!(count_yaml_aliases(""), 0);
    }

    #[test]
    fn rejects_yaml_alias_bomb() {
        let mut body = String::from("a: &a [x, x, x]\n");
        let mut prev = 'a';
        for level in 0..8 {
            let name = (b'b' + level) as char;
            body.push_str(&format!(
                "{name}: &{name} [*{prev}, *{prev}, *{prev}, *{prev}]\n"
            ));
            prev = name;
        }
        let err = detect_and_parse(&body, "test").unwrap_err();
        assert!(err.contains("aliasing"), "unexpected error: {err}");
    }

    #[test]
    fn rejects_alias_hidden_behind_plain_scalar_apostrophe() {
        let body = "name: Bob's node\nb: *x\n";
        let err = detect_and_parse(body, "test").unwrap_err();
        assert!(err.contains("aliasing"), "unexpected error: {err}");
    }

    #[test]
    fn alias_budget_rejects_any_alias() {
        assert!(ensure_alias_budget("a: x").is_ok());
        assert!(ensure_alias_budget("a: *x").is_err());
        assert!(ensure_alias_budget("name: \"a*b\"").is_ok());
    }

    #[test]
    fn sing_box_json_rejects_too_many_nodes() {
        let outbounds: Vec<Value> = (1..=super::super::MAX_NODES_PER_SOURCE + 1)
            .map(|port| {
                serde_json::json!({
                    "type": "shadowsocks",
                    "tag": format!("n{port}"),
                    "server": "example.com",
                    "server_port": port,
                    "method": "aes-128-gcm",
                    "password": "p"
                })
            })
            .collect();
        let body = serde_json::json!({ "outbounds": outbounds }).to_string();
        let err = detect_and_parse(&body, "test").unwrap_err();
        assert!(err.contains("more than"), "{err}");
    }

    #[test]
    fn sing_box_json_reports_missing_server_fields_but_ignores_groups() {
        let body = serde_json::json!({
            "outbounds": [
                { "type": "selector", "tag": "proxy", "outbounds": ["a"] },
                { "type": "direct", "tag": "direct" },
                { "type": "shadowsocks", "tag": "no-server", "server_port": 443,
                  "method": "aes-128-gcm", "password": "p" },
                { "type": "vmess", "tag": "no-port", "server": "example.com",
                  "uuid": "11111111-1111-1111-1111-111111111111" }
            ]
        })
        .to_string();
        let outcome = detect_and_parse(&body, "test").unwrap();
        assert_eq!(outcome.nodes.len(), 0);
        assert_eq!(outcome.unsupported.len(), 2);
        assert!(outcome
            .unsupported
            .iter()
            .all(|item| item.reason.contains("missing server or server_port")));
    }

    #[test]
    fn alias_rejection_is_not_masked_by_uri_fallback() {
        let body = "a: &a\n  x: 1\nb: *a\nurl: https://example.com/sub\n";
        let err = detect_and_parse(body, "test").unwrap_err();
        assert!(err.contains("aliasing"), "unexpected error: {err}");
    }

    // Heuristic scanner: block scalar content starting a line with `*` is
    // rejected (fail-safe) rather than risk an alias DoS.
    #[test]
    fn alias_scanner_rejects_star_lines_in_block_scalars() {
        let body = "proxies:\n  - name: a\n    type: ss\n    server: example.com\n    port: 443\n    cipher: aes-128-gcm\n    password: |\n      *literal\n";
        let err = detect_and_parse(body, "test").unwrap_err();
        assert!(err.contains("aliasing"), "unexpected error: {err}");
    }

    #[test]
    fn html_marker_beyond_the_prefix_does_not_reject_the_body() {
        let padding = "x".repeat(1100);
        let body = format!("ss://YWVzLTEyOC1nY206c2VjcmV0@example.com:443#{padding}-<html>");
        let outcome = detect_and_parse(&body, "test").unwrap();
        assert_eq!(outcome.nodes.len(), 1);
    }

    #[test]
    fn sing_box_json_rejects_unsupported_transport_and_fingerprint() {
        let body = serde_json::json!({
            "outbounds": [
                { "type": "vless", "tag": "kcp", "server": "example.com", "server_port": 443,
                  "uuid": "11111111-1111-1111-1111-111111111111",
                  "transport": { "type": "kcp" } },
                { "type": "vless", "tag": "fp", "server": "example.com", "server_port": 443,
                  "uuid": "11111111-1111-1111-1111-111111111111",
                  "tls": { "enabled": true, "utls": { "enabled": true, "fingerprint": "nope" } } },
                { "type": "vless", "tag": "ok", "server": "example.com", "server_port": 443,
                  "uuid": "11111111-1111-1111-1111-111111111111",
                  "transport": { "type": "ws", "path": "/ws" } }
            ]
        })
        .to_string();
        let outcome = detect_and_parse(&body, "test").unwrap();
        assert_eq!(outcome.nodes.len(), 1);
        assert_eq!(outcome.nodes[0].name, "ok");
        assert_eq!(outcome.unsupported.len(), 2);
        assert!(outcome.unsupported[0].reason.contains("transport"));
        assert!(outcome.unsupported[1].reason.contains("fingerprint"));
    }

    #[test]
    fn sing_box_json_validates_reality_fields() {
        let public_key = URL_SAFE_NO_PAD.encode([7u8; 32]);
        let body = serde_json::json!({
            "outbounds": [
                { "type": "vless", "tag": "no-utls", "server": "example.com", "server_port": 443,
                  "uuid": "11111111-1111-1111-1111-111111111111",
                  "tls": { "enabled": true, "reality": { "enabled": true, "public_key": public_key } } },
                { "type": "vless", "tag": "bad-key", "server": "example.com", "server_port": 443,
                  "uuid": "11111111-1111-1111-1111-111111111111",
                  "tls": { "enabled": true,
                           "utls": { "enabled": true, "fingerprint": "chrome" },
                           "reality": { "enabled": true, "public_key": "abc" } } },
                { "type": "vless", "tag": "bad-sid", "server": "example.com", "server_port": 443,
                  "uuid": "11111111-1111-1111-1111-111111111111",
                  "tls": { "enabled": true,
                           "utls": { "enabled": true, "fingerprint": "chrome" },
                           "reality": { "enabled": true, "public_key": public_key, "short_id": "zz" } } },
                { "type": "vless", "tag": "ok", "server": "example.com", "server_port": 443,
                  "uuid": "11111111-1111-1111-1111-111111111111",
                  "tls": { "enabled": true,
                           "utls": { "enabled": true, "fingerprint": "chrome" },
                           "reality": { "enabled": true, "public_key": public_key, "short_id": "abcd" } } }
            ]
        })
        .to_string();
        let outcome = detect_and_parse(&body, "test").unwrap();
        assert_eq!(outcome.nodes.len(), 1);
        assert_eq!(outcome.nodes[0].name, "ok");
        assert_eq!(outcome.unsupported.len(), 3);
        assert!(outcome.unsupported[0].reason.contains("utls"));
        assert!(outcome.unsupported[1].reason.contains("public key"));
        assert!(outcome.unsupported[2].reason.contains("short id"));
    }

    #[test]
    fn sing_box_json_hysteria2_obfs_requires_password() {
        let body = serde_json::json!({
            "outbounds": [
                { "type": "hysteria2", "tag": "no-pass", "server": "example.com", "server_port": 443,
                  "password": "p", "obfs": { "type": "salamander" } },
                { "type": "hysteria2", "tag": "ok", "server": "example.com", "server_port": 443,
                  "password": "p", "obfs": { "type": "salamander", "password": "o" } }
            ]
        })
        .to_string();
        let outcome = detect_and_parse(&body, "test").unwrap();
        assert_eq!(outcome.nodes.len(), 1);
        assert_eq!(outcome.unsupported.len(), 1);
        assert!(outcome.unsupported[0].reason.contains("obfs-password"));
    }

    #[test]
    fn sing_box_json_rejects_plugin_and_local_file_fields() {
        let body = serde_json::json!({
            "outbounds": [
                { "type": "shadowsocks", "tag": "plugin", "server": "example.com", "server_port": 443,
                  "method": "aes-128-gcm", "password": "p", "plugin": "v2ray-plugin" },
                { "type": "ssh", "tag": "ssh-path", "server": "example.com", "server_port": 22,
                  "user": "u", "private_key_path": "/etc/passwd" },
                { "type": "vless", "tag": "tls-path", "server": "example.com", "server_port": 443,
                  "uuid": "11111111-1111-1111-1111-111111111111",
                  "tls": { "enabled": true, "certificate_path": "/etc/passwd" } },
                { "type": "shadowsocks", "tag": "good", "server": "example.com", "server_port": 443,
                  "method": "aes-128-gcm", "password": "p" }
            ]
        })
        .to_string();
        let outcome = detect_and_parse(&body, "test").unwrap();
        assert_eq!(outcome.nodes.len(), 1);
        assert_eq!(outcome.nodes[0].name, "good");
        assert_eq!(outcome.unsupported.len(), 3);
        assert!(outcome.unsupported[0].reason.contains("plugin"));
        assert!(outcome.unsupported[1].reason.contains("private_key_path"));
        assert!(outcome.unsupported[2].reason.contains("certificate_path"));
    }

    #[test]
    fn detects_base64_wrapped_clash_yaml_and_sing_box_json() {
        let yaml = "proxies:\n  - name: a\n    type: ss\n    server: example.com\n    port: 443\n    cipher: aes-128-gcm\n    password: p\n";
        let outcome = detect_and_parse(&STANDARD.encode(yaml), "test").unwrap();
        assert_eq!(outcome.nodes.len(), 1);

        let json = serde_json::json!({
            "outbounds": [{
                "type": "shadowsocks", "tag": "a", "server": "example.com",
                "server_port": 443, "method": "aes-128-gcm", "password": "p"
            }]
        })
        .to_string();
        let outcome = detect_and_parse(&STANDARD.encode(json), "test").unwrap();
        assert_eq!(outcome.nodes.len(), 1);
    }
}
