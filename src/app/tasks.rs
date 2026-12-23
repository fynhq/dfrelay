use super::*;

impl App {
    pub(super) fn spawn_guarded<F>(&self, task: BackgroundTask, fut: F)
    where
        F: std::future::Future<Output = ()> + Send + 'static,
    {
        drop(self.spawn_guarded_handle(task, fut));
    }

    pub(super) fn spawn_guarded_handle<F>(&self, task: BackgroundTask, fut: F) -> JoinHandle<()>
    where
        F: std::future::Future<Output = ()> + Send + 'static,
    {
        let tx = self.events_tx.clone();
        let logger = self.logger.clone();
        tokio::spawn(async move {
            if let Err(payload) = crate::guard::CatchUnwind::new(fut).await {
                let message = crate::guard::panic_message(payload.as_ref());
                logger.app(
                    LogLevel::Error,
                    format!("background task panicked: {message}"),
                );
                let _ = tx.send(AppEvent::BackgroundPanic { task, message }).await;
            }
        })
    }

    pub(super) fn on_background_panic(&mut self, task: BackgroundTask, message: String) {
        self.logger.app(
            LogLevel::Error,
            format!("background task {task:?} panicked: {message}"),
        );
        let text = format!("background task failed: {message}");
        self.ui_state.last_error = Some(text.clone());
        self.notify(text);
    }

    pub(super) fn sample_event_queue(&mut self, current: usize) {
        self.stats.event_queue_peak = self.stats.event_queue_peak.max(current);
        let due = self
            .stats
            .last_event_queue_log
            .is_none_or(|last| last.elapsed() >= EVENT_QUEUE_LOG_INTERVAL);
        if !due {
            return;
        }
        if self.stats.event_queue_peak >= EVENT_QUEUE_WARN_DEPTH {
            self.logger.app(
                LogLevel::Info,
                format!(
                    "event queue peak {} (current {}), {} events processed in window",
                    self.stats.event_queue_peak, current, self.stats.events_processed_window
                ),
            );
        }
        self.stats.event_queue_peak = 0;
        self.stats.events_processed_window = 0;
        self.stats.last_event_queue_log = Some(Instant::now());
    }

    pub(super) fn publish_view(&mut self) {
        self.send_view_to_viewer(false);
    }

    pub fn notify(&mut self, message: impl Into<String>) {
        self.ui_state.message = Some(message.into());
        self.ui_state.message_at = Some(Instant::now());
    }

    pub(super) fn prune_node_state(&mut self) {
        let tags: HashSet<String> = self
            .metrics_state
            .nodes
            .iter()
            .map(|node| node.tag.clone())
            .collect();
        self.metrics_state
            .node_delays
            .retain(|tag, _| tags.contains(tag));
        self.metrics_state
            .delay_testing
            .retain(|tag| tags.contains(tag));
        self.health.quality.prune(&tags);
    }

    pub(super) fn sync_preferred_node(&mut self) {
        if let Some(tag) = self.selection_state.preferred_node.clone() {
            if !self.metrics_state.nodes.iter().any(|node| node.tag == tag) {
                let name = self
                    .proxy_runtime
                    .topology
                    .name(&tag)
                    .map(|name| sanitize_owned(name.to_string()))
                    .filter(|name| !name.is_empty())
                    .map(|name| format!(" ({name})"))
                    .unwrap_or_default();
                self.selection_state.preferred_node = None;
                self.selection_state.pending_selection = None;
                self.logger.app(
                    LogLevel::Warn,
                    format!(
                        "manual node removed from subscription: {tag}{name}; falling back to auto"
                    ),
                );
                self.notify(self.text().msg_preferred_missing);
            }
        }
    }

    pub(super) fn setup_busy(&self) -> bool {
        self.binary_state.setup.downloading
            || self.binary_state.setup.rollback_in_flight
            || self.binary_state.setup.installing
    }

    pub(super) fn proxy_busy(&self) -> bool {
        matches!(
            self.proxy_runtime.status,
            ProxyStatus::Starting | ProxyStatus::Stopping
        )
    }

    #[cfg(test)]
    pub(crate) fn set_restart_in_progress_for_test(&mut self, in_progress: bool) {
        self.proxy_runtime.restart_phase = if in_progress {
            RestartPhase::Starting
        } else {
            RestartPhase::Idle
        };
    }

    pub(super) fn start_or_stop(&mut self) {
        if self.proxy_busy() {
            self.notify(self.text().msg_proxy_busy);
            return;
        }
        if self.proxy_runtime.proxy.is_some() {
            self.stop_proxy();
            return;
        }
        if self.setup_busy() {
            self.notify(self.text().setup_busy);
            return;
        }
        self.proxy_runtime.restart_attempts = 0;
        self.proxy_runtime.restart_at = None;
        self.proxy_runtime.stable_reset_at = None;
        let _ = self.start_proxy();
    }

    pub(super) fn request_restart(&mut self) {
        if self.setup_busy() {
            self.notify(self.text().setup_busy);
            return;
        }
        if self.proxy_busy() {
            self.notify(self.text().msg_proxy_busy);
            return;
        }
        if self.proxy_runtime.status != ProxyStatus::Running {
            self.notify(self.text().msg_proxy_not_running);
            return;
        }
        self.ui_state.confirm = ConfirmAction::Restart;
        self.ui_state.message = None;
    }

    pub(super) fn apply_binary_metadata(&mut self, metadata: &BinaryMetadata) {
        self.binary_state.binary_version = Some(metadata.version.clone());
        self.binary_state.binary_verified = Some(metadata.verified);
        self.binary_state.binary_sha256 = metadata.sha256.clone();
        self.binary_state.binary_installed = true;
        self.binary_state.setup.message = None;
        self.ui_state.last_error = None;
        self.refresh_previous_binary_state();
    }
}
