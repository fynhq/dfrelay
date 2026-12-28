use super::*;

impl App {
    pub(super) fn ack_pending_start(&mut self, ok: bool, message: impl Into<String>) {
        let message = message.into();
        for client_id in std::mem::take(&mut self.selection_state.pending_start) {
            self.ack(client_id, ok, message.clone());
        }
    }

    pub(super) fn handle_start_request(&mut self, client_id: Option<u64>) {
        if let Some(client_id) = client_id {
            if !self.clients.contains_key(&client_id) {
                return;
            }
        }
        if self.proxy_runtime.status == ProxyStatus::Running {
            if let Some(client_id) = client_id {
                self.ack(client_id, true, "proxy is already running");
            } else {
                self.selection_state.pending_auto_start = false;
            }
            return;
        }
        if self.proxy_busy() {
            if let Some(client_id) = client_id {
                if self.proxy_runtime.status == ProxyStatus::Starting {
                    self.selection_state.pending_start.insert(client_id);
                } else {
                    self.ack(client_id, false, "proxy state is changing");
                }
            }
            return;
        }
        if self.setup_busy() {
            if let Some(client_id) = client_id {
                self.ack(client_id, false, "binary setup is in progress");
            }
            return;
        }
        if self.metrics_state.nodes.is_empty() {
            if let Some(client_id) = client_id {
                self.selection_state.pending_start.insert(client_id);
            } else {
                self.selection_state.pending_auto_start = true;
            }
            if self.subscription_state.refreshing_subscriptions {
                return;
            }
            if self.config.enabled_subscriptions().next().is_some() {
                self.refresh_subscriptions();
                return;
            }
            self.ack_pending_start(false, "no nodes available");
            self.selection_state.pending_auto_start = false;
            if client_id.is_none() {
                self.ui_state.last_error = Some(self.text().no_nodes.to_string());
                self.logger
                    .app(LogLevel::Warn, "auto-start: no nodes available");
            }
            return;
        }
        if client_id.is_none() {
            self.selection_state.pending_auto_start = true;
        }
        match self.start_proxy() {
            Ok(()) => {
                self.selection_state.pending_auto_start = false;
                if let Some(client_id) = client_id {
                    self.selection_state.pending_start.insert(client_id);
                } else {
                    self.logger
                        .app(LogLevel::Info, "auto-start: starting proxy");
                }
            }
            Err(err) => {
                self.selection_state.pending_auto_start = false;
                if let Some(client_id) = client_id {
                    self.ack(client_id, false, err);
                } else {
                    self.logger
                        .app(LogLevel::Warn, format!("auto-start: {err}"));
                }
            }
        }
    }

    pub(super) fn retry_pending_start(&mut self) {
        let has_client = !self.selection_state.pending_start.is_empty();
        let has_auto = self.selection_state.pending_auto_start;
        if !has_client && !has_auto {
            return;
        }
        if self.proxy_runtime.status == ProxyStatus::Running || self.proxy_runtime.proxy.is_some() {
            self.selection_state.pending_auto_start = false;
            self.ack_pending_start(true, "proxy is already running");
            return;
        }
        if self.metrics_state.nodes.is_empty() {
            if self.subscription_state.refreshing_subscriptions {
                return;
            }
            self.ack_pending_start(false, "no nodes available");
            self.selection_state.pending_auto_start = false;
            if has_auto && self.ui_state.last_error.is_none() {
                self.ui_state.last_error = Some(self.text().no_nodes.to_string());
                self.logger
                    .app(LogLevel::Warn, "auto-start: no nodes available");
            }
            return;
        }
        if self.proxy_busy() {
            return;
        }
        if self.setup_busy() {
            return;
        }
        match self.start_proxy_quiet() {
            Ok(()) => {
                self.selection_state.pending_auto_start = false;
            }
            Err(err) => {
                self.selection_state.pending_auto_start = false;
                if has_client {
                    self.ack_pending_start(false, err);
                } else {
                    self.logger
                        .app(LogLevel::Warn, format!("auto-start: {err}"));
                }
            }
        }
    }
}
