use super::*;

impl App {
    pub(super) fn spawn_selection_put(
        &mut self,
        target: String,
        label: String,
        retry: bool,
        notice: Option<SelectionNotice>,
    ) {
        let Some(proxy) = self.proxy_runtime.proxy.as_ref() else {
            return;
        };
        let client = proxy.clash_client.clone();
        let generation = self
            .selection_state
            .selection_generation
            .load(Ordering::Relaxed);
        let token = self.selection_state.selection_generation.clone();
        let lock = self.selection_state.selection_lock.clone();
        let tx = self.events_tx.clone();
        self.spawn_guarded(BackgroundTask::Selection, async move {
            let retries = if retry { 19 } else { 0 };
            let result = match catch_panic(select_with_generation(
                client, &target, &token, &lock, generation, retries,
            ))
            .await
            {
                Ok(Some(Ok(()))) => Some(Ok(())),
                Ok(Some(Err(err))) => Some(Err(err.to_string())),
                Ok(None) => None,
                Err(message) => Some(Err(message)),
            };
            match result {
                Some(Ok(())) => {
                    match notice {
                        Some(SelectionNotice::Node) => {
                            let _ = tx
                                .send(AppEvent::NodeSelected {
                                    tag: target,
                                    generation,
                                })
                                .await;
                        }
                        Some(SelectionNotice::Auto) => {
                            let _ = tx.send(AppEvent::AutoSelected { generation }).await;
                        }
                        None => {}
                    }
                    let _ = tx.send(AppEvent::Info(label)).await;
                    let _ = tx.send(AppEvent::SelectionApplied).await;
                }
                Some(Err(message)) => {
                    let _ = tx.send(AppEvent::ErrorNotice(message)).await;
                }
                None => {}
            }
        });
    }

    pub(super) fn select_node(&mut self) {
        let Some(node) = self
            .metrics_state
            .nodes
            .get(self.ui_state.selected)
            .cloned()
        else {
            return;
        };
        if self.proxy_busy() {
            self.ui_state.last_error = Some(self.text().msg_proxy_busy.to_string());
            return;
        }
        if self.proxy_runtime.proxy.is_none() {
            self.selection_state.preferred_node = Some(node.tag.clone());
            self.selection_state.pending_selection = Some(PendingSelection::Node(node.tag.clone()));
            self.notify(format!(
                "{}: {}",
                self.text().msg_node_selected_pending,
                node.name
            ));
            return;
        }
        self.selection_state
            .selection_generation
            .fetch_add(1, Ordering::Relaxed);
        self.invalidate_health_tasks();
        if !self.proxy_runtime.topology.is_empty()
            && !self.proxy_runtime.topology.contains(&node.tag)
        {
            self.selection_state.preferred_node = Some(node.tag.clone());
            self.selection_state.pending_selection = Some(PendingSelection::Node(node.tag.clone()));
            let restarting = self.auto_restart_after_change();
            self.notify(if restarting {
                self.text().msg_node_switching
            } else {
                self.text().msg_node_not_in_runtime
            });
            return;
        }
        let tag = node.tag.clone();
        let name = node.name.clone();
        self.selection_state.pending_selection = None;
        self.request_metrics_refresh();
        self.notify(format!("{}: {name}", self.text().msg_node_selected));
        let label = format!("{}: {name}", self.text().msg_node_selected);
        self.spawn_selection_put(tag, label, false, Some(SelectionNotice::Node));
    }

    pub(super) fn apply_pending_selection(&mut self) {
        let Some(pending) = self.selection_state.pending_selection.take() else {
            return;
        };
        let (target, label, notice) = match pending {
            PendingSelection::Auto => {
                let Some(target) = self.pending_auto_target() else {
                    let message = self.text().no_matching_nodes.to_string();
                    self.ui_state.last_error = Some(message.clone());
                    self.logger.app(LogLevel::Warn, message);
                    return;
                };
                (
                    target,
                    self.text().msg_auto_enabled.to_string(),
                    SelectionNotice::Auto,
                )
            }
            PendingSelection::Node(tag) => {
                if !self.proxy_runtime.topology.is_empty()
                    && !self.proxy_runtime.topology.contains(&tag)
                {
                    if self.selection_state.preferred_node.as_deref() == Some(tag.as_str()) {
                        self.selection_state.preferred_node = None;
                    }
                    self.logger.app(
                        LogLevel::Info,
                        format!(
                            "pending node selection skipped: {tag} is not in the running configuration"
                        ),
                    );
                    return;
                }
                let name = self
                    .metrics_state
                    .nodes
                    .iter()
                    .find(|node| node.tag == tag)
                    .map(|node| node.name.clone())
                    .unwrap_or_else(|| tag.clone());
                (
                    tag,
                    format!("{}: {name}", self.text().msg_node_selected),
                    SelectionNotice::Node,
                )
            }
        };
        self.request_metrics_refresh();
        self.spawn_selection_put(target, label, true, Some(notice));
    }

    pub(super) fn normal_auto_candidate_tags(&self) -> Vec<String> {
        crate::selection::filter_node_tags(
            &self.metrics_state.nodes,
            &self.config.keywords_include,
            &self.config.keywords_exclude,
        )
    }

    pub(super) fn auto_candidate_tags_for(&self, nodes: &[Node]) -> Vec<String> {
        if self.selection_state.emergency_all {
            nodes.iter().map(|node| node.tag.clone()).collect()
        } else {
            crate::selection::filter_node_tags(
                nodes,
                &self.config.keywords_include,
                &self.config.keywords_exclude,
            )
        }
    }

    pub(super) fn auto_candidate_tags(&self) -> Vec<String> {
        self.auto_candidate_tags_for(&self.metrics_state.nodes)
    }

    fn emergency_allowed(&self) -> bool {
        self.last_good.loaded
            && (self.proxy_runtime.status == ProxyStatus::Failed
                || (self.proxy_runtime.status == ProxyStatus::Stopped
                    && self.selection_state.pending_auto_start)
                || (self.proxy_runtime.status == ProxyStatus::Running
                    && (self.health.no_node_level > 0
                        || self.health.failures >= HEALTH_FAILURE_THRESHOLD)))
    }

    pub(super) fn maybe_enable_emergency_all(&mut self, trigger: &str) -> bool {
        if self.selection_state.emergency_all {
            return true;
        }
        if self.metrics_state.nodes.is_empty()
            || !self.normal_auto_candidate_tags().is_empty()
            || !self.emergency_allowed()
        {
            return false;
        }
        self.selection_state.emergency_all = true;
        self.selection_state.preferred_node = None;
        self.selection_state.pending_selection = None;
        self.logger.app(
            LogLevel::Warn,
            format!("no keyword candidates after {trigger}; entering one-shot emergency-all mode"),
        );
        self.notify(self.text().msg_subscription_emergency_all);
        true
    }

    pub(super) fn clear_emergency_all_if_matched(&mut self) {
        if self.selection_state.emergency_all && !self.normal_auto_candidate_tags().is_empty() {
            self.selection_state.emergency_all = false;
            self.logger.app(
                LogLevel::Info,
                "keyword candidates are available again; leaving emergency-all mode",
            );
        }
    }

    pub(super) fn pending_auto_target(&self) -> Option<String> {
        if self.proxy_runtime.topology.has_auto_group() {
            Some(tags::AUTO.to_string())
        } else if let Some(first) = self.proxy_runtime.topology.auto_order.first() {
            Some(first.clone())
        } else {
            self.auto_selection_target()
        }
    }

    fn auto_selection_target(&self) -> Option<String> {
        let filtered = self.auto_candidate_tags();
        if filtered.len() >= 2 {
            Some(tags::AUTO.to_string())
        } else {
            filtered.first().cloned()
        }
    }

    pub(super) fn select_node_auto(&mut self) {
        if self.proxy_busy() {
            self.ui_state.last_error = Some(self.text().msg_proxy_busy.to_string());
            return;
        }
        if self.proxy_runtime.proxy.is_none() {
            self.selection_state.preferred_node = None;
            self.selection_state.pending_selection = Some(PendingSelection::Auto);
            self.notify(self.text().msg_auto_pending);
            return;
        }
        self.selection_state
            .selection_generation
            .fetch_add(1, Ordering::Relaxed);
        self.invalidate_health_tasks();
        let Some(target) = self.auto_selection_target() else {
            self.ui_state.last_error = Some(self.text().no_matching_nodes.to_string());
            return;
        };
        if target != tags::AUTO && !self.proxy_runtime.topology.contains(&target) {
            self.selection_state.preferred_node = None;
            self.selection_state.pending_selection = Some(PendingSelection::Auto);
            if self.auto_restart_after_change() {
                self.notify(self.text().msg_auto_restarting);
            } else {
                self.selection_state.pending_selection = None;
                self.ui_state.last_error = Some(self.text().msg_node_not_in_runtime.to_string());
                self.notify(self.text().msg_node_not_in_runtime);
            }
            return;
        }
        if target == tags::AUTO && !self.proxy_runtime.topology.has_auto_group() {
            self.selection_state.preferred_node = None;
            self.selection_state.pending_selection = Some(PendingSelection::Auto);
            if self.auto_restart_after_change() {
                self.notify(self.text().msg_auto_restarting);
            } else {
                self.selection_state.pending_selection = None;
            }
            return;
        }
        if self.proxy_runtime.proxy.is_none() {
            return;
        }
        self.selection_state.pending_selection = None;
        self.request_metrics_refresh();
        let label = self.text().msg_auto_enabled.to_string();
        self.spawn_selection_put(target, label, false, Some(SelectionNotice::Auto));
    }
}
