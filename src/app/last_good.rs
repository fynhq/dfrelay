use std::collections::HashSet;
use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::config::{Paths, SubscriptionConfig};
use crate::fsutil;
use crate::subscription::{self, cache, model::Node};

use super::{PlanSource, StartPlan};

const LAST_GOOD_VERSION: u32 = 1;
const MAX_LAST_GOOD_BYTES: u64 = 32 * 1024 * 1024;

#[derive(Debug, Clone, Serialize, Deserialize)]
struct LastGoodFile {
    version: u32,
    saved_at: String,
    subscriptions: Vec<LastGoodSubscription>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct LastGoodSubscription {
    id: String,
    url_hash: String,
    nodes: Vec<Node>,
}

#[derive(Debug, Clone)]
pub(super) struct LoadedLastGood {
    pub(super) nodes: Vec<Node>,
    pub(super) sources: Vec<PlanSource>,
    pub(super) saved_at: String,
    pub(super) source_count: usize,
}

#[derive(Debug, Default)]
pub(super) struct LastGoodState {
    pub(super) loaded: bool,
    pub(super) sources: Vec<PlanSource>,
    pub(super) saved_at: Option<String>,
    pub(super) source_count: usize,
    pub(super) node_count: usize,
    pub(super) last_error: Option<String>,
}

pub(super) fn load(
    paths: &Paths,
    configs: &[SubscriptionConfig],
) -> Result<Option<LoadedLastGood>, String> {
    let path = paths.last_good();
    let metadata = match std::fs::metadata(&path) {
        Ok(metadata) => metadata,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(err) => return Err(format!("inspect last-known-good failed: {err}")),
    };
    if metadata.len() > MAX_LAST_GOOD_BYTES {
        return Err("last-known-good file exceeds the size limit".to_string());
    }
    let text = std::fs::read_to_string(&path)
        .map_err(|err| format!("read last-known-good failed: {err}"))?;
    let stored: LastGoodFile = serde_json::from_str(&text)
        .map_err(|err| format!("parse last-known-good failed: {err}"))?;
    if stored.version != LAST_GOOD_VERSION {
        return Err(format!(
            "last-known-good version {} is not supported",
            stored.version
        ));
    }

    let enabled: Vec<&SubscriptionConfig> =
        configs.iter().filter(|config| config.enabled).collect();
    let mut sources = Vec::new();
    for source in stored.subscriptions {
        let Some(config) = enabled.iter().find(|config| {
            config.id == source.id && cache::url_hash(&config.url) == source.url_hash
        }) else {
            continue;
        };
        let mut source_nodes = source.nodes;
        subscription::rename_source(&mut source_nodes, &config.name);
        sources.push(PlanSource {
            id: source.id,
            url_hash: source.url_hash,
            nodes: source_nodes,
        });
    }
    let mut seen = HashSet::new();
    let mut nodes = Vec::new();
    for source in &sources {
        for node in &source.nodes {
            if nodes.len() >= subscription::MAX_TOTAL_NODES {
                break;
            }
            if seen.insert(node.tag.clone()) {
                nodes.push(node.clone());
            }
        }
    }
    if nodes.is_empty() {
        return Ok(None);
    }
    let source_count = sources
        .iter()
        .filter(|source| !source.nodes.is_empty())
        .count();
    Ok(Some(LoadedLastGood {
        nodes,
        sources,
        saved_at: stored.saved_at,
        source_count,
    }))
}

impl super::App {
    pub(super) fn prune_last_good_sources(&mut self) {
        let path = self.paths.last_good();
        let Ok(text) = std::fs::read_to_string(&path) else {
            return;
        };
        let Ok(mut snapshot) = serde_json::from_str::<LastGoodFile>(&text) else {
            return;
        };
        if snapshot.version != LAST_GOOD_VERSION {
            return;
        }
        let before = snapshot.subscriptions.len();
        snapshot.subscriptions.retain(|source| {
            self.config.enabled_subscriptions().any(|config| {
                config.id == source.id && cache::url_hash(&config.url) == source.url_hash
            })
        });
        if snapshot.subscriptions.len() == before {
            return;
        }
        if snapshot.subscriptions.is_empty() {
            let _ = std::fs::remove_file(&path);
            self.last_good = LastGoodState::default();
            self.startup_lkg_active = false;
            self.logger.app(
                crate::logging::LogLevel::Info,
                "last-known-good removed because its subscriptions are no longer enabled",
            );
            return;
        }
        match write_snapshot(&path, &snapshot) {
            Ok(()) => {
                self.last_good.sources = snapshot
                    .subscriptions
                    .iter()
                    .map(|source| PlanSource {
                        id: source.id.clone(),
                        url_hash: source.url_hash.clone(),
                        nodes: source.nodes.clone(),
                    })
                    .collect();
                self.last_good.source_count = snapshot.subscriptions.len();
                self.last_good.node_count = snapshot
                    .subscriptions
                    .iter()
                    .map(|source| source.nodes.len())
                    .sum();
                self.last_good.last_error = None;
                if self.startup_lkg_active {
                    let allowed: HashSet<&str> = self
                        .last_good
                        .sources
                        .iter()
                        .flat_map(|source| source.nodes.iter().map(|node| node.tag.as_str()))
                        .collect();
                    let before = self.metrics_state.nodes.len();
                    self.metrics_state
                        .nodes
                        .retain(|node| allowed.contains(node.tag.as_str()));
                    if self.metrics_state.nodes.len() != before {
                        self.prune_node_state();
                        self.ui_state.selected = self
                            .ui_state
                            .selected
                            .min(self.max_selection_for(self.ui_state.page).saturating_sub(1));
                        self.sort_nodes_if_visible();
                    }
                }
                self.logger.app(
                    crate::logging::LogLevel::Info,
                    "last-known-good pruned after subscription changes",
                );
            }
            Err(err) => {
                self.last_good.last_error = Some(err.clone());
                self.logger.app(
                    crate::logging::LogLevel::Error,
                    format!("prune last-known-good failed: {err}"),
                );
            }
        }
    }

    pub(super) fn commit_last_good(&mut self, plan: &StartPlan) {
        if plan.sources.is_empty() {
            self.last_good.last_error =
                Some("last-known-good was not saved: plan has no subscription sources".to_string());
            self.logger.app(
                crate::logging::LogLevel::Warn,
                "last-known-good was not saved: plan has no subscription sources",
            );
            return;
        }
        let saved_at = jiff::Timestamp::now().to_string();
        let snapshot = LastGoodFile {
            version: LAST_GOOD_VERSION,
            saved_at: saved_at.clone(),
            subscriptions: plan
                .sources
                .iter()
                .map(|source| LastGoodSubscription {
                    id: source.id.clone(),
                    url_hash: source.url_hash.clone(),
                    nodes: source.nodes.clone(),
                })
                .collect(),
        };
        let path = self.paths.last_good();
        let result = write_snapshot(&path, &snapshot);
        match result {
            Ok(()) => {
                self.last_good.loaded = true;
                self.last_good.sources = plan.sources.clone();
                self.last_good.saved_at = Some(saved_at);
                self.last_good.source_count = snapshot.subscriptions.len();
                self.last_good.node_count = plan.nodes.len();
                self.last_good.last_error = None;
                self.logger.app(
                    crate::logging::LogLevel::Info,
                    format!(
                        "last-known-good committed: {} nodes from {} subscriptions",
                        plan.nodes.len(),
                        snapshot.subscriptions.len()
                    ),
                );
            }
            Err(err) => {
                self.last_good.last_error = Some(err.clone());
                self.logger.app(
                    crate::logging::LogLevel::Error,
                    format!("write last-known-good failed: {err}"),
                );
            }
        }
    }
}

fn write_snapshot(path: &Path, snapshot: &LastGoodFile) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        fsutil::ensure_private_dir(parent).map_err(|err| err.to_string())?;
    }
    fsutil::write_private_atomic_with(path, |file| {
        let mut writer = std::io::BufWriter::new(file);
        serde_json::to_writer(&mut writer, snapshot).map_err(std::io::Error::other)?;
        std::io::Write::flush(&mut writer)?;
        Ok(())
    })
    .map_err(|err| err.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{Config, SubscriptionConfig};
    use crate::logging::{LogLevel, Logger};
    use crate::subscription::SubscriptionRuntime;
    use serde_json::json;

    #[test]
    fn legacy_snapshots_with_removed_fields_still_load() {
        let dir = tempfile::tempdir().unwrap();
        let paths = paths(dir.path());
        let sub = config("one", "https://example.com/sub");
        let legacy = serde_json::json!({
            "version": LAST_GOOD_VERSION,
            "saved_at": "2026-12-08T00:00:00Z",
            "config_fingerprint": "unused",
            "binary_identity": "1.14.4:abc:1:2",
            "subscriptions": [{
                "id": sub.id,
                "url_hash": cache::url_hash(&sub.url),
                "nodes": [node()]
            }]
        });
        std::fs::write(paths.last_good(), serde_json::to_vec(&legacy).unwrap()).unwrap();
        let loaded = load(&paths, &[sub])
            .unwrap()
            .expect("legacy snapshot loads");
        assert_eq!(loaded.nodes.len(), 1);
    }

    async fn build_app(last_updated: String) -> (super::super::App, tempfile::TempDir) {
        let dir = tempfile::tempdir().unwrap();
        let paths = Paths::discover(
            Some(dir.path().join("config.toml")),
            Some(dir.path().join("data")),
        )
        .unwrap();
        paths.ensure().unwrap();
        let subscription = SubscriptionConfig {
            id: "one".to_string(),
            name: "airport".to_string(),
            url: "https://example.com/sub".to_string(),
            enabled: true,
        };
        let mut config = Config::default();
        config.subscriptions.push(subscription.clone());
        let lkg_node = node();
        let snapshot = LastGoodFile {
            version: LAST_GOOD_VERSION,
            saved_at: "2026-12-08T00:00:00Z".to_string(),
            subscriptions: vec![LastGoodSubscription {
                id: subscription.id.clone(),
                url_hash: cache::url_hash(&subscription.url),
                nodes: vec![lkg_node.clone()],
            }],
        };
        write_snapshot(&paths.last_good(), &snapshot).unwrap();

        let mut latest_node = node();
        latest_node.name = "latest".to_string();
        latest_node.outbound = crate::subscription::model::Outbound::from_value(&json!({
            "type": "shadowsocks", "server": "example.com", "server_port": 443,
            "method": "aes-128-gcm", "password": "latest"
        }));
        latest_node.tag = "n-latest".to_string();
        let runtime = SubscriptionRuntime {
            config: subscription,
            source_url_hash: Some(cache::url_hash("https://example.com/sub")),
            nodes: vec![latest_node],
            unsupported_count: 0,
            unsupported_reasons: std::collections::BTreeMap::new(),
            last_updated: Some(last_updated),
            userinfo: None,
            error: None,
            error_kind: None,
            retry_after_secs: None,
            fetched_via_proxy: false,
            stale: false,
        };
        crate::subscription::cache::save(&paths.subscription_cache(), &[runtime]).unwrap();
        let logger = Logger::new(&paths.logs_dir, LogLevel::Info, LogLevel::Info).unwrap();
        (super::super::App::new(config, paths, logger).await, dir)
    }

    #[tokio::test]
    async fn removing_all_subscriptions_removes_the_last_known_good_file() {
        let now = jiff::ZonedDateTime::now()
            .strftime("%Y-%m-%d %H:%M:%S")
            .to_string();
        let (mut app, _dir) = build_app(now).await;
        app.config.subscriptions.clear();
        app.prune_last_good_sources();
        assert!(!app.paths.last_good().exists());
        assert!(!app.last_good.loaded);
    }

    #[tokio::test]
    async fn cold_start_uses_last_known_good_nodes_over_newer_cache() {
        let now = jiff::ZonedDateTime::now()
            .strftime("%Y-%m-%d %H:%M:%S")
            .to_string();
        let (app, _dir) = build_app(now).await;
        assert!(app.last_good.loaded);
        assert_eq!(app.metrics_state.nodes.len(), 1);
        assert_eq!(app.metrics_state.nodes[0].tag, node().tag);
        assert_eq!(
            app.subscription_state.subscriptions[0].nodes[0].tag,
            "n-latest"
        );
        let plan = app.current_start_plan();
        assert_eq!(plan.sources[0].nodes[0].tag, node().tag);
    }

    fn paths(dir: &Path) -> Paths {
        let paths = Paths::discover(Some(dir.join("config.toml")), Some(dir.join("data"))).unwrap();
        paths.ensure().unwrap();
        paths
    }

    fn config(id: &str, url: &str) -> SubscriptionConfig {
        SubscriptionConfig {
            id: id.to_string(),
            name: "airport".to_string(),
            url: url.to_string(),
            enabled: true,
        }
    }

    fn node() -> Node {
        Node::new(
            "node".to_string(),
            "airport".to_string(),
            "shadowsocks".to_string(),
            "example.com".to_string(),
            443,
            json!({
                "type": "shadowsocks", "server": "example.com", "server_port": 443,
                "method": "aes-128-gcm", "password": "secret"
            }),
        )
    }

    #[test]
    fn load_filters_deleted_and_changed_subscriptions() {
        let dir = tempfile::tempdir().unwrap();
        let paths = paths(dir.path());
        let old = config("one", "https://example.com/old");
        let new = config("one", "https://example.com/new");
        let snapshot = LastGoodFile {
            version: LAST_GOOD_VERSION,
            saved_at: "2026-12-08T00:00:00Z".to_string(),
            subscriptions: vec![LastGoodSubscription {
                id: old.id.clone(),
                url_hash: cache::url_hash(&old.url),
                nodes: vec![node()],
            }],
        };
        write_snapshot(&paths.last_good(), &snapshot).unwrap();

        assert!(load(&paths, &[old]).unwrap().is_some());
        assert!(load(&paths, &[new]).unwrap().is_none());
    }

    #[cfg(unix)]
    #[test]
    fn snapshot_file_is_private() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let paths = paths(dir.path());
        let snapshot = LastGoodFile {
            version: LAST_GOOD_VERSION,
            saved_at: "2026-12-08T00:00:00Z".to_string(),
            subscriptions: Vec::new(),
        };
        write_snapshot(&paths.last_good(), &snapshot).unwrap();
        let mode = std::fs::metadata(paths.last_good())
            .unwrap()
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(mode, 0o600);
    }

    #[test]
    fn invalid_or_oversized_snapshots_are_rejected() {
        let dir = tempfile::tempdir().unwrap();
        let paths = paths(dir.path());
        std::fs::write(paths.last_good(), b"not json").unwrap();
        assert!(load(&paths, &[]).is_err());
        let file = std::fs::File::create(paths.last_good()).unwrap();
        file.set_len(MAX_LAST_GOOD_BYTES + 1).unwrap();
        assert!(load(&paths, &[]).is_err());
    }
}
