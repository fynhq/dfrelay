use super::quality::QualityBook;
use super::*;
use crate::singbox::tags;
use std::collections::VecDeque;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum RecoveryPhase {
    Probing,
    Applying {
        target: RecoveryTarget,
        selection_generation: u64,
    },
    AwaitingConfirm {
        target: RecoveryTarget,
        selection_generation: u64,
        proposed_at: Instant,
        deadline: Instant,
    },
}

impl RecoveryPhase {
    fn label(&self) -> &'static str {
        match self {
            Self::Probing => "probing",
            Self::Applying { .. } => "apply",
            Self::AwaitingConfirm { .. } => "confirmation",
        }
    }
}

#[derive(Debug)]
pub(super) struct RecoveryAttempt {
    pub(super) id: u64,
    pub(super) epoch: u64,
    pub(super) generation: u64,
    pub(super) trigger: String,
    pub(super) started_at: Instant,
    pub(super) phase: RecoveryPhase,
}

#[derive(Debug, Default)]
pub(super) struct HealthState {
    pub(super) failures: u32,
    pub(super) recovery_task: Option<JoinHandle<()>>,
    pub(super) recovery_attempt: Option<RecoveryAttempt>,
    pub(super) recovery_seq: u64,
    pub(super) failure_tag: Option<String>,
    pub(super) probe_in_flight: bool,
    pub(super) fast_probe_pending: bool,
    pub(super) generation: u64,
    pub(super) last_probe: Option<Instant>,
    pub(super) last_activity: Option<Instant>,
    pub(super) connection_ids: HashSet<u64>,
    pub(super) last_connections_at: Option<Instant>,
    pub(super) last_proxies_at: Option<Instant>,
    pub(super) last_recovery: Option<Instant>,
    pub(super) pause_until: Option<Instant>,
    pub(super) switch_budget_paused: bool,
    pub(super) no_node_level: u8,
    pub(super) recovery_refresh_pending: bool,
    pub(super) last_recovery_refresh: Option<Instant>,
    pub(super) last_failure_at: Option<Instant>,
    pub(super) last_failure_tag: Option<String>,
    pub(super) quality: QualityBook,
    pub(super) auto_switch_times: VecDeque<Instant>,
    pub(super) last_logged_selection: Option<(bool, Option<String>)>,
    pub(super) pending_switch_reason: Option<(&'static str, Instant)>,
}

fn recovery_target_label(target: &RecoveryTarget) -> String {
    match target {
        RecoveryTarget::Auto => tags::AUTO.to_string(),
        RecoveryTarget::Node(tag) => tag.clone(),
    }
}

impl App {
    pub(super) fn health_target(&self) -> Option<String> {
        let selected = self.metrics_state.metrics.selection.selected.as_deref()?;
        let tag = if selected == tags::AUTO {
            self.metrics_state
                .metrics
                .selection
                .auto_now
                .as_deref()
                .filter(|tag| *tag != tags::AUTO)?
        } else {
            selected
        };
        self.proxy_runtime
            .topology
            .contains(tag)
            .then(|| tag.to_string())
    }

    pub(super) fn metrics_api_fresh(&self) -> bool {
        self.health
            .last_connections_at
            .is_some_and(|at| at.elapsed() <= HEALTH_PROBE_STALE)
            && self
                .health
                .last_proxies_at
                .is_some_and(|at| at.elapsed() <= PROXIES_STALE)
    }

    pub(super) fn maybe_probe_health(&mut self) {
        if self.proxy_runtime.proxy.is_none()
            || self.proxy_runtime.status != ProxyStatus::Running
            || self.health.recovery_attempt.is_some()
            || self.health.recovery_refresh_pending
            || self.health.probe_in_flight
            || self
                .health
                .pause_until
                .is_some_and(|at| at > Instant::now())
        {
            return;
        }
        let now = Instant::now();
        if !self.metrics_api_fresh() {
            return;
        }
        let Some(tag) = self.health_target() else {
            return;
        };
        let active = self
            .health
            .last_activity
            .is_some_and(|at| now.duration_since(at) <= HEALTH_ACTIVE_WINDOW);
        let confirming =
            self.health.failures > 0 && self.health.failure_tag.as_deref() == Some(tag.as_str());
        let interval = if confirming {
            HEALTH_PROBE_INTERVAL
        } else if self.health.fast_probe_pending {
            HEALTH_FAST_PROBE_GAP
        } else if active {
            HEALTH_PROBE_INTERVAL
        } else {
            HEALTH_IDLE_PROBE_INTERVAL
        };
        if self
            .health
            .last_probe
            .is_some_and(|at| now.duration_since(at) < interval)
        {
            return;
        }
        let Some(proxy) = self.proxy_runtime.proxy.as_ref() else {
            return;
        };
        let port = proxy.port;
        let auth = proxy.lan_auth.clone();
        let targets = self.probe_targets();
        let tx = self.events_tx.clone();
        let logger = self.logger.clone();
        let generation = self.health.generation;
        self.health.probe_in_flight = true;
        self.health.fast_probe_pending = false;
        self.health.last_probe = Some(now);
        self.stats.health_probes_total = self.stats.health_probes_total.saturating_add(1);
        self.spawn_guarded(BackgroundTask::HealthProbe, async move {
            let outcome = match catch_panic(probe_proxy_outcome(port, auth, &targets)).await {
                Ok(outcome) => outcome,
                Err(message) => {
                    logger.app(LogLevel::Error, format!("health probe panicked: {message}"));
                    HealthOutcome::Unavailable
                }
            };
            if matches!(outcome, HealthOutcome::Unavailable) {
                logger.app(
                    LogLevel::Debug,
                    format!("health probe unavailable for {tag}: no target produced a result"),
                );
            }
            let _ = tx
                .send(AppEvent::HealthProbe {
                    generation,
                    tag,
                    outcome,
                })
                .await;
        });
    }

    pub(super) fn reset_health_failures(&mut self) {
        self.health.failures = 0;
        self.health.failure_tag = None;
    }

    pub(super) fn clear_health_error(&mut self) {
        if self.ui_state.last_error.as_deref() == Some(self.text().msg_health_no_nodes) {
            self.ui_state.last_error = None;
        }
    }

    pub(super) fn probe_targets(&self) -> Vec<String> {
        crate::config::probe_targets(&self.config.test_url)
    }

    pub(super) fn schedule_no_node_pause(&mut self) {
        let index = (self.health.no_node_level as usize)
            .min(HEALTH_NO_NODE_BACKOFF_SECS.len().saturating_sub(1));
        self.health.pause_until =
            Some(Instant::now() + Duration::from_secs(HEALTH_NO_NODE_BACKOFF_SECS[index]));
        self.health.switch_budget_paused = false;
        self.health.no_node_level = self
            .health
            .no_node_level
            .saturating_add(1)
            .min(HEALTH_NO_NODE_BACKOFF_SECS.len() as u8 - 1);
    }

    fn abort_recovery_attempt(&mut self) {
        self.health.recovery_attempt = None;
        if let Some(task) = self.health.recovery_task.take() {
            task.abort();
        }
    }

    pub(super) fn invalidate_health_tasks(&mut self) {
        self.health.generation = self.health.generation.wrapping_add(1);
        self.abort_recovery_attempt();
        self.health.probe_in_flight = false;
        self.health.fast_probe_pending = false;
        self.health.pause_until = None;
        self.health.switch_budget_paused = false;
        self.health.last_probe = None;
        self.health.no_node_level = 0;
        self.health.recovery_refresh_pending = false;
        self.health.last_failure_at = None;
        self.health.last_failure_tag = None;
        self.reset_health_failures();
        self.health.last_recovery = None;
    }

    pub(super) fn reset_health_state(&mut self) {
        self.invalidate_health_tasks();
        self.health.last_activity = None;
        self.health.connection_ids.clear();
        self.health.last_connections_at = None;
        self.health.last_proxies_at = None;
        self.metrics_state.idle_since = None;
        self.health.last_logged_selection = None;
        self.health.pending_switch_reason = None;
    }

    pub(super) fn reset_transient_state_for_network_change(&mut self) {
        let now = Instant::now();
        self.health.last_probe = None;
        self.health.last_connections_at = None;
        self.health.last_proxies_at = None;
        self.health.fast_probe_pending = true;
        if !self.health.switch_budget_paused {
            self.health.pause_until = None;
        }
        self.health.no_node_level = 0;
        self.metrics_state.last_proxy_ips =
            now.checked_sub(Duration::from_secs(300)).unwrap_or(now);
        if self.proxy_runtime.status == ProxyStatus::Failed {
            self.proxy_runtime.restart_at = Some(now);
        }
        if let Some(suspect) = self.subscription_state.suspect_refresh.as_mut() {
            suspect.retry_at = now;
        }
        let transient_subscription_error = self
            .subscription_state
            .subscriptions
            .iter()
            .filter(|runtime| runtime.config.enabled)
            .any(|runtime| {
                matches!(
                    runtime.error_kind,
                    Some(
                        subscription::SubscriptionErrorKind::Network
                            | subscription::SubscriptionErrorKind::Dns
                            | subscription::SubscriptionErrorKind::RateLimited
                            | subscription::SubscriptionErrorKind::Server
                    )
                )
            });
        if transient_subscription_error {
            self.subscription_state.subscription_refresh_retry_at = None;
            self.subscription_state.subscription_refresh_backoff = SUBSCRIPTION_REFRESH_MIN_BACKOFF;
        }
        self.proxy_runtime.watchdog.arm_grace(now);
    }

    pub(super) fn recovery_candidates(&self, trigger: &str) -> Vec<String> {
        let topology = &self.proxy_runtime.topology;
        let auto_mode =
            self.metrics_state.metrics.selection.selected.as_deref() == Some(tags::AUTO);
        let source: Vec<&Node> = self
            .metrics_state
            .nodes
            .iter()
            .filter(|node| {
                if auto_mode {
                    topology.auto_tags.contains(&node.tag)
                } else {
                    topology.contains(&node.tag)
                }
            })
            .collect();
        let mut ordered: Vec<&Node> = source
            .into_iter()
            .filter(|node| node.tag != trigger)
            .collect();
        ordered.sort_by(|left, right| {
            let left_score = self.health.quality.score(
                &left.tag,
                self.metrics_state.node_delays.get(&left.tag).copied(),
            );
            let right_score = self.health.quality.score(
                &right.tag,
                self.metrics_state.node_delays.get(&right.tag).copied(),
            );
            left_score
                .total_cmp(&right_score)
                .then_with(|| left.name.to_lowercase().cmp(&right.name.to_lowercase()))
                .then_with(|| left.tag.cmp(&right.tag))
        });
        ordered.truncate(MAX_LIST_ROWS);
        ordered.into_iter().map(|node| node.tag.clone()).collect()
    }

    pub(super) fn recovery_found_no_target(&mut self, had_node_failure: bool) {
        if had_node_failure {
            self.on_no_healthy_nodes();
        } else {
            self.stats.recovery_aborted = self.stats.recovery_aborted.saturating_add(1);
            self.logger.app(
                LogLevel::Warn,
                "health failover paused: recovery probes were unavailable",
            );
        }
    }

    pub(super) fn start_recovery(&mut self, trigger: String) {
        if self.health.recovery_attempt.is_some()
            || self.health.recovery_refresh_pending
            || self
                .health
                .pause_until
                .is_some_and(|at| at > Instant::now())
        {
            return;
        }
        if self.proxy_runtime.proxy.is_none() {
            return;
        }
        if !self.switch_budget_available() {
            return;
        }
        let Some(proxy) = self.proxy_runtime.proxy.as_ref() else {
            return;
        };
        let client = proxy.clash_client.clone();
        let targets = self.probe_targets();
        let candidates = self.recovery_candidates(&trigger);
        self.stats.recovery_attempts = self.stats.recovery_attempts.saturating_add(1);
        self.health.last_recovery = Some(Instant::now());
        self.logger.app(
            LogLevel::Warn,
            format!("health failover: {trigger} failed {HEALTH_FAILURE_THRESHOLD} probes"),
        );
        if candidates.is_empty() {
            self.on_no_healthy_nodes();
            return;
        }
        let tx = self.events_tx.clone();
        let logger = self.logger.clone();
        let generation = self.health.generation;
        let epoch = self.proxy_runtime.epoch;
        let auto_mode =
            self.metrics_state.metrics.selection.selected.as_deref() == Some(tags::AUTO);
        self.health.recovery_seq = self.health.recovery_seq.wrapping_add(1);
        let attempt = self.health.recovery_seq;
        self.health.recovery_attempt = Some(RecoveryAttempt {
            id: attempt,
            epoch,
            generation,
            trigger: trigger.clone(),
            started_at: Instant::now(),
            phase: RecoveryPhase::Probing,
        });
        self.notify(self.text().msg_health_recovering);
        let task = self.spawn_guarded_handle(BackgroundTask::Recovery, async move {
            let result = catch_panic(async {
                let started = Instant::now();
                let mut healthy = Vec::new();
                let mut had_node_failure = false;
                for chunk in candidates.chunks(DELAY_TEST_CONCURRENCY) {
                    if started.elapsed() >= RECOVERY_TOTAL_TIMEOUT {
                        logger.app(
                            LogLevel::Warn,
                            "health failover probe deadline reached; using results collected so far",
                        );
                        break;
                    }
                    let mut tasks = JoinSet::new();
                    for tag in chunk.iter().cloned() {
                        let client = client.clone();
                        let targets = targets.clone();
                        tasks.spawn(async move {
                            let outcome = match catch_panic(async {
                                tokio::time::timeout(
                                    RECOVERY_NODE_TIMEOUT,
                                    probe_node_outcome(&client, &tag, &targets),
                                )
                                .await
                                .unwrap_or(HealthOutcome::Unavailable)
                            })
                            .await
                            {
                                Ok(outcome) => outcome,
                                Err(message) => return (tag, None, false, Some(message)),
                            };
                            let (delay, failed) = match outcome {
                                HealthOutcome::Healthy(delay) => (Some(delay), false),
                                HealthOutcome::Failed => (None, true),
                                HealthOutcome::Unavailable => (None, false),
                            };
                            (tag, delay, failed, None)
                        });
                    }
                    while let Some(result) = tasks.join_next().await {
                        match result {
                            Ok((tag, delay, failed, panic_message)) => {
                                if let Some(message) = panic_message {
                                    logger.app(
                                        LogLevel::Error,
                                        format!("health failover node probe panicked: {message}"),
                                    );
                                }
                                had_node_failure |= failed;
                                if let Some(delay) = delay {
                                    healthy.push((tag.clone(), delay));
                                }
                                let _ = tx
                                    .send(AppEvent::NodeDelay {
                                        epoch,
                                        tag,
                                        delay,
                                        failed,
                                        clear_testing: false,
                                    })
                                    .await;
                            }
                            Err(err) => {
                                logger.app(
                                    LogLevel::Error,
                                    format!("health failover probe task failed: {err}"),
                                );
                            }
                        }
                    }
                    if !healthy.is_empty() {
                        break;
                    }
                }
                // A failing runtime urltest member keeps its stale history and tolerates
                // slower candidates; re-testing the trigger lets sing-box drop it and
                // re-evaluate auto before the selector is pointed back at auto.
                let trigger_recovered = if auto_mode {
                    match tokio::time::timeout(
                        RECOVERY_NODE_TIMEOUT,
                        probe_node_outcome(&client, &trigger, &targets),
                    )
                    .await
                    .unwrap_or(HealthOutcome::Unavailable)
                    {
                        HealthOutcome::Healthy(delay) => Some(delay),
                        _ => None,
                    }
                } else {
                    None
                };
                RecoveryProbeData {
                    healthy,
                    had_node_failure,
                    trigger_recovered,
                }
            })
            .await;
            let _ = tx
                .send(AppEvent::RecoveryProbe {
                    attempt,
                    epoch,
                    generation,
                    trigger,
                    result,
                })
                .await;
        });
        self.health.recovery_task = Some(task);
    }

    pub(super) fn set_switch_reason(&mut self, reason: &'static str) {
        self.health.pending_switch_reason = Some((reason, Instant::now()));
    }

    pub(super) fn record_auto_switch(&mut self) {
        self.health.auto_switch_times.push_back(Instant::now());
    }

    fn pause_for_switch_budget(&mut self, now: Instant) {
        self.health.auto_switch_times.clear();
        self.health.pause_until = Some(now + AUTO_SWITCH_PAUSE);
        self.health.switch_budget_paused = true;
        self.logger.app(
            LogLevel::Warn,
            format!(
                "health failover paused: automatic switch budget used ({AUTO_SWITCH_BUDGET} in {}m)",
                AUTO_SWITCH_WINDOW.as_secs() / 60
            ),
        );
        self.notify(self.text().msg_health_budget_paused);
    }

    pub(super) fn switch_budget_available(&mut self) -> bool {
        let now = Instant::now();
        self.health
            .auto_switch_times
            .retain(|at| now.saturating_duration_since(*at) < AUTO_SWITCH_WINDOW);
        if self.health.auto_switch_times.len() < AUTO_SWITCH_BUDGET {
            return true;
        }
        self.pause_for_switch_budget(now);
        false
    }

    pub(super) fn enforce_switch_budget_after_record(&mut self) -> bool {
        let now = Instant::now();
        self.health
            .auto_switch_times
            .retain(|at| now.saturating_duration_since(*at) < AUTO_SWITCH_WINDOW);
        if self.health.auto_switch_times.len() < AUTO_SWITCH_BUDGET {
            return false;
        }
        self.pause_for_switch_budget(now);
        true
    }

    fn selection_state(&self) -> Option<(bool, Option<String>)> {
        let selected = self.metrics_state.metrics.selection.selected.as_ref()?;
        if selected == tags::AUTO {
            Some((true, self.metrics_state.metrics.selection.auto_now.clone()))
        } else {
            Some((false, Some(selected.clone())))
        }
    }

    pub(super) fn observe_selection_change(&mut self, now: Instant) {
        let current = self.selection_state();
        if current == self.health.last_logged_selection {
            return;
        }
        let transition = match (&current, &self.health.last_logged_selection) {
            (Some((auto, Some(tag))), Some((_, Some(previous)))) => {
                Some((*auto, tag.clone(), previous.clone()))
            }
            _ => None,
        };
        if let Some((auto, tag, previous)) = transition {
            self.record_selection_change(now);
            let mode = if auto { "auto" } else { "manual" };
            let reason = match self.health.pending_switch_reason.take() {
                Some((reason, at)) if now.saturating_duration_since(at) <= SWITCH_REASON_TTL => {
                    reason
                }
                _ if auto => "urltest",
                _ => "manual",
            };
            self.logger.app(
                LogLevel::Info,
                format!("selection changed: {previous} -> {tag} (mode={mode}, reason={reason})"),
            );
        } else if let Some((auto, Some(tag))) = &current {
            let mode = if *auto { "auto" } else { "manual" };
            self.logger.app(
                LogLevel::Info,
                format!("selection active: {tag} (mode={mode})"),
            );
        }
        self.health.last_logged_selection = current;
    }

    pub(super) fn record_selection_change(&mut self, now: Instant) {
        self.stats.selection_changes_total = self.stats.selection_changes_total.saturating_add(1);
        self.stats.selection_change_times.push_back(now);
        while self
            .stats
            .selection_change_times
            .front()
            .is_some_and(|at| now.saturating_duration_since(*at) >= SELECTION_STORM_WINDOW)
        {
            self.stats.selection_change_times.pop_front();
        }
        if self.stats.selection_change_times.len() < SELECTION_STORM_THRESHOLD
            || self
                .stats
                .last_storm_warn
                .is_some_and(|at| now.saturating_duration_since(at) < SELECTION_STORM_WARN_COOLDOWN)
        {
            return;
        }
        self.stats.last_storm_warn = Some(now);
        let current = self
            .metrics_state
            .metrics
            .selection
            .selected
            .as_deref()
            .unwrap_or("-");
        self.logger.app(
            LogLevel::Warn,
            format!(
                "selection storm: {} changes in {}m (total {}); health probes={} failed={}; recovery attempts={} selected={} aborted={} no_healthy={}; current={current}",
                self.stats.selection_change_times.len(),
                SELECTION_STORM_WINDOW.as_secs() / 60,
                self.stats.selection_changes_total,
                self.stats.health_probes_total,
                self.stats.health_probe_failures_total,
                self.stats.recovery_attempts,
                self.stats.recovery_selected,
                self.stats.recovery_aborted,
                self.stats.recovery_no_healthy,
            ),
        );
    }

    pub(super) fn on_no_healthy_nodes(&mut self) {
        self.stats.recovery_no_healthy = self.stats.recovery_no_healthy.saturating_add(1);
        self.abort_recovery_attempt();
        self.reset_health_failures();
        self.schedule_no_node_pause();
        let message = self.text().msg_health_no_nodes.to_string();
        self.ui_state.last_error = Some(message.clone());
        self.logger
            .app(LogLevel::Warn, "health failover: no healthy nodes");
        if self.config.enabled_subscriptions().next().is_none() {
            self.notify(self.text().msg_no_enabled_subscriptions);
            return;
        }
        if self
            .health
            .last_recovery_refresh
            .is_some_and(|at| at.elapsed() < HEALTH_REFRESH_COOLDOWN)
        {
            self.notify(message);
            return;
        }
        if self.subscription_state.refreshing_subscriptions {
            self.health.last_recovery_refresh = Some(Instant::now());
            self.health.recovery_refresh_pending = true;
            return;
        }
        self.health.last_recovery_refresh = Some(Instant::now());
        self.health.recovery_refresh_pending = true;
        self.notify(self.text().msg_health_refreshing);
        self.refresh_subscriptions();
    }

    pub(super) fn finish_recovery_refresh(&mut self) {
        self.reset_health_failures();
        let auto_tags = crate::selection::filter_node_tags(
            &self.metrics_state.nodes,
            &self.config.keywords_include,
            &self.config.keywords_exclude,
        );
        let has_new = auto_tags
            .iter()
            .any(|tag| !self.proxy_runtime.topology.auto_tags.contains(tag));
        if !has_new {
            self.ui_state.last_error = Some(self.text().msg_health_no_nodes.to_string());
            self.logger.app(
                LogLevel::Warn,
                "health failover: subscription refresh added no auto candidates",
            );
            self.notify(self.text().msg_health_no_new_nodes);
            return;
        }
        if self.proxy_runtime.proxy.is_some() && self.proxy_runtime.status == ProxyStatus::Running {
            self.selection_state.preferred_node = None;
            self.selection_state.pending_selection = None;
            if self.perform_restart() {
                self.notify(self.text().msg_health_restarting);
            }
        } else {
            self.notify(self.text().msg_health_new_nodes);
        }
    }

    fn record_recovered_trigger(&mut self, tag: &str, delay: u64) {
        self.health.quality.record_success(tag, delay);
        self.metrics_state
            .node_delays
            .insert(tag.to_string(), delay);
        self.reset_health_failures();
        self.clear_health_error();
        self.sort_nodes_if_visible();
    }

    pub(super) fn handle_recovery_probe(
        &mut self,
        attempt: u64,
        epoch: u64,
        generation: u64,
        trigger: String,
        result: Result<RecoveryProbeData, String>,
    ) {
        let Some(current) = self.health.recovery_attempt.as_ref() else {
            return;
        };
        if current.id != attempt
            || current.generation != generation
            || current.trigger != trigger
            || !matches!(current.phase, RecoveryPhase::Probing)
        {
            return;
        }
        if current.epoch != epoch || epoch != self.proxy_runtime.epoch {
            self.abort_recovery_attempt();
            self.stats.recovery_aborted = self.stats.recovery_aborted.saturating_add(1);
            return;
        }
        self.health.recovery_task = None;
        let data = match result {
            Ok(data) => data,
            Err(message) => {
                self.health.recovery_attempt = None;
                self.stats.recovery_aborted = self.stats.recovery_aborted.saturating_add(1);
                self.logger.app(
                    LogLevel::Error,
                    format!("health failover probe failed: {message}"),
                );
                self.notify("health failover aborted");
                return;
            }
        };
        if self.proxy_runtime.status != ProxyStatus::Running || self.proxy_runtime.proxy.is_none() {
            self.health.recovery_attempt = None;
            self.stats.recovery_aborted = self.stats.recovery_aborted.saturating_add(1);
            return;
        }
        if self.health_target().as_deref() != Some(trigger.as_str()) {
            self.stats.recovery_aborted = self.stats.recovery_aborted.saturating_add(1);
            self.health.recovery_attempt = None;
            self.reset_health_failures();
            self.logger.app(
                LogLevel::Info,
                "health failover: selection changed before recovery completed",
            );
            return;
        }
        if let Some(delay) = data.trigger_recovered {
            self.health.recovery_attempt = None;
            self.stats.recovery_aborted = self.stats.recovery_aborted.saturating_add(1);
            self.record_recovered_trigger(&trigger, delay);
            self.logger.app(
                LogLevel::Info,
                format!("health failover: {trigger} recovered during recovery probes ({delay} ms)"),
            );
            return;
        }
        let Some(target) = choose_recovery_target(
            self.metrics_state.metrics.selection.selected.as_deref(),
            &data.healthy,
            &self.health.quality,
        ) else {
            self.health.recovery_attempt = None;
            self.recovery_found_no_target(data.had_node_failure);
            return;
        };
        let Some(proxy) = self.proxy_runtime.proxy.as_ref() else {
            self.health.recovery_attempt = None;
            self.stats.recovery_aborted = self.stats.recovery_aborted.saturating_add(1);
            return;
        };
        let client = proxy.clash_client.clone();
        let tag = match &target {
            RecoveryTarget::Auto => tags::AUTO.to_string(),
            RecoveryTarget::Node(tag) => tag.clone(),
        };
        self.selection_state
            .selection_generation
            .fetch_add(1, Ordering::Relaxed);
        let selection_generation = self
            .selection_state
            .selection_generation
            .load(Ordering::Relaxed);
        if let Some(current) = self.health.recovery_attempt.as_mut() {
            current.phase = RecoveryPhase::Applying {
                target: target.clone(),
                selection_generation,
            };
        }
        let tx = self.events_tx.clone();
        let token = self.selection_state.selection_generation.clone();
        let lock = self.selection_state.selection_lock.clone();
        let put_trigger = trigger.clone();
        let task = self.spawn_guarded_handle(BackgroundTask::Selection, async move {
            let result = match catch_panic(select_with_generation(
                client,
                &tag,
                &token,
                &lock,
                selection_generation,
                0,
            ))
            .await
            {
                Ok(Some(Ok(()))) => Some(Ok(())),
                Ok(Some(Err(err))) => Some(Err(err.to_string())),
                Ok(None) => None,
                Err(message) => Some(Err(message)),
            };
            if let Some(result) = result {
                let _ = tx
                    .send(AppEvent::RecoveryPutDone {
                        attempt,
                        epoch,
                        generation,
                        selection_generation,
                        target,
                        trigger: put_trigger,
                        result,
                    })
                    .await;
            }
        });
        self.health.recovery_task = Some(task);
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn handle_recovery_put_done(
        &mut self,
        attempt: u64,
        epoch: u64,
        generation: u64,
        selection_generation: u64,
        target: RecoveryTarget,
        trigger: String,
        result: Result<(), String>,
    ) {
        let matching = self.health.recovery_attempt.as_ref().is_some_and(|current| {
            current.id == attempt
                && current.epoch == epoch
                && current.generation == generation
                && current.trigger == trigger
                && matches!(
                    &current.phase,
                    RecoveryPhase::Applying {
                        target: current_target,
                        selection_generation: current_generation,
                    } if *current_target == target && *current_generation == selection_generation
                )
        });
        if !matching {
            return;
        }
        self.health.recovery_task = None;
        if epoch != self.proxy_runtime.epoch
            || generation != self.health.generation
            || selection_generation
                != self
                    .selection_state
                    .selection_generation
                    .load(Ordering::Relaxed)
        {
            self.abort_recovery_attempt();
            self.stats.recovery_aborted = self.stats.recovery_aborted.saturating_add(1);
            return;
        }
        match result {
            Ok(()) => {
                if self.proxy_runtime.status != ProxyStatus::Running
                    || self.proxy_runtime.proxy.is_none()
                {
                    self.health.recovery_attempt = None;
                    self.stats.recovery_aborted = self.stats.recovery_aborted.saturating_add(1);
                    return;
                }
                let proposed_at = Instant::now();
                if let Some(current) = self.health.recovery_attempt.as_mut() {
                    current.phase = RecoveryPhase::AwaitingConfirm {
                        target: target.clone(),
                        selection_generation,
                        proposed_at,
                        deadline: proposed_at + RECOVERY_CONFIRM_TIMEOUT,
                    };
                }
                self.request_metrics_refresh();
                self.logger.app(
                    LogLevel::Info,
                    format!(
                        "health failover: {trigger} -> {} accepted; awaiting confirmation",
                        recovery_target_label(&target)
                    ),
                );
                self.spawn_recovery_confirm_probe(
                    attempt,
                    epoch,
                    generation,
                    selection_generation,
                    target.clone(),
                    trigger.clone(),
                );
            }
            Err(message) => {
                self.health.recovery_attempt = None;
                self.stats.recovery_aborted = self.stats.recovery_aborted.saturating_add(1);
                self.logger.app(
                    LogLevel::Warn,
                    format!(
                        "health failover: {trigger} -> {} not applied: {message}",
                        recovery_target_label(&target)
                    ),
                );
                self.notify(format!("health failover failed: {message}"));
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn spawn_recovery_confirm_probe(
        &mut self,
        attempt: u64,
        epoch: u64,
        generation: u64,
        selection_generation: u64,
        target: RecoveryTarget,
        trigger: String,
    ) {
        let Some(proxy) = self.proxy_runtime.proxy.as_ref() else {
            return;
        };
        let port = proxy.port;
        let auth = proxy.lan_auth.clone();
        let targets = self.probe_targets();
        let tx = self.events_tx.clone();
        let task = self.spawn_guarded_handle(BackgroundTask::Recovery, async move {
            for probe_index in 0..RECOVERY_CONFIRM_PROBE_ATTEMPTS {
                let outcome =
                    match catch_panic(probe_proxy_outcome(port, auth.clone(), &targets)).await {
                        Ok(outcome) => outcome,
                        Err(_) => HealthOutcome::Unavailable,
                    };
                let healthy = matches!(outcome, HealthOutcome::Healthy(_));
                let _ = tx
                    .send(AppEvent::RecoveryConfirmProbe {
                        attempt,
                        epoch,
                        generation,
                        selection_generation,
                        target: target.clone(),
                        trigger: trigger.clone(),
                        outcome,
                    })
                    .await;
                if healthy {
                    break;
                }
                if probe_index + 1 < RECOVERY_CONFIRM_PROBE_ATTEMPTS {
                    tokio::time::sleep(RECOVERY_CONFIRM_PROBE_GAP).await;
                }
            }
        });
        self.health.recovery_task = Some(task);
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn handle_recovery_confirm_probe(
        &mut self,
        attempt: u64,
        epoch: u64,
        generation: u64,
        selection_generation: u64,
        target: RecoveryTarget,
        trigger: String,
        outcome: HealthOutcome,
    ) {
        let deadline = match self.health.recovery_attempt.as_ref() {
            Some(current)
                if current.id == attempt
                    && current.epoch == epoch
                    && current.generation == generation
                    && current.trigger == trigger =>
            {
                match &current.phase {
                    RecoveryPhase::AwaitingConfirm {
                        target: current_target,
                        selection_generation: current_generation,
                        proposed_at,
                        deadline,
                        ..
                    } if *current_target == target
                        && *current_generation == selection_generation =>
                    {
                        (*deadline, *proposed_at)
                    }
                    _ => return,
                }
            }
            _ => return,
        };
        let (deadline, proposed_at) = deadline;
        if Instant::now() > deadline {
            return;
        }
        if epoch != self.proxy_runtime.epoch
            || generation != self.health.generation
            || selection_generation
                != self
                    .selection_state
                    .selection_generation
                    .load(Ordering::Relaxed)
        {
            return;
        }
        if self.proxy_runtime.status != ProxyStatus::Running || self.proxy_runtime.proxy.is_none() {
            return;
        }
        let HealthOutcome::Healthy(delay) = outcome else {
            return;
        };
        let proxies_fresh = self
            .health
            .last_proxies_at
            .is_some_and(|sampled_at| sampled_at >= proposed_at);
        let same_auto_node = proxies_fresh
            && matches!(&target, RecoveryTarget::Auto)
            && self.metrics_state.metrics.selection.selected.as_deref() == Some(tags::AUTO)
            && self.metrics_state.metrics.selection.auto_now.as_deref() == Some(trigger.as_str());
        self.health.recovery_task = None;
        if same_auto_node {
            self.health.recovery_attempt = None;
            self.stats.recovery_aborted = self.stats.recovery_aborted.saturating_add(1);
            self.record_recovered_trigger(&trigger, delay);
            self.logger.app(
                LogLevel::Info,
                format!(
                    "health failover: {trigger} recovered while awaiting confirmation ({delay} ms)"
                ),
            );
            return;
        }
        let confirmed_tag = match &target {
            RecoveryTarget::Node(tag) => Some(tag.clone()),
            RecoveryTarget::Auto => {
                if proxies_fresh {
                    self.health_target()
                } else {
                    None
                }
            }
        };
        if let Some(tag) = confirmed_tag {
            self.health.quality.record_success(&tag, delay);
            self.metrics_state.node_delays.insert(tag, delay);
        }
        self.health.recovery_attempt = None;
        self.commit_recovery(target, trigger);
        self.sort_nodes_if_visible();
    }

    pub(super) fn confirm_recovery_from_proxies(
        &mut self,
        sampled_at: Instant,
        selection: &crate::singbox::clash::ProxySelection,
    ) -> bool {
        let (target, trigger, selection_generation, proposed_at, deadline) = {
            let Some(current) = self.health.recovery_attempt.as_ref() else {
                return false;
            };
            if current.epoch != self.proxy_runtime.epoch
                || current.generation != self.health.generation
            {
                return false;
            }
            let RecoveryPhase::AwaitingConfirm {
                target,
                selection_generation,
                proposed_at,
                deadline,
            } = &current.phase
            else {
                return false;
            };
            (
                target.clone(),
                current.trigger.clone(),
                *selection_generation,
                *proposed_at,
                *deadline,
            )
        };
        if self.proxy_runtime.status != ProxyStatus::Running || self.proxy_runtime.proxy.is_none() {
            return false;
        }
        if sampled_at < proposed_at {
            return false;
        }
        if sampled_at > deadline {
            self.abort_recovery_attempt();
            self.stats.recovery_aborted = self.stats.recovery_aborted.saturating_add(1);
            self.logger.app(
                LogLevel::Warn,
                format!(
                    "health failover: {trigger} -> {} was not confirmed within {}s; aborting",
                    recovery_target_label(&target),
                    RECOVERY_CONFIRM_TIMEOUT.as_secs()
                ),
            );
            self.notify("health failover timed out");
            return false;
        }
        if selection_generation
            != self
                .selection_state
                .selection_generation
                .load(Ordering::Relaxed)
        {
            return false;
        }
        if !recovery_target_matches(&target, &trigger, selection, &self.proxy_runtime.topology) {
            return false;
        }
        self.abort_recovery_attempt();
        self.commit_recovery(target, trigger);
        true
    }

    fn commit_recovery(&mut self, target: RecoveryTarget, trigger: String) {
        let (tag, name) = match &target {
            RecoveryTarget::Auto => {
                self.selection_state.preferred_node = None;
                (tags::AUTO.to_string(), String::new())
            }
            RecoveryTarget::Node(tag) => {
                let name = self
                    .metrics_state
                    .nodes
                    .iter()
                    .find(|node| node.tag == *tag)
                    .map(|node| node.name.clone())
                    .unwrap_or_else(|| tag.clone());
                self.selection_state.preferred_node = Some(tag.clone());
                (tag.clone(), name)
            }
        };
        self.selection_state.pending_selection = None;
        self.stats.recovery_selected = self.stats.recovery_selected.saturating_add(1);
        self.set_switch_reason("recovery");
        self.health.failures = 0;
        self.health.failure_tag = None;
        self.health.no_node_level = 0;
        self.health.pause_until = None;
        self.health.switch_budget_paused = false;
        self.clear_health_error();
        self.record_auto_switch();
        self.logger.app(
            LogLevel::Warn,
            format!("health failover: {trigger} -> {tag}"),
        );
        let label = match target {
            RecoveryTarget::Auto => self.text().msg_health_auto.to_string(),
            RecoveryTarget::Node(_) => {
                format!("{}: {name}", self.text().msg_health_switched)
            }
        };
        self.notify(label);
        if self.enforce_switch_budget_after_record() {
            self.logger.app(
                LogLevel::Warn,
                "health failover budget reached; automatic recovery paused",
            );
        }
    }

    pub(super) fn check_recovery_timeout(&mut self, now: Instant) -> bool {
        let (expired, trigger, phase_label, awaiting_confirm) =
            match self.health.recovery_attempt.as_ref() {
                None => return false,
                Some(current) => {
                    let expired = match &current.phase {
                        RecoveryPhase::AwaitingConfirm { deadline, .. } => now >= *deadline,
                        RecoveryPhase::Probing | RecoveryPhase::Applying { .. } => {
                            now >= current.started_at
                                + RECOVERY_TOTAL_TIMEOUT
                                + RECOVERY_ATTEMPT_GRACE
                        }
                    };
                    (
                        expired,
                        current.trigger.clone(),
                        current.phase.label(),
                        matches!(current.phase, RecoveryPhase::AwaitingConfirm { .. }),
                    )
                }
            };
        if !expired {
            return false;
        }
        self.abort_recovery_attempt();
        self.stats.recovery_aborted = self.stats.recovery_aborted.saturating_add(1);
        if awaiting_confirm {
            self.logger.app(
                LogLevel::Warn,
                format!(
                    "health failover: {trigger} selection was not confirmed within {}s; aborting",
                    RECOVERY_CONFIRM_TIMEOUT.as_secs()
                ),
            );
        } else {
            self.logger.app(
                LogLevel::Warn,
                format!("health failover: {trigger} timed out during {phase_label}; aborting"),
            );
        }
        self.notify("health failover timed out");
        true
    }

    pub(super) fn handle_health_probe(
        &mut self,
        generation: u64,
        tag: String,
        outcome: HealthOutcome,
    ) {
        if generation != self.health.generation {
            return;
        }
        self.health.probe_in_flight = false;
        if self.proxy_runtime.status != ProxyStatus::Running {
            self.reset_health_failures();
            return;
        }
        match outcome {
            HealthOutcome::Healthy(delay) => {
                self.health.quality.record_success(&tag, delay);
                self.metrics_state.node_delays.insert(tag.clone(), delay);
                if self.health_target().as_deref() != Some(tag.as_str()) {
                    self.sort_nodes_if_visible();
                    return;
                }
                if !self.proxy_runtime.active_plan_verified {
                    if let Some(plan) = self.proxy_runtime.last_running_plan.clone() {
                        self.proxy_runtime.active_plan_verified = true;
                        self.proxy_runtime.last_canary_at = Some(Instant::now());
                        self.commit_last_good(&plan);
                        self.logger.app(
                            LogLevel::Info,
                            "data-plane canary verified by a live health probe",
                        );
                    }
                }
                let budget_paused = self.health.switch_budget_paused
                    && self
                        .health
                        .pause_until
                        .is_some_and(|at| at > Instant::now());
                let paused = if budget_paused {
                    false
                } else {
                    let paused = self.health.pause_until.take().is_some();
                    if paused {
                        self.health.switch_budget_paused = false;
                    }
                    paused
                };
                let recovered = paused || self.health.no_node_level > 0;
                let had_failures = self.health.failures > 0;
                self.health.no_node_level = 0;
                self.health.failures = 0;
                self.health.failure_tag = None;
                self.clear_health_error();
                if recovered {
                    self.logger.app(
                        LogLevel::Info,
                        format!("health restored: {tag} ({delay} ms)"),
                    );
                } else if had_failures {
                    self.logger.app(
                        LogLevel::Info,
                        format!("health recovered: {tag} ({delay} ms)"),
                    );
                }
                self.sort_nodes_if_visible();
            }
            HealthOutcome::Failed => {
                if self.health_target().as_deref() != Some(tag.as_str()) {
                    self.reset_health_failures();
                    return;
                }
                self.stats.health_probe_failures_total =
                    self.stats.health_probe_failures_total.saturating_add(1);
                self.health.last_failure_at = Some(Instant::now());
                self.health.last_failure_tag = Some(tag.clone());
                if self.health.failure_tag.as_deref() != Some(tag.as_str()) {
                    self.health.failure_tag = Some(tag.clone());
                    self.health.failures = 0;
                }
                self.health.failures += 1;
                self.health.quality.record_failure(&tag);
                if self.health.failures == 1 {
                    self.logger.app(
                        LogLevel::Info,
                        format!("health degraded: {tag} (1/{HEALTH_FAILURE_THRESHOLD})"),
                    );
                }
                if self.health.failures >= HEALTH_FAILURE_THRESHOLD
                    && self.health.recovery_attempt.is_none()
                    && !self.health.recovery_refresh_pending
                    && self
                        .health
                        .last_recovery
                        .is_none_or(|at| at.elapsed() >= HEALTH_RECOVERY_COOLDOWN)
                {
                    self.start_recovery(tag);
                }
            }
            HealthOutcome::Unavailable => {}
        }
    }
}

pub(super) async fn probe_proxy_outcome(
    port: u16,
    auth: Option<(String, String)>,
    targets: &[String],
) -> HealthOutcome {
    // A dead local listener is not a node failure; the proxy watchdog restarts the process.
    match tokio::time::timeout(
        HEALTH_LOCAL_CONNECT_TIMEOUT,
        tokio::net::TcpStream::connect((std::net::Ipv4Addr::LOCALHOST, port)),
    )
    .await
    {
        Ok(Ok(_)) => {}
        _ => return HealthOutcome::Unavailable,
    }
    let mut proxy = match reqwest::Proxy::all(format!("http://127.0.0.1:{port}")) {
        Ok(proxy) => proxy,
        Err(_) => return HealthOutcome::Unavailable,
    };
    if let Some((username, password)) = &auth {
        proxy = proxy.basic_auth(username, password);
    }
    let client = match reqwest::Client::builder()
        .no_proxy()
        .proxy(proxy)
        .timeout(HEALTH_PROBE_TIMEOUT)
        .build()
    {
        Ok(client) => client,
        Err(_) => return HealthOutcome::Unavailable,
    };
    let mut saw_failed = false;
    let mut saw_unavailable = false;
    for target in targets {
        let started = Instant::now();
        match client.get(target).send().await {
            Ok(response) => {
                let outcome = http_probe_outcome(response.status().as_u16(), started.elapsed());
                if outcome == HealthOutcome::Unavailable {
                    saw_unavailable = true;
                    continue;
                }
                return outcome;
            }
            Err(_) => saw_failed = true,
        }
    }
    probe_failure_outcome(saw_failed, saw_unavailable)
}

pub(super) fn http_probe_outcome(status: u16, elapsed: Duration) -> HealthOutcome {
    if status == reqwest::StatusCode::PROXY_AUTHENTICATION_REQUIRED.as_u16() {
        HealthOutcome::Unavailable
    } else {
        HealthOutcome::Healthy(elapsed.as_millis().max(1) as u64)
    }
}

async fn probe_node_outcome(client: &ClashClient, tag: &str, targets: &[String]) -> HealthOutcome {
    let mut saw_failed = false;
    let mut saw_unavailable = false;
    for target in targets {
        match health_outcome(&client.delay(tag, target).await) {
            HealthOutcome::Healthy(delay) => return HealthOutcome::Healthy(delay),
            HealthOutcome::Failed => saw_failed = true,
            HealthOutcome::Unavailable => saw_unavailable = true,
        }
    }
    probe_failure_outcome(saw_failed, saw_unavailable)
}

pub(super) fn probe_failure_outcome(saw_failed: bool, saw_unavailable: bool) -> HealthOutcome {
    if saw_failed && !saw_unavailable {
        HealthOutcome::Failed
    } else {
        HealthOutcome::Unavailable
    }
}
