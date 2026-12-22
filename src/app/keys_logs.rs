use super::*;
use crate::logging::LogLine;

impl App {
    pub(super) fn open_log_detail(&mut self) {
        if let Some(line) = self.log_lines().get(self.ui_state.selected).cloned() {
            self.ui_state.overlay = Some(Overlay::LogDetail { line, scroll: 0 });
            self.ui_state.log_detail_max_scroll = 0;
        }
    }

    pub fn log_lines(&self) -> Vec<LogLine> {
        self.logger
            .recent_filtered(500, self.ui_state.log_filter, self.ui_state.log_source)
    }

    pub(super) fn log_count(&self) -> usize {
        self.logger
            .count_recent(500, self.ui_state.log_filter, self.ui_state.log_source)
    }

    pub(super) fn toggle_log_follow(&mut self) {
        self.ui_state.log_follow = !self.ui_state.log_follow;
        if self.ui_state.log_follow {
            self.ui_state.selected = self.max_selection().saturating_sub(1);
        }
        let state = if self.ui_state.log_follow {
            self.text().common_on
        } else {
            self.text().common_off
        };
        self.notify(format!("{}: {state}", self.text().logs_follow));
    }

    pub(super) fn cycle_log_timestamp(&mut self) {
        self.ui_state.log_timestamp = self.ui_state.log_timestamp.next();
    }

    pub(super) fn cycle_log_filter(&mut self) {
        self.ui_state.log_filter = self.ui_state.log_filter.next_filter();
        self.reset_log_selection();
        self.notify(format!(
            "{}: {}",
            self.text().logs_level,
            self.ui_state.log_filter.label()
        ));
    }

    pub(super) fn cycle_log_source(&mut self) {
        self.ui_state.log_source = self.ui_state.log_source.next();
        self.reset_log_selection();
        self.notify(format!(
            "{}: {}",
            self.text().logs_source,
            self.ui_state.log_source.label()
        ));
    }

    pub(super) fn reset_log_selection(&mut self) {
        let max = self.max_selection();
        if self.ui_state.log_follow {
            self.ui_state.selected = max.saturating_sub(1);
        } else {
            self.ui_state.selected = self.ui_state.selected.min(max.saturating_sub(1));
        }
    }

    pub(super) fn handle_log_detail_key(&mut self, key: KeyEvent) {
        match key.code {
            KeyCode::Esc | KeyCode::Enter | KeyCode::Char('q') => self.close_overlay(),
            KeyCode::Char('j') | KeyCode::Down => self.scroll_log_detail(1),
            KeyCode::Char('k') | KeyCode::Up => self.scroll_log_detail(-1),
            KeyCode::Char('g') | KeyCode::Home => self.scroll_log_detail_to(0),
            KeyCode::Char('G') | KeyCode::End => {
                self.scroll_log_detail_to(self.ui_state.log_detail_max_scroll)
            }
            _ => {}
        }
    }

    pub(super) fn scroll_log_detail(&mut self, delta: i32) {
        let max = self.ui_state.log_detail_max_scroll;
        if let Some(Overlay::LogDetail { scroll, .. }) = self.ui_state.overlay.as_mut() {
            *scroll = if delta >= 0 {
                scroll.saturating_add(delta as usize).min(max)
            } else {
                scroll.saturating_sub((-delta) as usize)
            };
        }
    }

    pub(super) fn scroll_log_detail_to(&mut self, offset: usize) {
        if let Some(Overlay::LogDetail { scroll, .. }) = self.ui_state.overlay.as_mut() {
            *scroll = offset.min(self.ui_state.log_detail_max_scroll);
        }
    }
}
