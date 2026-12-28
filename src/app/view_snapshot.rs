use super::*;
use crate::singbox::binary::is_newer_version;
use crate::text::sanitize_owned;
use crate::view::{BinaryStatus, ConfigView, View};

impl App {
    pub fn view(&self) -> View {
        let toast = self
            .ui_state
            .message
            .clone()
            .filter(|_| {
                self.ui_state
                    .message_at
                    .is_none_or(|at| at.elapsed() < TOAST_TTL)
            })
            .map(sanitize_owned);
        let show_nodes = self.ui_state.page == Page::Nodes;
        let show_delays = matches!(self.ui_state.page, Page::Dashboard | Page::Nodes);
        let show_ips = self.ui_state.page == Page::Dashboard;
        let show_subscriptions = self.ui_state.page == Page::Subscriptions;
        let filtered = if show_nodes {
            self.auto_candidate_tags()
        } else {
            Vec::new()
        };
        let connection_count = self.metrics_state.metrics.total_connections;
        let metrics = MetricsSnapshot {
            upload_total: self.metrics_state.metrics.upload_total,
            download_total: self.metrics_state.metrics.download_total,
            connections: if self.ui_state.page == Page::Connections {
                self.metrics_state.metrics.connections.clone()
            } else {
                Vec::new()
            },
            total_connections: connection_count,
            selection: self.metrics_state.metrics.selection.clone(),
        };
        let lan_password_set = !self.config.lan_password.is_empty();
        let config = ConfigView::from_config(&self.config);
        let binary_status = if !self.binary_state.binary_installed {
            BinaryStatus::NotInstalled
        } else if let (Some(latest), Some(current)) = (
            self.binary_state.latest_binary_version.as_deref(),
            self.binary_state.binary_version.as_deref(),
        ) {
            if is_newer_version(latest, current) {
                BinaryStatus::UpgradeAvailable
            } else {
                BinaryStatus::Installed
            }
        } else {
            BinaryStatus::Installed
        };
        let tab_page = match self.ui_state.page {
            Page::Help => self.ui_state.help_return.unwrap_or(Page::Dashboard),
            _ => self.ui_state.page,
        };
        View {
            config,
            lan_password_set,
            page: self.ui_state.page,
            tab_page,
            dashboard_scroll: self.ui_state.dashboard_scroll,
            status: self.proxy_runtime.status.clone(),
            metrics_stale: self.proxy_runtime.status == ProxyStatus::Running
                && self.proxy_runtime.proxy.is_some()
                && !self.metrics_api_fresh(),
            nodes: if show_nodes {
                self.metrics_state
                    .nodes
                    .iter()
                    .map(|node| crate::view::NodeView {
                        tag: node.tag.clone(),
                        name: sanitize_owned(node.name.clone()),
                        source: sanitize_owned(node.source.clone()),
                        protocol: sanitize_owned(node.protocol.clone()),
                    })
                    .collect()
            } else {
                Vec::new()
            },
            node_count: self.metrics_state.nodes.len(),
            auto_tags: filtered.iter().cloned().collect(),
            subscriptions: if show_subscriptions {
                self.subscription_state
                    .subscriptions
                    .iter()
                    .map(|runtime| crate::view::SubscriptionView {
                        name: sanitize_owned(runtime.config.name.clone()),
                        url: sanitize_owned(crate::subscription::redact_url(&runtime.config.url)),
                        enabled: runtime.config.enabled,
                        node_count: runtime.nodes.len(),
                        unsupported_count: runtime.unsupported_count,
                        last_updated: runtime.last_updated.clone(),
                        userinfo: runtime.userinfo,
                        error: runtime.error.clone().map(sanitize_owned),
                        stale: runtime.stale,
                    })
                    .collect()
            } else {
                Vec::new()
            },
            subscription_count: self.subscription_state.subscriptions.len(),
            subscription_apply_pending: self.subscription_state.pending_refresh_apply.as_ref().map(
                |pending| crate::view::SubscriptionApplyView {
                    added: pending.diff.added,
                    removed: pending.diff.removed,
                    auto_changed: pending.diff.auto_changed,
                },
            ),
            selected: self.ui_state.selected,
            preferred_node: self.selection_state.preferred_node.clone(),
            metrics,
            node_delays: if show_delays {
                self.metrics_state.node_delays.clone()
            } else {
                HashMap::new()
            },
            delay_testing: if show_delays {
                self.metrics_state.delay_testing.clone()
            } else {
                HashSet::new()
            },
            up_speed: self.metrics_state.up_speed,
            down_speed: self.metrics_state.down_speed,
            local_ips: if show_ips {
                self.metrics_state.local_ips.clone()
            } else {
                Vec::new()
            },
            proxy_ips: if show_ips {
                self.metrics_state.proxy_ips.clone()
            } else {
                Vec::new()
            },
            binary_version: self.binary_state.binary_version.clone().map(sanitize_owned),
            binary_verified: self.binary_state.binary_verified,
            binary_status,
            latest_binary_version: self
                .binary_state
                .latest_binary_version
                .clone()
                .map(sanitize_owned),
            previous_binary_available: self.binary_state.previous_binary_available,
            previous_binary_version: self
                .binary_state
                .previous_binary_version
                .clone()
                .map(sanitize_owned),
            setup: {
                let mut setup = if matches!(self.ui_state.overlay, Some(Overlay::Setup { .. })) {
                    self.binary_state.setup.clone()
                } else {
                    SetupState {
                        pending_install: self.binary_state.setup.pending_install.clone(),
                        ..SetupState::default()
                    }
                };
                setup.message = setup.message.map(sanitize_owned);
                for candidate in &mut setup.candidates {
                    candidate.label = sanitize_owned(std::mem::take(&mut candidate.label));
                }
                setup
            },
            overlay: self.ui_state.overlay.clone(),
            subscription_delete: matches!(
                self.ui_state.confirm,
                ConfirmAction::DeleteSubscription(_)
            ),
            log_source: self.ui_state.log_source,
            log_filter: self.ui_state.log_filter,
            log_follow: self.ui_state.log_follow,
            log_timestamp: self.ui_state.log_timestamp,
            logs: if self.ui_state.page == Page::Logs {
                self.log_lines()
            } else {
                Vec::new()
            },
            log_file: self.logger.current_file(),
            last_error: self.ui_state.last_error.clone().map(sanitize_owned),
            toast,
            restart_confirm: self.ui_state.confirm == ConfirmAction::Restart,
            rollback_confirm: self.ui_state.confirm == ConfirmAction::Rollback,
            restart_in_progress: self.proxy_runtime.restart_phase.in_progress(),
            help_scroll: self.ui_state.help_scroll,
            binary_path: self.paths.binary().display().to_string(),
            config_path: self.paths.config_file.display().to_string(),
            inbox_path: self.paths.inbox_dir.display().to_string(),
            uptime_secs: self
                .proxy_runtime
                .started_at
                .map(|started| started.elapsed().as_secs()),
            listen: self.listen_addresses(),
            current_node: self.current_node(),
            selection_mode_auto: self.selection_mode_auto(),
        }
    }
}
