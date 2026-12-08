use std::collections::BTreeSet;

use super::*;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum PendingSelection {
    Auto,
    Node(String),
}

pub(crate) struct SelectionState {
    pub(crate) preferred_node: Option<String>,
    pub(crate) selection_generation: Arc<AtomicU64>,
    pub(crate) selection_lock: Arc<tokio::sync::Mutex<()>>,
    pub(crate) pending_selection: Option<PendingSelection>,
    pub(crate) pending_start: BTreeSet<u64>,
    pub(crate) pending_auto_start: bool,
    pub(crate) emergency_all: bool,
}

impl Default for SelectionState {
    fn default() -> Self {
        Self {
            preferred_node: None,
            selection_generation: Arc::new(AtomicU64::new(0)),
            selection_lock: Arc::new(tokio::sync::Mutex::new(())),
            pending_selection: None,
            pending_start: BTreeSet::new(),
            pending_auto_start: false,
            emergency_all: false,
        }
    }
}
