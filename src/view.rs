use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::config::Config;
use crate::i18n::{Lang, Text};
use crate::logging::{LogLevel, LogLine, LogSource, LogTimestamp};
use crate::service::ServiceIdentity;
use crate::singbox::clash::MetricsSnapshot;
use crate::singbox::tags;
use crate::state::{Overlay, Page, ProxyStatus, SettingsItem, SetupState};

pub fn format_uptime_display(secs: u64) -> String {
    format!(
        "{:02}:{:02}:{:02}",
        secs / 3600,
        (secs / 60) % 60,
        secs % 60
    )
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct NodeView {
    pub tag: String,
    pub name: String,
    pub source: String,
    pub protocol: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum BinaryStatus {
    NotInstalled,
    Installed,
    UpgradeAvailable,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SubscriptionView {
    pub name: String,
    pub url: String,
    pub enabled: bool,
    pub node_count: usize,
    pub unsupported_count: usize,
    pub last_updated: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub userinfo: Option<crate::subscription::SubscriptionUserinfo>,
    pub error: Option<String>,
    pub stale: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct SubscriptionApplyView {
    pub added: usize,
    pub removed: usize,
    pub auto_changed: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ConfigView {
    pub language: Lang,
    pub port: u16,
    pub allow_lan: bool,
    pub lan_username: String,
    pub dns_servers: Vec<String>,
    pub test_url: String,
    pub keywords_include: Vec<String>,
    pub keywords_exclude: Vec<String>,
    pub app_log_level: LogLevel,
    pub singbox_log_level: LogLevel,
}

impl ConfigView {
    pub fn from_config(config: &Config) -> Self {
        Self {
            language: config.language,
            port: config.port,
            allow_lan: config.allow_lan,
            lan_username: crate::text::sanitize_owned(config.lan_username.clone()),
            dns_servers: config.dns_servers.clone(),
            test_url: crate::text::sanitize_owned(config.test_url.clone()),
            keywords_include: config
                .keywords_include
                .iter()
                .cloned()
                .map(crate::text::sanitize_owned)
                .collect(),
            keywords_exclude: config
                .keywords_exclude
                .iter()
                .cloned()
                .map(crate::text::sanitize_owned)
                .collect(),
            app_log_level: config.app_log_level,
            singbox_log_level: config.singbox_log_level,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum DataPlaneStatus {
    #[default]
    Unknown,
    Ok,
    Unverified,
    Failed,
    Down,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DaemonSubscriptionStatus {
    pub id: String,
    pub name: String,
    pub enabled: bool,
    pub node_count: usize,
    pub unsupported_count: usize,
    #[serde(default)]
    pub unsupported_reasons: BTreeMap<String, usize>,
    pub last_updated: Option<String>,
    pub stale: bool,
    pub error: Option<String>,
    #[serde(default)]
    pub error_kind: Option<String>,
    #[serde(default)]
    pub fetched_via_proxy: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DaemonStatus {
    #[serde(default = "status_schema_version")]
    pub schema_version: u32,
    #[serde(default)]
    pub daemon_running: bool,
    pub pid: u32,
    pub managed: bool,
    #[serde(default)]
    pub service: Option<ServiceIdentity>,
    pub proxy: ProxyStatus,
    pub uptime_secs: u64,
    #[serde(default)]
    pub daemon_uptime_secs: u64,
    pub listen: String,
    pub current_node: Option<String>,
    #[serde(default)]
    pub version: String,
    #[serde(default)]
    pub data_plane: DataPlaneStatus,
    #[serde(default)]
    pub active_plan_verified: bool,
    #[serde(default)]
    pub last_canary_age_secs: Option<u64>,
    #[serde(default)]
    pub last_good_saved_at: Option<String>,
    #[serde(default)]
    pub last_good_error: Option<String>,
    #[serde(default)]
    pub last_good_nodes: usize,
    #[serde(default)]
    pub last_good_subscriptions: usize,
    #[serde(default)]
    pub restart_attempts: u32,
    #[serde(default)]
    pub restart_degraded: bool,
    #[serde(default)]
    pub next_restart_in_secs: Option<u64>,
    #[serde(default)]
    pub next_subscription_retry_in_secs: Option<u64>,
    #[serde(default)]
    pub subscription_suspect: bool,
    #[serde(default)]
    pub emergency_all: bool,
    #[serde(default)]
    pub last_error: Option<String>,
    #[serde(default)]
    pub subscriptions: Vec<DaemonSubscriptionStatus>,
    #[serde(default)]
    pub pending_subscription_apply: Option<SubscriptionApplyView>,
}

pub const fn status_schema_version() -> u32 {
    1
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct View {
    pub config: ConfigView,
    pub lan_password_set: bool,
    pub page: Page,
    pub tab_page: Page,
    pub dashboard_scroll: usize,
    pub status: ProxyStatus,
    pub metrics_stale: bool,
    pub nodes: Vec<NodeView>,
    #[serde(default)]
    pub node_count: usize,
    pub auto_tags: HashSet<String>,
    pub subscriptions: Vec<SubscriptionView>,
    #[serde(default)]
    pub subscription_count: usize,
    #[serde(default)]
    pub subscription_apply_pending: Option<SubscriptionApplyView>,
    pub selected: usize,
    pub preferred_node: Option<String>,
    pub metrics: MetricsSnapshot,
    pub node_delays: HashMap<String, u64>,
    pub delay_testing: HashSet<String>,
    pub up_speed: f64,
    pub down_speed: f64,
    pub local_ips: Vec<String>,
    pub proxy_ips: Vec<String>,
    pub binary_version: Option<String>,
    pub binary_verified: Option<bool>,
    pub binary_status: BinaryStatus,
    pub latest_binary_version: Option<String>,
    pub previous_binary_available: bool,
    pub previous_binary_version: Option<String>,
    pub setup: SetupState,
    pub overlay: Option<Overlay>,
    pub subscription_delete: bool,
    pub log_source: LogSource,
    pub log_filter: LogLevel,
    pub log_follow: bool,
    pub log_timestamp: LogTimestamp,
    pub logs: Vec<LogLine>,
    pub log_file: PathBuf,
    pub last_error: Option<String>,
    pub toast: Option<String>,
    pub restart_confirm: bool,
    pub rollback_confirm: bool,
    pub restart_in_progress: bool,
    pub help_scroll: usize,
    pub binary_path: String,
    pub config_path: String,
    pub inbox_path: String,
    pub uptime_secs: Option<u64>,
    pub listen: String,
    pub current_node: Option<String>,
    pub selection_mode_auto: bool,
}

impl View {
    pub fn text(&self) -> &'static Text {
        self.config.language.text()
    }

    pub fn language_label(&self) -> &'static str {
        self.config.language.label()
    }

    pub fn binary_status_text(&self) -> String {
        match self.binary_status {
            BinaryStatus::NotInstalled => self.text().setup_not_installed.to_string(),
            BinaryStatus::Installed => self.text().settings_binary_installed.to_string(),
            BinaryStatus::UpgradeAvailable => self.text().settings_binary_upgrade.to_string(),
        }
    }

    pub fn setting_value(&self, item: SettingsItem) -> String {
        let text = self.text();
        let on_off = |value: bool| {
            if value {
                text.common_on
            } else {
                text.common_off
            }
        };
        match item {
            SettingsItem::Language => self.language_label().to_string(),
            SettingsItem::Port => self.config.port.to_string(),
            SettingsItem::AllowLan => on_off(self.config.allow_lan).to_string(),
            SettingsItem::LanAuth => {
                let username = if self.config.lan_username.is_empty() {
                    text.settings_unset.to_string()
                } else {
                    self.config.lan_username.clone()
                };
                let password = if self.lan_password_set {
                    text.settings_set.to_string()
                } else {
                    text.settings_unset.to_string()
                };
                format!("{username} / {password}")
            }
            SettingsItem::DnsServers => self.config.dns_servers.join(", "),
            SettingsItem::TestUrl => self.config.test_url.clone(),
            SettingsItem::KeywordsInclude => {
                if self.config.keywords_include.is_empty() {
                    text.settings_keywords_all.to_string()
                } else {
                    self.config.keywords_include.join(", ")
                }
            }
            SettingsItem::KeywordsExclude => {
                if self.config.keywords_exclude.is_empty() {
                    text.settings_keywords_none.to_string()
                } else {
                    self.config.keywords_exclude.join(", ")
                }
            }
            SettingsItem::AppLogLevel => self.config.app_log_level.label().to_string(),
            SettingsItem::BinaryInfo => self.binary_status_text(),
            SettingsItem::ConfigPath => self.config_path.clone(),
            SettingsItem::LogFile => self.log_file.display().to_string(),
        }
    }

    pub fn uptime_text(&self) -> Option<String> {
        self.uptime_secs.map(format_uptime_display)
    }

    pub fn listen_addresses(&self) -> &str {
        &self.listen
    }

    pub fn current_node(&self) -> Option<&str> {
        self.current_node.as_deref()
    }

    pub fn lan_auth_configured(&self) -> bool {
        self.config.allow_lan && !self.config.lan_username.is_empty() && self.lan_password_set
    }

    pub fn current_delay(&self) -> Option<u64> {
        let selected = self.metrics.selection.selected.as_deref();
        let tag = match selected {
            Some(tags::AUTO) | None => self.metrics.selection.auto_now.as_deref(),
            Some(tag) => Some(tag),
        };
        if let Some(delay) = tag.and_then(|tag| self.node_delays.get(tag)) {
            return Some(*delay);
        }
        if selected.is_none() || selected == Some(tags::AUTO) {
            self.metrics.selection.auto_delay
        } else {
            None
        }
    }

    pub fn log_detail(&self) -> Option<&LogLine> {
        match &self.overlay {
            Some(Overlay::LogDetail { line, .. }) => Some(line),
            _ => None,
        }
    }
}
