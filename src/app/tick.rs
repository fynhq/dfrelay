use super::*;

impl App {
    pub(super) fn handle_system_resume(&mut self) -> bool {
        let now = jiff::Timestamp::now();
        let jump = now.as_second().abs_diff(self.last_wall_tick.as_second());
        self.last_wall_tick = now;
        if jump < 120 {
            return false;
        }
        self.logger.app(
            LogLevel::Warn,
            format!(
                "system resume or wall-clock jump detected ({jump}s); revalidating runtime state"
            ),
        );
        let now_instant = Instant::now();
        self.metrics_state.last_local_ips = now_instant
            .checked_sub(Duration::from_secs(30))
            .unwrap_or(now_instant);
        self.reset_transient_state_for_network_change();
        true
    }

    pub(super) async fn on_tick(&mut self) -> bool {
        let mut changed = self.handle_system_resume();
        if self
            .ui_state
            .message_at
            .is_some_and(|at| at.elapsed() >= TOAST_TTL)
        {
            self.ui_state.message = None;
            self.ui_state.message_at = None;
            changed = true;
        }
        let mut crashed = None;
        if let Some(proxy) = self.proxy_runtime.proxy.as_mut() {
            match proxy.child.try_wait() {
                Ok(Some(status)) => crashed = Some(status.to_string()),
                Ok(None) => {}
                Err(err) => {
                    self.logger
                        .app(LogLevel::Warn, format!("sing-box wait failed: {err}"));
                    crashed = Some(format!("wait error: {err}"));
                }
            }
        }
        if let Some(status) = crashed {
            self.invalidate_proxy_generations();
            self.proxy_runtime.status = ProxyStatus::Failed;
            self.proxy_runtime.restart_phase = RestartPhase::Idle;
            self.clear_proxy_runtime_terminal();
            self.ui_state.last_error =
                Some(format!("{}: {status}", self.text().msg_singbox_exited));
            self.logger.app(
                LogLevel::Error,
                format!("sing-box exited unexpectedly: {status}"),
            );
            self.schedule_restart();
            changed = true;
        }
        if self.proxy_runtime.proxy.is_some()
            && self
                .proxy_runtime
                .stable_reset_at
                .is_some_and(|at| Instant::now() >= at)
            && self.proxy_stable_for_reset()
        {
            self.proxy_runtime.restart_attempts = 0;
            self.proxy_runtime.stable_reset_at = None;
            self.proxy_runtime.watchdog.on_stable();
        }
        self.maybe_restart_metrics_task();
        let log_generation = self.logger.generation();
        if log_generation != self.last_log_generation {
            self.last_log_generation = log_generation;
            if self.has_viewer() && self.ui_state.page == Page::Logs {
                changed = true;
            }
        }
        if self.has_viewer() && self.ui_state.page == Page::Logs && self.ui_state.log_follow {
            let selected = self.log_count().saturating_sub(1);
            if self.ui_state.selected != selected {
                self.ui_state.selected = selected;
                changed = true;
            }
        }
        let metrics_stale = self.proxy_runtime.status == ProxyStatus::Running
            && self.proxy_runtime.proxy.is_some()
            && !self.metrics_api_fresh();
        if metrics_stale != self.last_metrics_stale {
            self.last_metrics_stale = metrics_stale;
            changed = true;
        }
        if self.metrics_state.last_local_ips.elapsed() >= Duration::from_secs(30) {
            let previous = std::mem::take(&mut self.metrics_state.local_ips);
            let current = netinfo::local_addresses(false);
            let addresses_changed = previous != current;
            self.metrics_state.local_ips = current;
            self.metrics_state.last_local_ips = Instant::now();
            if addresses_changed {
                self.logger.app(
                    LogLevel::Info,
                    "network change detected: local addresses changed; revalidating runtime state",
                );
                self.reset_transient_state_for_network_change();
            }
            changed = true;
        }
        if self.proxy_runtime.proxy.is_some() && !self.metrics_state.proxy_ips_in_flight {
            let interval = if self.metrics_state.proxy_ips.is_empty() {
                Duration::from_secs(self.metrics_state.proxy_ip_backoff_secs)
            } else {
                Duration::from_secs(300)
            };
            if self.metrics_state.last_proxy_ips.elapsed() >= interval {
                self.refresh_proxy_ips();
            }
        }
        if self.check_recovery_timeout(Instant::now()) {
            changed = true;
        }
        self.maybe_probe_health();
        self.maybe_watchdog();
        self.maybe_apply_subscription_changes();
        self.refresh_suspect_subscription_if_due();
        if self.subscription_refresh_due() {
            self.refresh_subscriptions();
            changed = true;
        }
        if self.proxy_runtime.status == ProxyStatus::Failed
            && self.proxy_runtime.proxy.is_none()
            && !self.proxy_runtime.restart_phase.in_progress()
            && !self.setup_busy()
            && self
                .proxy_runtime
                .restart_at
                .is_some_and(|at| Instant::now() >= at)
        {
            self.proxy_runtime.restart_at = None;
            if self.start_proxy_quiet().is_err() {
                self.schedule_restart();
            }
            changed = true;
        }
        if self.selection_state.pending_auto_start || !self.selection_state.pending_start.is_empty()
        {
            self.retry_pending_start();
        }
        if self.has_viewer() {
            // Tick-driven helpers above can mutate toasts, errors, pages and restart state.
            changed = true;
        }
        self.logger.flush_async();
        changed
    }
}
