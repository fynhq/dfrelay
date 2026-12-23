use super::*;
use crate::singbox::binary::is_newer_version;

// Only download when no binary is installed or the resolved release is strictly newer.
pub(super) fn download_needed(current: Option<&str>, latest: Option<&str>) -> bool {
    current.is_none_or(|current| latest.is_some_and(|latest| is_newer_version(latest, current)))
}

impl App {
    pub(super) fn refresh_previous_binary_state(&mut self) {
        let available = self.paths.previous_binary().is_file();
        self.binary_state.previous_binary_available = available;
        self.binary_state.previous_binary_version = if available {
            self.binary_manager
                .previous_metadata()
                .map(|metadata| metadata.version)
        } else {
            None
        };
    }

    pub(super) fn maybe_check_binary_update(&mut self) {
        if self.binary_state.update_check_in_flight || !self.binary_state.binary_installed {
            return;
        }
        if self
            .binary_state
            .last_update_check
            .is_some_and(|at| at.elapsed() < UPDATE_CHECK_INTERVAL)
        {
            return;
        }
        self.binary_state.update_check_in_flight = true;
        self.binary_state.last_update_check = Some(Instant::now());
        let manager = self.binary_manager.clone();
        let config = self.config.clone();
        let tx = self.events_tx.clone();
        self.spawn_guarded(BackgroundTask::BinaryUpdateCheck, async move {
            let result = match catch_panic(manager.latest_version(&config)).await {
                Ok(result) => result.map_err(|err| err.to_string()),
                Err(message) => Err(message),
            };
            let _ = tx.send(AppEvent::UpdateCheckDone(result)).await;
        });
    }

    pub(super) fn request_rollback(&mut self) {
        if self.setup_busy() {
            self.notify(self.text().setup_busy);
            return;
        }
        if !self.paths.previous_binary().is_file() {
            self.notify(self.text().msg_rollback_unavailable);
            return;
        }
        self.ui_state.confirm = ConfirmAction::Rollback;
        self.ui_state.message = None;
    }

    pub(super) fn perform_rollback(&mut self) {
        if self.setup_busy() {
            self.notify(self.text().setup_busy);
            return;
        }
        if !self.paths.previous_binary().is_file() {
            self.notify(self.text().msg_rollback_unavailable);
            return;
        }
        self.binary_state.setup.rollback_in_flight = true;
        self.binary_state.setup.message = None;
        let manager = self.binary_manager.clone();
        let logger = self.logger.clone();
        let tx = self.events_tx.clone();
        self.spawn_guarded(BackgroundTask::BinaryRollback, async move {
            let result = match catch_panic(manager.rollback(&logger)).await {
                Ok(result) => result.map_err(|err| err.to_string()),
                Err(message) => Err(message),
            };
            let _ = tx.send(AppEvent::RollbackDone(result)).await;
        });
    }

    pub(super) fn start_download(&mut self) {
        if self.binary_state.setup.downloading || self.binary_state.setup.installing {
            return;
        }
        if self.binary_state.setup.rollback_in_flight {
            self.notify(self.text().setup_busy);
            return;
        }
        let current = if self.paths.binary().is_file() {
            self.binary_state.binary_version.clone()
        } else {
            None
        };
        let latest = self.binary_state.latest_binary_version.as_deref();
        if !download_needed(current.as_deref(), latest) {
            self.notify(format!(
                "{} {}",
                self.text().setup_current_version,
                current.as_deref().unwrap_or_default()
            ));
            return;
        }
        self.binary_state.setup.downloading = true;
        self.binary_state.setup.message = None;
        let config = self.config.clone();
        let logger = self.logger.clone();
        let manager = self.binary_manager.clone();
        let tx = self.events_tx.clone();
        self.spawn_guarded(BackgroundTask::BinaryDownload, async move {
            let result = match catch_panic(manager.download_latest(&config, &logger)).await {
                Ok(result) => result.map_err(|err| err.to_string()),
                Err(message) => Err(message),
            };
            let _ = tx.send(AppEvent::DownloadDone(result)).await;
        });
    }

    pub(super) fn install_selected(&mut self) {
        if self.binary_state.setup.downloading || self.binary_state.setup.installing {
            return;
        }
        if self.binary_state.setup.rollback_in_flight {
            self.notify(self.text().setup_busy);
            return;
        }
        let Some(selected) = self.setup_overlay_selected() else {
            return;
        };
        let Some(candidate) = self.binary_state.setup.candidates.get(selected).cloned() else {
            return;
        };
        if !candidate.has_checksum
            && self.binary_state.setup.pending_install.as_ref() != Some(&candidate.path)
        {
            self.binary_state.setup.pending_install = Some(candidate.path.clone());
            self.binary_state.setup.message = None;
            return;
        }
        self.binary_state.setup.pending_install = None;
        self.binary_state.setup.installing = true;
        self.binary_state.setup.message = None;
        let manager = self.binary_manager.clone();
        let logger = self.logger.clone();
        let tx = self.events_tx.clone();
        let path = candidate.path.clone();
        self.spawn_guarded(BackgroundTask::BinaryInstall, async move {
            let result = match catch_panic(manager.install_from_inbox(&path, &logger)).await {
                Ok(result) => result.map_err(|err| err.to_string()),
                Err(message) => Err(message),
            };
            let _ = tx.send(AppEvent::InstallDone(result)).await;
        });
    }

    pub(super) fn handle_download_done(&mut self, result: Result<BinaryMetadata, String>) {
        self.binary_state.setup.downloading = false;
        match result {
            Ok(metadata) => {
                self.binary_state.latest_binary_version = Some(metadata.version.clone());
                self.binary_state.last_update_check = Some(Instant::now());
                self.apply_binary_metadata(&metadata);
                self.notify(format!(
                    "{} {}",
                    self.text().msg_binary_installed,
                    metadata.version
                ));
                self.close_overlay();
                self.switch_page(Page::Dashboard);
                self.auto_restart_after_change();
            }
            Err(err) => {
                self.binary_state.setup.message =
                    Some(format!("{}: {err}", self.text().setup_failed));
                self.ui_state.last_error = Some(err);
            }
        }
    }

    pub(super) fn handle_install_done(&mut self, result: Result<BinaryMetadata, String>) {
        self.binary_state.setup.installing = false;
        match result {
            Ok(metadata) => {
                self.binary_state.latest_binary_version = None;
                self.binary_state.last_update_check = None;
                self.binary_state.setup.pending_install = None;
                self.apply_binary_metadata(&metadata);
                self.notify(format!(
                    "{} {}",
                    self.text().msg_binary_installed,
                    metadata.version
                ));
                self.close_overlay();
                self.switch_page(Page::Dashboard);
                self.maybe_check_binary_update();
                self.auto_restart_after_change();
            }
            Err(err) => {
                self.binary_state.setup.message =
                    Some(format!("{}: {err}", self.text().setup_failed));
                self.ui_state.last_error = Some(err);
            }
        }
    }

    pub(super) fn handle_update_check_done(&mut self, result: Result<String, String>) {
        self.binary_state.update_check_in_flight = false;
        match result {
            Ok(version) => {
                self.logger.app(
                    LogLevel::Info,
                    format!("latest sing-box release: {version}"),
                );
                self.binary_state.latest_binary_version = Some(version);
            }
            Err(err) => {
                self.logger.app(
                    LogLevel::Debug,
                    format!("sing-box update check failed: {err}"),
                );
            }
        }
    }

    pub(super) fn handle_rollback_done(&mut self, result: Result<BinaryMetadata, String>) {
        self.binary_state.setup.rollback_in_flight = false;
        if self.ui_state.confirm == ConfirmAction::Rollback {
            self.ui_state.confirm = ConfirmAction::None;
        }
        match result {
            Ok(metadata) => {
                self.apply_binary_metadata(&metadata);
                self.notify(format!(
                    "{} {}",
                    self.text().msg_binary_switched,
                    metadata.version
                ));
                self.logger.app(
                    LogLevel::Info,
                    format!("switched sing-box binary to {}", metadata.version),
                );
                self.auto_restart_after_change();
            }
            Err(err) => {
                self.binary_state.setup.message =
                    Some(format!("{}: {err}", self.text().setup_switch_failed));
                self.ui_state.last_error = Some(err);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::download_needed;

    #[test]
    fn download_is_allowed_without_a_current_version_or_for_a_newer_release() {
        assert!(download_needed(None, None));
        assert!(download_needed(None, Some("1.14.4")));
        assert!(download_needed(Some("1.14.4"), Some("1.15.0")));
        assert!(download_needed(Some("1.15.0-alpha.1"), Some("1.15.0")));
    }

    #[test]
    fn download_is_blocked_for_the_same_or_an_older_release() {
        assert!(!download_needed(Some("1.15.0"), Some("1.15.0")));
        assert!(!download_needed(Some("1.15.0"), Some("1.14.4")));
        assert!(!download_needed(Some("1.15.0"), None));
    }
}
