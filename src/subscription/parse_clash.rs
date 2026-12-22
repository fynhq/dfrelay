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

mod helpers;
mod proxy;
mod transport;

#[cfg(test)]
mod tests;

use helpers::yaml_str;
use proxy::parse_proxy;
