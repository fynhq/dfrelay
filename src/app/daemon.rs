use super::*;

impl App {
    pub async fn new(config: Config, paths: Paths, logger: Logger) -> Self {
        let binary_manager = BinaryManager::new(paths.clone());
        binary_manager.recover_install();
        let mut setup = SetupState::default();
        let locator = binary_manager.locate();
        let binary_installed = locator.is_some();
        let mut binary_version = None;
        let mut binary_verified = None;
        let mut binary_sha256 = None;
        if locator.is_none() {
            setup.candidates = binary_manager.scan_inbox().unwrap_or_default();
        } else if let Some(binary) = locator.as_ref() {
            let metadata = binary_manager.metadata();
            binary_version = binary_manager
                .version(binary)
                .await
                .ok()
                .or_else(|| metadata.as_ref().map(|metadata| metadata.version.clone()));
            binary_verified = metadata.as_ref().map(|metadata| metadata.verified);
            binary_sha256 = metadata
                .as_ref()
                .and_then(|metadata| metadata.sha256.clone());
        }
        let overlay = if locator.is_none() {
            Some(Overlay::Setup { selected: 0 })
        } else {
            None
        };
        let mut cached_subscriptions =
            subscription::cache::load(&paths.subscription_cache(), &config.subscriptions);
        for subscription_config in &config.subscriptions {
            if !cached_subscriptions
                .iter()
                .any(|runtime| runtime.config.id == subscription_config.id)
            {
                cached_subscriptions.push(empty_runtime(subscription_config.clone()));
            }
        }
        let cached_nodes = merge_nodes(&cached_subscriptions);
        let startup_cache_fresh = cached_subscription_age(&cached_subscriptions)
            .is_some_and(|age| age < SUBSCRIPTION_STARTUP_MAX_AGE);
        let has_enabled = config.enabled_subscriptions().next().is_some();
        let mut last_good_state = LastGoodState::default();
        let startup_nodes = match last_good::load(&paths, &config.subscriptions) {
            Ok(Some(loaded)) => {
                logger.app(
                    LogLevel::Info,
                    format!(
                        "loaded last-known-good plan: {} nodes from {} subscriptions",
                        loaded.nodes.len(),
                        loaded.source_count
                    ),
                );
                last_good_state.loaded = true;
                last_good_state.sources = loaded.sources;
                last_good_state.saved_at = Some(loaded.saved_at);
                last_good_state.source_count = loaded.source_count;
                last_good_state.node_count = loaded.nodes.len();
                loaded.nodes
            }
            Ok(None) => cached_nodes,
            Err(err) => {
                logger.app(
                    LogLevel::Warn,
                    format!("last-known-good unavailable: {err}"),
                );
                last_good_state.last_error = Some(err);
                cached_nodes
            }
        };
        let (events_tx, events_rx) = mpsc::channel(EVENT_CHANNEL_CAPACITY);
        let mut app = Self {
            config,
            paths,
            logger,
            ui_state: UiState {
                overlay,
                ..UiState::default()
            },
            proxy_runtime: ProxyRuntime::default(),
            metrics_state: MetricsState {
                nodes: startup_nodes,
                local_ips: netinfo::local_addresses(false),
                ..MetricsState::default()
            },
            subscription_state: SubscriptionState {
                subscriptions: cached_subscriptions,
                last_subscription_refresh: startup_cache_fresh.then(Instant::now),
                last_subscription_refresh_wall: startup_cache_fresh.then(jiff::Timestamp::now),
                subscription_refresh_backoff: SUBSCRIPTION_REFRESH_MIN_BACKOFF,
                ..SubscriptionState::default()
            },
            binary_state: BinaryState {
                binary_version,
                binary_verified,
                binary_sha256,
                binary_installed,
                setup,
                ..BinaryState::default()
            },
            managed: false,
            service: None,
            should_quit: false,
            daemon_started_at: Instant::now(),
            last_wall_tick: jiff::Timestamp::now(),
            last_metrics_stale: false,
            last_log_generation: 0,
            health: HealthState::default(),
            startup_lkg_active: last_good_state.loaded,
            last_good: last_good_state,
            stats: RuntimeStats::default(),
            selection_state: SelectionState::default(),
            binary_manager,
            events_tx,
            events_rx,
            event_queue_pressure: Arc::new(ipc::EventQueuePressure::new()),
            clients: HashMap::new(),
            last_published_view: None,
        };
        if has_enabled && !startup_cache_fresh {
            app.refresh_subscriptions();
        }
        app.refresh_previous_binary_state();
        app.maybe_check_binary_update();
        app
    }

    pub async fn run_daemon(
        &mut self,
        listener: UnixListener,
        socket_path: PathBuf,
        managed: bool,
        service: Option<ServiceIdentity>,
    ) -> io::Result<()> {
        self.managed = managed;
        self.service = service;
        ipc::spawn_listener(
            listener,
            self.events_tx.clone(),
            self.event_queue_pressure.clone(),
        );
        spawn_signal_handler(self.events_tx.clone());
        let _ = self.events_tx.send(AppEvent::AutoStart).await;
        let mut ticker = tokio::time::interval(Duration::from_millis(250));
        let loop_result = crate::guard::CatchUnwind::new(async {
            loop {
                let queued = self.events_rx.len();
                self.event_queue_pressure.update(queued);
                self.sample_event_queue(queued);
                let mut publish = false;
                tokio::select! {
                    maybe_event = self.events_rx.recv() => {
                        if let Some(event) = maybe_event {
                            self.stats.events_processed_window += 1;
                            self.handle_event(event).await;
                            for _ in 0..32 {
                                let Ok(event) = self.events_rx.try_recv() else {
                                    break;
                                };
                                self.stats.events_processed_window += 1;
                                self.handle_event(event).await;
                            }
                            publish = true;
                        }
                    }
                    _ = ticker.tick() => {
                        publish = self.on_tick().await;
                    }
                }
                if publish {
                    self.publish_view();
                }
                if self.should_quit {
                    break;
                }
            }
        })
        .await;
        let panic_message = loop_result
            .err()
            .map(|payload| crate::guard::panic_message(payload.as_ref()));
        if let Some(message) = panic_message.as_deref() {
            self.logger.app(
                LogLevel::Error,
                format!("daemon event loop panicked: {message}"),
            );
        }
        self.broadcast(ServerMsg::Shutdown);
        self.clients.clear();
        self.abort_metrics_tasks();
        if let Some(mut task) = self.proxy_runtime.start_task.take() {
            if tokio::time::timeout(Duration::from_secs(3), &mut task)
                .await
                .is_err()
            {
                self.logger.app(
                    LogLevel::Error,
                    "proxy start task did not finish during shutdown; aborting",
                );
                task.abort();
                let _ = task.await;
            }
        }
        let mut completed_start = None;
        while let Ok(event) = self.events_rx.try_recv() {
            if let AppEvent::ProxyStarted {
                epoch,
                result: Ok(proxy),
                ..
            } = event
            {
                if epoch == self.proxy_runtime.epoch {
                    completed_start = Some(proxy);
                }
            }
        }
        if let Some(mut proxy) = self.proxy_runtime.proxy.take().or(completed_start) {
            let logger = self.logger.clone();
            match tokio::time::timeout(
                Duration::from_secs(6),
                supervisor::stop(&mut proxy, &logger),
            )
            .await
            {
                Ok(supervisor::StopOutcome::Confirmed) => {}
                Ok(supervisor::StopOutcome::Unconfirmed) => self.logger.app(
                    LogLevel::Warn,
                    "sing-box stop unconfirmed during daemon shutdown",
                ),
                Err(_) => self.logger.app(
                    LogLevel::Error,
                    "sing-box stop timed out during daemon shutdown",
                ),
            }
        }
        if let Some(mut task) = self.proxy_runtime.stop_task.take() {
            if tokio::time::timeout(Duration::from_secs(6), &mut task)
                .await
                .is_err()
            {
                self.logger.app(
                    LogLevel::Error,
                    "proxy stop task did not finish during shutdown; aborting",
                );
                task.abort();
                let _ = task.await;
            }
        }
        self.logger.flush();
        let _ = std::fs::remove_file(&socket_path);
        daemon_exit_result(panic_message.as_deref())
    }
}

fn spawn_signal_handler(tx: Sender<AppEvent>) {
    tokio::spawn(async move {
        #[cfg(unix)]
        {
            use tokio::signal::unix::{signal, SignalKind};
            let mut terminate = match signal(SignalKind::terminate()) {
                Ok(stream) => stream,
                Err(_) => return,
            };
            let mut interrupt = match signal(SignalKind::interrupt()) {
                Ok(stream) => stream,
                Err(_) => return,
            };
            tokio::select! {
                _ = terminate.recv() => {}
                _ = interrupt.recv() => {}
            }
        }
        #[cfg(not(unix))]
        {
            let _ = tokio::signal::ctrl_c().await;
        }
        let _ = tx.send(AppEvent::DaemonSignal).await;
    });
}
