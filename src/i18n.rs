use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, clap::ValueEnum, Default)]
#[serde(rename_all = "kebab-case")]
pub enum Lang {
    #[default]
    Zh,
    En,
    Fa,
    Ru,
    Ar,
    Es,
}

impl Lang {
    pub const ALL: [Self; 6] = [Self::En, Self::Zh, Self::Ru, Self::Es, Self::Fa, Self::Ar];

    pub fn index(self) -> usize {
        match self {
            Self::En => 0,
            Self::Zh => 1,
            Self::Ru => 2,
            Self::Es => 3,
            Self::Fa => 4,
            Self::Ar => 5,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Zh => "中文",
            Self::En => "English",
            Self::Fa => "فارسی",
            Self::Ru => "Русский",
            Self::Ar => "العربية",
            Self::Es => "Español",
        }
    }

    pub fn text(self) -> &'static Text {
        match self {
            Self::Zh => &ZH,
            Self::En => &EN,
            Self::Fa => &FA,
            Self::Ru => &RU,
            Self::Ar => &AR,
            Self::Es => &ES,
        }
    }

    pub fn running_with_uptime(self, running: &str, uptime: &str) -> String {
        match self {
            Self::Zh => format!("{running}（{uptime}）"),
            _ => format!("{running} ({uptime})"),
        }
    }

    pub fn from_locale(locale: &str) -> Option<Self> {
        let primary = locale
            .trim()
            .split(['.', '@'])
            .next()
            .unwrap_or_default()
            .split(['_', '-'])
            .next()
            .unwrap_or_default()
            .to_ascii_lowercase();
        match primary.as_str() {
            "zh" => Some(Self::Zh),
            "en" => Some(Self::En),
            "fa" => Some(Self::Fa),
            "ru" => Some(Self::Ru),
            "ar" => Some(Self::Ar),
            "es" => Some(Self::Es),
            _ => None,
        }
    }

    fn from_locale_vars(vars: [Option<String>; 3]) -> Self {
        vars.into_iter()
            .flatten()
            .find(|value| !value.trim().is_empty())
            .and_then(|value| Self::from_locale(&value))
            .unwrap_or(Self::En)
    }

    /// First non-empty of `LC_ALL`, `LC_MESSAGES`, `LANG`; unsupported or absent locales fall back to English.
    pub fn from_env() -> Self {
        Self::from_locale_vars([
            std::env::var("LC_ALL").ok(),
            std::env::var("LC_MESSAGES").ok(),
            std::env::var("LANG").ok(),
        ])
    }
}

pub struct HelpSection {
    pub title: &'static str,
    pub lines: &'static [&'static str],
}

pub struct FooterHint {
    pub key: &'static str,
    pub label: &'static str,
}

#[deny(dead_code)]
pub struct Text {
    pub(crate) app_title: &'static str,

    pub(crate) status_running: &'static str,
    pub(crate) status_stopped: &'static str,
    pub(crate) status_starting: &'static str,
    pub(crate) status_stopping: &'static str,
    pub(crate) status_failed: &'static str,
    pub(crate) slogan: &'static str,

    pub(crate) dashboard_title: &'static str,
    pub(crate) listen: &'static str,
    pub(crate) selection_mode: &'static str,
    pub(crate) selection_mode_auto: &'static str,
    pub(crate) selection_mode_manual: &'static str,
    pub(crate) current_node: &'static str,
    pub(crate) node_removed_suffix: &'static str,
    pub(crate) node_unknown: &'static str,
    pub(crate) latency: &'static str,
    pub(crate) network: &'static str,
    pub(crate) local_ip: &'static str,
    pub(crate) proxy_ip: &'static str,
    pub(crate) connections: &'static str,
    pub(crate) binary_version: &'static str,
    pub(crate) subscription_summary: &'static str,
    pub(crate) last_error: &'static str,
    pub(crate) no_nodes: &'static str,
    pub(crate) no_matching_nodes: &'static str,
    pub(crate) no_error: &'static str,

    pub(crate) nodes_title: &'static str,
    pub(crate) nodes_empty: &'static str,
    pub(crate) nodes_name: &'static str,
    pub(crate) nodes_source: &'static str,
    pub(crate) nodes_protocol: &'static str,
    pub(crate) nodes_latency: &'static str,
    pub(crate) nodes_auto: &'static str,
    pub(crate) nodes_auto_candidates: &'static str,

    pub(crate) subscriptions_title: &'static str,
    pub(crate) subscriptions_pending_apply: &'static str,
    pub(crate) subscriptions_empty: &'static str,
    pub(crate) subscriptions_name: &'static str,
    pub(crate) subscriptions_url: &'static str,
    pub(crate) subscriptions_updated: &'static str,
    pub(crate) subscriptions_nodes: &'static str,
    pub(crate) subscriptions_stale: &'static str,
    pub(crate) subscriptions_traffic: &'static str,
    pub(crate) subscriptions_traffic_used: &'static str,
    pub(crate) subscriptions_traffic_remaining: &'static str,
    pub(crate) subscriptions_traffic_expires: &'static str,
    pub(crate) subscriptions_traffic_expired: &'static str,
    pub(crate) subscription_form_add_title: &'static str,
    pub(crate) subscription_form_edit_title: &'static str,
    pub(crate) subscription_form_name: &'static str,
    pub(crate) subscription_form_url: &'static str,
    pub(crate) subscription_form_enabled: &'static str,
    pub(crate) edit_form_hint: &'static str,
    pub(crate) subscription_form_invalid_url: &'static str,
    pub(crate) subscription_http_warning: &'static str,

    pub(crate) connections_title: &'static str,
    pub(crate) connections_empty: &'static str,
    pub(crate) connections_dest: &'static str,
    pub(crate) connections_network: &'static str,
    pub(crate) connections_traffic: &'static str,
    pub(crate) connections_duration: &'static str,

    pub(crate) logs_title: &'static str,
    pub(crate) logs_empty: &'static str,
    pub(crate) logs_empty_source: &'static str,
    pub(crate) logs_level: &'static str,
    pub(crate) logs_source: &'static str,
    pub(crate) logs_follow: &'static str,
    pub(crate) logs_detail_title: &'static str,
    pub(crate) logs_detail_hint: &'static str,

    pub(crate) settings_title: &'static str,
    pub(crate) settings_language: &'static str,
    pub(crate) language_hint: &'static str,
    pub(crate) settings_port: &'static str,
    pub(crate) settings_allow_lan: &'static str,
    pub(crate) settings_lan_auth: &'static str,
    pub(crate) settings_lan_auth_title: &'static str,
    pub(crate) settings_lan_username: &'static str,
    pub(crate) settings_lan_password: &'static str,
    pub(crate) settings_set: &'static str,
    pub(crate) settings_unset: &'static str,
    pub(crate) settings_lan_warning: &'static str,
    pub(crate) settings_lan_auth_warning: &'static str,
    pub(crate) settings_lan_warning_short: &'static str,
    pub(crate) settings_lan_auth_short: &'static str,
    pub(crate) settings_dns_servers: &'static str,
    pub(crate) settings_test_url: &'static str,
    pub(crate) settings_keywords_include: &'static str,
    pub(crate) settings_keywords_exclude: &'static str,
    pub(crate) settings_keywords_all: &'static str,
    pub(crate) settings_keywords_none: &'static str,
    pub(crate) settings_keywords_title: &'static str,
    pub(crate) settings_keywords_hint: &'static str,
    pub(crate) settings_keywords_saved: &'static str,
    pub(crate) settings_keywords_no_match: &'static str,
    pub(crate) settings_app_log_level: &'static str,
    pub(crate) settings_singbox_log_level: &'static str,
    pub(crate) settings_binary_info: &'static str,
    pub(crate) settings_binary_installed: &'static str,
    pub(crate) settings_binary_upgrade: &'static str,
    pub(crate) settings_binary: &'static str,
    pub(crate) settings_config_path: &'static str,
    pub(crate) settings_log_file: &'static str,
    pub(crate) settings_read_only: &'static str,
    pub(crate) settings_copied: &'static str,
    pub(crate) settings_invalid_username: &'static str,
    pub(crate) settings_invalid_auth: &'static str,
    pub(crate) settings_saved: &'static str,

    pub(crate) help_title: &'static str,
    pub(crate) version: &'static str,
    pub(crate) help_footer: &'static [FooterHint],
    pub(crate) help_sections: &'static [HelpSection],
    pub(crate) settings_key_hints: &'static str,
    pub(crate) setup_key_hints: &'static str,

    pub(crate) setup_title: &'static str,
    pub(crate) setup_current_version: &'static str,
    pub(crate) setup_latest_version: &'static str,
    pub(crate) setup_previous_version: &'static str,
    pub(crate) setup_status: &'static str,
    pub(crate) setup_not_installed: &'static str,
    pub(crate) setup_downloading: &'static str,
    pub(crate) setup_installing: &'static str,
    pub(crate) setup_switching: &'static str,
    pub(crate) setup_install_hint: &'static str,
    pub(crate) setup_busy: &'static str,
    pub(crate) setup_switch_failed: &'static str,
    pub(crate) setup_official_url: &'static str,
    pub(crate) setup_inbox_path: &'static str,
    pub(crate) setup_formats: &'static str,
    pub(crate) setup_checksum: &'static str,
    pub(crate) setup_verified: &'static str,
    pub(crate) setup_verified_ok: &'static str,
    pub(crate) setup_unverified: &'static str,
    pub(crate) setup_no_candidates: &'static str,
    pub(crate) setup_failed: &'static str,
    pub(crate) setup_confirm_unverified: &'static str,

    pub(crate) msg_proxy_not_running: &'static str,
    pub(crate) msg_proxy_busy: &'static str,
    pub(crate) msg_node_selected_pending: &'static str,
    pub(crate) msg_auto_pending: &'static str,
    pub(crate) msg_node_not_in_runtime: &'static str,
    pub(crate) msg_node_switching: &'static str,
    pub(crate) msg_preferred_missing: &'static str,
    pub(crate) msg_no_enabled_subscriptions: &'static str,
    pub(crate) msg_subscriptions_refreshed: &'static str,
    pub(crate) msg_subscriptions_partial: &'static str,
    pub(crate) msg_subscriptions_failed: &'static str,
    pub(crate) msg_random_failed: &'static str,
    pub(crate) msg_node_selected: &'static str,
    pub(crate) msg_node_delay: &'static str,
    pub(crate) msg_auto_enabled: &'static str,
    pub(crate) msg_auto_restarting: &'static str,
    pub(crate) msg_health_recovering: &'static str,
    pub(crate) msg_health_switched: &'static str,
    pub(crate) msg_health_auto: &'static str,
    pub(crate) msg_health_no_nodes: &'static str,
    pub(crate) msg_health_refreshing: &'static str,
    pub(crate) msg_health_restarting: &'static str,
    pub(crate) msg_health_new_nodes: &'static str,
    pub(crate) msg_health_no_new_nodes: &'static str,
    pub(crate) msg_health_budget_paused: &'static str,
    pub(crate) msg_subscription_applied_idle: &'static str,
    pub(crate) msg_subscription_emergency_all: &'static str,
    pub(crate) msg_subscription_suspect: &'static str,
    pub(crate) msg_subscription_suspect_confirmed: &'static str,
    pub(crate) msg_singbox_started: &'static str,
    pub(crate) msg_singbox_exited: &'static str,
    pub(crate) msg_ipv6_fallback: &'static str,
    pub(crate) msg_binary_installed: &'static str,
    pub(crate) msg_binary_switched: &'static str,
    pub(crate) msg_singbox_missing: &'static str,
    pub(crate) msg_rollback_confirm: &'static str,
    pub(crate) msg_rollback_unavailable: &'static str,
    pub(crate) msg_clash_api: &'static str,
    pub(crate) msg_clash_api_unknown: &'static str,
    pub(crate) msg_subscription_saved: &'static str,
    pub(crate) msg_subscription_deleted: &'static str,
    pub(crate) msg_subscription_delete_confirm: &'static str,
    pub(crate) msg_restart_scheduled: &'static str,
    pub(crate) msg_restart_degraded: &'static str,
    pub(crate) msg_restart_confirm: &'static str,
    pub(crate) msg_restarting: &'static str,
    pub(crate) msg_preflight_failed: &'static str,
    pub(crate) msg_connecting: &'static str,
    pub(crate) msg_attach_busy: &'static str,
    pub(crate) msg_detached: &'static str,
    pub(crate) msg_daemon_closed: &'static str,
    pub(crate) msg_daemon_unavailable: &'static str,
    pub(crate) msg_daemon_incompatible: &'static str,

    pub(crate) common_on: &'static str,
    pub(crate) common_off: &'static str,
    pub(crate) common_auto: &'static str,
    pub(crate) terminal_too_small: &'static str,
}

mod ar;
mod en;
mod es;
mod fa;
mod ru;
mod zh;

use ar::*;
use en::*;
use es::*;
use fa::*;
use ru::*;
use zh::*;

include!(concat!(env!("OUT_DIR"), "/i18n_gen.rs"));

#[cfg(test)]
mod tests;
