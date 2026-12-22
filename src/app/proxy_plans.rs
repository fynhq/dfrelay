use super::*;

impl App {
    pub(super) fn current_start_plan(&self) -> StartPlan {
        // Plan equality must not depend on the UI sort order, or display re-sorts
        // would keep invalidating restart preflights.
        let mut nodes = self.metrics_state.nodes.clone();
        nodes.sort_by(|left, right| left.tag.cmp(&right.tag));
        let active_tags: HashSet<&str> = nodes.iter().map(|node| node.tag.as_str()).collect();
        let mut sources = if self.startup_lkg_active && !self.last_good.sources.is_empty() {
            self.last_good
                .sources
                .iter()
                .map(|source| {
                    let mut source_nodes: Vec<Node> = source
                        .nodes
                        .iter()
                        .filter(|node| active_tags.contains(node.tag.as_str()))
                        .cloned()
                        .collect();
                    source_nodes.sort_by(|left, right| left.tag.cmp(&right.tag));
                    PlanSource {
                        id: source.id.clone(),
                        url_hash: source.url_hash.clone(),
                        nodes: source_nodes,
                    }
                })
                .filter(|source| !source.nodes.is_empty())
                .collect::<Vec<_>>()
        } else {
            self.subscription_state
                .subscriptions
                .iter()
                .filter(|runtime| runtime.config.enabled)
                .map(|runtime| {
                    let mut source_nodes: Vec<Node> = runtime
                        .nodes
                        .iter()
                        .filter(|node| active_tags.contains(node.tag.as_str()))
                        .cloned()
                        .collect();
                    source_nodes.sort_by(|left, right| left.tag.cmp(&right.tag));
                    PlanSource {
                        id: runtime.config.id.clone(),
                        url_hash: runtime
                            .source_url_hash
                            .clone()
                            .unwrap_or_else(|| subscription::cache::url_hash(&runtime.config.url)),
                        nodes: source_nodes,
                    }
                })
                .filter(|source| !source.nodes.is_empty())
                .collect::<Vec<_>>()
        };
        sources.sort_by(|left, right| left.id.cmp(&right.id));
        StartPlan {
            config: self.config.clone(),
            nodes,
            preferred: self.selection_state.preferred_node.clone(),
            binary_identity: self.binary_identity(),
            sources,
            emergency_all: self.selection_state.emergency_all,
        }
    }

    pub(super) fn safe_fallback_plan(&self, desired: &StartPlan) -> Option<StartPlan> {
        let previous = self.proxy_runtime.last_running_plan.as_ref()?;
        if previous.nodes == desired.nodes {
            return None;
        }
        let previous_tags: HashSet<&str> = previous
            .nodes
            .iter()
            .map(|node| node.tag.as_str())
            .collect();
        Some(StartPlan {
            // Never restore an older security configuration. Only the node set
            // and its source metadata are rolled back.
            config: desired.config.clone(),
            nodes: previous.nodes.clone(),
            preferred: desired
                .preferred
                .clone()
                .filter(|tag| previous_tags.contains(tag.as_str())),
            binary_identity: desired.binary_identity.clone(),
            sources: previous.sources.clone(),
            emergency_all: desired.emergency_all,
        })
    }

    pub(super) fn binary_identity(&self) -> Option<String> {
        let path = self.binary_manager.locate()?;
        let file = std::fs::metadata(&path).ok()?;
        let modified = file
            .modified()
            .ok()
            .and_then(|time| time.duration_since(std::time::UNIX_EPOCH).ok())
            .map(|duration| duration.as_nanos())
            .unwrap_or(0);
        let version = self
            .binary_state
            .binary_version
            .clone()
            .unwrap_or_else(|| "-".to_string());
        let digest = self.binary_state.binary_sha256.clone().unwrap_or_default();
        Some(format!("{version}:{digest}:{}:{modified}", file.len()))
    }
}
