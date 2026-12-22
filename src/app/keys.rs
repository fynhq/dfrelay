use super::*;
use crate::state::{OverlayKind, MAIN_PAGES};
use std::time::Instant;

impl App {
    pub(super) fn handle_paste(&mut self, text: String) {
        if self.proxy_runtime.restart_phase.in_progress()
            || self.binary_state.setup.pending_install.is_some()
            || self.ui_state.confirm != ConfirmAction::None
        {
            return;
        }
        let Some(form) = self.edit_form_mut() else {
            return;
        };
        match form {
            EditForm::Subscription(form) => {
                let focus = form.focus;
                let input = match focus {
                    0 => &mut form.name,
                    1 => &mut form.url,
                    _ => return,
                };
                if input.insert_text(&text) {
                    form.error = None;
                }
            }
            EditForm::Keyword(form) => {
                if form.value.insert_text(&text) {
                    form.error = None;
                }
            }
            EditForm::Settings(form) => {
                if form.active_input_mut().insert_text(&text) {
                    form.error = None;
                }
            }
        }
    }

    pub(super) fn handle_key(&mut self, key: KeyEvent) {
        if key.code == KeyCode::Char('c') && key.modifiers.contains(KeyModifiers::CONTROL) {
            if self.ui_state.overlay.is_some() {
                self.close_overlay();
                return;
            }
            self.ui_state.confirm = ConfirmAction::None;
            self.binary_state.setup.pending_install = None;
            self.binary_state.setup.message = None;
            self.detach_clients();
            return;
        }
        if self.proxy_runtime.restart_phase.in_progress() {
            if key.code == KeyCode::Char('q') {
                self.detach_clients();
            }
            return;
        }
        if key
            .modifiers
            .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT)
        {
            return;
        }
        if self.ui_state.confirm == ConfirmAction::Rollback {
            self.handle_confirm_key(key);
            return;
        }
        if self.binary_state.setup.pending_install.is_some() {
            if key.code == KeyCode::Enter {
                self.install_selected();
            } else {
                self.binary_state.setup.pending_install = None;
                self.binary_state.setup.message = None;
            }
            return;
        }
        if let Some(kind) = self.ui_state.overlay.as_ref().map(Overlay::kind) {
            self.handle_overlay_key(kind, key);
            return;
        }
        if matches!(
            self.ui_state.confirm,
            ConfirmAction::Restart | ConfirmAction::DeleteSubscription(_)
        ) {
            self.handle_confirm_key(key);
            return;
        }
        if self.ui_state.page == Page::Dashboard {
            match key.code {
                KeyCode::Char('j') | KeyCode::Down => {
                    self.ui_state.dashboard_scroll = self
                        .ui_state
                        .dashboard_scroll
                        .saturating_add(1)
                        .min(self.ui_state.dashboard_max_scroll);
                    return;
                }
                KeyCode::Char('k') | KeyCode::Up => {
                    self.ui_state.dashboard_scroll =
                        self.ui_state.dashboard_scroll.saturating_sub(1);
                    return;
                }
                KeyCode::Char('g') | KeyCode::Home => {
                    self.ui_state.dashboard_scroll = 0;
                    return;
                }
                KeyCode::Char('G') | KeyCode::End => {
                    self.ui_state.dashboard_scroll = self.ui_state.dashboard_max_scroll;
                    return;
                }
                _ => {}
            }
        }
        if self.ui_state.page == Page::Help {
            match key.code {
                KeyCode::Char('j') | KeyCode::Down => {
                    self.ui_state.help_scroll = self
                        .ui_state
                        .help_scroll
                        .saturating_add(1)
                        .min(self.ui_state.help_max_scroll);
                    return;
                }
                KeyCode::Char('k') | KeyCode::Up => {
                    self.ui_state.help_scroll = self.ui_state.help_scroll.saturating_sub(1);
                    return;
                }
                KeyCode::Char('g') | KeyCode::Home => {
                    self.ui_state.help_scroll = 0;
                    return;
                }
                KeyCode::Char('G') | KeyCode::End => {
                    self.ui_state.help_scroll = self.ui_state.help_max_scroll;
                    return;
                }
                _ => {}
            }
        }
        match key.code {
            KeyCode::Char('q') => self.detach_clients(),
            KeyCode::Esc => {
                if self.ui_state.page == Page::Help {
                    self.return_from_help();
                }
            }
            KeyCode::Char('l') | KeyCode::Right => {
                let target = if MAIN_PAGES.contains(&self.ui_state.page) {
                    self.ui_state.page.next_main()
                } else {
                    Page::Dashboard
                };
                self.switch_page(target);
            }
            KeyCode::Char('h') | KeyCode::Left => {
                let target = if MAIN_PAGES.contains(&self.ui_state.page) {
                    self.ui_state.page.previous_main()
                } else {
                    Page::Settings
                };
                self.switch_page(target);
            }
            KeyCode::Char('?') => self.toggle_help(),
            KeyCode::Char('L') => self.open_language_picker(),
            KeyCode::Char('s') => self.start_or_stop(),
            KeyCode::Char('R') => self.request_restart(),
            KeyCode::Char('r') => self.refresh_current(),
            KeyCode::Char('d') if self.ui_state.page == Page::Subscriptions => {
                self.request_delete_subscription();
            }
            KeyCode::Char('n') if self.ui_state.page == Page::Subscriptions => {
                self.ui_state.overlay = Some(Overlay::Edit(EditForm::Subscription(
                    SubscriptionForm::new(),
                )));
                self.ui_state.message = None;
            }
            KeyCode::Char('e') if self.ui_state.page == Page::Subscriptions => {
                self.open_edit_subscription_form();
            }
            KeyCode::Char('j') | KeyCode::Down => self.move_selection(1),
            KeyCode::Char('k') | KeyCode::Up => self.move_selection(-1),
            KeyCode::Char('g') | KeyCode::Home => self.jump_selection(false),
            KeyCode::Char('G') | KeyCode::End => self.jump_selection(true),
            KeyCode::Char('f') if self.ui_state.page == Page::Logs => self.toggle_log_follow(),
            KeyCode::Char('d') if self.ui_state.page == Page::Logs => self.cycle_log_timestamp(),
            KeyCode::Char('v') if self.ui_state.page == Page::Logs => self.cycle_log_filter(),
            KeyCode::Char('x') if self.ui_state.page == Page::Logs => self.cycle_log_source(),
            KeyCode::Char('c') if self.ui_state.page == Page::Logs => {
                self.logger.clear_view();
                self.ui_state.selected = 0;
                self.ui_state.log_follow = true;
            }
            KeyCode::Char('a') if self.ui_state.page == Page::Nodes => self.select_node_auto(),
            KeyCode::Char('n') if self.ui_state.page == Page::Nodes => self.toggle_node_sort(),
            KeyCode::Char('t') if self.ui_state.page == Page::Nodes => self.test_node_delay(),
            KeyCode::Enter => self.handle_enter(),
            _ => {}
        }
    }

    fn handle_confirm_key(&mut self, key: KeyEvent) {
        let action = self.ui_state.confirm.clone();
        self.ui_state.confirm = ConfirmAction::None;
        match action {
            ConfirmAction::Restart => {
                if key.code == KeyCode::Char('R') {
                    self.perform_restart();
                }
            }
            ConfirmAction::Rollback => {
                if key.code == KeyCode::Char('b') {
                    self.perform_rollback();
                }
            }
            ConfirmAction::DeleteSubscription(id) => {
                if key.code == KeyCode::Char('d') {
                    self.delete_subscription(&id);
                }
            }
            ConfirmAction::None => {}
        }
    }

    pub(super) fn handle_enter(&mut self) {
        match self.ui_state.page {
            Page::Dashboard => {
                if self.ui_state.last_error.is_some() {
                    self.switch_page(Page::Logs);
                }
            }
            Page::Nodes => self.select_node(),
            Page::Subscriptions => self.open_edit_subscription_form(),
            Page::Connections => self.copy_connection_target(),
            Page::Logs => self.open_log_detail(),
            Page::Settings => self.activate_setting(),
            _ => {}
        }
    }

    pub(super) fn handle_overlay_key(&mut self, kind: OverlayKind, key: KeyEvent) {
        match kind {
            OverlayKind::Subscription => self.handle_form_key(key),
            OverlayKind::Keyword => self.handle_keyword_form_key(key),
            OverlayKind::Settings => self.handle_settings_form_key(key),
            OverlayKind::Setup => self.handle_setup_overlay_key(key),
            OverlayKind::LogDetail => self.handle_log_detail_key(key),
            OverlayKind::Language => self.handle_language_picker_key(key),
        }
    }

    pub(super) fn refresh_current(&mut self) {
        match self.ui_state.page {
            Page::Nodes => self.maybe_test_node_delays(true),
            Page::Subscriptions | Page::Dashboard => self.refresh_subscriptions(),
            _ => {
                self.metrics_state.local_ips = netinfo::local_addresses(false);
                self.metrics_state.last_local_ips = Instant::now();
            }
        }
        self.refresh_proxy_ips();
    }
}
