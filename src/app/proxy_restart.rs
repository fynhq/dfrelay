use super::*;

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

    pub(super) fn begin_restart(&mut self) -> bool {
        self.begin_restart_at(0, false)
    }

    pub(super) fn begin_restart_at(&mut self, revalidations: u32, force: bool) -> bool {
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
            let result = match catch_panic(supervisor::preflight(
                &paths,
                &preflight_plan.config,
                &preflight_plan.nodes,
                preflight_plan.preferred.as_deref(),
            ))
            .await
            {
                Ok(result) => result.map_err(|err| err.to_string()),
                Err(message) => Err(message),
            };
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
                        let _ = self.start_proxy_quiet();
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
}
