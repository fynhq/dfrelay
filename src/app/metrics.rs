use super::*;

impl App {
    pub(super) fn start_metrics(&mut self, epoch: u64, port: u16, secret: String) {
        if let Some(task) = self.proxy_runtime.metrics_task.take() {
            task.abort();
        }
        let tx = self.events_tx.clone();
        let client = ClashClient::new(port, secret);
        self.logger.app(
            LogLevel::Info,
            format!("{}: {}", self.text().msg_clash_api, client.base_url()),
        );
        let clash_api_label = self.text().msg_clash_api;
        let viewer_active = self.metrics_state.viewer_active.clone();
        let metrics_wake = self.metrics_state.metrics_wake.clone();
        let proxies_refresh = self.metrics_state.proxies_refresh.clone();
        self.proxy_runtime.metrics_task = Some(self.spawn_guarded_handle(
            BackgroundTask::Metrics,
            async move {
                let mut next_proxies = Instant::now();
                let mut last_connection_error: Option<String> = None;
                let mut last_proxy_error: Option<String> = None;
                loop {
                    let mut interval = Duration::from_secs(1);
                    let proxies_due = Instant::now() >= next_proxies
                        || proxies_refresh.swap(false, Ordering::Relaxed);
                    if proxies_due {
                        let (connections, proxies) =
                            tokio::join!(client.connections(), client.proxies());
                        match connections {
                            Ok(snapshot) => {
                                last_connection_error = None;
                                if snapshot.total_connections == 0
                                    && !viewer_active.load(Ordering::Relaxed)
                                {
                                    interval = IDLE_METRICS_INTERVAL;
                                }
                                if tx
                                    .send(AppEvent::Connections { epoch, snapshot })
                                    .await
                                    .is_err()
                                {
                                    break;
                                }
                            }
                            Err(err) => {
                                report_clash_error(
                                    &tx,
                                    clash_api_label,
                                    &mut last_connection_error,
                                    err,
                                )
                                .await;
                            }
                        }
                        match proxies {
                            Ok(snapshot) => {
                                last_proxy_error = None;
                                if tx
                                    .send(AppEvent::Proxies { epoch, snapshot })
                                    .await
                                    .is_err()
                                {
                                    break;
                                }
                            }
                            Err(err) => {
                                report_clash_error(
                                    &tx,
                                    clash_api_label,
                                    &mut last_proxy_error,
                                    err,
                                )
                                .await;
                            }
                        }
                        next_proxies = Instant::now() + PROXIES_REFRESH_INTERVAL;
                    } else {
                        match client.connections().await {
                            Ok(snapshot) => {
                                last_connection_error = None;
                                if snapshot.total_connections == 0
                                    && !viewer_active.load(Ordering::Relaxed)
                                {
                                    interval = IDLE_METRICS_INTERVAL;
                                }
                                if tx
                                    .send(AppEvent::Connections { epoch, snapshot })
                                    .await
                                    .is_err()
                                {
                                    break;
                                }
                            }
                            Err(err) => {
                                report_clash_error(
                                    &tx,
                                    clash_api_label,
                                    &mut last_connection_error,
                                    err,
                                )
                                .await;
                            }
                        }
                    }
                    tokio::select! {
                        _ = tokio::time::sleep(interval) => {}
                        _ = metrics_wake.notified() => {}
                    }
                }
            },
        ));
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
        let client = ClashClient::new(proxy.clash.port, proxy.clash.secret.clone());
        let tag = node.tag.clone();
        if !self.metrics_state.delay_testing.insert(tag.clone()) {
            return;
        }
        let epoch = self.proxy_runtime.epoch;
        let test_url = self.config.test_url.clone();
        let label = self.text().msg_node_delay;
        let tx = self.events_tx.clone();
        self.spawn_guarded(BackgroundTask::DelayTest, async move {
            let result = client.delay(&tag, &test_url).await;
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
                    let _ = tx.send(AppEvent::Error(err.to_string())).await;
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
        let client = ClashClient::new(proxy.clash.port, proxy.clash.secret.clone());
        let test_url = self.config.test_url.clone();
        let tx = self.events_tx.clone();
        let epoch = self.proxy_runtime.epoch;
        self.metrics_state.delay_sweep_running = true;
        self.metrics_state.last_delay_sweep = Some(Instant::now());
        self.metrics_state.delay_testing = tags.iter().cloned().collect();
        self.spawn_guarded(BackgroundTask::DelaySweep, async move {
            for chunk in tags.chunks(DELAY_TEST_CONCURRENCY) {
                let mut tasks = JoinSet::new();
                for tag in chunk.iter().cloned() {
                    let client = client.clone();
                    let test_url = test_url.clone();
                    tasks.spawn(async move {
                        let result = client.delay(&tag, &test_url).await;
                        let failed = matches!(health_outcome(&result), HealthOutcome::Failed);
                        (tag, result.ok(), failed)
                    });
                }
                while let Some(result) = tasks.join_next().await {
                    if let Ok((tag, delay, failed)) = result {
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
                }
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
        self.subscription_state.pending_refresh_apply = None;
        self.reset_health_state();
    }
}
