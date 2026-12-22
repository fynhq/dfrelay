use super::*;

impl App {
    pub(super) fn respond_status(&self, client_id: u64) {
        let Some(client) = self.clients.get(&client_id) else {
            return;
        };
        let now = Instant::now();
        let data_plane = if self.proxy_runtime.status != ProxyStatus::Running {
            DataPlaneStatus::Down
        } else if self.health.no_node_level > 0 || self.health.failures >= HEALTH_FAILURE_THRESHOLD
        {
            DataPlaneStatus::Failed
        } else if self.proxy_runtime.active_plan_verified {
            DataPlaneStatus::Ok
        } else {
            DataPlaneStatus::Unverified
        };
        let next_subscription_retry = [
            self.subscription_state.subscription_refresh_retry_at,
            self.subscription_state
                .suspect_refresh
                .as_ref()
                .map(|suspect| suspect.retry_at),
        ]
        .into_iter()
        .flatten()
        .min()
        .map(|at| at.saturating_duration_since(now).as_secs());
        let status = DaemonStatus {
            schema_version: crate::view::status_schema_version(),
            daemon_running: true,
            pid: std::process::id(),
            managed: self.managed,
            service: self.service.clone(),
            proxy: self.proxy_runtime.status.clone(),
            uptime_secs: self
                .proxy_runtime
                .started_at
                .map(|started| started.elapsed().as_secs())
                .unwrap_or(0),
            daemon_uptime_secs: self.daemon_started_at.elapsed().as_secs(),
            listen: self.listen_addresses(),
            current_node: self.current_node(),
            version: crate::version::DISPLAY.to_string(),
            data_plane,
            active_plan_verified: self.proxy_runtime.active_plan_verified,
            last_canary_age_secs: self
                .proxy_runtime
                .last_canary_at
                .map(|at| at.elapsed().as_secs()),
            last_good_saved_at: self.last_good.saved_at.clone(),
            last_good_error: self
                .last_good
                .last_error
                .clone()
                .map(crate::text::sanitize_owned),
            last_good_nodes: self.last_good.node_count,
            last_good_subscriptions: self.last_good.source_count,
            restart_attempts: self.proxy_runtime.restart_attempts,
            restart_degraded: self.proxy_runtime.restart_attempts > MAX_RESTART_ATTEMPTS,
            next_restart_in_secs: self
                .proxy_runtime
                .restart_at
                .map(|at| at.saturating_duration_since(now).as_secs()),
            next_subscription_retry_in_secs: next_subscription_retry,
            subscription_suspect: self.subscription_state.suspect_refresh.is_some(),
            emergency_all: self.selection_state.emergency_all,
            last_error: self
                .ui_state
                .last_error
                .clone()
                .map(crate::text::sanitize_owned),
            subscriptions: self
                .subscription_state
                .subscriptions
                .iter()
                .map(|runtime| DaemonSubscriptionStatus {
                    id: runtime.config.id.clone(),
                    name: crate::text::sanitize_owned(runtime.config.name.clone()),
                    enabled: runtime.config.enabled,
                    node_count: runtime.nodes.len(),
                    unsupported_count: runtime.unsupported_count,
                    unsupported_reasons: runtime.unsupported_reasons.clone(),
                    last_updated: runtime.last_updated.clone(),
                    stale: runtime.stale,
                    error: runtime.error.clone().map(crate::text::sanitize_owned),
                    error_kind: runtime.error_kind.map(|kind| kind.as_str().to_string()),
                    fetched_via_proxy: runtime.fetched_via_proxy,
                })
                .collect(),
            pending_subscription_apply: self.subscription_state.pending_refresh_apply.as_ref().map(
                |pending| crate::view::SubscriptionApplyView {
                    added: pending.diff.added,
                    removed: pending.diff.removed,
                    auto_changed: pending.diff.auto_changed,
                },
            ),
        };
        let _ = client.tx.try_send(ServerMsg::Status(Box::new(status)));
    }

    pub fn current_node(&self) -> Option<String> {
        let active = self
            .metrics_state
            .metrics
            .selection
            .selected
            .as_deref()
            .map(|selected| {
                if selected == tags::AUTO {
                    self.metrics_state
                        .metrics
                        .selection
                        .auto_now
                        .clone()
                        .unwrap_or_else(|| tags::AUTO.to_string())
                } else {
                    selected.to_string()
                }
            });
        let fallback = self.selection_state.preferred_node.clone();
        match active.or(fallback) {
            Some(tag) if tag == tags::AUTO => Some(self.text().common_auto.to_string()),
            Some(tag) => Some(self.node_display_name(&tag)),
            None if !self.metrics_state.nodes.is_empty() => {
                Some(self.text().common_auto.to_string())
            }
            None => None,
        }
    }

    pub fn selection_mode_auto(&self) -> bool {
        match self.metrics_state.metrics.selection.selected.as_deref() {
            Some(selected) => selected == tags::AUTO,
            None => self.selection_state.preferred_node.is_none(),
        }
    }

    pub(super) fn node_display_name(&self, tag: &str) -> String {
        if let Some(node) = self.metrics_state.nodes.iter().find(|node| node.tag == tag) {
            return sanitize_display(&node.name);
        }
        if let Some(name) = self.proxy_runtime.topology.name(tag) {
            return format!(
                "{}{}",
                sanitize_display(name),
                self.text().node_removed_suffix
            );
        }
        self.text().node_unknown.to_string()
    }

    pub fn proxy_pid(&self) -> u32 {
        self.proxy_runtime
            .proxy
            .as_ref()
            .map(|proxy| proxy.pid)
            .unwrap_or(0)
    }

    pub fn listen_addresses(&self) -> String {
        let (v4, port, ipv6) = match self.proxy_runtime.proxy.as_ref() {
            Some(proxy) => (proxy.listen_v4.as_str(), proxy.port, proxy.ipv6),
            None => (
                if self.config.allow_lan {
                    "0.0.0.0"
                } else {
                    "127.0.0.1"
                },
                self.config.port,
                self.config.enable_ipv6,
            ),
        };
        format_listen_addresses(v4, port, ipv6)
    }
}
