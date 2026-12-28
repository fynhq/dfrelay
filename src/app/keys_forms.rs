use super::*;
use crate::state::{KeywordField, SettingsAction};
use ring::rand::SecureRandom;

impl App {
    pub(super) fn open_edit_subscription_form(&mut self) {
        let Some(runtime) = self
            .subscription_state
            .subscriptions
            .get(self.ui_state.selected)
        else {
            self.notify(self.text().subscriptions_empty);
            return;
        };
        self.ui_state.overlay = Some(Overlay::Edit(EditForm::Subscription(
            SubscriptionForm::edit(&runtime.config),
        )));
        self.ui_state.message = None;
    }

    pub(super) fn request_delete_subscription(&mut self) {
        let Some(runtime) = self
            .subscription_state
            .subscriptions
            .get(self.ui_state.selected)
        else {
            return;
        };
        self.ui_state.confirm = ConfirmAction::DeleteSubscription(runtime.config.id.clone());
        self.ui_state.message = None;
        self.ui_state.message_at = None;
    }

    pub(super) fn delete_subscription(&mut self, id: &str) {
        let mut config = self.config.clone();
        let was_enabled = config
            .subscriptions
            .iter()
            .any(|subscription| subscription.id == id && subscription.enabled);
        let before = config.subscriptions.len();
        config
            .subscriptions
            .retain(|subscription| subscription.id != id);
        if config.subscriptions.len() == before {
            return;
        }
        if let Err(err) = self.save_config_changes(config) {
            self.ui_state.last_error = Some(err);
            return;
        }
        self.subscription_state.subscription_refresh_seq.remove(id);
        if self
            .subscription_state
            .pending_restart_subscription
            .as_deref()
            == Some(id)
        {
            self.subscription_state.pending_restart_subscription = None;
        }
        self.subscription_state
            .subscriptions
            .retain(|runtime| runtime.config.id != id);
        self.recompute_nodes();
        self.save_subscription_cache();
        self.refresh_last_error_from_subscriptions();
        self.notify(self.text().msg_subscription_deleted);
        if was_enabled {
            self.apply_nodes_change_to_proxy();
        }
        self.logger
            .app(LogLevel::Info, format!("subscription deleted: {id}"));
    }

    pub(super) fn handle_form_key(&mut self, key: KeyEvent) {
        match key.code {
            KeyCode::Esc => {
                self.close_overlay();
                return;
            }
            KeyCode::Enter => {
                self.save_subscription_form();
                return;
            }
            KeyCode::Tab | KeyCode::Down => {
                if let Some(form) = self.subscription_form_mut() {
                    form.focus = (form.focus + 1) % SubscriptionForm::FOCUS_COUNT;
                    form.error = None;
                }
                return;
            }
            KeyCode::BackTab | KeyCode::Up => {
                if let Some(form) = self.subscription_form_mut() {
                    form.focus = (form.focus + SubscriptionForm::FOCUS_COUNT - 1)
                        % SubscriptionForm::FOCUS_COUNT;
                    form.error = None;
                }
                return;
            }
            _ => {}
        }
        let Some(form) = self.subscription_form_mut() else {
            return;
        };
        if form.focus == 2 {
            if key.code == KeyCode::Char(' ') {
                form.enabled = !form.enabled;
                form.error = None;
            }
            return;
        }
        let input = if form.focus == 0 {
            &mut form.name
        } else {
            &mut form.url
        };
        if edit_line_input(input, &key) {
            form.error = None;
        }
    }

    pub(super) fn save_subscription_form(&mut self) {
        let Some(form) = self.subscription_form().cloned() else {
            return;
        };
        let url = form.url.trim_start_end();
        if !crate::config::valid_subscription_url(&url) {
            self.set_edit_error(self.text().subscription_form_invalid_url.to_string());
            return;
        }
        let mut name = form.name.trim_start_end();
        if name.is_empty() {
            name = default_subscription_name(&url);
        }
        let id = match form.editing_id.clone() {
            Some(id) => id,
            None => {
                let mut bytes = [0u8; 8];
                let rng = ring::rand::SystemRandom::new();
                if rng.fill(&mut bytes).is_err() {
                    self.set_edit_error(self.text().msg_random_failed.to_string());
                    return;
                }
                format!("s-{:016x}", u64::from_le_bytes(bytes))
            }
        };
        let previous = self
            .config
            .subscriptions
            .iter()
            .find(|subscription| subscription.id == id)
            .cloned();
        let was_enabled = previous
            .as_ref()
            .is_some_and(|subscription| subscription.enabled);
        let restart_needed = previous
            .as_ref()
            .is_none_or(|old| old.url != url || old.enabled != form.enabled);
        let mut updated_config = self.config.clone();
        let config = if let Some(existing) = updated_config
            .subscriptions
            .iter_mut()
            .find(|config| config.id == id)
        {
            existing.name = name.clone();
            existing.url = url;
            existing.enabled = form.enabled;
            existing.clone()
        } else {
            let config = SubscriptionConfig {
                id,
                name: name.clone(),
                url,
                enabled: form.enabled,
            };
            updated_config.subscriptions.push(config.clone());
            config
        };
        if let Err(err) = self.save_config_changes(updated_config) {
            self.set_edit_error(err);
            return;
        }
        self.close_overlay();
        let mut saved_message = format!("{}: {name}", self.text().msg_subscription_saved);
        if config.url.starts_with("http://") {
            saved_message.push_str(" · ");
            saved_message.push_str(self.text().subscription_http_warning);
        }
        self.notify(saved_message);
        self.logger.app(
            LogLevel::Info,
            format!(
                "subscription saved: {} (enabled={})",
                config.id, config.enabled
            ),
        );
        if config.enabled {
            if !self
                .subscription_state
                .subscriptions
                .iter()
                .any(|runtime| runtime.config.id == config.id)
            {
                self.subscription_state
                    .subscriptions
                    .push(empty_runtime(config.clone()));
            }
            if restart_needed {
                self.subscription_state.pending_restart_subscription = Some(config.id.clone());
            }
            self.refresh_subscription(config);
        } else {
            self.subscription_state
                .subscription_refresh_seq
                .remove(&config.id);
            let placeholder = empty_runtime(config);
            if let Some(existing) = self
                .subscription_state
                .subscriptions
                .iter_mut()
                .find(|runtime| runtime.config.id == placeholder.config.id)
            {
                *existing = placeholder;
            } else {
                self.subscription_state.subscriptions.push(placeholder);
            }
            self.recompute_nodes();
            self.save_subscription_cache();
            self.refresh_last_error_from_subscriptions();
            if was_enabled {
                self.apply_nodes_change_to_proxy();
            }
        }
    }

    pub(super) fn apply_nodes_change_to_proxy(&mut self) {
        if self.metrics_state.nodes.is_empty() {
            if self.proxy_runtime.proxy.is_some() {
                self.stop_proxy();
            }
        } else {
            self.auto_restart_after_change();
        }
    }

    pub(super) fn open_keyword_form(&mut self, field: KeywordField) {
        self.ui_state.overlay = Some(Overlay::Edit(EditForm::Keyword(KeywordForm::from_config(
            &self.config,
            field,
        ))));
        self.ui_state.message = None;
    }

    pub(super) fn activate_setting(&mut self) {
        let items = settings_items(self.config.allow_lan);
        let Some(item) = items.get(self.ui_state.selected).copied() else {
            return;
        };
        match item.action() {
            SettingsAction::CopyValue => {
                let value = self.view().setting_value(item);
                self.broadcast(ServerMsg::Copy { text: value });
                self.notify(self.text().settings_copied);
            }
            SettingsAction::OpenLanguage => self.open_language_picker(),
            SettingsAction::ToggleAllowLan => self.toggle_allow_lan(),
            SettingsAction::EditLanAuth => self.open_settings_form(),
            SettingsAction::EditKeywordsInclude => self.open_keyword_form(KeywordField::Include),
            SettingsAction::EditKeywordsExclude => self.open_keyword_form(KeywordField::Exclude),
            SettingsAction::CycleAppLogLevel => self.cycle_app_log_level(),
            SettingsAction::OpenBinary => self.open_setup_overlay(),
        }
    }

    pub(super) fn open_settings_form(&mut self) {
        self.ui_state.overlay = Some(Overlay::Edit(EditForm::Settings(SettingsForm::new(
            &self.config,
        ))));
        self.ui_state.message = None;
    }

    pub(super) fn handle_settings_form_key(&mut self, key: KeyEvent) {
        match key.code {
            KeyCode::Esc => {
                self.close_overlay();
                return;
            }
            KeyCode::Enter => {
                self.save_settings_form();
                return;
            }
            KeyCode::Tab | KeyCode::Down => {
                if let Some(form) = self.settings_form_mut() {
                    form.switch_field(true);
                    form.error = None;
                }
                return;
            }
            KeyCode::BackTab | KeyCode::Up => {
                if let Some(form) = self.settings_form_mut() {
                    form.switch_field(false);
                    form.error = None;
                }
                return;
            }
            _ => {}
        }
        let Some(form) = self.settings_form_mut() else {
            return;
        };
        if edit_line_input(form.active_input_mut(), &key) {
            form.error = None;
        }
    }

    pub(super) fn save_settings_form(&mut self) {
        let Some(form) = self.settings_form().cloned() else {
            return;
        };
        let username = form.username.trim_start_end();
        if username.contains(':') {
            self.set_edit_error(self.text().settings_invalid_username.to_string());
            return;
        }
        if username.is_empty() != form.password.value.is_empty() {
            self.set_edit_error(self.text().settings_invalid_auth.to_string());
            return;
        }
        let mut config = self.config.clone();
        config.lan_username = username;
        config.lan_password = form.password.value.clone();
        if let Err(err) = self.save_config_changes(config) {
            self.set_edit_error(err);
            return;
        }
        self.close_overlay();
        self.notify_saved_with_restart();
    }

    pub(super) fn cycle_app_log_level(&mut self) {
        let mut config = self.config.clone();
        config.app_log_level = config.app_log_level.next_filter();
        if let Err(err) = self.save_config_changes(config) {
            self.ui_state.last_error = Some(err);
            return;
        }
        self.logger
            .set_levels(self.config.app_log_level, self.config.singbox_log_level);
        self.notify(self.text().settings_saved);
    }

    pub(super) fn notify_saved_with_restart(&mut self) {
        self.notify(self.text().settings_saved);
        self.auto_restart_after_change();
    }

    pub(super) fn handle_keyword_form_key(&mut self, key: KeyEvent) {
        match key.code {
            KeyCode::Esc => {
                self.close_overlay();
                return;
            }
            KeyCode::Enter => {
                self.save_keyword_form();
                return;
            }
            _ => {}
        }
        let Some(form) = self.keyword_form_mut() else {
            return;
        };
        if edit_line_input(&mut form.value, &key) {
            form.error = None;
        }
    }

    pub(super) fn save_keyword_form(&mut self) {
        let Some(form) = self.keyword_form().cloned() else {
            return;
        };
        let keywords = parse_keyword_input(&form.value.value);
        let mut config = self.config.clone();
        match form.field {
            KeywordField::Include => config.keywords_include = keywords,
            KeywordField::Exclude => config.keywords_exclude = keywords,
        }
        if let Err(err) = self.save_config_changes(config) {
            self.set_edit_error(err);
            return;
        }
        self.close_overlay();
        let filtered = self.auto_candidate_tags().len();
        let total = self.metrics_state.nodes.len();
        let mut message =
            if self.config.keywords_include.is_empty() && self.config.keywords_exclude.is_empty() {
                format!(
                    "{}: {}",
                    self.text().settings_keywords_saved,
                    self.text().settings_keywords_all
                )
            } else {
                format!(
                    "{}: {} {}/{}",
                    self.text().settings_keywords_saved,
                    self.text().nodes_auto_candidates,
                    filtered,
                    total
                )
            };
        if filtered == 0 && total > 0 {
            message.push_str(" · ");
            message.push_str(self.text().settings_keywords_no_match);
        }
        self.notify(message);
        self.auto_restart_after_change();
        self.logger.app(
            LogLevel::Info,
            format!(
                "node keywords updated: include={} exclude={} auto={filtered}/{total}",
                self.config.keywords_include.len(),
                self.config.keywords_exclude.len()
            ),
        );
    }
}
