use std::collections::HashMap;

use base64::engine::general_purpose::{STANDARD, STANDARD_NO_PAD, URL_SAFE, URL_SAFE_NO_PAD};
use base64::Engine;
use serde_json::{json, Map, Value};
use url::Url;

use super::model::Node;
use super::outbound::{
    ensure_hysteria2_obfs, ensure_reality_public_key, ensure_reality_short_id,
    ensure_shadowsocks_method, ensure_supported_network, ensure_tuic_congestion,
    ensure_tuic_udp_relay_mode, ensure_uuid, ensure_vless_flow, ensure_vmess_security,
    hysteria2_obfs_password, parse_port_ranges,
};

pub type UriParseOutput = (Vec<Node>, Vec<(String, String)>);

pub fn parse_uri_list(text: &str, source: &str) -> Result<UriParseOutput, String> {
    let mut nodes = Vec::new();
    let mut unsupported = Vec::new();
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if !line.contains("://") {
            continue;
        }
        match parse_uri(line, source) {
            Ok(node) => {
                super::push_limited(&mut nodes, node, "nodes", super::MAX_NODES_PER_SOURCE)?
            }
            Err(reason) => super::push_limited(
                &mut unsupported,
                (short_name(line), reason),
                "unsupported entries",
                super::MAX_UNSUPPORTED_PER_SOURCE,
            )?,
        }
    }
    Ok((nodes, unsupported))
}

pub fn parse_uri(uri: &str, source: &str) -> Result<Node, String> {
    let scheme = uri
        .split_once("://")
        .map(|(scheme, _)| scheme.to_ascii_lowercase())
        .ok_or_else(|| "not a URI".to_string())?;
    match scheme.as_str() {
        "ss" => parse_ss(uri, source),
        "vmess" => parse_vmess(uri, source),
        "vless" => parse_vless(uri, source),
        "trojan" => parse_trojan(uri, source),
        "hysteria2" | "hy2" => parse_hysteria2(uri, source),
        "tuic" => parse_tuic(uri, source),
        "http" | "https" => parse_http(uri, source),
        "socks5" | "socks" => parse_socks(uri, source),
        other => Err(format!("unsupported protocol: {other}")),
    }
}

pub(crate) fn decode_base64_text(input: &str) -> Option<String> {
    let cleaned: String = input.chars().filter(|c| !c.is_whitespace()).collect();
    if cleaned.is_empty() {
        return None;
    }
    for engine in [&STANDARD, &STANDARD_NO_PAD, &URL_SAFE, &URL_SAFE_NO_PAD] {
        if let Ok(bytes) = engine.decode(&cleaned) {
            if let Ok(text) = String::from_utf8(bytes) {
                return Some(text);
            }
        }
    }
    None
}

fn strip_uri_scheme<'a>(uri: &'a str, expected: &str) -> Result<&'a str, String> {
    let (scheme, rest) = uri
        .split_once("://")
        .ok_or_else(|| format!("invalid {expected} URI"))?;
    if scheme.eq_ignore_ascii_case(expected) {
        Ok(rest)
    } else {
        Err(format!("invalid {expected} URI"))
    }
}

fn single_secret(url: &Url) -> String {
    let mut value = url.username().to_string();
    if let Some(extra) = url.password() {
        if !value.is_empty() {
            value.push(':');
        }
        value.push_str(extra);
    }
    decode_percent(&value)
}

fn split_fragment(input: &str) -> (&str, Option<String>) {
    match input.split_once('#') {
        Some((body, fragment)) => (body, Some(fragment.to_string())),
        None => (input, None),
    }
}

fn split_query(input: &str) -> (&str, &str) {
    match input.split_once('?') {
        Some((body, query)) => (body, query),
        None => (input, ""),
    }
}

fn parse_host_port(input: &str) -> Result<(String, u16), String> {
    if let Some(rest) = input.strip_prefix('[') {
        let (host, tail) = rest.split_once(']').ok_or("invalid IPv6 host")?;
        let port = tail
            .strip_prefix(':')
            .ok_or("missing port")?
            .parse::<u16>()
            .map_err(|_| "invalid port".to_string())?;
        if port == 0 {
            return Err("invalid port".to_string());
        }
        return Ok((host.to_string(), port));
    }
    if input.matches(':').count() != 1 {
        return Err("unbracketed IPv6 host".to_string());
    }
    let (host, port) = input.rsplit_once(':').ok_or("missing port")?;
    if host.is_empty() {
        return Err("missing host".to_string());
    }
    let port = port
        .parse::<u16>()
        .map_err(|_| "invalid port".to_string())?;
    if port == 0 {
        return Err("invalid port".to_string());
    }
    Ok((host.to_string(), port))
}

fn normalize_host(host: &str) -> String {
    host.trim_start_matches('[')
        .trim_end_matches(']')
        .to_string()
}

fn port_or(port: Option<u16>, default: u16) -> Result<u16, String> {
    let port = port.unwrap_or(default);
    if port == 0 {
        Err("invalid port".to_string())
    } else {
        Ok(port)
    }
}

fn decode_percent(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'%' && index + 2 < bytes.len() {
            if let (Some(high), Some(low)) =
                (hex_value(bytes[index + 1]), hex_value(bytes[index + 2]))
            {
                out.push(high * 16 + low);
                index += 3;
                continue;
            }
        }
        out.push(bytes[index]);
        index += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn hex_value(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

fn fragment_name(url: &Url, server: &str, port: u16) -> String {
    url.fragment()
        .filter(|name| !name.is_empty())
        .map(decode_percent)
        .unwrap_or_else(|| format!("{server}:{port}"))
}

fn query_map(url: &Url) -> HashMap<String, String> {
    let mut map = HashMap::new();
    for pair in url.query().unwrap_or("").split('&') {
        if pair.is_empty() {
            continue;
        }
        let (key, value) = pair.split_once('=').unwrap_or((pair, ""));
        map.insert(decode_percent(key), decode_percent(value));
    }
    map
}

fn bool_query(query: &HashMap<String, String>, key: &str) -> bool {
    query.get(key).is_some_and(|value| {
        matches!(value.as_str(), "1" | "yes") || value.eq_ignore_ascii_case("true")
    })
}

fn split_alpn(value: Option<&String>) -> Vec<String> {
    value
        .map(|value| super::outbound::split_alpn_list(value))
        .unwrap_or_default()
}

fn transport_value(
    network: &str,
    host: Option<&str>,
    path: Option<&str>,
    service_name: Option<&str>,
) -> Option<Value> {
    match network {
        "ws" => {
            let mut transport = Map::new();
            transport.insert("type".into(), json!("ws"));
            transport.insert("path".into(), json!(path.unwrap_or("/")));
            if let Some(host) = host {
                transport.insert("headers".into(), json!({ "Host": host }));
            }
            Some(Value::Object(transport))
        }
        "grpc" => {
            let mut transport = Map::new();
            transport.insert("type".into(), json!("grpc"));
            transport.insert(
                "service_name".into(),
                json!(service_name.or(path).unwrap_or("")),
            );
            Some(Value::Object(transport))
        }
        "h2" | "http" => {
            let mut transport = Map::new();
            transport.insert("type".into(), json!("http"));
            if let Some(host) = host {
                transport.insert("host".into(), json!([host]));
            }
            transport.insert("path".into(), json!(path.unwrap_or("/")));
            Some(Value::Object(transport))
        }
        _ => None,
    }
}

fn tls_value(
    enabled: bool,
    server_name: Option<&str>,
    insecure: bool,
    alpn: &[String],
    fingerprint: Option<&str>,
    reality: Option<(&str, &str)>,
) -> Result<Value, String> {
    super::outbound::tls_value(
        enabled,
        server_name,
        Some(insecure),
        alpn,
        fingerprint,
        reality,
    )
}

fn string_field<'a>(object: &'a Map<String, Value>, key: &str) -> Option<&'a str> {
    object.get(key).and_then(Value::as_str)
}

fn bool_field(object: &Map<String, Value>, key: &str) -> bool {
    match object.get(key) {
        Some(Value::Bool(value)) => *value,
        Some(Value::String(value)) => {
            matches!(value.as_str(), "1" | "yes") || value.eq_ignore_ascii_case("true")
        }
        _ => false,
    }
}

fn number_field(object: &Map<String, Value>, key: &str) -> Option<u16> {
    object
        .get(key)
        .and_then(|value| value.as_u64().or_else(|| value.as_str()?.parse().ok()))
        .and_then(|value| u16::try_from(value).ok())
}

fn short_name(uri: &str) -> String {
    let (scheme, rest) = uri
        .split_once("://")
        .map_or(("unknown", ""), |(scheme, rest)| (scheme, rest));
    if scheme.eq_ignore_ascii_case("vmess") {
        return "vmess://…".to_string();
    }
    if scheme.eq_ignore_ascii_case("ss") {
        let authority = rest.split(['?', '#']).next().unwrap_or(rest);
        if !authority.contains('@') {
            return "ss://…".to_string();
        }
    }
    let host = Url::parse(uri)
        .ok()
        .and_then(|url| url.host_str().map(str::to_string));
    match host {
        Some(host) => format!("{scheme}://{host}"),
        None => format!("{scheme}://…"),
    }
}

mod http_socks;
mod hysteria;
mod ss;
mod trojan;
mod vless;
mod vmess;

#[cfg(test)]
mod tests;

use http_socks::*;
use hysteria::*;
use ss::*;
use trojan::*;
use vless::*;
use vmess::*;
