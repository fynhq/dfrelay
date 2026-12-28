use super::helpers::*;
use super::*;

pub(super) fn attach_transport_tls(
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

pub(super) fn attach_transport(proxy: &Mapping, network: &str, outbound: &mut Map<String, Value>) {
    match network {
        "ws" => {
            let mut transport = Map::new();
            transport.insert("type".into(), json!("ws"));
            let mut path = None;
            if let Some(opts) = proxy.get("ws-opts") {
                if let Some(value) = opts
                    .as_object()
                    .and_then(|mapping| mapping.get("path"))
                    .and_then(Value::as_str)
                {
                    path = Some(value.to_string());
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
            transport.insert("path".into(), json!(path.as_deref().unwrap_or("/")));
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
                    let hosts = match host {
                        Value::String(host) => json!([host]),
                        Value::Array(_) => host.clone(),
                        _ => Value::Null,
                    };
                    if !hosts.is_null() {
                        transport.insert("host".into(), hosts);
                    }
                }
                if let Some(path) = opts
                    .as_object()
                    .and_then(|mapping| mapping.get("path"))
                    .and_then(Value::as_str)
                {
                    transport.insert("path".into(), json!(path));
                }
            }
            if !transport.contains_key("path") {
                transport.insert("path".into(), json!("/"));
            }
            outbound.insert("transport".into(), Value::Object(transport));
        }
        _ => {}
    }
}

pub(super) fn tls_enabled(proxy: &Mapping) -> bool {
    match proxy.get("tls") {
        Some(Value::Bool(value)) => *value,
        Some(Value::String(value)) => {
            super::super::outbound::tls_string_enabled(Some(value.as_str()))
        }
        _ => false,
    }
}

pub(super) fn tls_value(proxy: &Mapping, enabled: bool) -> Result<Value, String> {
    let server_name = yaml_str(proxy, "servername")
        .or_else(|| yaml_str(proxy, "sni"))
        .or_else(|| yaml_str(proxy, "host"));
    let insecure = yaml_bool(proxy, "skip-cert-verify")
        .unwrap_or(false)
        .then_some(true);
    let alpn = match proxy.get("alpn") {
        Some(Value::String(value)) => super::super::outbound::split_alpn_list(value),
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
    super::super::outbound::tls_value(enabled, server_name, insecure, &alpn, fingerprint, reality)
}
