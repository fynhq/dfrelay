use super::*;
use std::time::{Duration, Instant};

impl App {
    pub(super) fn toggle_help(&mut self) {
        if self.ui_state.page == Page::Help {
            self.return_from_help();
            return;
        }
        self.ui_state.help_return = Some(self.ui_state.page);
        self.ui_state.help_scroll = 0;
        self.switch_page(Page::Help);
    }

    pub(super) fn return_from_help(&mut self) {
        let target = self.ui_state.help_return.take().unwrap_or(Page::Dashboard);
        self.ui_state.help_scroll = 0;
        self.switch_page(target);
    }

    pub(super) fn copy_binary_path(&mut self) {
        let path = self.paths.binary().display().to_string();
        self.broadcast(ServerMsg::Copy { text: path });
        self.notify(self.text().settings_copied);
    }

    pub(super) fn copy_connection_target(&mut self) {
        let Some(cursor) = self.connection_cursor_id() else {
            return;
        };
        let Some(connection) = self
            .metrics_state
            .metrics
            .connections
            .iter()
            .find(|connection| connection.id == cursor)
        else {
            return;
        };
        let Some(target) = connection.target() else {
            return;
        };
        self.broadcast(ServerMsg::Copy { text: target });
        self.notify(self.text().settings_copied);
    }

    fn connection_cursor_id(&self) -> Option<String> {
        match &self.ui_state.page_cursors[Page::Connections.index()] {
            PageCursor::Connection { id: Some(id), .. } => Some(id.clone()),
            _ => None,
        }
    }

    pub(super) fn remember_cursor(&mut self) {
        let page = self.ui_state.page;
        let selected = self.ui_state.selected;
        let cursor = match page {
            Page::Nodes => PageCursor::Node {
                tag: self
                    .metrics_state
                    .nodes
                    .get(selected)
                    .map(|node| node.tag.clone()),
                index: selected,
            },
            Page::Connections => PageCursor::Connection {
                id: self
                    .metrics_state
                    .metrics
                    .connections
                    .get(selected)
                    .map(|connection| connection.id.clone()),
                index: selected,
            },
            _ => PageCursor::Index(selected),
        };
        self.ui_state.page_cursors[page.index()] = cursor;
    }

    pub(super) fn reindex_connection_selection(&mut self) {
        if self.ui_state.page != Page::Connections {
            return;
        }
        let (cursor, fallback) = match &self.ui_state.page_cursors[Page::Connections.index()] {
            PageCursor::Connection { id, index } => (id.clone(), *index),
            _ => (
                self.metrics_state
                    .metrics
                    .connections
                    .get(self.ui_state.selected)
                    .map(|connection| connection.id.clone()),
                self.ui_state.selected,
            ),
        };
        let connections = &self.metrics_state.metrics.connections;
        let max = connections.len().saturating_sub(1);
        if let Some(cursor) = cursor {
            if let Some(index) = connections
                .iter()
                .position(|connection| connection.id == cursor)
            {
                self.ui_state.selected = index;
            } else {
                self.ui_state.selected = fallback.min(max);
                self.ui_state.page_cursors[Page::Connections.index()] = PageCursor::Connection {
                    id: None,
                    index: self.ui_state.selected,
                };
            }
        } else {
            self.ui_state.selected = fallback.min(max);
        }
    }

    pub(super) fn detach_clients(&mut self) {
        self.broadcast(ServerMsg::Detach);
        for client in self.clients.values().filter(|client| client.viewer) {
            client.revoked.store(true, Ordering::Relaxed);
        }
        self.clients.retain(|_, client| !client.viewer);
        self.metrics_state
            .viewer_active
            .store(false, Ordering::Relaxed);
        self.last_published_view = None;
    }

    pub(super) fn switch_page(&mut self, page: Page) {
        if self.ui_state.page == page {
            return;
        }
        self.remember_cursor();
        if self.ui_state.page == Page::Help && page != Page::Help {
            self.ui_state.help_return = None;
        }
        self.close_overlay();
        self.ui_state.page = page;
        if matches!(
            self.ui_state.confirm,
            ConfirmAction::Rollback | ConfirmAction::DeleteSubscription(_)
        ) {
            self.ui_state.confirm = ConfirmAction::None;
        }
        let max = self.max_selection_for(page);
        let saved = self.ui_state.page_cursors[page.index()].clone();
        let selected = match saved {
            PageCursor::Node { tag, index } => tag
                .and_then(|tag| {
                    self.metrics_state
                        .nodes
                        .iter()
                        .position(|node| node.tag == tag)
                })
                .unwrap_or(index),
            PageCursor::Connection { id, index } => id
                .and_then(|id| {
                    self.metrics_state
                        .metrics
                        .connections
                        .iter()
                        .position(|connection| connection.id == id)
                })
                .unwrap_or(index),
            PageCursor::Index(index) => index,
        };
        self.ui_state.selected = if page == Page::Logs && self.ui_state.log_follow {
            max.saturating_sub(1)
        } else {
            selected.min(max.saturating_sub(1))
        };
        self.remember_cursor();
        if page == Page::Nodes {
            self.sort_nodes_preserving_selection();
            self.maybe_test_node_delays(false);
        }
        if page == Page::Settings {
            self.maybe_check_binary_update();
        }
    }

    pub(super) fn move_selection(&mut self, delta: i32) {
        if self.ui_state.page == Page::Logs {
            self.ui_state.log_follow = false;
        }
        let max = self.max_selection();
        if max == 0 {
            self.ui_state.selected = 0;
            return;
        }
        let next = self.ui_state.selected as i32 + delta;
        self.ui_state.selected = next.clamp(0, max as i32 - 1) as usize;
        if self.ui_state.page == Page::Logs && self.ui_state.selected == max - 1 {
            self.ui_state.log_follow = true;
        }
    }

    pub(super) fn jump_selection(&mut self, bottom: bool) {
        if self.ui_state.page == Page::Logs {
            self.ui_state.log_follow = bottom;
        }
        let max = self.max_selection();
        self.ui_state.selected = if bottom { max.saturating_sub(1) } else { 0 };
    }

    pub(super) fn max_selection(&self) -> usize {
        self.max_selection_for(self.ui_state.page)
    }

    pub(super) fn max_selection_for(&self, page: Page) -> usize {
        match page {
            Page::Nodes => self.metrics_state.nodes.len(),
            Page::Connections => self.metrics_state.metrics.connections.len(),
            Page::Subscriptions => self.subscription_state.subscriptions.len(),
            Page::Logs => self.log_count(),
            Page::Settings => settings_items(self.config.allow_lan).len(),
            _ => 0,
        }
    }

    pub(super) fn toggle_node_sort(&mut self) {
        self.ui_state.node_sort = match self.ui_state.node_sort {
            NodeSort::AutoLatency => NodeSort::Name,
            NodeSort::Name => NodeSort::AutoLatency,
        };
        self.sort_nodes_preserving_selection();
    }

    pub(super) fn sort_nodes_if_visible(&mut self) {
        if !(self.has_viewer() && self.ui_state.page == Page::Nodes) {
            return;
        }
        if self
            .ui_state
            .last_node_sort
            .is_some_and(|at| at.elapsed() < Duration::from_secs(5))
        {
            return;
        }
        self.sort_nodes_preserving_selection();
    }

    pub(super) fn sort_nodes_preserving_selection(&mut self) {
        let selected_tag = self
            .metrics_state
            .nodes
            .get(self.ui_state.selected)
            .map(|node| node.tag.clone());
        let auto_tags: HashSet<String> = self.auto_candidate_tags().into_iter().collect();
        sort_nodes(
            &mut self.metrics_state.nodes,
            self.ui_state.node_sort,
            &auto_tags,
            &self.metrics_state.node_delays,
        );
        self.ui_state.selected = selected_tag
            .and_then(|tag| {
                self.metrics_state
                    .nodes
                    .iter()
                    .position(|node| node.tag == tag)
            })
            .unwrap_or_else(|| {
                self.ui_state
                    .selected
                    .min(self.metrics_state.nodes.len().saturating_sub(1))
            });
        if self.ui_state.page == Page::Nodes {
            self.remember_cursor();
        }
        self.ui_state.last_node_sort = Some(Instant::now());
    }
}
