use super::*;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum NodeSort {
    #[default]
    AutoLatency,
    Name,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub(crate) enum ConfirmAction {
    #[default]
    None,
    Restart,
    Rollback,
    DeleteSubscription(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum PageCursor {
    Index(usize),
    Node { tag: Option<String>, index: usize },
    Connection { id: Option<String>, index: usize },
}

impl Default for PageCursor {
    fn default() -> Self {
        Self::Index(0)
    }
}

pub(crate) struct UiState {
    pub(crate) page: Page,
    pub(crate) dashboard_scroll: usize,
    pub(crate) dashboard_max_scroll: usize,
    pub(crate) selected: usize,
    pub(crate) page_cursors: [PageCursor; Page::COUNT],
    pub(crate) log_detail_max_scroll: usize,
    pub(crate) confirm: ConfirmAction,
    pub(crate) log_source: LogSource,
    pub(crate) log_filter: LogLevel,
    pub(crate) log_follow: bool,
    pub(crate) log_timestamp: LogTimestamp,
    pub(crate) last_error: Option<String>,
    pub(crate) message: Option<String>,
    pub(crate) message_at: Option<Instant>,
    pub(crate) help_scroll: usize,
    pub(crate) help_max_scroll: usize,
    pub(crate) overlay: Option<Overlay>,
    pub(crate) help_return: Option<Page>,
    pub(crate) node_sort: NodeSort,
    pub(crate) last_node_sort: Option<Instant>,
}

impl Default for UiState {
    fn default() -> Self {
        Self {
            page: Page::Dashboard,
            dashboard_scroll: 0,
            dashboard_max_scroll: 0,
            selected: 0,
            page_cursors: std::array::from_fn(|_| PageCursor::default()),
            log_detail_max_scroll: 0,
            confirm: ConfirmAction::default(),
            log_source: LogSource::All,
            log_filter: LogLevel::Info,
            log_follow: true,
            log_timestamp: LogTimestamp::Time,
            last_error: None,
            message: None,
            message_at: None,
            help_scroll: 0,
            help_max_scroll: 0,
            overlay: None,
            help_return: None,
            node_sort: NodeSort::default(),
            last_node_sort: None,
        }
    }
}
