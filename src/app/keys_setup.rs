use super::*;
use crate::i18n::Lang;

impl App {
    pub(super) fn open_setup_overlay(&mut self) {
        self.close_overlay();
        self.ui_state.overlay = Some(Overlay::Setup { selected: 0 });
        self.binary_state.setup.pending_install = None;
        self.refresh_inbox_candidates();
        self.refresh_previous_binary_state();
        self.maybe_check_binary_update();
    }

    fn refresh_inbox_candidates(&mut self) {
        match self.binary_manager.scan_inbox() {
            Ok(candidates) => {
                self.binary_state.setup.candidates = candidates;
                self.binary_state.setup.message = None;
            }
            Err(err) => {
                self.binary_state.setup.candidates = Vec::new();
                self.binary_state.setup.message =
                    Some(format!("{}: {err}", self.text().setup_failed));
            }
        }
    }

    pub(super) fn setup_overlay_selected(&self) -> Option<usize> {
        match &self.ui_state.overlay {
            Some(Overlay::Setup { selected }) => Some(*selected),
            _ => None,
        }
    }

    pub(super) fn move_setup_selection(&mut self, delta: i32) {
        let count = self.binary_state.setup.candidates.len();
        if let Some(Overlay::Setup { selected }) = self.ui_state.overlay.as_mut() {
            if count == 0 {
                *selected = 0;
                return;
            }
            let next = *selected as i32 + delta;
            *selected = next.clamp(0, count as i32 - 1) as usize;
        }
    }

    pub(super) fn jump_setup_selection(&mut self, bottom: bool) {
        let count = self.binary_state.setup.candidates.len();
        if let Some(Overlay::Setup { selected }) = self.ui_state.overlay.as_mut() {
            *selected = if bottom { count.saturating_sub(1) } else { 0 };
        }
    }

    pub(super) fn rescan_inbox(&mut self) {
        self.refresh_inbox_candidates();
        if let Some(Overlay::Setup { selected }) = self.ui_state.overlay.as_mut() {
            *selected = 0;
        }
    }

    pub(super) fn handle_setup_overlay_key(&mut self, key: KeyEvent) {
        match key.code {
            KeyCode::Esc | KeyCode::Char('q') => self.close_overlay(),
            KeyCode::Char('j') | KeyCode::Down => self.move_setup_selection(1),
            KeyCode::Char('k') | KeyCode::Up => self.move_setup_selection(-1),
            KeyCode::Char('g') | KeyCode::Home => self.jump_setup_selection(false),
            KeyCode::Char('G') | KeyCode::End => self.jump_setup_selection(true),
            KeyCode::Enter => self.install_selected(),
            KeyCode::Char('d') => self.start_download(),
            KeyCode::Char('b') => self.request_rollback(),
            KeyCode::Char('p') => self.copy_binary_path(),
            KeyCode::Char('r') => self.rescan_inbox(),
            _ => {}
        }
    }

    pub(super) fn handle_language_picker_key(&mut self, key: KeyEvent) {
        match key.code {
            KeyCode::Esc | KeyCode::Char('q') => self.close_overlay(),
            KeyCode::Char('j') | KeyCode::Down => self.move_language_selection(1),
            KeyCode::Char('k') | KeyCode::Up => self.move_language_selection(-1),
            KeyCode::Char('g') | KeyCode::Home => self.jump_language_selection(false),
            KeyCode::Char('G') | KeyCode::End => self.jump_language_selection(true),
            KeyCode::Enter => self.apply_language_selection(),
            _ => {}
        }
    }

    fn move_language_selection(&mut self, delta: i32) {
        if let Some(Overlay::LanguagePicker { selected }) = self.ui_state.overlay.as_mut() {
            let next = (*selected as i32 + delta).clamp(0, Lang::ALL.len() as i32 - 1);
            *selected = next as usize;
        }
    }

    fn jump_language_selection(&mut self, bottom: bool) {
        if let Some(Overlay::LanguagePicker { selected }) = self.ui_state.overlay.as_mut() {
            *selected = if bottom { Lang::ALL.len() - 1 } else { 0 };
        }
    }
}
