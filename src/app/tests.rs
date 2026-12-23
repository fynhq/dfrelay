#![allow(clippy::field_reassign_with_default)]
use super::health::{
    http_probe_outcome, probe_failure_outcome, probe_proxy_outcome, RecoveryAttempt, RecoveryPhase,
};
use super::selection_state::PendingSelection;
use super::subscriptions::{
    subscription_apply_reason, PendingRefreshApply, SubscriptionApplyReason, SubscriptionDiff,
};
use super::ui_state::{ConfirmAction, PageCursor};
use super::*;
use crate::config::FALLBACK_TEST_URL;
use crate::i18n::Lang;
use crate::singbox::binary::InboxCandidate;
use crate::singbox::supervisor::test_running_proxy;
use crate::state::{KeywordField, SettingsField, SettingsItem};
use crate::view::{BinaryStatus, View};
use tempfile::TempDir;

async fn test_app() -> (App, TempDir) {
    let dir = TempDir::new().unwrap();
    let paths = Paths::discover(
        Some(dir.path().join("config.toml")),
        Some(dir.path().join("data")),
    )
    .unwrap();
    paths.ensure().unwrap();
    let config = Config::default();
    let logger = Logger::new(&paths.logs_dir, LogLevel::Info, LogLevel::Info).unwrap();
    let mut app = App::new(config, paths, logger).await;
    app.ui_state.overlay = None;
    (app, dir)
}

fn key(code: KeyCode) -> KeyEvent {
    KeyEvent::new(code, KeyModifiers::NONE)
}

fn setting_index(app: &App, item: SettingsItem) -> usize {
    settings_items(app.config.allow_lan)
        .iter()
        .position(|entry| *entry == item)
        .unwrap()
}

fn connection_cursor(app: &App) -> Option<String> {
    match &app.ui_state.page_cursors[Page::Connections.index()] {
        PageCursor::Connection { id, .. } => id.clone(),
        _ => None,
    }
}

async fn attach_client(app: &mut App, id: u64, viewer: bool) -> mpsc::UnboundedReceiver<ServerMsg> {
    let (tx, rx) = crate::ipc::ClientTx::test_channel();
    let (accept, accept_rx) = tokio::sync::oneshot::channel();
    app.handle_event(AppEvent::ClientAttached {
        id,
        viewer,
        tx,
        accept,
        revoked: Arc::new(AtomicBool::new(false)),
    })
    .await;
    assert!(accept_rx.await.expect("client acceptance result"));
    rx
}

fn set_runtime_topology(app: &mut App, tags: &[&str], auto_tags: &[&str]) {
    app.proxy_runtime.topology.tags = tags.iter().map(|tag| (*tag).to_string()).collect();
    app.proxy_runtime.topology.auto_tags = auto_tags.iter().map(|tag| (*tag).to_string()).collect();
    app.proxy_runtime.topology.auto_order =
        auto_tags.iter().map(|tag| (*tag).to_string()).collect();
}

fn set_latest_subscription_nodes(app: &mut App, nodes: Vec<Node>) {
    let config = SubscriptionConfig {
        id: "latest".to_string(),
        name: "latest".to_string(),
        url: "https://example.com/latest".to_string(),
        enabled: true,
    };
    let mut runtime = empty_runtime(config);
    runtime.nodes = nodes;
    app.subscription_state.subscriptions = vec![runtime];
}

fn node(name: &str) -> Node {
    Node::new(
        name.to_string(),
        "test".to_string(),
        "shadowsocks".to_string(),
        "example.com".to_string(),
        443,
        serde_json::json!({
            "type": "shadowsocks", "server": "example.com", "server_port": 443,
            "method": "aes-128-gcm", "password": "secret"
        }),
    )
}

fn drain_until_detach(rx: &mut mpsc::UnboundedReceiver<ServerMsg>) -> bool {
    while let Ok(message) = rx.try_recv() {
        if matches!(message, ServerMsg::Detach) {
            return true;
        }
    }
    false
}

fn tagged_node(name: &str, tag: &str) -> Node {
    let mut item = node(name);
    item.tag = tag.to_string();
    item
}

fn health_outcome_for(status: u16) -> HealthOutcome {
    health_outcome(&Err(ClashError::Http(status)))
}

async fn app_with_cached_subscription(last_updated: Option<String>) -> (App, TempDir) {
    let dir = TempDir::new().unwrap();
    let paths = Paths::discover(
        Some(dir.path().join("config.toml")),
        Some(dir.path().join("data")),
    )
    .unwrap();
    paths.ensure().unwrap();
    let mut config = Config::default();
    let subscription = SubscriptionConfig {
        id: "s-1".to_string(),
        name: "test".to_string(),
        url: "https://example.com/sub".to_string(),
        enabled: true,
    };
    config.subscriptions.push(subscription.clone());
    let mut runtime = empty_runtime(subscription);
    runtime.nodes = vec![node("cached")];
    runtime.last_updated = last_updated;
    subscription::cache::save(&paths.subscription_cache(), &[runtime]).unwrap();
    let logger = Logger::new(&paths.logs_dir, LogLevel::Info, LogLevel::Info).unwrap();
    (App::new(config, paths, logger).await, dir)
}

mod binary_setup;
mod health;
mod proxy_lifecycle;
mod selection_control;
mod subscription_apply;
mod subscriptions;
mod tui_forms;
mod tui_navigation;
mod view_events;
mod watchdog_metrics;
