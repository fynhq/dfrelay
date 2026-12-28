use std::borrow::Cow;
use std::collections::BTreeMap;
use std::fs::File;
use std::io::{BufReader, BufWriter, Write};
use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::config::SubscriptionConfig;
use crate::fsutil;

use super::model::Node;
use super::{SubscriptionRuntime, SubscriptionUserinfo};

const CACHE_VERSION: u32 = 2;

#[derive(Debug, Serialize, Deserialize)]
struct CacheFile {
    version: u32,
    subscriptions: Vec<CachedSubscription>,
}

#[derive(Debug, Serialize, Deserialize)]
struct CachedSubscription {
    id: String,
    url_hash: String,
    #[serde(default)]
    last_updated: Option<String>,
    #[serde(default)]
    userinfo: Option<SubscriptionUserinfo>,
    #[serde(default)]
    nodes: Vec<Node>,
    #[serde(default)]
    unsupported_count: usize,
    #[serde(default)]
    unsupported_reasons: BTreeMap<String, usize>,
}

// Borrowed mirror of CacheFile so saving neither clones nodes nor builds a full JSON string.
#[derive(Serialize)]
struct CacheFileRef<'a> {
    version: u32,
    subscriptions: Vec<CachedSubscriptionRef<'a>>,
}

#[derive(Serialize)]
struct CachedSubscriptionRef<'a> {
    id: &'a str,
    url_hash: Cow<'a, str>,
    last_updated: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    userinfo: Option<&'a SubscriptionUserinfo>,
    nodes: &'a [Node],
    unsupported_count: usize,
    unsupported_reasons: &'a BTreeMap<String, usize>,
}

pub fn load(path: &Path, configs: &[SubscriptionConfig]) -> Vec<SubscriptionRuntime> {
    let Ok(file) = File::open(path) else {
        return Vec::new();
    };
    let Ok(cache) = serde_json::from_reader::<_, CacheFile>(BufReader::new(file)) else {
        return Vec::new();
    };
    if cache.version != CACHE_VERSION {
        return Vec::new();
    }
    let mut remaining = cache.subscriptions;
    configs
        .iter()
        .filter(|config| config.enabled)
        .filter_map(|config| {
            let hash = url_hash(&config.url);
            let index = remaining
                .iter()
                .position(|item| item.id == config.id && item.url_hash == hash)?;
            let cached = remaining.swap_remove(index);
            let nodes: Vec<Node> = cached
                .nodes
                .into_iter()
                .filter_map(|node| super::detect::revalidate_cached_node(&node))
                .collect();
            if nodes.is_empty() {
                return None;
            }
            let mut nodes = nodes;
            super::rename_source(&mut nodes, &config.name);
            Some(SubscriptionRuntime {
                config: config.clone(),
                source_url_hash: Some(cached.url_hash),
                nodes,
                unsupported_count: cached.unsupported_count,
                unsupported_reasons: cached.unsupported_reasons,
                last_updated: cached.last_updated,
                userinfo: cached.userinfo,
                error: None,
                error_kind: None,
                retry_after_secs: None,
                fetched_via_proxy: false,
                stale: true,
            })
        })
        .collect()
}

pub fn save(path: &Path, runtimes: &[SubscriptionRuntime]) -> std::io::Result<()> {
    if let Some(parent) = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
    {
        fsutil::ensure_private_dir(parent)?;
    }
    let cache = CacheFileRef {
        version: CACHE_VERSION,
        subscriptions: runtimes
            .iter()
            .map(|runtime| CachedSubscriptionRef {
                id: runtime.config.id.as_str(),
                url_hash: match runtime.source_url_hash.as_deref() {
                    Some(hash) => Cow::Borrowed(hash),
                    None => Cow::Owned(url_hash(&runtime.config.url)),
                },
                last_updated: runtime.last_updated.as_deref(),
                userinfo: runtime.userinfo.as_ref(),
                nodes: &runtime.nodes,
                unsupported_count: runtime.unsupported_count,
                unsupported_reasons: &runtime.unsupported_reasons,
            })
            .collect(),
    };
    fsutil::write_private_atomic_with(path, |file| {
        let mut writer = BufWriter::new(file);
        serde_json::to_writer(&mut writer, &cache).map_err(std::io::Error::other)?;
        writer.flush()?;
        Ok(())
    })
}

pub(crate) fn url_hash(url: &str) -> String {
    crate::hex::encode(ring::digest::digest(&ring::digest::SHA256, url.as_bytes()).as_ref())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::fs;
    use tempfile::TempDir;

    fn config(id: &str, url: &str) -> SubscriptionConfig {
        SubscriptionConfig {
            id: id.to_string(),
            name: "airport".to_string(),
            url: url.to_string(),
            enabled: true,
        }
    }

    fn runtime(config: SubscriptionConfig) -> SubscriptionRuntime {
        let node = Node::new(
            "node".to_string(),
            "airport".to_string(),
            "shadowsocks".to_string(),
            "example.com".to_string(),
            443,
            json!({
                "type": "shadowsocks", "server": "example.com", "server_port": 443,
                "method": "aes-128-gcm", "password": "secret"
            }),
        );
        SubscriptionRuntime {
            config,
            source_url_hash: None,
            nodes: vec![node],
            unsupported_count: 0,
            unsupported_reasons: std::collections::BTreeMap::new(),
            last_updated: Some("2026-10-29 10:00:00".to_string()),
            userinfo: None,
            error: None,
            error_kind: None,
            retry_after_secs: None,
            fetched_via_proxy: false,
            stale: false,
        }
    }

    #[test]
    fn roundtrip_keeps_nodes_and_marks_stale_until_refresh() {
        let dir = TempDir::new().unwrap();
        let path = dir.path().join("cache.json");
        let config = config("one", "https://example.com/sub?token=secret");
        save(&path, &[runtime(config.clone())]).unwrap();
        assert!(!fs::read_to_string(&path).unwrap().contains("token=secret"));

        let loaded = load(&path, &[config]);
        assert_eq!(loaded.len(), 1);
        assert_eq!(loaded[0].nodes.len(), 1);
        assert_eq!(loaded[0].nodes[0].outbound.value()["method"], "aes-128-gcm");
        assert!(loaded[0].stale);
        assert!(loaded[0].last_updated.is_some());
        assert_eq!(
            loaded[0].source_url_hash,
            Some(url_hash("https://example.com/sub?token=secret"))
        );
    }

    #[test]
    fn failed_url_change_keeps_nodes_under_the_old_source_hash() {
        let dir = TempDir::new().unwrap();
        let path = dir.path().join("cache.json");
        let old = config("one", "https://example.com/old");
        let new = config("one", "https://example.com/new");
        let mut failed = runtime(new.clone());
        failed.source_url_hash = Some(url_hash(&old.url));
        failed.error = Some("timeout".to_string());
        failed.stale = true;

        save(&path, &[failed]).unwrap();
        assert!(load(&path, &[new]).is_empty());
        assert_eq!(load(&path, &[old]).len(), 1);
    }

    #[test]
    fn roundtrip_keeps_userinfo_and_legacy_cache_loads_without_it() {
        let dir = TempDir::new().unwrap();
        let path = dir.path().join("cache.json");
        let config = config("one", "https://example.com/sub");
        let mut cached = runtime(config.clone());
        let userinfo = SubscriptionUserinfo {
            upload: Some(1),
            download: Some(2),
            total: Some(10),
            expire: Some(1_893_499_200),
        };
        cached.userinfo = Some(userinfo);
        save(&path, &[cached]).unwrap();
        let loaded = load(&path, std::slice::from_ref(&config));
        assert_eq!(loaded[0].userinfo, Some(userinfo));

        let mut value: serde_json::Value =
            serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
        value["subscriptions"][0]
            .as_object_mut()
            .unwrap()
            .remove("userinfo");
        fs::write(&path, serde_json::to_vec(&value).unwrap()).unwrap();
        let loaded = load(&path, &[config]);
        assert_eq!(loaded.len(), 1);
        assert_eq!(loaded[0].userinfo, None);
    }

    #[cfg(unix)]
    #[test]
    fn cache_file_is_private() {
        use std::os::unix::fs::PermissionsExt;
        let dir = TempDir::new().unwrap();
        let path = dir.path().join("cache.json");
        save(&path, &[runtime(config("one", "https://example.com/sub"))]).unwrap();
        let mode = fs::metadata(&path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
    }

    #[test]
    fn url_change_invalidates_cached_nodes() {
        let dir = TempDir::new().unwrap();
        let path = dir.path().join("cache.json");
        save(&path, &[runtime(config("one", "https://example.com/old"))]).unwrap();
        assert!(load(&path, &[config("one", "https://example.com/new")]).is_empty());
    }

    #[test]
    fn disabled_or_unknown_subscriptions_are_not_loaded() {
        let dir = TempDir::new().unwrap();
        let path = dir.path().join("cache.json");
        let mut disabled = config("one", "https://example.com/sub");
        disabled.enabled = false;
        save(&path, &[runtime(config("one", "https://example.com/sub"))]).unwrap();
        assert!(load(&path, &[disabled]).is_empty());
        assert!(load(&path, &[config("other", "https://example.com/sub")]).is_empty());
    }

    #[test]
    fn load_rewrites_source_to_current_subscription_name() {
        let dir = TempDir::new().unwrap();
        let path = dir.path().join("cache.json");
        let mut old = config("one", "https://example.com/sub");
        old.name = "old".to_string();
        save(&path, &[runtime(old)]).unwrap();

        let mut current = config("one", "https://example.com/sub");
        current.name = "new".to_string();
        let loaded = load(&path, &[current]);
        assert_eq!(loaded.len(), 1);
        assert_eq!(loaded[0].nodes[0].source, "new");
    }

    #[test]
    fn load_revalidates_cached_outbound_fields_and_sanitizes_names() {
        let dir = TempDir::new().unwrap();
        let path = dir.path().join("cache.json");
        let config = config("one", "https://example.com/sub");
        save(&path, &[runtime(config.clone())]).unwrap();
        let mut value: serde_json::Value =
            serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
        value["subscriptions"][0]["nodes"][0]["name"] = json!("bad\u{0007}name");
        value["subscriptions"][0]["nodes"][0]["outbound"]["plugin"] = json!("v2ray-plugin");
        fs::write(&path, serde_json::to_vec(&value).unwrap()).unwrap();
        assert!(load(&path, std::slice::from_ref(&config)).is_empty());

        let mut value: serde_json::Value =
            serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
        value["subscriptions"][0]["nodes"][0]["outbound"]
            .as_object_mut()
            .unwrap()
            .remove("plugin");
        value["subscriptions"][0]["nodes"][0]["name"] = json!("bad\u{0007}name");
        fs::write(&path, serde_json::to_vec(&value).unwrap()).unwrap();
        let loaded = load(&path, &[config]);
        assert_eq!(loaded.len(), 1);
        assert_eq!(loaded[0].nodes[0].name, "badname");
    }
}
