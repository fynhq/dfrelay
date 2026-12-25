use super::*;

impl App {
    pub(super) async fn handle_event(&mut self, event: AppEvent) {
        match event {
            AppEvent::Key(key) => {
                if self.has_viewer() {
                    self.handle_key(key);
                    self.remember_cursor();
                }
            }
            AppEvent::Paste(text) => {
                if self.has_viewer() {
                    self.handle_paste(text);
                }
            }
            AppEvent::BackgroundPanic { task, message } => {
                self.on_background_panic(task, message);
            }
            AppEvent::PreflightDone { id, plan, result } => {
                self.finish_restart_after_preflight(id, *plan, result);
            }
            AppEvent::Subscriptions { seq, result } => {
                self.handle_subscriptions_refreshed(seq, result);
            }
            AppEvent::SubscriptionUpdated { seq, id, result } => {
                self.handle_subscription_updated(seq, id, result);
            }
            AppEvent::DownloadDone(result) => {
                self.handle_download_done(result);
            }
            AppEvent::InstallDone(result) => {
                self.handle_install_done(result);
            }
            AppEvent::ProxyStarted {
                epoch,
                plan,
                result,
            } => {
                self.handle_proxy_started(epoch, plan, result);
            }
            AppEvent::ProxyStopDone { epoch, outcome } => {
                self.handle_proxy_stopped(epoch, outcome);
            }
            AppEvent::Connections {
                epoch,
                sampled_at,
                seq,
                snapshot,
            } => {
                self.handle_connections(epoch, sampled_at, seq, snapshot);
            }
            AppEvent::Proxies {
                epoch,
                sampled_at,
                seq,
                snapshot,
            } => {
                self.handle_proxies(epoch, sampled_at, seq, snapshot);
            }
            AppEvent::WatchdogPortProbe { epoch, result } => {
                self.on_watchdog_port_probe(epoch, result);
            }
            AppEvent::HealthProbe {
                generation,
                tag,
                outcome,
            } => {
                self.handle_health_probe(generation, tag, outcome);
            }
            AppEvent::RecoveryProbe {
                attempt,
                epoch,
                generation,
                trigger,
                result,
            } => {
                self.handle_recovery_probe(attempt, epoch, generation, trigger, result);
            }
            AppEvent::RecoveryPutDone {
                attempt,
                epoch,
                generation,
                selection_generation,
                target,
                trigger,
                result,
            } => {
                self.handle_recovery_put_done(
                    attempt,
                    epoch,
                    generation,
                    selection_generation,
                    target,
                    trigger,
                    result,
                );
            }
            AppEvent::RecoveryConfirmProbe {
                attempt,
                epoch,
                generation,
                selection_generation,
                target,
                trigger,
                outcome,
            } => {
                self.handle_recovery_confirm_probe(
                    attempt,
                    epoch,
                    generation,
                    selection_generation,
                    target,
                    trigger,
                    outcome,
                );
            }
            AppEvent::ProxyIps { epoch, ips, errors } => {
                if epoch != self.proxy_runtime.epoch {
                    return;
                }
                self.metrics_state.proxy_ips_in_flight = false;
                if self.proxy_runtime.proxy.is_none() {
                    return;
                }
                if ips.is_empty() {
                    self.metrics_state.proxy_ips.clear();
                    self.metrics_state.proxy_ip_backoff_secs =
                        (self.metrics_state.proxy_ip_backoff_secs * 2).min(60);
                    let in_grace = self
                        .proxy_runtime
                        .started_at
                        .is_some_and(|at| at.elapsed() < PROXY_IP_STARTUP_GRACE);
                    if !in_grace {
                        self.metrics_state.proxy_ip_failures =
                            self.metrics_state.proxy_ip_failures.saturating_add(1);
                    }
                    self.logger.app(
                        proxy_ip_failure_level(self.metrics_state.proxy_ip_failures, in_grace),
                        format!("proxy IP lookup failed: {}", errors.join("; ")),
                    );
                } else {
                    self.metrics_state.proxy_ips = ips;
                    self.metrics_state.proxy_ip_backoff_secs = 5;
                    self.metrics_state.proxy_ip_failures = 0;
                }
            }
            AppEvent::NodeDelay {
                epoch,
                tag,
                delay,
                failed,
                clear_testing,
            } => {
                if epoch != self.proxy_runtime.epoch {
                    return;
                }
                if clear_testing {
                    self.metrics_state.delay_testing.remove(&tag);
                }
                if self.proxy_runtime.proxy.is_none() {
                    return;
                }
                self.record_delay_measurement(tag, delay, failed);
            }
            AppEvent::NodeSelected { tag, generation } => {
                if generation
                    != self
                        .selection_state
                        .selection_generation
                        .load(Ordering::Relaxed)
                {
                    return;
                }
                if self.metrics_state.nodes.iter().any(|node| node.tag == tag) {
                    if self.metrics_state.metrics.selection.selected.as_deref()
                        != Some(tag.as_str())
                    {
                        self.set_switch_reason("manual");
                    }
                    self.selection_state.preferred_node = Some(tag);
                }
            }
            AppEvent::AutoSelected { generation } => {
                if generation
                    != self
                        .selection_state
                        .selection_generation
                        .load(Ordering::Relaxed)
                {
                    return;
                }
                self.selection_state.preferred_node = None;
                self.selection_state.pending_selection = None;
                self.set_switch_reason("manual");
            }
            AppEvent::SelectionApplied => self.request_metrics_refresh(),
            AppEvent::NodeDelaySweepDone { epoch } => {
                if epoch != self.proxy_runtime.epoch {
                    return;
                }
                self.metrics_state.delay_sweep_running = false;
                self.metrics_state.delay_testing.clear();
                self.metrics_state.last_delay_sweep = Some(Instant::now());
            }
            AppEvent::DashboardViewport(max_scroll) => {
                self.ui_state.dashboard_max_scroll = max_scroll;
                self.ui_state.dashboard_scroll = self.ui_state.dashboard_scroll.min(max_scroll);
            }
            AppEvent::HelpViewport(max_scroll) => {
                self.ui_state.help_max_scroll = max_scroll;
                self.ui_state.help_scroll = self.ui_state.help_scroll.min(max_scroll);
            }
            AppEvent::LogDetailViewport(max_scroll) => {
                self.ui_state.log_detail_max_scroll = max_scroll;
                if let Some(Overlay::LogDetail { scroll, .. }) = self.ui_state.overlay.as_mut() {
                    *scroll = (*scroll).min(max_scroll);
                }
            }
            AppEvent::UpdateCheckDone(result) => {
                self.handle_update_check_done(result);
            }
            AppEvent::RollbackDone(result) => {
                self.handle_rollback_done(result);
            }
            AppEvent::Info(message) => {
                self.notify(message.clone());
                self.logger.app(LogLevel::Info, message);
            }
            AppEvent::ErrorNotice(message) => {
                self.notify(message.clone());
                self.logger.app(LogLevel::Error, message);
            }
            AppEvent::ClientAttached {
                id,
                viewer,
                tx,
                accept,
                revoked,
            } => {
                if self.clients.len() >= MAX_CLIENTS
                    || (viewer && self.clients.values().any(|client| client.viewer))
                {
                    revoked.store(true, Ordering::Relaxed);
                    let _ = tx.try_send(ServerMsg::Busy);
                    let _ = accept.send(false);
                } else {
                    self.clients.insert(
                        id,
                        ClientHandle {
                            viewer,
                            tx,
                            revoked,
                        },
                    );
                    if accept.send(true).is_err() {
                        if let Some(client) = self.clients.remove(&id) {
                            client.revoked.store(true, Ordering::Relaxed);
                        }
                        return;
                    }
                    if viewer {
                        self.metrics_state
                            .viewer_active
                            .store(true, Ordering::Relaxed);
                        self.metrics_state.connections_wake.notify_one();
                        if self.ui_state.page == Page::Logs && self.ui_state.log_follow {
                            self.ui_state.selected = self.log_count().saturating_sub(1);
                        }
                        self.sort_nodes_if_visible();
                        self.remember_cursor();
                        self.send_view_to_viewer(true);
                    }
                }
            }
            AppEvent::ClientDetached(id) => {
                self.selection_state.pending_start.remove(&id);
                if let Some(client) = self.clients.remove(&id) {
                    client.revoked.store(true, Ordering::Relaxed);
                    if client.viewer {
                        self.metrics_state
                            .viewer_active
                            .store(false, Ordering::Relaxed);
                        self.last_published_view = None;
                    }
                }
            }
            AppEvent::StartProxyRequest { client_id } => {
                self.handle_start_request(Some(client_id));
            }
            AppEvent::AutoStart => {
                self.handle_start_request(None);
            }
            AppEvent::StatusRequest { client_id } => {
                self.respond_status(client_id);
            }
            AppEvent::ShutdownRequest { client_id } => {
                if self.clients.contains_key(&client_id) {
                    self.ack(client_id, true, "stopping");
                    self.should_quit = true;
                }
            }
            AppEvent::DaemonSignal => {
                self.should_quit = true;
            }
        }
    }
}
