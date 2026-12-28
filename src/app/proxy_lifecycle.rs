use super::proxy::RuntimeTopology;
use super::*;

impl App {
    pub(super) fn start_proxy(&mut self) -> Result<(), String> {
        self.start_proxy_with_hint(true)
    }

    pub(super) fn start_proxy_quiet(&mut self) -> Result<(), String> {
        self.start_proxy_with_hint(false)
    }

    fn start_proxy_with_hint(&mut self, ui_hint: bool) -> Result<(), String> {
        if matches!(
            self.proxy_runtime.status,
            ProxyStatus::Failed | ProxyStatus::Stopped
        ) && self.auto_candidate_tags().is_empty()
            && self.maybe_enable_emergency_all("proxy recovery")
        {
            self.logger.app(
                LogLevel::Warn,
                "proxy recovery is using the one-shot emergency-all candidate set",
            );
        }
        let plan = self.current_start_plan();
        let fallback = self.safe_fallback_plan(&plan);
        self.start_proxy_with_plan_hint(plan, fallback, ui_hint)
    }

    pub(super) fn promote_latest_cache_after_lkg_failure(&mut self) -> bool {
        if !self.startup_lkg_active {
            return false;
        }
        let latest = merge_nodes(&self.subscription_state.subscriptions);
        if latest.is_empty() {
            return false;
        }
        self.startup_lkg_active = false;
        let current: HashSet<&str> = self
            .metrics_state
            .nodes
            .iter()
            .map(|node| node.tag.as_str())
            .collect();
        if latest.len() == current.len()
            && latest
                .iter()
                .all(|node| current.contains(node.tag.as_str()))
        {
            return false;
        }
        self.recompute_nodes();
        true
    }

    pub(super) fn drop_pending_selection_missing_from_topology(&mut self) {
        let Some(PendingSelection::Node(tag)) = self.selection_state.pending_selection.clone()
        else {
            return;
        };
        if self.proxy_runtime.topology.contains(&tag) {
            return;
        }
        self.selection_state.pending_selection = None;
        if self.selection_state.preferred_node.as_deref() == Some(tag.as_str()) {
            self.selection_state.preferred_node = None;
        }
        self.logger.app(
            LogLevel::Info,
            format!("pending node selection dropped: {tag} is not in the started configuration"),
        );
    }

    pub(super) fn start_proxy_with_plan(
        &mut self,
        plan: StartPlan,
        fallback: Option<StartPlan>,
    ) -> Result<(), String> {
        self.start_proxy_with_plan_hint(plan, fallback, true)
    }

    fn start_proxy_with_plan_hint(
        &mut self,
        plan: StartPlan,
        fallback: Option<StartPlan>,
        ui_hint: bool,
    ) -> Result<(), String> {
        if self.proxy_busy() {
            return Err(self.text().msg_proxy_busy.to_string());
        }
        if self.binary_manager.locate().is_none() {
            if ui_hint {
                self.open_setup_overlay();
            }
            self.ui_state.last_error = Some(self.text().msg_singbox_missing.to_string());
            return Err(self.text().msg_singbox_missing.to_string());
        }
        if plan.nodes.is_empty() {
            self.ui_state.last_error = Some(self.text().no_nodes.to_string());
            if ui_hint {
                self.switch_page(Page::Subscriptions);
            }
            return Err(self.text().no_nodes.to_string());
        }
        let filtered = if plan.emergency_all {
            plan.nodes.iter().map(|node| node.tag.clone()).collect()
        } else {
            crate::selection::filter_node_tags(
                &plan.nodes,
                &plan.config.keywords_include,
                &plan.config.keywords_exclude,
            )
        };
        if filtered.is_empty() {
            self.ui_state.last_error = Some(self.text().no_matching_nodes.to_string());
            return Err(self.text().no_matching_nodes.to_string());
        }
        let mut preferred = plan.preferred.clone();
        if let Some(tag) = preferred.as_deref() {
            if !plan.nodes.iter().any(|node| node.tag == tag) {
                preferred = None;
            }
        }
        self.proxy_runtime.topology = RuntimeTopology::from_plan(&plan.nodes, filtered);
        self.drop_pending_selection_missing_from_topology();
        self.proxy_runtime.status = ProxyStatus::Starting;
        self.proxy_runtime.epoch = self.proxy_runtime.epoch.wrapping_add(1);
        let epoch = self.proxy_runtime.epoch;
        self.proxy_runtime.restart_fallback_plan = fallback;
        let paths = self.paths.clone();
        let config = plan.config.clone();
        let nodes = plan.nodes.clone();
        let logger = self.logger.clone();
        let tx = self.events_tx.clone();
        let start_plan = plan.clone();
        let task = self.spawn_guarded_handle(BackgroundTask::ProxyStart, async move {
            let result = match catch_panic(supervisor::start(
                &paths,
                &config,
                &nodes,
                &logger,
                preferred.as_deref(),
            ))
            .await
            {
                Ok(result) => result.map_err(|err| err.to_string()),
                Err(message) => Err(message),
            };
            let _ = tx
                .send(AppEvent::ProxyStarted {
                    epoch,
                    plan: Box::new(start_plan),
                    result,
                })
                .await;
        });
        if let Some(previous) = self.proxy_runtime.start_task.replace(task) {
            previous.abort();
        }
        Ok(())
    }

    pub(super) fn restart_base_delay(attempt: u32) -> u64 {
        if (attempt as usize) < RESTART_DELAYS.len() {
            RESTART_DELAYS[attempt as usize]
        } else {
            let index = (attempt as usize)
                .saturating_sub(RESTART_DELAYS.len())
                .min(DEGRADED_RESTART_DELAYS.len() - 1);
            DEGRADED_RESTART_DELAYS[index]
        }
    }

    pub(super) fn restart_jitter(base: u64) -> u64 {
        if base < 30 {
            return 0;
        }
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|duration| duration.subsec_nanos() as u64)
            .unwrap_or(0);
        nanos % (base / 10 + 1)
    }

    pub(super) fn schedule_restart(&mut self) {
        let attempt = self.proxy_runtime.restart_attempts;
        let base = Self::restart_base_delay(attempt);
        let delay = base.saturating_add(Self::restart_jitter(base));
        self.proxy_runtime.restart_attempts = attempt.saturating_add(1);
        self.proxy_runtime.restart_at = Some(Instant::now() + Duration::from_secs(delay));
        let degraded = attempt >= MAX_RESTART_ATTEMPTS;
        if attempt == MAX_RESTART_ATTEMPTS {
            self.notify(self.text().msg_restart_degraded);
        } else {
            self.notify(format!(
                "{}: {delay}s (#{})",
                self.text().msg_restart_scheduled,
                self.proxy_runtime.restart_attempts
            ));
        }
        self.logger.app(
            if degraded {
                LogLevel::Error
            } else {
                LogLevel::Warn
            },
            format!(
                "restart scheduled in {delay}s (attempt {}; {} mode)",
                self.proxy_runtime.restart_attempts,
                if degraded { "degraded" } else { "fast" }
            ),
        );
    }

    pub(super) fn retry_proxy_soon(&mut self) {
        if self.proxy_runtime.status != ProxyStatus::Failed
            || self.proxy_runtime.proxy.is_some()
            || self.proxy_runtime.restart_phase.in_progress()
        {
            return;
        }
        self.proxy_runtime.restart_attempts = 0;
        self.proxy_runtime.restart_at = Some(Instant::now());
        self.logger.app(
            LogLevel::Info,
            "proxy retry accelerated after a configuration or subscription change",
        );
    }

    pub(super) fn invalidate_proxy_generations(&mut self) -> u64 {
        self.selection_state
            .selection_generation
            .fetch_add(1, Ordering::Relaxed);
        self.proxy_runtime.epoch = self.proxy_runtime.epoch.wrapping_add(1);
        self.proxy_runtime.epoch
    }

    pub(super) fn stop_proxy(&mut self) {
        self.stop_proxy_inner(None);
    }

    pub(super) fn stop_proxy_with_plan(&mut self, plan: StartPlan) {
        self.stop_proxy_inner(Some(plan));
    }

    pub(super) fn clear_proxy_terminal_state(&mut self) {
        self.abort_metrics_tasks();
        self.proxy_runtime.active_plan_verified = false;
        self.proxy_runtime.last_canary_at = None;
        self.selection_state.pending_auto_start = false;
        self.proxy_runtime.topology.clear();
        self.proxy_runtime.started_at = None;
        self.proxy_runtime.stable_reset_at = None;
        self.proxy_runtime.restart_fallback_plan = None;
        self.proxy_runtime.watchdog.reset_timers();
        self.reset_metrics();
    }

    pub(super) fn clear_proxy_runtime_terminal(&mut self) {
        self.proxy_runtime.proxy = None;
        self.clear_proxy_terminal_state();
    }

    pub(super) fn stop_proxy_inner(&mut self, restart_plan: Option<StartPlan>) {
        self.abort_metrics_tasks();
        self.proxy_runtime.restart_at = None;
        self.proxy_runtime.restart_attempts = 0;
        self.proxy_runtime.stable_reset_at = None;
        self.proxy_runtime.watchdog.reset_timers();
        self.reset_metrics();
        let epoch = self.invalidate_proxy_generations();
        self.proxy_runtime.restart_phase = match restart_plan {
            Some(plan) => RestartPhase::Stopping {
                plan: Box::new(plan),
            },
            None => RestartPhase::Idle,
        };
        if let Some(mut proxy) = self.proxy_runtime.proxy.take() {
            self.proxy_runtime.status = ProxyStatus::Stopping;
            let logger = self.logger.clone();
            let tx = self.events_tx.clone();
            let task = self.spawn_guarded_handle(BackgroundTask::ProxyStop, async move {
                let status = match catch_panic(supervisor::stop(&mut proxy, &logger)).await {
                    Ok(status) => status,
                    Err(message) => {
                        logger.app(
                            LogLevel::Error,
                            format!("proxy stop task panicked: {message}"),
                        );
                        supervisor::StopOutcome::Unconfirmed
                    }
                };
                let outcome = match status {
                    supervisor::StopOutcome::Confirmed => ProxyStopOutcome::Stopped,
                    supervisor::StopOutcome::Unconfirmed => {
                        ProxyStopOutcome::Unconfirmed(Box::new(proxy))
                    }
                };
                let _ = tx.send(AppEvent::ProxyStopDone { epoch, outcome }).await;
            });
            if let Some(previous) = self.proxy_runtime.stop_task.replace(task) {
                previous.abort();
            }
        } else {
            self.proxy_runtime.status = ProxyStatus::Stopped;
        }
    }

    pub(super) fn handle_proxy_started(
        &mut self,
        epoch: u64,
        plan: Box<StartPlan>,
        result: Result<RunningProxy, String>,
    ) {
        if epoch != self.proxy_runtime.epoch {
            return;
        }
        self.proxy_runtime.start_task = None;
        match result {
            Ok(proxy) => {
                let clash_client = proxy.clash_client.clone();
                let ipv6 = proxy.ipv6;
                let egress_verified = proxy.egress_verified;
                self.startup_lkg_active = false;
                self.proxy_runtime.proxy = Some(proxy);
                self.proxy_runtime.status = ProxyStatus::Running;
                self.proxy_runtime.restart_phase = RestartPhase::Idle;
                self.selection_state.pending_auto_start = false;
                self.proxy_runtime.started_at = Some(Instant::now());
                self.proxy_runtime.restart_at = None;
                self.proxy_runtime.stable_reset_at = Some(Instant::now() + Duration::from_secs(60));
                self.proxy_runtime.active_plan_verified = egress_verified;
                self.proxy_runtime.last_canary_at = egress_verified.then(Instant::now);
                if egress_verified {
                    self.commit_last_good(&plan);
                }
                self.proxy_runtime.last_running_plan = Some(*plan);
                self.proxy_runtime.restart_fallback_plan = None;
                self.metrics_state.last_totals = None;
                self.metrics_state.up_speed = 0.0;
                self.metrics_state.down_speed = 0.0;
                self.ui_state.last_error = None;
                self.reset_health_state();
                self.proxy_runtime.watchdog.on_started(Instant::now());
                self.metrics_state.proxy_ip_backoff_secs = 5;
                self.metrics_state.proxy_ip_failures = 0;
                self.start_metrics(epoch, clash_client);
                self.apply_pending_selection();
                self.reconcile_subscription_apply_after_start();
                self.refresh_proxy_ips();
                if self.ui_state.page == Page::Nodes {
                    self.maybe_test_node_delays(false);
                }
                let message = if self.config.enable_ipv6 && !ipv6 {
                    format!(
                        "{} · {}",
                        self.text().msg_singbox_started,
                        self.text().msg_ipv6_fallback
                    )
                } else {
                    self.text().msg_singbox_started.to_string()
                };
                self.notify(message);
                self.ack_pending_start(true, "proxy started");
                self.logger.app(
                    LogLevel::Info,
                    format!("sing-box running (pid {})", self.proxy_pid()),
                );
            }
            Err(err) => {
                self.logger
                    .app(LogLevel::Error, format!("sing-box start failed: {err}"));
                let fallback = self.proxy_runtime.restart_fallback_plan.take();
                if let Some(fallback) = fallback.filter(|fallback| fallback != plan.as_ref()) {
                    if self.subscription_state.pending_refresh_apply.is_some() {
                        self.subscription_state.apply_retry_at =
                            Some(Instant::now() + SUBSCRIPTION_APPLY_FAILURE_COOLDOWN);
                    }
                    self.proxy_runtime.status = ProxyStatus::Failed;
                    self.proxy_runtime.restart_phase = RestartPhase::Starting;
                    self.logger.app(
                        LogLevel::Warn,
                        "new configuration failed to start; restoring the previous node set with current settings",
                    );
                    match self.start_proxy_with_plan(fallback, None) {
                        Ok(()) => return,
                        Err(fallback_err) => {
                            self.logger.app(
                                LogLevel::Error,
                                format!("previous runtime plan also failed: {fallback_err}"),
                            );
                        }
                    }
                }
                if self.promote_latest_cache_after_lkg_failure() {
                    self.logger.app(
                        LogLevel::Warn,
                        "last-known-good failed to start; retrying with the latest fetched nodes",
                    );
                }
                self.proxy_runtime.status = ProxyStatus::Failed;
                self.proxy_runtime.restart_phase = RestartPhase::Idle;
                self.ui_state.last_error = Some(err);
                self.clear_proxy_runtime_terminal();
                let detail = self.ui_state.last_error.clone().unwrap_or_default();
                self.ack_pending_start(false, format!("proxy start failed: {detail}"));
                self.schedule_restart();
            }
        }
    }

    pub(super) fn handle_proxy_stopped(&mut self, epoch: u64, outcome: ProxyStopOutcome) {
        if epoch != self.proxy_runtime.epoch {
            if let ProxyStopOutcome::Unconfirmed(proxy) = outcome {
                self.logger.app(
                    LogLevel::Warn,
                    format!(
                        "discarding unconfirmed stop result for stale epoch (pid {})",
                        proxy.pid
                    ),
                );
            }
            return;
        }
        self.proxy_runtime.stop_task = None;
        match outcome {
            ProxyStopOutcome::Unconfirmed(proxy) => {
                self.clear_proxy_terminal_state();
                self.proxy_runtime.proxy = Some(*proxy);
                self.proxy_runtime.status = ProxyStatus::Failed;
                self.proxy_runtime.restart_phase = RestartPhase::Idle;
                if self.ui_state.confirm == ConfirmAction::Restart {
                    self.ui_state.confirm = ConfirmAction::None;
                }
                self.ui_state.last_error = Some("sing-box stop unconfirmed".to_string());
                self.logger.app(
                    LogLevel::Error,
                    "sing-box stop unconfirmed; retaining process supervision and skipping restart",
                );
                self.notify("sing-box stop unconfirmed");
            }
            ProxyStopOutcome::Stopped => self.finish_proxy_stopped(),
        }
    }

    fn finish_proxy_stopped(&mut self) {
        self.proxy_runtime.status = ProxyStatus::Stopped;
        self.proxy_runtime.restart_attempts = 0;
        self.proxy_runtime.restart_at = None;
        if self.ui_state.confirm == ConfirmAction::Restart {
            self.ui_state.confirm = ConfirmAction::None;
        }
        self.clear_proxy_runtime_terminal();
        let restart_plan = match std::mem::take(&mut self.proxy_runtime.restart_phase) {
            RestartPhase::Stopping { plan } => Some(*plan),
            _ => None,
        };
        if restart_plan.is_some() {
            self.proxy_runtime.restart_phase = RestartPhase::Starting;
        }
        if let Some(plan) = restart_plan {
            let fallback = self.safe_fallback_plan(&plan);
            if let Err(err) = self.start_proxy_with_plan(plan, fallback.clone()) {
                self.logger.app(
                    LogLevel::Error,
                    format!("restart plan failed validation: {err}"),
                );
                if let Some(fallback) = fallback {
                    if self.start_proxy_with_plan(fallback, None).is_ok() {
                        return;
                    }
                }
                self.proxy_runtime.restart_phase = RestartPhase::Idle;
                self.ui_state.last_error = Some(err);
                self.schedule_restart();
            }
        }
    }
}
