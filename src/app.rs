use std::collections::{HashMap, HashSet, VecDeque};
use std::io;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use tokio::net::UnixListener;
use tokio::sync::mpsc::{self, Receiver, Sender};
use tokio::sync::Notify;
use tokio::task::{JoinHandle, JoinSet};

use crate::config::{Config, Paths, SubscriptionConfig};
use crate::i18n::{Lang, Text};
use crate::ipc::{self, ServerMsg};
use crate::logging::{LogLevel, LogSource, LogTimestamp, Logger};
use crate::netinfo;
use crate::service::ServiceIdentity;
use crate::singbox::binary::{BinaryManager, BinaryMetadata};
use crate::singbox::clash::{
    ClashClient, ClashError, ConnectionsSnapshot, MetricsSnapshot, ProxiesSnapshot,
};
use crate::singbox::supervisor::{self, RunningProxy};
use crate::singbox::tags;
use crate::state::{
    settings_items, EditForm, KeywordForm, LineInput, Overlay, Page, ProxyStatus, SettingsForm,
    SetupState, SubscriptionForm,
};
use crate::subscription::model::Node;
use crate::subscription::{self, merge_nodes, SubscriptionRuntime};
use crate::text::{sanitize_display, sanitize_owned};
use crate::view::{DaemonStatus, DaemonSubscriptionStatus, DataPlaneStatus, View};

mod binary_state;
mod clients;
mod daemon;
mod events;
mod health;
mod keys;
mod keys_forms;
mod keys_logs;
mod keys_navigation;
mod keys_setup;
mod last_good;
mod metrics;
mod metrics_state;
mod overlay;
mod proxy;
mod proxy_lifecycle;
mod proxy_plans;
mod proxy_restart;
mod quality;
mod selection_ops;
mod selection_state;
mod startup;
mod status;
mod subscriptions;
mod tasks;
mod tick;
mod ui_state;
mod updates;
mod view_snapshot;

use binary_state::BinaryState;
use health::HealthState;
use last_good::LastGoodState;
use metrics_state::MetricsState;
use proxy::{PlanSource, ProxyRuntime, RestartPhase, StartPlan};
use quality::QualityBook;
use selection_state::{PendingSelection, SelectionState};
use subscriptions::SubscriptionState;
pub(crate) use ui_state::ConfirmAction;
use ui_state::{NodeSort, PageCursor, UiState};

const MAX_RESTART_ATTEMPTS: u32 = 5;
const RESTART_DELAYS: [u64; MAX_RESTART_ATTEMPTS as usize] = [1, 2, 5, 10, 30];
const DEGRADED_RESTART_DELAYS: [u64; 4] = [300, 900, 1800, 3600];
const MAX_PREFLIGHT_REVALIDATIONS: u32 = 3;
const DELAY_TEST_CONCURRENCY: usize = 4;
const DELAY_SWEEP_COOLDOWN: Duration = Duration::from_secs(300);
const HEALTH_PROBE_INTERVAL: Duration = Duration::from_secs(10);
const HEALTH_ACTIVE_WINDOW: Duration = Duration::from_secs(120);
const HEALTH_IDLE_PROBE_INTERVAL: Duration = Duration::from_secs(120);
const HEALTH_FAST_PROBE_GAP: Duration = Duration::from_secs(1);
const HEALTH_PROBE_STALE: Duration = Duration::from_secs(5);
const PROXIES_STALE: Duration = Duration::from_secs(10);
const RECOVERY_NODE_TIMEOUT: Duration = Duration::from_secs(12);
const RECOVERY_TOTAL_TIMEOUT: Duration = Duration::from_secs(120);
const RECOVERY_CONFIRM_TIMEOUT: Duration = Duration::from_secs(15);
const RECOVERY_CONFIRM_PROBE_ATTEMPTS: u32 = 3;
const RECOVERY_CONFIRM_PROBE_GAP: Duration = Duration::from_secs(3);
const RECOVERY_ATTEMPT_GRACE: Duration = Duration::from_secs(30);
const HEALTH_PROBE_TIMEOUT: Duration = Duration::from_secs(8);
const HEALTH_FAILURE_THRESHOLD: u32 = 3;
const HEALTH_RECOVERY_COOLDOWN: Duration = Duration::from_secs(120);
const HEALTH_NO_NODE_BACKOFF_SECS: [u64; 3] = [60, 120, 300];
const HEALTH_REFRESH_COOLDOWN: Duration = Duration::from_secs(600);
const AUTO_SWITCH_BUDGET: usize = 6;
const AUTO_SWITCH_WINDOW: Duration = Duration::from_secs(60 * 60);
const AUTO_SWITCH_PAUSE: Duration = Duration::from_secs(10 * 60);
const SELECTION_STORM_WINDOW: Duration = Duration::from_secs(60 * 60);
const SELECTION_STORM_THRESHOLD: usize = 30;
const SELECTION_STORM_WARN_COOLDOWN: Duration = Duration::from_secs(60 * 60);
const SWITCH_REASON_TTL: Duration = Duration::from_secs(15);
const REFRESH_IDLE_GRACE: Duration = Duration::from_secs(10);
const REFRESH_IDLE_WAIT_LOG: Duration = Duration::from_secs(5 * 60);
const REFRESH_APPLY_MAX_DEFER: Duration = Duration::from_secs(2 * 60 * 60);
const REFRESH_DEGRADED_WINDOW: Duration = Duration::from_secs(5 * 60);
const PROXY_IP_STARTUP_GRACE: Duration = Duration::from_secs(30);
const SUBSCRIPTION_STARTUP_MAX_AGE: Duration = Duration::from_secs(60 * 60);
const SUBSCRIPTION_REFRESH_MIN_BACKOFF: Duration = Duration::from_secs(5 * 60);
const SUBSCRIPTION_REFRESH_MAX_BACKOFF: Duration = Duration::from_secs(6 * 60 * 60);
const SUSPECT_REFRESH_DELAY: Duration = Duration::from_secs(30);
const SUBSCRIPTION_APPLY_FAILURE_COOLDOWN: Duration = Duration::from_secs(60 * 60);
const SUSPECT_SHRINK_DIVISOR: usize = 5;
const SUSPECT_UNSUPPORTED_PERCENT: usize = 50;
const UPDATE_CHECK_INTERVAL: Duration = Duration::from_secs(24 * 60 * 60);
const IDLE_METRICS_INTERVAL: Duration = Duration::from_secs(3);
const PROXIES_REFRESH_INTERVAL: Duration = Duration::from_secs(5);
const METRICS_RESTART_MIN_INTERVAL: Duration = Duration::from_secs(5);
const HEALTH_LOCAL_CONNECT_TIMEOUT: Duration = Duration::from_secs(2);
const WATCHDOG_API_STALE: Duration = Duration::from_secs(60);
const WATCHDOG_PORT_DOWN: Duration = Duration::from_secs(30);
const WATCHDOG_PORT_PROBE_INTERVAL: Duration = Duration::from_secs(5);
const WATCHDOG_PORT_PROBE_TIMEOUT: Duration = Duration::from_secs(2);
const WATCHDOG_STARTUP_GRACE: Duration = Duration::from_secs(20);
const WATCHDOG_RESET_GRACE: Duration = Duration::from_secs(30);
const WATCHDOG_STABLE_WINDOW: Duration = Duration::from_secs(30 * 60);
const WATCHDOG_IMMEDIATE_TRIPS: u32 = 3;
const EVENT_QUEUE_WARN_DEPTH: usize = 64;
const EVENT_QUEUE_LOG_INTERVAL: Duration = Duration::from_secs(300);
const EVENT_CHANNEL_CAPACITY: usize = 4096;
pub const MAX_LIST_ROWS: usize = 200;
pub const TOAST_TTL: Duration = Duration::from_secs(3);
pub const MAX_CLIENTS: usize = 16;
const MAX_HEALTH_CONNECTION_IDS: usize = 8192;

fn connection_id_hash(id: &str) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    id.hash(&mut hasher);
    hasher.finish()
}

fn daemon_exit_result(panic_message: Option<&str>) -> io::Result<()> {
    if let Some(message) = panic_message {
        Err(io::Error::other(format!(
            "daemon event loop panicked: {message}"
        )))
    } else {
        Ok(())
    }
}

#[derive(Debug, Default)]
struct RuntimeStats {
    selection_change_times: VecDeque<Instant>,
    selection_changes_total: u64,
    last_storm_warn: Option<Instant>,
    health_probes_total: u64,
    health_probe_failures_total: u64,
    recovery_attempts: u64,
    recovery_selected: u64,
    recovery_aborted: u64,
    recovery_no_healthy: u64,
    event_queue_peak: usize,
    events_processed_window: u64,
    last_event_queue_log: Option<Instant>,
}

fn edit_line_input(input: &mut LineInput, key: &KeyEvent) -> bool {
    match key.code {
        KeyCode::Backspace => input.backspace(),
        KeyCode::Delete => input.delete(),
        KeyCode::Left => input.left(),
        KeyCode::Right => input.right(),
        KeyCode::Home => input.home(),
        KeyCode::End => input.end(),
        KeyCode::Char(ch)
            if !key.modifiers.contains(KeyModifiers::CONTROL)
                && !key.modifiers.contains(KeyModifiers::ALT) =>
        {
            input.insert(ch);
        }
        _ => return false,
    }
    true
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HealthOutcome {
    Healthy(u64),
    Failed,
    Unavailable,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum RecoveryTarget {
    Auto,
    Node(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SelectionNotice {
    Node,
    Auto,
}

fn health_outcome(result: &Result<u64, ClashError>) -> HealthOutcome {
    match result {
        Ok(delay) if *delay > 0 => HealthOutcome::Healthy(*delay),
        Ok(_) => HealthOutcome::Failed,
        Err(ClashError::Http(status)) if *status == 408 || (500..=599).contains(status) => {
            HealthOutcome::Failed
        }
        Err(_) => HealthOutcome::Unavailable,
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct RecoveryProbeData {
    pub(crate) healthy: Vec<(String, u64)>,
    pub(crate) had_node_failure: bool,
    pub(crate) trigger_recovered: Option<u64>,
}

pub(crate) enum ProxyStopOutcome {
    Stopped,
    Unconfirmed(Box<RunningProxy>),
}

async fn catch_panic<F>(fut: F) -> Result<F::Output, String>
where
    F: std::future::Future,
{
    match crate::guard::CatchUnwind::new(fut).await {
        Ok(output) => Ok(output),
        Err(payload) => Err(format!(
            "background task panicked: {}",
            crate::guard::panic_message(payload.as_ref())
        )),
    }
}

fn recovery_target_matches(
    target: &RecoveryTarget,
    trigger: &str,
    selection: &crate::singbox::clash::ProxySelection,
    topology: &proxy::RuntimeTopology,
) -> bool {
    match target {
        RecoveryTarget::Node(tag) => selection.selected.as_deref() == Some(tag.as_str()),
        RecoveryTarget::Auto => {
            selection.selected.as_deref() == Some(tags::AUTO)
                && selection.auto_now.as_deref().is_some_and(|current| {
                    current != trigger && topology.auto_tags.contains(current)
                })
        }
    }
}

fn choose_recovery_target(
    selected: Option<&str>,
    healthy: &[(String, u64)],
    quality: &QualityBook,
) -> Option<RecoveryTarget> {
    if healthy.is_empty() {
        return None;
    }
    if selected == Some(tags::AUTO) {
        return Some(RecoveryTarget::Auto);
    }
    healthy
        .iter()
        .min_by(|(left, left_delay), (right, right_delay)| {
            quality
                .score(left, Some(*left_delay))
                .total_cmp(&quality.score(right, Some(*right_delay)))
                .then_with(|| left.cmp(right))
        })
        .map(|(tag, _)| RecoveryTarget::Node(tag.clone()))
}

async fn select_with_generation(
    client: ClashClient,
    target: &str,
    token: &Arc<AtomicU64>,
    lock: &Arc<tokio::sync::Mutex<()>>,
    generation: u64,
    retries: u32,
) -> Option<Result<(), ClashError>> {
    for attempt in 0..=retries {
        let guard = lock.lock().await;
        if token.load(Ordering::Relaxed) != generation {
            return None;
        }
        match client.select(target).await {
            Ok(()) => {
                return (token.load(Ordering::Relaxed) == generation).then_some(Ok(()));
            }
            Err(_) if attempt < retries => {
                drop(guard);
                tokio::time::sleep(Duration::from_millis(250)).await;
            }
            Err(err) => {
                return (token.load(Ordering::Relaxed) == generation).then_some(Err(err));
            }
        }
    }
    None
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BackgroundTask {
    SubscriptionRefresh,
    ProxyStart,
    ProxyStop,
    ProxyIps,
    DelaySweep,
    HealthProbe,
    Recovery,
    BinaryDownload,
    BinaryInstall,
    BinaryRollback,
    BinaryUpdateCheck,
    Preflight,
    Metrics,
    WatchdogProbe,
    DelayTest,
    Selection,
    Ipc,
    Other,
}

pub enum AppEvent {
    Key(KeyEvent),
    Paste(String),
    BackgroundPanic {
        task: BackgroundTask,
        message: String,
    },
    PreflightDone {
        id: u64,
        plan: Box<StartPlan>,
        result: Result<(), String>,
    },
    Subscriptions {
        seq: u64,
        result: Result<Vec<SubscriptionRuntime>, String>,
    },
    SubscriptionUpdated {
        seq: u64,
        id: String,
        result: Result<SubscriptionRuntime, String>,
    },
    DownloadDone(Result<BinaryMetadata, String>),
    InstallDone(Result<BinaryMetadata, String>),
    ProxyStarted {
        epoch: u64,
        plan: Box<StartPlan>,
        result: Result<RunningProxy, String>,
    },
    ProxyStopDone {
        epoch: u64,
        outcome: ProxyStopOutcome,
    },
    Connections {
        epoch: u64,
        sampled_at: Instant,
        seq: u64,
        snapshot: ConnectionsSnapshot,
    },
    Proxies {
        epoch: u64,
        sampled_at: Instant,
        seq: u64,
        snapshot: ProxiesSnapshot,
    },
    ProxyIps {
        epoch: u64,
        ips: Vec<String>,
        errors: Vec<String>,
    },
    HealthProbe {
        generation: u64,
        tag: String,
        outcome: HealthOutcome,
    },
    WatchdogPortProbe {
        epoch: u64,
        result: Result<bool, String>,
    },
    RecoveryProbe {
        attempt: u64,
        epoch: u64,
        generation: u64,
        trigger: String,
        result: Result<RecoveryProbeData, String>,
    },
    RecoveryPutDone {
        attempt: u64,
        epoch: u64,
        generation: u64,
        selection_generation: u64,
        target: RecoveryTarget,
        trigger: String,
        result: Result<(), String>,
    },
    RecoveryConfirmProbe {
        attempt: u64,
        epoch: u64,
        generation: u64,
        selection_generation: u64,
        target: RecoveryTarget,
        trigger: String,
        outcome: HealthOutcome,
    },
    NodeDelay {
        epoch: u64,
        tag: String,
        delay: Option<u64>,
        failed: bool,
        clear_testing: bool,
    },
    NodeDelaySweepDone {
        epoch: u64,
    },
    NodeSelected {
        tag: String,
        generation: u64,
    },
    AutoSelected {
        generation: u64,
    },
    SelectionApplied,
    DashboardViewport(usize),
    HelpViewport(usize),
    LogDetailViewport(usize),
    UpdateCheckDone(Result<String, String>),
    RollbackDone(Result<BinaryMetadata, String>),
    Info(String),
    ErrorNotice(String),
    ClientAttached {
        id: u64,
        viewer: bool,
        tx: ipc::ClientTx,
        accept: tokio::sync::oneshot::Sender<bool>,
        revoked: Arc<AtomicBool>,
    },
    ClientDetached(u64),
    StartProxyRequest {
        client_id: u64,
    },
    AutoStart,
    StatusRequest {
        client_id: u64,
    },
    ShutdownRequest {
        client_id: u64,
    },
    DaemonSignal,
}

struct ClientHandle {
    viewer: bool,
    tx: ipc::ClientTx,
    revoked: Arc<AtomicBool>,
}

pub struct App {
    pub config: Config,
    pub paths: Paths,
    pub logger: Logger,
    pub(crate) ui_state: UiState,
    pub(crate) proxy_runtime: ProxyRuntime,
    pub(crate) metrics_state: MetricsState,
    pub(crate) binary_state: BinaryState,
    pub(crate) selection_state: SelectionState,
    subscription_state: SubscriptionState,
    managed: bool,
    service: Option<ServiceIdentity>,
    pub should_quit: bool,
    daemon_started_at: Instant,
    last_wall_tick: jiff::Timestamp,
    last_metrics_stale: bool,
    last_log_generation: u64,
    health: HealthState,
    last_good: LastGoodState,
    startup_lkg_active: bool,
    stats: RuntimeStats,
    binary_manager: BinaryManager,
    events_tx: Sender<AppEvent>,
    events_rx: Receiver<AppEvent>,
    event_queue_pressure: Arc<ipc::EventQueuePressure>,
    clients: HashMap<u64, ClientHandle>,
    last_published_view: Option<Arc<View>>,
}

impl App {
    pub fn text(&self) -> &'static Text {
        self.config.language.text()
    }
}

async fn report_clash_error(
    tx: &Sender<AppEvent>,
    label: &str,
    last_error: &mut Option<String>,
    err: ClashError,
) {
    let message = format!("{label}: {err}");
    if last_error.as_deref() != Some(message.as_str()) {
        *last_error = Some(message.clone());
        let _ = tx.send(AppEvent::Info(message)).await;
    }
}

fn proxy_ip_failure_level(failures: u32, in_startup_grace: bool) -> LogLevel {
    if in_startup_grace || failures > 1 {
        LogLevel::Debug
    } else {
        LogLevel::Warn
    }
}

fn cached_subscription_age(runtimes: &[SubscriptionRuntime]) -> Option<Duration> {
    let now = jiff::ZonedDateTime::now().datetime();
    let mut oldest = 0i64;
    let mut count = 0usize;
    for runtime in runtimes.iter().filter(|runtime| runtime.config.enabled) {
        count += 1;
        let updated = runtime
            .last_updated
            .as_deref()
            .and_then(|value| jiff::civil::DateTime::strptime("%Y-%m-%d %H:%M:%S", value).ok())?;
        oldest = oldest.max(now.duration_since(updated).as_secs_f64().max(0.0) as i64);
    }
    (count > 0).then(|| Duration::from_secs(oldest as u64))
}

fn sort_nodes(
    nodes: &mut [Node],
    mode: NodeSort,
    auto_tags: &HashSet<String>,
    delays: &HashMap<String, u64>,
) {
    match mode {
        NodeSort::AutoLatency => nodes.sort_by_cached_key(|node| {
            (
                !auto_tags.contains(&node.tag),
                delays.get(&node.tag).copied().unwrap_or(u64::MAX),
                node.name.to_lowercase(),
                node.tag.clone(),
            )
        }),
        NodeSort::Name => {
            nodes.sort_by_cached_key(|node| (node.name.to_lowercase(), node.tag.clone()))
        }
    }
}

fn format_listen_addresses(v4: &str, port: u16, ipv6: bool) -> String {
    if ipv6 {
        format!("{v4}:{port} + [::1]:{port}")
    } else {
        format!("{v4}:{port}")
    }
}

fn parse_keyword_input(input: &str) -> Vec<String> {
    let mut out = Vec::new();
    for value in input.split([',', '，', ';', '；', '\n']) {
        let value = value.trim();
        if !value.is_empty() && !out.iter().any(|item| item == value) {
            out.push(value.to_string());
        }
    }
    out
}

fn empty_runtime(config: SubscriptionConfig) -> SubscriptionRuntime {
    SubscriptionRuntime {
        config,
        source_url_hash: None,
        nodes: Vec::new(),
        unsupported_count: 0,
        unsupported_reasons: std::collections::BTreeMap::new(),
        last_updated: None,
        userinfo: None,
        error: None,
        error_kind: None,
        retry_after_secs: None,
        fetched_via_proxy: false,
        stale: false,
    }
}

fn default_subscription_name(url: &str) -> String {
    url::Url::parse(url)
        .ok()
        .and_then(|parsed| parsed.host_str().map(str::to_string))
        .unwrap_or_else(|| "subscription".to_string())
}

#[cfg(test)]
mod tests;
