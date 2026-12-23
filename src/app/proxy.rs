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
    pub(super) fn from_plan(nodes: &[Node], auto_order: Vec<String>) -> Self {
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
    pub(super) fn reset_timers(&mut self) {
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
    pub(crate) metrics_connections_task: Option<JoinHandle<()>>,
    pub(crate) metrics_proxies_task: Option<JoinHandle<()>>,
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
            metrics_connections_task: None,
            metrics_proxies_task: None,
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
    pub(super) fn abort_metrics_tasks(&mut self) {
        if let Some(task) = self.proxy_runtime.metrics_connections_task.take() {
            task.abort();
        }
        if let Some(task) = self.proxy_runtime.metrics_proxies_task.take() {
            task.abort();
        }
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
                let result = catch_panic(async {
                    tokio::time::timeout(
                        WATCHDOG_PORT_PROBE_TIMEOUT,
                        tokio::net::TcpStream::connect((std::net::Ipv4Addr::LOCALHOST, port)),
                    )
                    .await
                    .is_ok_and(|result| result.is_ok())
                })
                .await;
                let _ = tx.send(AppEvent::WatchdogPortProbe { epoch, result }).await;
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

    pub(super) fn on_watchdog_port_probe(&mut self, epoch: u64, result: Result<bool, String>) {
        if epoch != self.proxy_runtime.epoch {
            return;
        }
        let now = Instant::now();
        self.proxy_runtime.watchdog.port_probe_in_flight = false;
        if self.proxy_runtime.watchdog.in_grace(now) {
            return;
        }
        let ok = match result {
            Ok(ok) => ok,
            Err(message) => {
                self.logger.app(
                    LogLevel::Error,
                    format!("watchdog port probe failed: {message}"),
                );
                return;
            }
        };
        let watchdog = &mut self.proxy_runtime.watchdog;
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
