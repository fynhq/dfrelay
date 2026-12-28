use super::*;
use crate::subscription::FetchOptions;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct SuspectSource {
    pub(crate) id: String,
    pub(crate) name: String,
}

#[derive(Debug, Clone)]
pub(crate) struct SuspectRefresh {
    pub(crate) retry_at: Instant,
    pub(crate) sources: Vec<SuspectSource>,
}

fn suspect_names(sources: &[SuspectSource]) -> String {
    sources
        .iter()
        .map(|source| source.name.as_str())
        .collect::<Vec<_>>()
        .join(", ")
}

#[derive(Debug, Default)]
pub(crate) struct SubscriptionState {
    pub(crate) subscriptions: Vec<SubscriptionRuntime>,
    pub(crate) refreshing_subscriptions: bool,
    pub(crate) subscription_seq: u64,
    pub(crate) subscription_refresh_seq: HashMap<String, u64>,
    pub(crate) last_subscription_refresh: Option<Instant>,
    pub(crate) last_subscription_refresh_wall: Option<jiff::Timestamp>,
    pub(crate) subscription_refresh_retry_at: Option<Instant>,
    pub(crate) subscription_refresh_backoff: Duration,
    pub(crate) pending_restart_subscription: Option<String>,
    pub(crate) pending_refresh_apply: Option<PendingRefreshApply>,
    pub(crate) apply_retry_at: Option<Instant>,
    pub(crate) suspect_refresh: Option<SuspectRefresh>,
}

#[derive(Debug, Clone)]
pub(crate) struct PendingRefreshApply {
    pub(crate) diff: SubscriptionDiff,
    pub(crate) since: Instant,
    pub(crate) wait_logged: bool,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct SubscriptionDiff {
    pub(crate) added: usize,
    pub(crate) removed: usize,
    pub(crate) auto_changed: bool,
}

impl SubscriptionDiff {
    pub(crate) fn needs_rebuild(self) -> bool {
        self.added > 0 || self.removed > 0 || self.auto_changed
    }

    pub(crate) fn detail(self) -> String {
        let auto = if self.auto_changed {
            ", auto-candidates changed"
        } else {
            ""
        };
        format!("+{} -{}{auto}", self.added, self.removed)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum SubscriptionApplyReason {
    Idle,
    HealthDegraded,
    MaxDefer,
}

impl SubscriptionApplyReason {
    fn label(self) -> &'static str {
        match self {
            Self::Idle => "idle",
            Self::HealthDegraded => "health-degraded",
            Self::MaxDefer => "max-defer",
        }
    }
}

pub(super) fn subscription_apply_reason(
    idle: bool,
    degraded: bool,
    pending_for: Duration,
) -> Option<SubscriptionApplyReason> {
    if idle {
        Some(SubscriptionApplyReason::Idle)
    } else if degraded {
        Some(SubscriptionApplyReason::HealthDegraded)
    } else if pending_for >= REFRESH_APPLY_MAX_DEFER {
        Some(SubscriptionApplyReason::MaxDefer)
    } else {
        None
    }
}

impl App {
    fn subscription_fetch_options(&self) -> FetchOptions {
        let proxy_fallback = if self.proxy_runtime.status == ProxyStatus::Running
            && self.proxy_runtime.active_plan_verified
        {
            self.proxy_runtime
                .proxy
                .as_ref()
                .map(|proxy| subscription::ProxyFallback {
                    port: proxy.port,
                    auth: proxy.lan_auth.clone(),
                })
        } else {
            None
        };
        FetchOptions {
            proxy_fallback,
            ..FetchOptions::default()
        }
    }

    fn subscription_guard_bypassed(&self) -> bool {
        self.proxy_runtime.status == ProxyStatus::Running
            && (self.health.no_node_level > 0 || self.health.failures >= HEALTH_FAILURE_THRESHOLD)
    }

    fn suspicious_subscription_sources(
        &self,
        candidate: &[SubscriptionRuntime],
    ) -> Vec<SuspectSource> {
        if self.subscription_guard_bypassed() {
            return Vec::new();
        }
        let previous: HashMap<&str, &SubscriptionRuntime> = self
            .subscription_state
            .subscriptions
            .iter()
            .filter(|runtime| runtime.config.enabled && !runtime.nodes.is_empty())
            .map(|runtime| (runtime.config.id.as_str(), runtime))
            .collect();
        let mut suspicious = Vec::new();
        for runtime in candidate
            .iter()
            .filter(|runtime| runtime.config.enabled && runtime.error.is_none())
        {
            let Some(old) = previous.get(runtime.config.id.as_str()) else {
                continue;
            };
            let old_nodes = old.nodes.len();
            let new_nodes = runtime.nodes.len();
            if old_nodes >= 2 && new_nodes < 2 {
                suspicious.push(SuspectSource {
                    id: runtime.config.id.clone(),
                    name: runtime.config.name.clone(),
                });
                continue;
            }
            if old_nodes >= SUSPECT_SHRINK_DIVISOR
                && new_nodes.saturating_mul(SUSPECT_SHRINK_DIVISOR) <= old_nodes
            {
                suspicious.push(SuspectSource {
                    id: runtime.config.id.clone(),
                    name: runtime.config.name.clone(),
                });
                continue;
            }
            let old_auto = crate::selection::filter_node_tags(
                &old.nodes,
                &self.config.keywords_include,
                &self.config.keywords_exclude,
            )
            .len();
            let new_auto = crate::selection::filter_node_tags(
                &runtime.nodes,
                &self.config.keywords_include,
                &self.config.keywords_exclude,
            )
            .len();
            if old_auto >= 2 && new_auto < 2 {
                suspicious.push(SuspectSource {
                    id: runtime.config.id.clone(),
                    name: runtime.config.name.clone(),
                });
                continue;
            }
            let new_total = new_nodes.saturating_add(runtime.unsupported_count);
            let old_total = old_nodes.saturating_add(old.unsupported_count);
            if new_total > 0
                && runtime.unsupported_count.saturating_mul(100)
                    >= new_total.saturating_mul(SUSPECT_UNSUPPORTED_PERCENT)
                && (old_total == 0
                    || old.unsupported_count.saturating_mul(100) < old_total.saturating_mul(25))
            {
                suspicious.push(SuspectSource {
                    id: runtime.config.id.clone(),
                    name: runtime.config.name.clone(),
                });
            }
        }
        suspicious
    }

    pub(super) fn handle_suspicious_subscription_result(
        &mut self,
        candidate: &[SubscriptionRuntime],
        full_batch: bool,
    ) -> bool {
        if self.subscription_state.suspect_refresh.is_some() && !full_batch {
            self.logger.app(
                LogLevel::Info,
                "partial subscription refresh deferred until the pending full recheck",
            );
            return true;
        }
        let suspicious = self.suspicious_subscription_sources(candidate);
        if suspicious.is_empty() {
            if self.subscription_state.suspect_refresh.take().is_some() {
                self.logger.app(
                    LogLevel::Info,
                    "subscription suspect guard cleared; the new result is within expected bounds",
                );
            }
            return false;
        }
        if let Some(previous) = self.subscription_state.suspect_refresh.as_ref() {
            let mut previous_ids: Vec<&str> = previous
                .sources
                .iter()
                .map(|source| source.id.as_str())
                .collect();
            let mut current_ids: Vec<&str> =
                suspicious.iter().map(|source| source.id.as_str()).collect();
            previous_ids.sort_unstable();
            current_ids.sort_unstable();
            if previous_ids != current_ids {
                self.logger.app(
                    LogLevel::Warn,
                    format!(
                        "subscription suspect sources changed; restarting confirmation for {}",
                        suspect_names(&suspicious)
                    ),
                );
                self.subscription_state.suspect_refresh = Some(SuspectRefresh {
                    retry_at: Instant::now() + SUSPECT_REFRESH_DELAY,
                    sources: suspicious,
                });
                self.notify(self.text().msg_subscription_suspect);
                return true;
            }
            self.subscription_state.suspect_refresh = None;
            self.logger.app(
                LogLevel::Warn,
                format!(
                    "subscription suspect change confirmed on the second fetch: {}",
                    suspect_names(&suspicious)
                ),
            );
            self.notify(self.text().msg_subscription_suspect_confirmed);
            return false;
        }
        self.subscription_state.suspect_refresh = Some(SuspectRefresh {
            retry_at: Instant::now() + SUSPECT_REFRESH_DELAY,
            sources: suspicious.clone(),
        });
        self.logger.app(
            LogLevel::Warn,
            format!(
                "subscription node-set anomaly held for confirmation: {}; keeping the previous nodes",
                suspect_names(&suspicious)
            ),
        );
        self.notify(self.text().msg_subscription_suspect);
        true
    }

    pub(super) fn refresh_suspect_subscription_if_due(&mut self) {
        if self.config.enabled_subscriptions().next().is_none() {
            self.subscription_state.suspect_refresh = None;
            return;
        }
        let Some(suspect) = self.subscription_state.suspect_refresh.as_ref() else {
            return;
        };
        if Instant::now() < suspect.retry_at || self.subscription_state.refreshing_subscriptions {
            return;
        }
        if self
            .subscription_state
            .subscription_refresh_retry_at
            .is_some_and(|at| at > Instant::now())
        {
            return;
        }
        self.logger.app(
            LogLevel::Info,
            format!(
                "rechecking suspicious subscription result: {}",
                suspect_names(&suspect.sources)
            ),
        );
        self.refresh_subscriptions();
    }

    pub(super) fn refresh_subscriptions(&mut self) {
        if self.subscription_state.refreshing_subscriptions {
            return;
        }
        let configs: Vec<SubscriptionConfig> =
            self.config.enabled_subscriptions().cloned().collect();
        if configs.is_empty() {
            self.ui_state.last_error = Some(self.text().msg_no_enabled_subscriptions.to_string());
            return;
        }
        self.subscription_state.refreshing_subscriptions = true;
        let seq = self.next_subscription_seq();
        for config in &configs {
            self.subscription_state
                .subscription_refresh_seq
                .insert(config.id.clone(), seq);
        }
        let previous = self.subscription_state.subscriptions.clone();
        let options = self.subscription_fetch_options();
        let tx = self.events_tx.clone();
        let logger = self.logger.clone();
        self.spawn_guarded(BackgroundTask::SubscriptionRefresh, async move {
            logger.app(
                LogLevel::Info,
                format!("refreshing {} subscriptions", configs.len()),
            );
            let result =
                catch_panic(subscription::refresh_all(&configs, &options, &previous)).await;
            let _ = tx.send(AppEvent::Subscriptions { seq, result }).await;
        });
    }

    pub(super) fn subscription_refresh_due(&self) -> bool {
        if self.subscription_state.refreshing_subscriptions
            || self.subscription_state.suspect_refresh.is_some()
            || self.config.subscription_refresh_hours == 0
            || self.config.enabled_subscriptions().next().is_none()
        {
            return false;
        }
        let now = Instant::now();
        if let Some(retry_at) = self.subscription_state.subscription_refresh_retry_at {
            return now >= retry_at;
        }
        let interval =
            Duration::from_secs(self.config.subscription_refresh_hours.saturating_mul(3600));
        let monotonic_due = self
            .subscription_state
            .last_subscription_refresh
            .is_none_or(|last| last.elapsed() >= interval);
        let wall_due = self
            .subscription_state
            .last_subscription_refresh_wall
            .is_some_and(|last| {
                jiff::Timestamp::now()
                    .as_second()
                    .saturating_sub(last.as_second())
                    >= interval.as_secs() as i64
            });
        monotonic_due || wall_due
    }

    pub(super) fn subscription_refresh_succeeded(&mut self) {
        self.subscription_state.last_subscription_refresh = Some(Instant::now());
        self.subscription_state.last_subscription_refresh_wall = Some(jiff::Timestamp::now());
        self.subscription_state.subscription_refresh_retry_at = None;
        self.subscription_state.subscription_refresh_backoff = SUBSCRIPTION_REFRESH_MIN_BACKOFF;
    }

    pub(super) fn clear_refresh_retry_if_healthy(&mut self) {
        let has_errors = self
            .subscription_state
            .subscriptions
            .iter()
            .any(|runtime| runtime.config.enabled && runtime.error.is_some());
        if !has_errors {
            self.subscription_state.subscription_refresh_retry_at = None;
            self.subscription_state.subscription_refresh_backoff = SUBSCRIPTION_REFRESH_MIN_BACKOFF;
        }
    }

    pub(super) fn schedule_subscription_retry(&mut self) {
        let mut delay = self.subscription_state.subscription_refresh_backoff;
        let mut retry_after = None;
        for runtime in self
            .subscription_state
            .subscriptions
            .iter()
            .filter(|runtime| runtime.config.enabled && runtime.error.is_some())
        {
            if let Some(seconds) = runtime.retry_after_secs {
                retry_after =
                    Some(retry_after.map_or(seconds, |current: u64| current.max(seconds)));
            }
            match runtime.error_kind {
                Some(
                    subscription::SubscriptionErrorKind::Auth
                    | subscription::SubscriptionErrorKind::NotFound,
                ) => delay = delay.max(Duration::from_secs(60 * 60)),
                Some(subscription::SubscriptionErrorKind::RateLimited) => {
                    delay = delay.max(Duration::from_secs(5 * 60));
                }
                Some(subscription::SubscriptionErrorKind::Server) => {
                    delay = delay.max(Duration::from_secs(5 * 60));
                }
                _ => {}
            }
        }
        if let Some(seconds) = retry_after {
            delay = delay.max(Duration::from_secs(seconds));
        } else {
            delay = delay.min(SUBSCRIPTION_REFRESH_MAX_BACKOFF);
        }
        self.subscription_state.subscription_refresh_retry_at = Some(Instant::now() + delay);
        self.subscription_state.subscription_refresh_backoff =
            (self.subscription_state.subscription_refresh_backoff * 2)
                .min(SUBSCRIPTION_REFRESH_MAX_BACKOFF);
    }

    pub(super) fn subscription_tag_diff(&self) -> SubscriptionDiff {
        if self.proxy_runtime.topology.is_empty() {
            return SubscriptionDiff::default();
        }
        let latest_nodes = merge_nodes(&self.subscription_state.subscriptions);
        let next: HashSet<&str> = latest_nodes.iter().map(|node| node.tag.as_str()).collect();
        let live: HashSet<&str> = self
            .proxy_runtime
            .topology
            .tags
            .iter()
            .map(String::as_str)
            .collect();
        let auto_now: HashSet<String> = self
            .auto_candidate_tags_for(&latest_nodes)
            .into_iter()
            .collect();
        SubscriptionDiff {
            added: next.difference(&live).count(),
            removed: live.difference(&next).count(),
            auto_changed: self.proxy_runtime.topology.auto_tags != auto_now,
        }
    }

    pub(super) fn note_subscription_apply(&mut self) {
        if self.proxy_runtime.topology.is_empty() {
            self.subscription_state.pending_refresh_apply = None;
            return;
        }
        let diff = self.subscription_tag_diff();
        if !diff.needs_rebuild() {
            if self
                .subscription_state
                .pending_refresh_apply
                .take()
                .is_some()
            {
                self.logger
                    .app(LogLevel::Info, "subscription apply pending cleared");
            }
            return;
        }
        match self.subscription_state.pending_refresh_apply.as_mut() {
            Some(pending) => {
                pending.diff = diff;
            }
            None => {
                self.subscription_state.pending_refresh_apply = Some(PendingRefreshApply {
                    diff,
                    since: Instant::now(),
                    wait_logged: false,
                });
                self.logger.app(
                    LogLevel::Info,
                    format!("subscription apply pending: {}", diff.detail()),
                );
            }
        }
    }

    pub(super) fn maybe_apply_subscription_changes(&mut self) {
        if self
            .subscription_state
            .apply_retry_at
            .is_some_and(|at| at > Instant::now())
        {
            return;
        }
        self.subscription_state.apply_retry_at = None;
        let Some(pending) = self.subscription_state.pending_refresh_apply.as_ref() else {
            return;
        };
        let (diff, since, wait_logged) = (pending.diff, pending.since, pending.wait_logged);
        // A restart that is already in flight (including the Stopping/Starting
        // phases, where the proxy is briefly absent) owns the pending apply;
        // clearing it here would reset the max-defer clock and log noise.
        if self.proxy_runtime.restart_phase.in_progress() || self.setup_busy() {
            return;
        }
        if self.proxy_runtime.proxy.is_none() || self.proxy_runtime.status != ProxyStatus::Running {
            self.subscription_state.pending_refresh_apply = None;
            if self.proxy_runtime.status == ProxyStatus::Failed {
                self.maybe_enable_emergency_all("subscription apply while proxy failed");
                self.retry_proxy_soon();
            }
            self.logger.app(
                LogLevel::Info,
                "subscription apply pending cleared: proxy not running",
            );
            return;
        }
        if self.subscription_state.refreshing_subscriptions
            || self.health.recovery_attempt.is_some()
            || self
                .subscription_state
                .pending_restart_subscription
                .is_some()
        {
            return;
        }
        let idle = self.metrics_api_fresh()
            && self
                .metrics_state
                .idle_since
                .is_some_and(|at| at.elapsed() >= REFRESH_IDLE_GRACE);
        let degraded = self
            .health
            .last_failure_at
            .is_some_and(|at| at.elapsed() <= REFRESH_DEGRADED_WINDOW)
            && self
                .health
                .last_failure_tag
                .as_deref()
                .is_some_and(|tag| self.health_target().as_deref() == Some(tag));
        let Some(reason) = subscription_apply_reason(idle, degraded, since.elapsed()) else {
            if !wait_logged && since.elapsed() >= REFRESH_IDLE_WAIT_LOG {
                if let Some(pending) = self.subscription_state.pending_refresh_apply.as_mut() {
                    pending.wait_logged = true;
                }
                self.logger.app(
                    LogLevel::Info,
                    format!(
                        "subscription changes pending for {}s: waiting for idle or health degradation (max {}m) ({})",
                        since.elapsed().as_secs(),
                        REFRESH_APPLY_MAX_DEFER.as_secs() / 60,
                        diff.detail()
                    ),
                );
            }
            return;
        };
        if self.auto_restart_after_change() {
            self.logger.app(
                LogLevel::Info,
                format!(
                    "subscription changes applying ({}): {}",
                    reason.label(),
                    diff.detail()
                ),
            );
            if reason == SubscriptionApplyReason::Idle {
                self.notify(self.text().msg_subscription_applied_idle);
            }
            return;
        }
        let temporarily_busy = self.proxy_runtime.restart_phase.in_progress()
            || self.setup_busy()
            || self
                .subscription_state
                .pending_restart_subscription
                .is_some();
        if temporarily_busy {
            self.logger.app(
                LogLevel::Debug,
                format!(
                    "subscription apply deferred ({}): {}",
                    reason.label(),
                    diff.detail()
                ),
            );
        } else {
            self.subscription_state.pending_refresh_apply = None;
            self.logger.app(
                LogLevel::Warn,
                format!(
                    "subscription apply skipped ({}): {}",
                    reason.label(),
                    diff.detail()
                ),
            );
        }
    }

    pub(super) fn reconcile_subscription_apply_after_start(&mut self) {
        let diff = self.subscription_tag_diff();
        if !diff.needs_rebuild() {
            if self
                .subscription_state
                .pending_refresh_apply
                .take()
                .is_some()
            {
                self.logger.app(
                    LogLevel::Info,
                    "subscription apply pending resolved by restart",
                );
            }
            return;
        }
        match self.subscription_state.pending_refresh_apply.as_mut() {
            Some(pending) => pending.diff = diff,
            None => {
                self.subscription_state.pending_refresh_apply = Some(PendingRefreshApply {
                    diff,
                    since: Instant::now(),
                    wait_logged: false,
                });
            }
        }
        self.logger.app(
            LogLevel::Info,
            format!(
                "subscription apply still pending after start: {}",
                diff.detail()
            ),
        );
    }

    pub(super) fn restart_after_pending_subscription(&mut self) {
        let Some(id) = self.subscription_state.pending_restart_subscription.take() else {
            return;
        };
        let diff = self.subscription_tag_diff();
        if !diff.needs_rebuild() {
            self.logger.app(
                LogLevel::Info,
                format!("subscription {id} refresh produced no config changes; restart skipped"),
            );
            return;
        }
        self.logger.app(
            LogLevel::Info,
            format!("subscription {id} changed: {}; restarting", diff.detail()),
        );
        if !self.auto_restart_after_change() {
            self.subscription_state.pending_restart_subscription = Some(id);
            self.logger.app(
                LogLevel::Info,
                "subscription restart deferred until the proxy is free",
            );
        }
    }

    pub(super) fn after_subscription_update(&mut self, id: &str) {
        if self
            .subscription_state
            .pending_restart_subscription
            .as_deref()
            == Some(id)
        {
            self.restart_after_pending_subscription();
        } else {
            self.note_subscription_apply();
        }
        self.retry_pending_start();
    }

    pub(super) fn recompute_nodes(&mut self) {
        let merged = merge_nodes(&self.subscription_state.subscriptions);
        if merged.is_empty() && self.startup_lkg_active && !self.last_good.sources.is_empty() {
            return;
        }
        self.startup_lkg_active = false;
        let selected_tag = if self.ui_state.page == Page::Nodes {
            self.metrics_state
                .nodes
                .get(self.ui_state.selected)
                .map(|node| node.tag.clone())
        } else {
            None
        };
        self.metrics_state.nodes = merged;
        self.prune_node_state();
        self.sync_preferred_node();
        if let Some(tag) = selected_tag {
            if let Some(index) = self
                .metrics_state
                .nodes
                .iter()
                .position(|node| node.tag == tag)
            {
                self.ui_state.selected = index;
            }
        }
        self.ui_state.selected = self
            .ui_state
            .selected
            .min(self.max_selection_for(self.ui_state.page).saturating_sub(1));
        if self.ui_state.page == Page::Nodes {
            self.remember_cursor();
        }
        self.ui_state.last_node_sort = None;
        self.sort_nodes_if_visible();
    }

    pub(super) fn finalize_subscription_change(&mut self) {
        self.save_subscription_cache();
        self.refresh_last_error_from_subscriptions();
    }

    pub(super) fn save_subscription_cache(&self) {
        if let Err(err) = subscription::cache::save(
            &self.paths.subscription_cache(),
            &self.subscription_state.subscriptions,
        ) {
            self.logger.app(
                LogLevel::Warn,
                format!("write subscription cache failed: {err}"),
            );
        }
    }

    pub(super) fn next_subscription_seq(&mut self) -> u64 {
        self.subscription_state.subscription_seq =
            self.subscription_state.subscription_seq.wrapping_add(1);
        self.subscription_state.subscription_seq
    }

    pub(super) fn refresh_last_error_from_subscriptions(&mut self) {
        let errors: Vec<String> = self
            .subscription_state
            .subscriptions
            .iter()
            .filter_map(|runtime| {
                runtime
                    .error
                    .as_ref()
                    .map(|error| format!("{}: {error}", runtime.config.name))
            })
            .collect();
        if !errors.is_empty() {
            self.ui_state.last_error = Some(errors.join("; "));
        } else if self.proxy_runtime.status != ProxyStatus::Failed
            && self.ui_state.last_error.as_deref() != Some(self.text().msg_health_no_nodes)
        {
            self.ui_state.last_error = None;
        }
    }

    pub(super) fn refresh_subscription(&mut self, config: SubscriptionConfig) {
        let previous = self
            .subscription_state
            .subscriptions
            .iter()
            .find(|runtime| runtime.config.id == config.id)
            .cloned();
        let seq = self.next_subscription_seq();
        let id = config.id.clone();
        self.subscription_state
            .subscription_refresh_seq
            .insert(id.clone(), seq);
        let options = self.subscription_fetch_options();
        let tx = self.events_tx.clone();
        let logger = self.logger.clone();
        self.spawn_guarded(BackgroundTask::Other, async move {
            logger.app(
                LogLevel::Info,
                format!("refreshing subscription {}", config.name),
            );
            let result = catch_panic(subscription::refresh_one(
                config,
                &options,
                previous.as_ref(),
            ))
            .await;
            let _ = tx
                .send(AppEvent::SubscriptionUpdated { seq, id, result })
                .await;
        });
    }

    pub(super) fn handle_subscriptions_refreshed(
        &mut self,
        seq: u64,
        result: Result<Vec<SubscriptionRuntime>, String>,
    ) {
        self.subscription_state.refreshing_subscriptions = false;
        let recovery_refresh = self.health.recovery_refresh_pending;
        self.health.recovery_refresh_pending = false;
        let runtimes = match result {
            Ok(runtimes) => runtimes,
            Err(message) => {
                self.subscription_state
                    .subscription_refresh_seq
                    .retain(|_, current| *current != seq);
                self.schedule_subscription_retry();
                let detail = format!("subscription refresh failed: {message}");
                self.logger.app(LogLevel::Error, detail.clone());
                self.ui_state.last_error = Some(detail);
                self.notify(self.text().msg_subscriptions_failed);
                return;
            }
        };
        let mut accepted: HashMap<String, SubscriptionRuntime> = runtimes
            .into_iter()
            .filter(|runtime| {
                self.subscription_state
                    .subscription_refresh_seq
                    .get(&runtime.config.id)
                    == Some(&seq)
            })
            .map(|runtime| (runtime.config.id.clone(), runtime))
            .collect();
        let mut ordered = Vec::with_capacity(self.config.subscriptions.len());
        for config in &self.config.subscriptions {
            let mut runtime = accepted
                .remove(&config.id)
                .or_else(|| {
                    self.subscription_state
                        .subscriptions
                        .iter()
                        .find(|runtime| runtime.config.id == config.id)
                        .cloned()
                })
                .unwrap_or_else(|| empty_runtime(config.clone()));
            runtime.config = config.clone();
            ordered.push(runtime);
        }
        self.subscription_state
            .subscription_refresh_seq
            .retain(|id, _| {
                self.config
                    .subscriptions
                    .iter()
                    .any(|config| &config.id == id)
            });
        let failed_details: Vec<String> = ordered
            .iter()
            .filter(|runtime| runtime.config.enabled)
            .filter_map(|runtime| {
                runtime.error.as_ref().map(|error| {
                    format!(
                        "subscription {} refresh failed: {error}",
                        runtime.config.name
                    )
                })
            })
            .collect();
        for detail in failed_details {
            self.logger.app(LogLevel::Warn, detail);
        }
        if self.handle_suspicious_subscription_result(&ordered, true) {
            if recovery_refresh {
                self.health.recovery_refresh_pending = true;
            }
            return;
        }
        let node_count: usize = ordered.iter().map(|item| item.nodes.len()).sum();
        let capped = node_count > subscription::MAX_TOTAL_NODES;
        self.subscription_state.subscriptions = ordered;
        self.subscription_state.apply_retry_at = None;
        self.recompute_nodes();
        self.clear_emergency_all_if_matched();
        if capped {
            self.logger.app(
                LogLevel::Warn,
                format!(
                    "node cap reached: {node_count} parsed, {} merged (limit {})",
                    self.metrics_state.nodes.len(),
                    subscription::MAX_TOTAL_NODES
                ),
            );
        }
        let failed_count = self
            .subscription_state
            .subscriptions
            .iter()
            .filter(|runtime| runtime.config.enabled && runtime.error.is_some())
            .count();
        if failed_count > 0 {
            self.schedule_subscription_retry();
        } else {
            self.subscription_refresh_succeeded();
        }
        if self.ui_state.page == Page::Logs && self.ui_state.log_follow {
            self.ui_state.selected = self.max_selection_for(Page::Logs).saturating_sub(1);
        }
        self.finalize_subscription_change();
        let enabled_count = self
            .subscription_state
            .subscriptions
            .iter()
            .filter(|runtime| runtime.config.enabled)
            .count();
        if failed_count == 0 {
            self.notify(format!(
                "{}: {node_count}",
                self.text().msg_subscriptions_refreshed
            ));
        } else if failed_count == enabled_count {
            self.notify(self.text().msg_subscriptions_failed);
        } else {
            self.notify(format!(
                "{}: {failed_count}",
                self.text().msg_subscriptions_partial
            ));
        }
        let unique_count = self.metrics_state.nodes.len();
        let count_detail = if unique_count == node_count {
            format!("subscriptions refreshed: {node_count} nodes")
        } else {
            format!("subscriptions refreshed: {node_count} nodes ({unique_count} unique)")
        };
        if failed_count == 0 {
            self.logger.app(LogLevel::Info, count_detail);
        } else {
            self.logger.app(
                LogLevel::Warn,
                format!("{count_detail}; {failed_count} subscription source(s) failed"),
            );
        }
        if self
            .subscription_state
            .pending_restart_subscription
            .is_some()
        {
            self.restart_after_pending_subscription();
        } else {
            self.note_subscription_apply();
        }
        self.retry_pending_start();
        if self.proxy_runtime.status == ProxyStatus::Failed {
            self.maybe_enable_emergency_all("subscription refresh");
            self.retry_proxy_soon();
        }
        if recovery_refresh {
            self.finish_recovery_refresh();
        }
    }

    pub(super) fn handle_subscription_updated(
        &mut self,
        seq: u64,
        id: String,
        result: Result<SubscriptionRuntime, String>,
    ) {
        let Some(config) = self
            .config
            .subscriptions
            .iter()
            .find(|config| config.id == id)
            .cloned()
        else {
            return;
        };
        if self.subscription_state.subscription_refresh_seq.get(&id) != Some(&seq) {
            return;
        }
        let runtime = match result {
            Ok(runtime) => runtime,
            Err(message) => {
                if self
                    .subscription_state
                    .pending_restart_subscription
                    .as_deref()
                    == Some(id.as_str())
                {
                    self.subscription_state.pending_restart_subscription = None;
                }
                self.schedule_subscription_retry();
                let detail = format!("subscription {} refresh failed: {message}", config.name);
                self.logger.app(LogLevel::Error, detail.clone());
                self.ui_state.last_error = Some(detail);
                self.notify(self.text().msg_subscriptions_failed);
                return;
            }
        };
        let mut runtime = runtime;
        runtime.config = config;
        let name = runtime.config.name.clone();
        let error = runtime.error.clone();
        let node_count = runtime.nodes.len();
        if self.handle_suspicious_subscription_result(std::slice::from_ref(&runtime), false) {
            return;
        }
        if let Some(existing) = self
            .subscription_state
            .subscriptions
            .iter_mut()
            .find(|item| item.config.id == id)
        {
            *existing = runtime;
        } else {
            self.subscription_state.subscriptions.push(runtime);
        }
        self.subscription_state.apply_retry_at = None;
        self.recompute_nodes();
        self.clear_emergency_all_if_matched();
        self.finalize_subscription_change();
        if self.proxy_runtime.status == ProxyStatus::Failed {
            self.maybe_enable_emergency_all("subscription update");
            self.retry_proxy_soon();
        }
        match error {
            Some(err) => {
                self.logger.app(
                    LogLevel::Warn,
                    format!("subscription {name} refresh failed: {err}"),
                );
                self.schedule_subscription_retry();
            }
            None => {
                self.logger.app(
                    LogLevel::Info,
                    format!("subscription {name} refreshed: {node_count} nodes"),
                );
                self.clear_refresh_retry_if_healthy();
            }
        }
        self.after_subscription_update(&id);
    }
}
