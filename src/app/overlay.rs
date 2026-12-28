use super::*;

impl App {
    pub(super) fn edit_form(&self) -> Option<&EditForm> {
        match &self.ui_state.overlay {
            Some(Overlay::Edit(form)) => Some(form),
            _ => None,
        }
    }

    pub(super) fn edit_form_mut(&mut self) -> Option<&mut EditForm> {
        match &mut self.ui_state.overlay {
            Some(Overlay::Edit(form)) => Some(form),
            _ => None,
        }
    }

    pub(crate) fn subscription_form(&self) -> Option<&SubscriptionForm> {
        match self.edit_form() {
            Some(EditForm::Subscription(form)) => Some(form),
            _ => None,
        }
    }

    pub(super) fn subscription_form_mut(&mut self) -> Option<&mut SubscriptionForm> {
        match self.edit_form_mut() {
            Some(EditForm::Subscription(form)) => Some(form),
            _ => None,
        }
    }

    pub(crate) fn keyword_form(&self) -> Option<&KeywordForm> {
        match self.edit_form() {
            Some(EditForm::Keyword(form)) => Some(form),
            _ => None,
        }
    }

    pub(super) fn keyword_form_mut(&mut self) -> Option<&mut KeywordForm> {
        match self.edit_form_mut() {
            Some(EditForm::Keyword(form)) => Some(form),
            _ => None,
        }
    }

    pub(crate) fn settings_form(&self) -> Option<&SettingsForm> {
        match self.edit_form() {
            Some(EditForm::Settings(form)) => Some(form),
            _ => None,
        }
    }

    pub(super) fn settings_form_mut(&mut self) -> Option<&mut SettingsForm> {
        match self.edit_form_mut() {
            Some(EditForm::Settings(form)) => Some(form),
            _ => None,
        }
    }

    #[cfg(test)]
    pub fn log_detail(&self) -> Option<&crate::logging::LogLine> {
        match &self.ui_state.overlay {
            Some(Overlay::LogDetail { line, .. }) => Some(line),
            _ => None,
        }
    }

    #[cfg(test)]
    pub(crate) fn log_detail_scroll(&self) -> usize {
        match &self.ui_state.overlay {
            Some(Overlay::LogDetail { scroll, .. }) => *scroll,
            _ => 0,
        }
    }

    pub(super) fn close_overlay(&mut self) {
        if matches!(self.ui_state.overlay, Some(Overlay::Setup { .. })) {
            self.binary_state.setup.pending_install = None;
            self.binary_state.setup.message = None;
            if self.ui_state.confirm == ConfirmAction::Rollback {
                self.ui_state.confirm = ConfirmAction::None;
            }
        }
        self.ui_state.overlay = None;
        self.ui_state.log_detail_max_scroll = 0;
    }

    pub(super) fn set_edit_error(&mut self, message: String) {
        if let Some(form) = self.edit_form_mut() {
            form.set_error(Some(message));
        }
    }

    pub(super) fn save_config_changes(&mut self, mut config: Config) -> Result<(), String> {
        config.validate();
        let subscriptions_changed = self.config.subscriptions != config.subscriptions;
        config
            .save(&self.paths.config_file)
            .map_err(|err| err.to_string())?;
        self.config = config;
        if subscriptions_changed {
            self.subscription_state.apply_retry_at = None;
            self.prune_last_good_sources();
        }
        Ok(())
    }

    pub(super) fn open_language_picker(&mut self) {
        self.ui_state.overlay = Some(Overlay::LanguagePicker {
            selected: self.config.language.index(),
        });
        self.ui_state.message = None;
    }

    pub(super) fn apply_language_selection(&mut self) {
        let selected = match &self.ui_state.overlay {
            Some(Overlay::LanguagePicker { selected }) => *selected,
            _ => return,
        };
        let Some(language) = Lang::ALL.get(selected).copied() else {
            self.close_overlay();
            return;
        };
        let mut config = self.config.clone();
        config.language = language;
        if let Err(err) = self.save_config_changes(config) {
            self.ui_state.last_error = Some(err);
            self.close_overlay();
            return;
        }
        self.close_overlay();
        self.notify(self.text().settings_saved);
    }

    pub fn toggle_allow_lan(&mut self) {
        let mut config = self.config.clone();
        config.allow_lan = !config.allow_lan;
        if let Err(err) = self.save_config_changes(config) {
            self.ui_state.last_error = Some(err);
            return;
        }
        self.ui_state.selected = self.ui_state.selected.min(
            settings_items(self.config.allow_lan)
                .len()
                .saturating_sub(1),
        );
        let message = if self.config.allow_lan {
            self.lan_warning().to_string()
        } else {
            self.text().settings_saved.to_string()
        };
        self.notify(message);
        self.logger.app(
            if self.config.allow_lan {
                LogLevel::Warn
            } else {
                LogLevel::Info
            },
            format!(
                "LAN access set to {} (auth={})",
                self.config.allow_lan,
                self.config.lan_auth().is_some()
            ),
        );
        self.auto_restart_after_change();
    }

    pub(super) fn lan_warning(&self) -> &'static str {
        if self.config.lan_auth().is_some() {
            self.text().settings_lan_auth_warning
        } else {
            self.text().settings_lan_warning
        }
    }
}
