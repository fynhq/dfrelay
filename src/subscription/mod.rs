pub mod cache;
pub mod detect;
pub mod fetch;
pub mod model;
pub mod outbound;
pub mod parse_clash;
pub mod parse_uri;

#[cfg(test)]
mod corpus_tests;

use std::collections::{BTreeMap, HashSet};

use jiff::ZonedDateTime;
use serde::{Deserialize, Serialize};

use crate::config::SubscriptionConfig;
use detect::detect_and_parse;
use fetch::{fetch_subscription, FetchError};
pub use fetch::{FetchOptions, ProxyFallback};
use model::Node;

pub const MAX_NODES_PER_SOURCE: usize = 2000;
pub const MAX_UNSUPPORTED_PER_SOURCE: usize = 500;
pub const MAX_TOTAL_NODES: usize = 5000;

pub(crate) fn node_limit_error(kind: &str, limit: usize) -> String {
    format!("subscription contains more than {limit} {kind}; rejected to bound memory use")
}

pub(crate) fn push_limited<T>(
    items: &mut Vec<T>,
    item: T,
    kind: &str,
    limit: usize,
) -> Result<(), String> {
    if items.len() >= limit {
        return Err(node_limit_error(kind, limit));
    }
    items.push(item);
    Ok(())
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SubscriptionErrorKind {
    #[default]
    Other,
    Network,
    Dns,
    Auth,
    NotFound,
    RateLimited,
    Server,
    Format,
    Redirect,
}

impl SubscriptionErrorKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Other => "other",
            Self::Network => "network",
            Self::Dns => "dns",
            Self::Auth => "auth",
            Self::NotFound => "not_found",
            Self::RateLimited => "rate_limited",
            Self::Server => "server",
            Self::Format => "format",
            Self::Redirect => "redirect",
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SubscriptionUserinfo {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub upload: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub download: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub total: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expire: Option<u64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SubscriptionRuntime {
    pub config: SubscriptionConfig,
    #[serde(default)]
    pub source_url_hash: Option<String>,
    pub nodes: Vec<Node>,
    pub unsupported_count: usize,
    #[serde(default)]
    pub unsupported_reasons: BTreeMap<String, usize>,
    pub last_updated: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub userinfo: Option<SubscriptionUserinfo>,
    pub error: Option<String>,
    #[serde(default)]
    pub error_kind: Option<SubscriptionErrorKind>,
    #[serde(default)]
    pub retry_after_secs: Option<u64>,
    #[serde(default)]
    pub fetched_via_proxy: bool,
    pub stale: bool,
}

pub async fn refresh_one(
    config: SubscriptionConfig,
    options: &FetchOptions,
    previous: Option<&SubscriptionRuntime>,
) -> SubscriptionRuntime {
    match fetch_subscription(&config.url, options).await {
        Ok(fetched) => match detect_and_parse(&fetched.body, &config.name) {
            Ok(outcome) if outcome.nodes.is_empty() => {
                let error = if outcome.unsupported.is_empty() {
                    "subscription contains no usable nodes".to_string()
                } else {
                    format!(
                        "no usable nodes ({} unsupported)",
                        outcome.unsupported.len()
                    )
                };
                failed_runtime(config, previous, error, SubscriptionErrorKind::Format, None)
            }
            Ok(outcome) => {
                let unsupported_reasons = summarize_unsupported(&outcome.unsupported);
                SubscriptionRuntime {
                    source_url_hash: Some(cache::url_hash(&config.url)),
                    config,
                    nodes: outcome.nodes,
                    unsupported_count: outcome.unsupported.len(),
                    unsupported_reasons,
                    last_updated: Some(
                        ZonedDateTime::now()
                            .strftime("%Y-%m-%d %H:%M:%S")
                            .to_string(),
                    ),
                    userinfo: fetched.userinfo,
                    error: None,
                    error_kind: None,
                    retry_after_secs: None,
                    fetched_via_proxy: fetched.via_proxy,
                    stale: false,
                }
            }
            Err(err) => failed_runtime(config, previous, err, SubscriptionErrorKind::Format, None),
        },
        Err(err) => {
            let retry_after_secs = err.retry_after_secs();
            let kind = fetch_error_kind(&err);
            failed_runtime(config, previous, err.to_string(), kind, retry_after_secs)
        }
    }
}

fn failed_runtime(
    config: SubscriptionConfig,
    previous: Option<&SubscriptionRuntime>,
    error: String,
    error_kind: SubscriptionErrorKind,
    retry_after_secs: Option<u64>,
) -> SubscriptionRuntime {
    match previous.filter(|runtime| !runtime.nodes.is_empty()) {
        Some(previous) => {
            let source_url_hash = previous
                .source_url_hash
                .clone()
                .or_else(|| Some(cache::url_hash(&previous.config.url)));
            let mut nodes = previous.nodes.clone();
            rename_source(&mut nodes, &config.name);
            SubscriptionRuntime {
                config,
                source_url_hash,
                nodes,
                unsupported_count: previous.unsupported_count,
                unsupported_reasons: previous.unsupported_reasons.clone(),
                last_updated: previous.last_updated.clone(),
                userinfo: previous.userinfo,
                error: Some(error),
                error_kind: Some(error_kind),
                retry_after_secs,
                fetched_via_proxy: false,
                stale: true,
            }
        }
        None => SubscriptionRuntime {
            config,
            source_url_hash: None,
            nodes: Vec::new(),
            unsupported_count: 0,
            unsupported_reasons: BTreeMap::new(),
            last_updated: None,
            userinfo: None,
            error: Some(error),
            error_kind: Some(error_kind),
            retry_after_secs,
            fetched_via_proxy: false,
            stale: false,
        },
    }
}

fn fetch_error_kind(err: &FetchError) -> SubscriptionErrorKind {
    match err {
        FetchError::Http { status, .. } => match *status {
            401 | 403 => SubscriptionErrorKind::Auth,
            404 | 410 => SubscriptionErrorKind::NotFound,
            429 => SubscriptionErrorKind::RateLimited,
            500..=599 => SubscriptionErrorKind::Server,
            _ => SubscriptionErrorKind::Other,
        },
        FetchError::Resolve(_) => SubscriptionErrorKind::Dns,
        FetchError::Timeout => SubscriptionErrorKind::Network,
        FetchError::Request(_) | FetchError::Fallback { .. } => SubscriptionErrorKind::Network,
        FetchError::BlockedRedirect | FetchError::InsecureRedirect => {
            SubscriptionErrorKind::Redirect
        }
        FetchError::Empty | FetchError::TooLarge | FetchError::InvalidUrl => {
            SubscriptionErrorKind::Format
        }
    }
}

fn summarize_unsupported(unsupported: &[detect::UnsupportedNode]) -> BTreeMap<String, usize> {
    let mut summary = BTreeMap::new();
    for item in unsupported {
        let reason = item.reason.to_ascii_lowercase();
        let category = if reason.contains("protocol") {
            "protocol"
        } else if reason.contains("transport") || reason.contains("obfs") {
            "transport"
        } else if reason.contains("uuid")
            || reason.contains("password")
            || reason.contains("authentication")
            || reason.contains("credential")
        {
            "credentials"
        } else if reason.contains("tls")
            || reason.contains("reality")
            || reason.contains("public")
            || reason.contains("fingerprint")
        {
            "tls"
        } else {
            "other"
        };
        *summary.entry(category.to_string()).or_insert(0) += 1;
    }
    summary
}

pub(crate) fn rename_source(nodes: &mut [Node], name: &str) {
    let name = crate::text::sanitize_owned(name.to_string());
    for node in nodes {
        node.source = name.clone();
    }
}

const REFRESH_CONCURRENCY: usize = 4;

pub async fn refresh_all(
    configs: &[SubscriptionConfig],
    options: &FetchOptions,
    previous: &[SubscriptionRuntime],
) -> Vec<SubscriptionRuntime> {
    let mut results: Vec<Option<SubscriptionRuntime>> = (0..configs.len()).map(|_| None).collect();
    let mut tasks = tokio::task::JoinSet::new();
    let mut next = 0;
    while next < configs.len() || !tasks.is_empty() {
        while next < configs.len() && tasks.len() < REFRESH_CONCURRENCY {
            let config = configs[next].clone();
            let old = previous
                .iter()
                .find(|runtime| runtime.config.id == config.id)
                .cloned();
            let options = options.clone();
            let index = next;
            next += 1;
            tasks.spawn(async move {
                let outcome =
                    crate::guard::CatchUnwind::new(refresh_one(config, &options, old.as_ref()))
                        .await;
                match outcome {
                    Ok(runtime) => (index, Ok(runtime)),
                    Err(payload) => (index, Err(crate::guard::panic_message(payload.as_ref()))),
                }
            });
        }
        if let Some(result) = tasks.join_next().await {
            match result {
                Ok((index, Ok(runtime))) => results[index] = Some(runtime),
                Ok((index, Err(message))) => {
                    let config = configs[index].clone();
                    let old = previous
                        .iter()
                        .find(|runtime| runtime.config.id == config.id);
                    results[index] = Some(failed_runtime(
                        config,
                        old,
                        format!("refresh task failed: {message}"),
                        SubscriptionErrorKind::Other,
                        None,
                    ));
                }
                Err(_) => {}
            }
        }
    }
    for (index, slot) in results.iter_mut().enumerate() {
        if slot.is_none() {
            let config = configs[index].clone();
            let old = previous
                .iter()
                .find(|runtime| runtime.config.id == config.id);
            *slot = Some(failed_runtime(
                config,
                old,
                "refresh task did not complete".to_string(),
                SubscriptionErrorKind::Other,
                None,
            ));
        }
    }
    results.into_iter().flatten().collect()
}

pub fn merge_nodes(runtimes: &[SubscriptionRuntime]) -> Vec<Node> {
    let mut seen = HashSet::new();
    let mut nodes = Vec::new();
    'runtimes: for runtime in runtimes {
        for node in &runtime.nodes {
            if nodes.len() >= MAX_TOTAL_NODES {
                break 'runtimes;
            }
            if seen.insert(node.tag.clone()) {
                nodes.push(node.clone());
            }
        }
    }
    nodes
}

pub fn redact_url(url: &str) -> String {
    match url::Url::parse(url) {
        Ok(parsed) => {
            let host = parsed.host_str().unwrap_or("invalid");
            format!("{}://{}/***", parsed.scheme(), host)
        }
        Err(_) => "***".to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn node(name: &str, material: &str) -> Node {
        Node::new(
            name.to_string(),
            "test".to_string(),
            "shadowsocks".to_string(),
            "example.com".to_string(),
            443,
            json!({
                "type": "shadowsocks", "server": "example.com", "server_port": 443,
                "method": "aes-128-gcm", "password": material
            }),
        )
    }

    fn runtime(nodes: Vec<Node>) -> SubscriptionRuntime {
        SubscriptionRuntime {
            config: SubscriptionConfig {
                id: "id".into(),
                name: "test".into(),
                url: "https://example.com/sub".into(),
                enabled: true,
            },
            source_url_hash: Some(cache::url_hash("https://example.com/sub")),
            nodes,
            unsupported_count: 0,
            unsupported_reasons: BTreeMap::new(),
            last_updated: None,
            userinfo: None,
            error: None,
            error_kind: None,
            retry_after_secs: None,
            fetched_via_proxy: false,
            stale: false,
        }
    }

    #[test]
    fn merge_deduplicates_stable_tags() {
        let a = node("A", "same");
        let b = node("B", "same");
        let c = node("C", "other");
        let merged = merge_nodes(&[runtime(vec![a, c]), runtime(vec![b])]);
        assert_eq!(merged.len(), 2);
    }

    #[test]
    fn merge_caps_total_nodes() {
        let nodes: Vec<Node> = (0..MAX_TOTAL_NODES + 10)
            .map(|index| node(&format!("n{index}"), &format!("p{index}")))
            .collect();
        let merged = merge_nodes(&[runtime(nodes)]);
        assert_eq!(merged.len(), MAX_TOTAL_NODES);
    }

    #[test]
    fn redacts_subscription_path() {
        assert_eq!(
            redact_url("https://airport.example.com/sub?token=secret"),
            "https://airport.example.com/***"
        );
        assert_eq!(redact_url("not a url"), "***");
    }

    #[test]
    fn failed_refresh_after_url_edit_keeps_the_old_source_hash() {
        let old_url = "https://example.com/old";
        let mut previous = runtime(vec![node("A", "same")]);
        previous.config.url = old_url.to_string();
        previous.source_url_hash = Some(cache::url_hash(old_url));

        let mut new_config = previous.config.clone();
        new_config.url = "https://example.com/new".to_string();
        let failed = failed_runtime(
            new_config.clone(),
            Some(&previous),
            "timeout".to_string(),
            SubscriptionErrorKind::Network,
            None,
        );

        assert_eq!(failed.nodes.len(), 1);
        assert_eq!(failed.source_url_hash, Some(cache::url_hash(old_url)));
        assert_ne!(
            failed.source_url_hash,
            Some(cache::url_hash(&new_config.url))
        );
    }

    #[test]
    fn failed_refresh_keeps_previous_nodes_as_stale() {
        let mut previous = runtime(vec![node("A", "same")]);
        previous.userinfo = Some(userinfo());
        let failed = failed_runtime(
            previous.config.clone(),
            Some(&previous),
            "timeout".to_string(),
            SubscriptionErrorKind::Network,
            None,
        );
        assert_eq!(failed.nodes.len(), 1);
        assert!(failed.stale);
        assert_eq!(failed.error.as_deref(), Some("timeout"));
        assert_eq!(failed.userinfo, previous.userinfo);

        let first_failure = failed_runtime(
            previous.config.clone(),
            None,
            "timeout".to_string(),
            SubscriptionErrorKind::Network,
            None,
        );
        assert!(first_failure.nodes.is_empty());
        assert!(!first_failure.stale);
    }

    #[test]
    fn failed_refresh_after_rename_updates_node_source() {
        let previous = runtime(vec![node("A", "same")]);
        let mut new_config = previous.config.clone();
        new_config.name = "renamed".to_string();
        let failed = failed_runtime(
            new_config,
            Some(&previous),
            "timeout".to_string(),
            SubscriptionErrorKind::Network,
            None,
        );
        assert_eq!(failed.nodes[0].source, "renamed");
        assert_eq!(failed.nodes[0].tag, previous.nodes[0].tag);
    }

    fn userinfo() -> SubscriptionUserinfo {
        SubscriptionUserinfo {
            upload: Some(1024),
            download: Some(2048),
            total: Some(10 * 1024 * 1024),
            expire: Some(1_893_499_200),
        }
    }

    async fn serve_subscription(body: Vec<u8>, requests: usize) -> std::net::SocketAddr {
        serve_subscription_with_header(body, None, requests).await
    }

    async fn serve_subscription_with_header(
        body: Vec<u8>,
        extra_header: Option<&'static str>,
        requests: usize,
    ) -> std::net::SocketAddr {
        let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
            .await
            .unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            for _ in 0..requests {
                let Ok((mut stream, _)) = listener.accept().await else {
                    break;
                };
                let mut buffer = [0u8; 2048];
                let _ = tokio::io::AsyncReadExt::read(&mut stream, &mut buffer).await;
                let extra = extra_header
                    .map(|header| format!("{header}\r\n"))
                    .unwrap_or_default();
                let header = format!(
                    "HTTP/1.1 200 OK\r\n{extra}Content-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                let _ = tokio::io::AsyncWriteExt::write_all(&mut stream, header.as_bytes()).await;
                let _ = tokio::io::AsyncWriteExt::write_all(&mut stream, &body).await;
            }
        });
        addr
    }

    #[tokio::test]
    async fn refresh_one_records_subscription_userinfo() {
        let body = b"ss://YWVzLTEyOC1nY206c2VjcmV0@example.com:443#a".to_vec();
        let addr = serve_subscription_with_header(
            body,
            Some(
                "Subscription-Userinfo: upload=1024; download=2048; total=10485760; expire=1893499200",
            ),
            1,
        )
        .await;
        let config = SubscriptionConfig {
            id: "id".to_string(),
            name: "test".to_string(),
            url: format!("http://{addr}/sub"),
            enabled: true,
        };
        let runtime = refresh_one(config, &FetchOptions::default(), None).await;
        assert!(runtime.error.is_none(), "{:?}", runtime.error);
        assert_eq!(runtime.userinfo, Some(userinfo()));
    }

    #[tokio::test]
    async fn refresh_all_preserves_order_and_isolates_failures() {
        let body = b"ss://YWVzLTEyOC1nY206c2VjcmV0@example.com:443#a".to_vec();
        let addr = serve_subscription(body, 6).await;
        let mut configs: Vec<SubscriptionConfig> = (0..6)
            .map(|index| SubscriptionConfig {
                id: format!("s{index}"),
                name: format!("n{index}"),
                url: format!("http://{addr}/sub{index}"),
                enabled: true,
            })
            .collect();
        configs.push(SubscriptionConfig {
            id: "bad".to_string(),
            name: "bad".to_string(),
            url: "http://127.0.0.1:1/none".to_string(),
            enabled: true,
        });
        let runtimes = refresh_all(&configs, &FetchOptions::default(), &[]).await;
        assert_eq!(runtimes.len(), configs.len());
        for (index, runtime) in runtimes.iter().enumerate().take(6) {
            assert_eq!(runtime.config.id, format!("s{index}"));
            assert_eq!(runtime.nodes.len(), 1);
            assert!(runtime.error.is_none(), "{:?}", runtime.error);
        }
        let bad = &runtimes[6];
        assert_eq!(bad.config.id, "bad");
        assert!(bad.nodes.is_empty());
        assert!(bad.error.is_some());
    }

    #[tokio::test]
    async fn refresh_all_keeps_previous_nodes_for_a_failed_source() {
        let config = SubscriptionConfig {
            id: "id".to_string(),
            name: "test".to_string(),
            url: "http://127.0.0.1:1/none".to_string(),
            enabled: true,
        };
        let previous = vec![runtime(vec![node("A", "same")])];
        let runtimes = refresh_all(&[config], &FetchOptions::default(), &previous).await;
        assert_eq!(runtimes.len(), 1);
        assert!(runtimes[0].stale);
        assert_eq!(runtimes[0].nodes.len(), 1);
        assert!(runtimes[0].error.is_some());
    }
}
