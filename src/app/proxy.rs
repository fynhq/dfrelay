use super::*;

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct PlanSource {
    pub(crate) id: String,
    pub(crate) url_hash: String,
    pub(crate) nodes: Vec<Node>,
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct StartPlan {
    pub(crate) config: Config,
    pub(crate) nodes: Vec<Node>,
    pub(crate) preferred: Option<String>,
    pub(crate) binary_identity: Option<String>,
    pub(crate) sources: Vec<PlanSource>,
    pub(crate) emergency_all: bool,
}

#[derive(Debug, Default)]
pub(crate) struct RuntimeTopology {
    pub(crate) tags: HashSet<String>,
    pub(crate) auto_tags: HashSet<String>,
    pub(crate) auto_order: Vec<String>,
    pub(crate) names: HashMap<String, String>,
}

impl RuntimeTopology {
    fn from_plan(nodes: &[Node], auto_order: Vec<String>) -> Self {
        Self {
            tags: nodes.iter().map(|node| node.tag.clone()).collect(),
            auto_tags: auto_order.iter().cloned().collect(),
            auto_order,
            names: nodes
                .iter()
                .map(|node| (node.tag.clone(), node.name.clone()))
                .collect(),
        }
    }

    pub(crate) fn contains(&self, tag: &str) -> bool {
        self.tags.contains(tag)
    }

    pub(crate) fn name(&self, tag: &str) -> Option<&str> {
        self.names.get(tag).map(String::as_str)
    }

    pub(crate) fn has_auto_group(&self) -> bool {
        self.auto_tags.len() >= 2
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.tags.is_empty()
    }

    pub(crate) fn clear(&mut self) {
        self.tags.clear();
        self.auto_tags.clear();
        self.auto_order.clear();
        self.names.clear();
    }
}

#[derive(Debug, Clone, PartialEq, Default)]
pub(crate) enum RestartPhase {
    #[default]
    Idle,
    Preflight {
        id: u64,
        revalidations: u32,
        force: bool,
    },
    Stopping {
        plan: Box<StartPlan>,
    },
    Starting,
}

impl RestartPhase {
    pub(crate) fn in_progress(&self) -> bool {
        !matches!(self, Self::Idle)
    }
}

#[derive(Debug, Default)]
pub(crate) struct WatchdogState {
    api_stale_since: Option<Instant>,
    port_down_since: Option<Instant>,
    port_probe_in_flight: bool,
    last_port_probe: Option<Instant>,
    grace_until: Option<Instant>,
    trips: u32,
    last_trip_at: Option<Instant>,
    next_trip_at: Option<Instant>,
}

impl WatchdogState {
    fn reset_timers(&mut self) {
        self.api_stale_since = None;
        self.port_down_since = None;
        self.port_probe_in_flight = false;
        self.last_port_probe = None;
    }

    pub(super) fn on_started(&mut self, now: Instant) {
        self.reset_timers();
        self.grace_until = Some(now + WATCHDOG_STARTUP_GRACE);
    }

    pub(super) fn arm_grace(&mut self, now: Instant) {
        self.reset_timers();
        self.grace_until = Some(now + WATCHDOG_RESET_GRACE);
    }

    pub(super) fn on_stable(&mut self) {
        self.trips = 0;
        self.last_trip_at = None;
        self.next_trip_at = None;
    }

    pub(super) fn clear_probe_in_flight(&mut self) {
        self.port_probe_in_flight = false;
    }

    fn in_grace(&self, now: Instant) -> bool {
        self.grace_until.is_some_and(|until| now < until)
    }

    #[cfg(test)]
    pub(super) fn port_down_since_for_test(&self) -> Option<Instant> {
        self.port_down_since
    }

    #[cfg(test)]
    pub(super) fn trips_for_test(&self) -> u32 {
        self.trips
    }

    #[cfg(test)]
    pub(super) fn next_trip_at_for_test(&self) -> Option<Instant> {
        self.next_trip_at
    }

    #[cfg(test)]
    pub(super) fn skip_grace_for_test(&mut self) {
        self.grace_until = None;
    }
}

pub(super) fn watchdog_retry_delay(completed_restarts: u32) -> Duration {
    if completed_restarts < WATCHDOG_IMMEDIATE_TRIPS {
        return Duration::ZERO;
    }
    let index = (completed_restarts - WATCHDOG_IMMEDIATE_TRIPS) as usize;
    let seconds = DEGRADED_RESTART_DELAYS[index.min(DEGRADED_RESTART_DELAYS.len() - 1)];
    Duration::from_secs(seconds)
}

pub(crate) struct ProxyRuntime {
    pub(crate) status: ProxyStatus,
    pub(crate) proxy: Option<RunningProxy>,
    pub(crate) started_at: Option<Instant>,
    pub(crate) metrics_task: Option<JoinHandle<()>>,
    pub(crate) start_task: Option<JoinHandle<()>>,
    pub(crate) stop_task: Option<JoinHandle<()>>,
    pub(crate) restart_phase: RestartPhase,
    pub(crate) preflight_seq: u64,
    pub(crate) restart_attempts: u32,
    pub(crate) restart_at: Option<Instant>,
    pub(crate) stable_reset_at: Option<Instant>,
    pub(crate) topology: RuntimeTopology,
    pub(crate) last_running_plan: Option<StartPlan>,
    pub(crate) restart_fallback_plan: Option<StartPlan>,
    pub(crate) active_plan_verified: bool,
    pub(crate) last_canary_at: Option<Instant>,
    pub(crate) epoch: u64,
    pub(crate) watchdog: WatchdogState,
}

impl Default for ProxyRuntime {
    fn default() -> Self {
        Self {
            status: ProxyStatus::Stopped,
            proxy: None,
            started_at: None,
            metrics_task: None,
            start_task: None,
            stop_task: None,
            restart_phase: RestartPhase::Idle,
            preflight_seq: 0,
            restart_attempts: 0,
            restart_at: None,
            stable_reset_at: None,
            topology: RuntimeTopology::default(),
            last_running_plan: None,
            restart_fallback_plan: None,
            active_plan_verified: false,
            last_canary_at: None,
            epoch: 0,
            watchdog: WatchdogState::default(),
        }
    }
}

impl App {
    pub(super) fn perform_restart(&mut self) -> bool {
        if self.setup_busy() {
            self.notify(self.text().setup_busy);
            return false;
        }
        if self.proxy_busy() {
            self.notify(self.text().msg_proxy_busy);
            return false;
        }
        if self.proxy_runtime.status != ProxyStatus::Running || self.proxy_runtime.proxy.is_none() {
            self.notify(self.text().msg_proxy_not_running);
            return false;
        }
        self.begin_restart()
    }

    pub(super) fn auto_restart_after_change(&mut self) -> bool {
        self.clear_emergency_all_if_matched();
        if self.proxy_runtime.restart_phase.in_progress() {
            return false;
        }
        if self.proxy_runtime.status != ProxyStatus::Running || self.proxy_runtime.proxy.is_none() {
            if self.proxy_runtime.status == ProxyStatus::Failed {
                self.maybe_enable_emergency_all("configuration change");
                self.retry_proxy_soon();
            }
            return false;
        }
        if self
            .subscription_state
            .pending_restart_subscription
            .is_some()
        {
            return false;
        }
        if self.setup_busy() {
            return false;
        }
        if self.metrics_state.nodes.is_empty() {
            self.ui_state.last_error = Some(self.text().no_nodes.to_string());
            self.notify(self.text().no_nodes);
            return false;
        }
        if self.auto_candidate_tags().is_empty()
            && self.maybe_enable_emergency_all("subscription or health recovery")
        {
            self.logger.app(
                LogLevel::Warn,
                "falling back to all nodes after the last verified plan lost its candidates",
            );
        }
        let filtered = self.auto_candidate_tags();
        if filtered.is_empty() {
            self.ui_state.last_error = Some(self.text().no_matching_nodes.to_string());
            self.notify(self.text().no_matching_nodes);
            return false;
        }
        self.begin_restart()
    }

    pub(super) fn current_start_plan(&self) -> StartPlan {
        // Plan equality must not depend on the UI sort order, or display re-sorts
        // would keep invalidating restart preflights.
        let mut nodes = self.metrics_state.nodes.clone();
        nodes.sort_by(|left, right| left.tag.cmp(&right.tag));
        let active_tags: HashSet<&str> = nodes.iter().map(|node| node.tag.as_str()).collect();
        let mut sources = if self.startup_lkg_active && !self.last_good.sources.is_empty() {
            self.last_good
                .sources
                .iter()
                .map(|source| {
                    let mut source_nodes: Vec<Node> = source
                        .nodes
                        .iter()
                        .filter(|node| active_tags.contains(node.tag.as_str()))
                        .cloned()
                        .collect();
                    source_nodes.sort_by(|left, right| left.tag.cmp(&right.tag));
                    PlanSource {
                        id: source.id.clone(),
                        url_hash: source.url_hash.clone(),
                        nodes: source_nodes,
                    }
                })
                .filter(|source| !source.nodes.is_empty())
                .collect::<Vec<_>>()
        } else {
            self.subscription_state
                .subscriptions
                .iter()
                .filter(|runtime| runtime.config.enabled)
                .map(|runtime| {
                    let mut source_nodes: Vec<Node> = runtime
                        .nodes
                        .iter()
                        .filter(|node| active_tags.contains(node.tag.as_str()))
                        .cloned()
                        .collect();
                    source_nodes.sort_by(|left, right| left.tag.cmp(&right.tag));
                    PlanSource {
                        id: runtime.config.id.clone(),
                        url_hash: runtime
                            .source_url_hash
                            .clone()
                            .unwrap_or_else(|| subscription::cache::url_hash(&runtime.config.url)),
                        nodes: source_nodes,
                    }
                })
                .filter(|source| !source.nodes.is_empty())
                .collect::<Vec<_>>()
        };
        sources.sort_by(|left, right| left.id.cmp(&right.id));
        StartPlan {
            config: self.config.clone(),
            nodes,
            preferred: self.selection_state.preferred_node.clone(),
            binary_identity: self.binary_identity(),
            sources,
            emergency_all: self.selection_state.emergency_all,
        }
    }

    pub(super) fn safe_fallback_plan(&self, desired: &StartPlan) -> Option<StartPlan> {
        let previous = self.proxy_runtime.last_running_plan.as_ref()?;
        if previous.nodes == desired.nodes {
            return None;
        }
        let previous_tags: HashSet<&str> = previous
            .nodes
            .iter()
            .map(|node| node.tag.as_str())
            .collect();
        Some(StartPlan {
            // Never restore an older security configuration. Only the node set
            // and its source metadata are rolled back.
            config: desired.config.clone(),
            nodes: previous.nodes.clone(),
            preferred: desired
                .preferred
                .clone()
                .filter(|tag| previous_tags.contains(tag.as_str())),
            binary_identity: desired.binary_identity.clone(),
            sources: previous.sources.clone(),
            emergency_all: desired.emergency_all,
        })
    }

    pub(super) fn binary_identity(&self) -> Option<String> {
        let path = self.binary_manager.locate()?;
        let file = std::fs::metadata(&path).ok()?;
        let modified = file
            .modified()
            .ok()
            .and_then(|time| time.duration_since(std::time::UNIX_EPOCH).ok())
            .map(|duration| duration.as_nanos())
            .unwrap_or(0);
        let version = self
            .binary_state
            .binary_version
            .clone()
            .unwrap_or_else(|| "-".to_string());
        let digest = self.binary_state.binary_sha256.clone().unwrap_or_default();
        Some(format!("{version}:{digest}:{}:{modified}", file.len()))
    }

    pub(super) fn begin_restart(&mut self) -> bool {
        self.begin_restart_at(0, false)
    }

    fn begin_restart_at(&mut self, revalidations: u32, force: bool) -> bool {
        if self.proxy_runtime.restart_phase.in_progress() {
            return false;
        }
        let force = force || revalidations >= MAX_PREFLIGHT_REVALIDATIONS;
        self.ui_state.confirm = ConfirmAction::None;
        self.proxy_runtime.preflight_seq = self.proxy_runtime.preflight_seq.wrapping_add(1);
        let id = self.proxy_runtime.preflight_seq;
        self.proxy_runtime.restart_phase = RestartPhase::Preflight {
            id,
            revalidations,
            force,
        };
        self.notify(self.text().msg_restarting);
        let paths = self.paths.clone();
        let plan = self.current_start_plan();
        let preflight_plan = plan.clone();
        let tx = self.events_tx.clone();
        self.spawn_guarded(BackgroundTask::Preflight, async move {
            let result = supervisor::preflight(
                &paths,
                &preflight_plan.config,
                &preflight_plan.nodes,
                preflight_plan.preferred.as_deref(),
            )
            .await
            .map_err(|err| err.to_string());
            let _ = tx
                .send(AppEvent::PreflightDone {
                    id,
                    plan: Box::new(plan),
                    result,
                })
                .await;
        });
        true
    }

    pub(super) fn finish_restart_after_preflight(
        &mut self,
        id: u64,
        plan: StartPlan,
        result: Result<(), String>,
    ) {
        let (current_id, revalidations, force) = match &self.proxy_runtime.restart_phase {
            RestartPhase::Preflight {
                id,
                revalidations,
                force,
            } => (*id, *revalidations, *force),
            _ => return,
        };
        if current_id != id {
            return;
        }
        match result {
            Ok(()) => {
                if !force && plan != self.current_start_plan() {
                    self.proxy_runtime.restart_phase = RestartPhase::Idle;
                    self.logger.app(
                        LogLevel::Info,
                        "restart preflight invalidated by a state change; revalidating",
                    );
                    if self.proxy_runtime.proxy.is_some()
                        || self.proxy_runtime.status == ProxyStatus::Running
                    {
                        self.begin_restart_at(revalidations.saturating_add(1), force);
                    } else {
                        let _ = self.start_proxy();
                    }
                    return;
                }
                if force {
                    self.logger.app(
                        LogLevel::Warn,
                        "restart preflight revalidation limit reached; applying the last preflighted plan",
                    );
                }
                if self.proxy_runtime.proxy.is_some() {
                    self.stop_proxy_with_plan(plan);
                } else {
                    self.proxy_runtime.restart_phase = RestartPhase::Idle;
                    let _ = self.start_proxy_with_plan(plan, None);
                }
            }
            Err(err) => {
                self.proxy_runtime.restart_phase = RestartPhase::Idle;
                let message = format!("{}: {err}", self.text().msg_preflight_failed);
                self.ui_state.last_error = Some(message.clone());
                self.logger.app(LogLevel::Warn, message);
                self.notify(self.text().msg_preflight_failed);
                self.ui_state.confirm = ConfirmAction::None;
                if self.proxy_runtime.status == ProxyStatus::Running {
                    self.note_subscription_apply();
                    if self.subscription_state.pending_refresh_apply.is_some() {
                        // RELIABILITY: a pending apply whose preflight keeps
                        // failing must not retry on every tick.
                        self.subscription_state.apply_retry_at =
                            Some(Instant::now() + SUBSCRIPTION_APPLY_FAILURE_COOLDOWN);
                    }
                }
            }
        }
    }

    pub(super) fn start_proxy(&mut self) -> Result<(), String> {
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
        self.start_proxy_with_plan(plan, fallback)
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

    fn drop_pending_selection_missing_from_topology(&mut self) {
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
        if self.proxy_busy() {
            return Err(self.text().msg_proxy_busy.to_string());
        }
        if self.binary_manager.locate().is_none() {
            self.open_setup_overlay();
            self.ui_state.last_error = Some(self.text().msg_singbox_missing.to_string());
            return Err(self.text().msg_singbox_missing.to_string());
        }
        if plan.nodes.is_empty() {
            self.ui_state.last_error = Some(self.text().no_nodes.to_string());
            self.switch_page(Page::Subscriptions);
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
            let result = supervisor::start(&paths, &config, &nodes, &logger, preferred.as_deref())
                .await
                .map_err(|err| err.to_string());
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

    fn restart_base_delay(attempt: u32) -> u64 {
        if (attempt as usize) < RESTART_DELAYS.len() {
            RESTART_DELAYS[attempt as usize]
        } else {
            let index = (attempt as usize)
                .saturating_sub(RESTART_DELAYS.len())
                .min(DEGRADED_RESTART_DELAYS.len() - 1);
            DEGRADED_RESTART_DELAYS[index]
        }
    }

    fn restart_jitter(base: u64) -> u64 {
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

    pub(super) fn proxy_stable_for_reset(&self) -> bool {
        let watchdog = &self.proxy_runtime.watchdog;
        self.metrics_api_fresh()
            && watchdog.api_stale_since.is_none()
            && watchdog.port_down_since.is_none()
    }

    pub(super) fn maybe_watchdog(&mut self) {
        if self.proxy_runtime.status != ProxyStatus::Running
            || self.proxy_runtime.restart_phase.in_progress()
            || self.setup_busy()
        {
            return;
        }
        let port = match self.proxy_runtime.proxy.as_ref() {
            Some(proxy) => proxy.port,
            None => return,
        };
        let now = Instant::now();
        if self.proxy_runtime.watchdog.in_grace(now) {
            return;
        }
        let epoch = self.proxy_runtime.epoch;

        if self.metrics_api_fresh() {
            self.proxy_runtime.watchdog.api_stale_since = None;
        } else {
            self.proxy_runtime
                .watchdog
                .api_stale_since
                .get_or_insert(now);
        }

        let probe_due = !self.proxy_runtime.watchdog.port_probe_in_flight
            && self
                .proxy_runtime
                .watchdog
                .last_port_probe
                .is_none_or(|at| now.duration_since(at) >= WATCHDOG_PORT_PROBE_INTERVAL);
        if probe_due {
            self.proxy_runtime.watchdog.port_probe_in_flight = true;
            self.proxy_runtime.watchdog.last_port_probe = Some(now);
            let tx = self.events_tx.clone();
            self.spawn_guarded(BackgroundTask::WatchdogProbe, async move {
                let ok = tokio::time::timeout(
                    WATCHDOG_PORT_PROBE_TIMEOUT,
                    tokio::net::TcpStream::connect((std::net::Ipv4Addr::LOCALHOST, port)),
                )
                .await
                .is_ok_and(|result| result.is_ok());
                let _ = tx.send(AppEvent::WatchdogPortProbe { epoch, ok }).await;
            });
        }

        let api_stale = self
            .proxy_runtime
            .watchdog
            .api_stale_since
            .is_some_and(|since| now.duration_since(since) >= WATCHDOG_API_STALE);
        let port_down = self
            .proxy_runtime
            .watchdog
            .port_down_since
            .is_some_and(|since| now.duration_since(since) >= WATCHDOG_PORT_DOWN);
        if api_stale || port_down {
            let reason = if api_stale {
                "clash api unreachable"
            } else {
                "mixed port unreachable"
            };
            self.trigger_watchdog_restart(reason, now);
        }
    }

    pub(super) fn on_watchdog_port_probe(&mut self, epoch: u64, ok: bool) {
        if epoch != self.proxy_runtime.epoch {
            return;
        }
        let now = Instant::now();
        let watchdog = &mut self.proxy_runtime.watchdog;
        watchdog.port_probe_in_flight = false;
        if watchdog.in_grace(now) {
            return;
        }
        if ok {
            watchdog.port_down_since = None;
        } else {
            watchdog.port_down_since.get_or_insert(now);
        }
    }

    pub(super) fn trigger_watchdog_restart(&mut self, reason: &'static str, now: Instant) {
        {
            let watchdog = &mut self.proxy_runtime.watchdog;
            if watchdog.next_trip_at.is_some_and(|at| now < at) {
                return;
            }
            if watchdog
                .last_trip_at
                .is_some_and(|at| now.duration_since(at) >= WATCHDOG_STABLE_WINDOW)
            {
                watchdog.on_stable();
            }
        }
        if !self.begin_restart() {
            return;
        }
        let watchdog = &mut self.proxy_runtime.watchdog;
        watchdog.reset_timers();
        watchdog.trips = watchdog.trips.saturating_add(1);
        watchdog.last_trip_at = Some(now);
        let delay = watchdog_retry_delay(watchdog.trips);
        watchdog.next_trip_at = (!delay.is_zero()).then(|| now + delay);
        let trips = watchdog.trips;
        self.logger.app(
            LogLevel::Warn,
            format!(
                "proxy watchdog: {reason}; restarting sing-box (restart #{trips}, next wait {}s)",
                delay.as_secs()
            ),
        );
    }

    fn stop_proxy_with_plan(&mut self, plan: StartPlan) {
        self.stop_proxy_inner(Some(plan));
    }

    fn stop_proxy_inner(&mut self, restart_plan: Option<StartPlan>) {
        if let Some(task) = self.proxy_runtime.metrics_task.take() {
            task.abort();
        }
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
        if let Some(proxy) = self.proxy_runtime.proxy.take() {
            self.proxy_runtime.status = ProxyStatus::Stopping;
            let logger = self.logger.clone();
            let tx = self.events_tx.clone();
            let task = self.spawn_guarded_handle(BackgroundTask::ProxyStop, async move {
                supervisor::stop(proxy, &logger).await;
                let _ = tx.send(AppEvent::ProxyStopped { epoch }).await;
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
                self.proxy_runtime.active_plan_verified = false;
                self.proxy_runtime.last_canary_at = None;
                self.proxy_runtime.restart_phase = RestartPhase::Idle;
                self.selection_state.pending_auto_start = false;
                self.proxy_runtime.topology.clear();
                self.proxy_runtime.stable_reset_at = None;
                self.ui_state.last_error = Some(err);
                let detail = self.ui_state.last_error.clone().unwrap_or_default();
                self.ack_pending_start(false, format!("proxy start failed: {detail}"));
                self.schedule_restart();
            }
        }
    }

    pub(super) fn handle_proxy_stopped(&mut self, epoch: u64) {
        if epoch != self.proxy_runtime.epoch {
            return;
        }
        self.proxy_runtime.stop_task = None;
        self.proxy_runtime.status = ProxyStatus::Stopped;
        self.proxy_runtime.active_plan_verified = false;
        self.proxy_runtime.last_canary_at = None;
        self.selection_state.pending_auto_start = false;
        self.proxy_runtime.topology.clear();
        self.proxy_runtime.started_at = None;
        self.proxy_runtime.restart_attempts = 0;
        self.proxy_runtime.restart_at = None;
        self.proxy_runtime.stable_reset_at = None;
        if self.ui_state.confirm == ConfirmAction::Restart {
            self.ui_state.confirm = ConfirmAction::None;
        }
        self.reset_metrics();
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn watchdog_retry_delay_is_immediate_then_backs_off() {
        assert_eq!(watchdog_retry_delay(0), Duration::ZERO);
        assert_eq!(watchdog_retry_delay(1), Duration::ZERO);
        assert_eq!(watchdog_retry_delay(2), Duration::ZERO);
        assert_eq!(watchdog_retry_delay(3), Duration::from_secs(300));
        assert_eq!(watchdog_retry_delay(4), Duration::from_secs(900));
        assert_eq!(watchdog_retry_delay(5), Duration::from_secs(1800));
        assert_eq!(watchdog_retry_delay(6), Duration::from_secs(3600));
        assert_eq!(watchdog_retry_delay(50), Duration::from_secs(3600));
    }

    #[test]
    fn watchdog_grace_skips_checks_and_resets_timers() {
        let mut watchdog = WatchdogState::default();
        let now = Instant::now();
        watchdog.on_started(now);
        assert!(watchdog.in_grace(now));
        assert!(watchdog.in_grace(now + WATCHDOG_STARTUP_GRACE - Duration::from_millis(1)));
        assert!(!watchdog.in_grace(now + WATCHDOG_STARTUP_GRACE));
        watchdog.api_stale_since = Some(now);
        watchdog.port_down_since = Some(now);
        watchdog.port_probe_in_flight = true;
        watchdog.arm_grace(now);
        assert!(watchdog.api_stale_since.is_none());
        assert!(watchdog.port_down_since.is_none());
        assert!(!watchdog.port_probe_in_flight);
        assert!(watchdog.in_grace(now + WATCHDOG_RESET_GRACE - Duration::from_millis(1)));
        assert!(!watchdog.in_grace(now + WATCHDOG_RESET_GRACE));
    }

    #[test]
    fn watchdog_stable_reset_clears_trip_history() {
        let mut watchdog = WatchdogState {
            trips: 4,
            last_trip_at: Some(Instant::now()),
            next_trip_at: Some(Instant::now() + Duration::from_secs(900)),
            ..WatchdogState::default()
        };
        watchdog.on_stable();
        assert_eq!(watchdog.trips, 0);
        assert!(watchdog.last_trip_at.is_none());
        assert!(watchdog.next_trip_at.is_none());
    }
}
