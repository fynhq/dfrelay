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
    pub(crate) names: HashMap<String, String>,
}

impl RuntimeTopology {
    fn from_plan(nodes: &[Node], auto_tags: HashSet<String>) -> Self {
        Self {
            tags: nodes.iter().map(|node| node.tag.clone()).collect(),
            auto_tags,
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
        let metadata = self.binary_manager.metadata();
        let version = metadata
            .as_ref()
            .map(|metadata| metadata.version.clone())
            .unwrap_or_else(|| "-".to_string());
        let digest = metadata
            .and_then(|metadata| metadata.sha256)
            .unwrap_or_default();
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
        self.startup_lkg_active = false;
        let latest = merge_nodes(&self.subscription_state.subscriptions);
        if latest.is_empty() {
            return false;
        }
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
        self.proxy_runtime.topology =
            RuntimeTopology::from_plan(&plan.nodes, filtered.into_iter().collect());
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
}
