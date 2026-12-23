use super::*;

impl App {
    pub(super) fn start_metrics(&mut self, epoch: u64, client: ClashClient) {
        self.abort_metrics_tasks();
        self.metrics_state.last_connections_seq = 0;
        self.metrics_state.last_proxies_seq = 0;
        self.logger.app(
            LogLevel::Info,
            format!("{}: {}", self.text().msg_clash_api, client.base_url()),
        );
        let clash_api_label = self.text().msg_clash_api;
        let viewer_active = self.metrics_state.viewer_active.clone();
        let connections_wake = self.metrics_state.connections_wake.clone();
        let proxies_wake = self.metrics_state.proxies_wake.clone();
        let connections_seq = self.metrics_state.sample_seq.clone();
        let proxies_seq = self.metrics_state.sample_seq.clone();
        let connections_tx = self.events_tx.clone();
        let proxies_tx = self.events_tx.clone();
        let connections_client = client.clone();
        let connections_task = self.spawn_guarded_handle(BackgroundTask::Metrics, async move {
            let mut last_error: Option<String> = None;
            loop {
                let sampled_at = Instant::now();
                let seq = connections_seq.fetch_add(1, Ordering::Relaxed) + 1;
                let interval = match connections_client.connections().await {
                    Ok(snapshot) => {
                        last_error = None;
                        let interval = if snapshot.total_connections == 0
                            && !viewer_active.load(Ordering::Relaxed)
                        {
                            IDLE_METRICS_INTERVAL
                        } else {
                            Duration::from_secs(1)
                        };
                        if connections_tx
                            .send(AppEvent::Connections {
                                epoch,
                                sampled_at,
                                seq,
                                snapshot,
                            })
                            .await
                            .is_err()
                        {
                            break;
                        }
                        interval
                    }
                    Err(err) => {
                        report_clash_error(&connections_tx, clash_api_label, &mut last_error, err)
                            .await;
                        Duration::from_secs(1)
                    }
                };
                tokio::select! {
                    _ = tokio::time::sleep(interval) => {}
                    _ = connections_wake.notified() => {}
                }
            }
        });
        let proxies_task = self.spawn_guarded_handle(BackgroundTask::Metrics, async move {
            let mut last_error: Option<String> = None;
            loop {
                let sampled_at = Instant::now();
                let seq = proxies_seq.fetch_add(1, Ordering::Relaxed) + 1;
                match client.proxies().await {
                    Ok(snapshot) => {
                        last_error = None;
                        if proxies_tx
                            .send(AppEvent::Proxies {
                                epoch,
                                sampled_at,
                                seq,
                                snapshot,
                            })
                            .await
                            .is_err()
                        {
                            break;
                        }
                    }
                    Err(err) => {
                        report_clash_error(&proxies_tx, clash_api_label, &mut last_error, err)
                            .await;
                    }
                }
                tokio::select! {
                    _ = tokio::time::sleep(PROXIES_REFRESH_INTERVAL) => {}
                    _ = proxies_wake.notified() => {}
                }
            }
        });
        self.proxy_runtime.metrics_connections_task = Some(connections_task);
        self.proxy_runtime.metrics_proxies_task = Some(proxies_task);
    }

    pub(super) fn maybe_restart_metrics_task(&mut self) {
        if self.proxy_runtime.status != ProxyStatus::Running {
            return;
        }
        let (epoch, client) = match self.proxy_runtime.proxy.as_ref() {
            Some(proxy) => (self.proxy_runtime.epoch, proxy.clash_client.clone()),
            None => return,
        };
        let stopped = self
            .proxy_runtime
            .metrics_connections_task
            .as_ref()
            .is_none_or(|task| task.is_finished())
            || self
                .proxy_runtime
                .metrics_proxies_task
                .as_ref()
                .is_none_or(|task| task.is_finished());
        if !stopped {
            return;
        }
        let now = Instant::now();
        if self
            .metrics_state
            .last_metrics_restart
            .is_some_and(|at| now.duration_since(at) < METRICS_RESTART_MIN_INTERVAL)
        {
            return;
        }
        self.metrics_state.last_metrics_restart = Some(now);
        self.logger.app(
            LogLevel::Warn,
            "metrics polling task stopped unexpectedly; restarting",
        );
        self.start_metrics(epoch, client);
    }

    pub(super) fn refresh_proxy_ips(&mut self) {
        if self.proxy_runtime.proxy.is_none() || self.metrics_state.proxy_ips_in_flight {
            return;
        }
        self.metrics_state.proxy_ips_in_flight = true;
        self.metrics_state.last_proxy_ips = Instant::now();
        let epoch = self.proxy_runtime.epoch;
        let tx = self.events_tx.clone();
        let v4_url = self.config.proxy_ip_v4_url.clone();
        let v6_url = self.config.proxy_ip_v6_url.clone();
        let proxy_url = match self
            .proxy_runtime
            .proxy
            .as_ref()
            .and_then(|proxy| proxy.lan_auth.as_ref())
        {
            Some((username, password)) => netinfo::local_proxy_url_with_auth(
                self.proxy_runtime
                    .proxy
                    .as_ref()
                    .map_or(self.config.port, |proxy| proxy.port),
                username,
                password,
            ),
            None => netinfo::local_proxy_url(
                self.proxy_runtime
                    .proxy
                    .as_ref()
                    .map_or(self.config.port, |proxy| proxy.port),
            ),
        };
        self.spawn_guarded(BackgroundTask::ProxyIps, async move {
            let result = catch_panic(async {
                let (v4, v6) = tokio::join!(
                    netinfo::fetch_proxy_ip(&v4_url, &proxy_url),
                    netinfo::fetch_proxy_ip(&v6_url, &proxy_url)
                );
                let mut ips = Vec::new();
                let mut errors = Vec::new();
                match v4 {
                    Ok(ip) => ips.push(format!("v4 {ip}")),
                    Err(err) => errors.push(format!("v4 {err}")),
                }
                match v6 {
                    Ok(ip) => ips.push(format!("v6 {ip}")),
                    Err(err) => errors.push(format!("v6 {err}")),
                }
                (ips, errors)
            })
            .await;
            let (ips, errors) = match result {
                Ok(result) => result,
                Err(message) => (Vec::new(), vec![message]),
            };
            let _ = tx.send(AppEvent::ProxyIps { epoch, ips, errors }).await;
        });
    }

    pub(super) fn test_node_delay(&mut self) {
        let Some(node) = self.metrics_state.nodes.get(self.ui_state.selected) else {
            return;
        };
        let Some(proxy) = self.proxy_runtime.proxy.as_ref() else {
            self.ui_state.last_error = Some(self.text().msg_proxy_not_running.to_string());
            return;
        };
        let client = proxy.clash_client.clone();
        let tag = node.tag.clone();
        if !self.metrics_state.delay_testing.insert(tag.clone()) {
            return;
        }
        let epoch = self.proxy_runtime.epoch;
        let test_url = self.config.test_url.clone();
        let label = self.text().msg_node_delay;
        let tx = self.events_tx.clone();
        self.spawn_guarded(BackgroundTask::DelayTest, async move {
            let result = match catch_panic(client.delay(&tag, &test_url)).await {
                Ok(result) => result,
                Err(message) => {
                    let _ = tx
                        .send(AppEvent::NodeDelay {
                            epoch,
                            tag,
                            delay: None,
                            failed: false,
                            clear_testing: true,
                        })
                        .await;
                    let _ = tx.send(AppEvent::ErrorNotice(message)).await;
                    return;
                }
            };
            let failed = matches!(health_outcome(&result), HealthOutcome::Failed);
            match result {
                Ok(delay) => {
                    let _ = tx
                        .send(AppEvent::NodeDelay {
                            epoch,
                            tag: tag.clone(),
                            delay: Some(delay),
                            failed: false,
                            clear_testing: true,
                        })
                        .await;
                    let _ = tx
                        .send(AppEvent::Info(format!("{label}: {tag} {delay} ms")))
                        .await;
                }
                Err(err) => {
                    let _ = tx
                        .send(AppEvent::NodeDelay {
                            epoch,
                            tag,
                            delay: None,
                            failed,
                            clear_testing: true,
                        })
                        .await;
                    let _ = tx.send(AppEvent::ErrorNotice(err.to_string())).await;
                }
            }
        });
    }

    pub(super) fn maybe_test_node_delays(&mut self, force: bool) {
        if self.proxy_runtime.proxy.is_none()
            || self.metrics_state.delay_sweep_running
            || !self.metrics_state.delay_testing.is_empty()
        {
            return;
        }
        if !force
            && self
                .metrics_state
                .last_delay_sweep
                .is_some_and(|at| at.elapsed() < DELAY_SWEEP_COOLDOWN)
        {
            return;
        }
        let Some(proxy) = self.proxy_runtime.proxy.as_ref() else {
            return;
        };
        let tags: Vec<String> = self
            .metrics_state
            .nodes
            .iter()
            .take(MAX_LIST_ROWS)
            .filter(|node| force || !self.metrics_state.node_delays.contains_key(&node.tag))
            .map(|node| node.tag.clone())
            .collect();
        if tags.is_empty() {
            return;
        }
        let client = proxy.clash_client.clone();
        let test_url = self.config.test_url.clone();
        let tx = self.events_tx.clone();
        let epoch = self.proxy_runtime.epoch;
        self.metrics_state.delay_sweep_running = true;
        self.metrics_state.last_delay_sweep = Some(Instant::now());
        self.metrics_state.delay_testing = tags.iter().cloned().collect();
        self.spawn_guarded(BackgroundTask::DelaySweep, async move {
            let result = catch_panic(async {
                for chunk in tags.chunks(DELAY_TEST_CONCURRENCY) {
                    let mut tasks = JoinSet::new();
                    for tag in chunk.iter().cloned() {
                        let client = client.clone();
                        let test_url = test_url.clone();
                        tasks.spawn(async move {
                            let result = match catch_panic(client.delay(&tag, &test_url)).await {
                                Ok(result) => result,
                                Err(message) => return (tag, None, false, Some(message)),
                            };
                            let failed = matches!(health_outcome(&result), HealthOutcome::Failed);
                            (tag, result.ok(), failed, None)
                        });
                    }
                    while let Some(result) = tasks.join_next().await {
                        match result {
                            Ok((tag, delay, failed, panic_message)) => {
                                if let Some(message) = panic_message {
                                    let _ = tx.send(AppEvent::ErrorNotice(message)).await;
                                }
                                let _ = tx
                                    .send(AppEvent::NodeDelay {
                                        epoch,
                                        tag,
                                        delay,
                                        failed,
                                        clear_testing: true,
                                    })
                                    .await;
                            }
                            Err(err) => {
                                let _ = tx
                                    .send(AppEvent::ErrorNotice(format!(
                                        "delay sweep task panicked: {err}"
                                    )))
                                    .await;
                            }
                        }
                    }
                }
            })
            .await;
            if let Err(message) = result {
                let _ = tx.send(AppEvent::ErrorNotice(message)).await;
            }
            let _ = tx.send(AppEvent::NodeDelaySweepDone { epoch }).await;
        });
    }

    pub(super) fn record_delay_measurement(
        &mut self,
        tag: String,
        delay: Option<u64>,
        failed: bool,
    ) {
        if let Some(delay) = delay.filter(|delay| *delay > 0) {
            self.health.quality.record_success(&tag, delay);
            self.metrics_state.node_delays.insert(tag, delay);
            self.sort_nodes_if_visible();
        } else if failed {
            self.health.quality.record_failure(&tag);
        }
    }

    pub(super) fn reset_metrics(&mut self) {
        self.metrics_state.up_speed = 0.0;
        self.metrics_state.down_speed = 0.0;
        self.metrics_state.last_totals = None;
        self.metrics_state.metrics = MetricsSnapshot::default();
        self.metrics_state.proxy_ips.clear();
        self.ui_state.last_node_sort = None;
        self.sort_nodes_if_visible();
        self.metrics_state.proxy_ips_in_flight = false;
        self.metrics_state.proxy_ip_backoff_secs = 5;
        self.metrics_state.node_delays.clear();
        self.metrics_state.delay_testing.clear();
        self.ui_state.page_cursors[Page::Connections.index()] =
            PageCursor::Connection { id: None, index: 0 };
        self.metrics_state.delay_sweep_running = false;
        self.metrics_state.last_delay_sweep = None;
        self.reset_health_state();
    }

    pub(super) fn handle_connections(
        &mut self,
        epoch: u64,
        sampled_at: Instant,
        seq: u64,
        snapshot: ConnectionsSnapshot,
    ) {
        if epoch != self.proxy_runtime.epoch {
            return;
        }
        if seq <= self.metrics_state.last_connections_seq {
            return;
        }
        self.metrics_state.last_connections_seq = seq;
        let now = sampled_at;
        if let Some((up, down, at)) = self.metrics_state.last_totals {
            let seconds = now.duration_since(at).as_secs_f64();
            if seconds >= 0.2 {
                self.metrics_state.up_speed =
                    snapshot.upload_total.saturating_sub(up) as f64 / seconds;
                self.metrics_state.down_speed =
                    snapshot.download_total.saturating_sub(down) as f64 / seconds;
            }
        }
        self.metrics_state.last_totals =
            Some((snapshot.upload_total, snapshot.download_total, now));
        self.health.last_connections_at = Some(now);
        let connection_ids = snapshot
            .connections
            .iter()
            .take(MAX_HEALTH_CONNECTION_IDS)
            .map(|connection| connection_id_hash(&connection.id));
        let new_connection = connection_ids
            .clone()
            .any(|id| !self.health.connection_ids.contains(&id));
        self.health.connection_ids.clear();
        self.health.connection_ids.extend(connection_ids);
        // Probes and proxy-IP lookups create their own connections through the
        // proxy; ignoring them while in flight avoids a self-triggered probe loop.
        if new_connection && !self.metrics_state.proxy_ips_in_flight && !self.health.probe_in_flight
        {
            self.health.last_activity = Some(now);
            self.health.fast_probe_pending = true;
        }
        self.metrics_state.metrics.upload_total = snapshot.upload_total;
        self.metrics_state.metrics.download_total = snapshot.download_total;
        self.metrics_state.metrics.connections = snapshot.connections;
        self.metrics_state.metrics.total_connections = snapshot.total_connections;
        self.reindex_connection_selection();
        if snapshot.total_connections == 0 {
            self.metrics_state.idle_since.get_or_insert(now);
        } else {
            self.metrics_state.idle_since = None;
        }
    }

    pub(super) fn handle_proxies(
        &mut self,
        epoch: u64,
        sampled_at: Instant,
        seq: u64,
        snapshot: ProxiesSnapshot,
    ) {
        if epoch != self.proxy_runtime.epoch {
            return;
        }
        if seq <= self.metrics_state.last_proxies_seq {
            return;
        }
        self.metrics_state.last_proxies_seq = seq;
        self.health.last_proxies_at = Some(sampled_at);
        let ProxiesSnapshot {
            selection,
            node_delays,
        } = snapshot;
        self.metrics_state.metrics.selection = selection.clone();
        for (tag, delay) in node_delays {
            self.metrics_state.node_delays.insert(tag, delay);
        }
        self.confirm_recovery_from_proxies(sampled_at, &selection);
        self.observe_selection_change(sampled_at);
        self.sort_nodes_if_visible();
    }
}
