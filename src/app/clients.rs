use super::*;

impl App {
    pub(super) fn ack(&self, client_id: u64, ok: bool, message: impl Into<String>) {
        if let Some(client) = self.clients.get(&client_id) {
            let _ = client.tx.try_send(ServerMsg::Ack {
                ok,
                message: message.into(),
            });
        }
    }

    pub(super) fn broadcast(&self, message: ServerMsg) {
        for client in self.clients.values().filter(|client| client.viewer) {
            let _ = client.tx.try_send(message.clone());
        }
    }

    pub(super) fn has_viewer(&self) -> bool {
        self.metrics_state.viewer_active.load(Ordering::Relaxed)
    }

    pub(super) fn request_metrics_refresh(&self) {
        self.metrics_state
            .proxies_refresh
            .store(true, Ordering::Relaxed);
        self.metrics_state.metrics_wake.notify_one();
    }

    pub(super) fn send_view_to_viewer(&mut self, force: bool) {
        if !self.has_viewer() {
            return;
        }
        let view = Arc::new(self.view());
        if !force
            && self
                .last_published_view
                .as_deref()
                .is_some_and(|previous| previous == view.as_ref())
        {
            return;
        }
        self.last_published_view = Some(view.clone());
        for client in self.clients.values().filter(|client| client.viewer) {
            client.tx.send_view(view.clone());
        }
    }
}
