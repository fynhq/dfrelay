use super::*;

pub(super) fn render_nodes(frame: &mut Frame, view: &View, area: ratatui::layout::Rect, tick: u64) {
    let text = view.text();
    let block = titled_block(format!(
        "{}  {} {}/{}",
        text.nodes_title,
        text.nodes_auto_candidates,
        view.auto_tags.len(),
        view.nodes.len()
    ));
    if view.nodes.is_empty() {
        frame.render_widget(
            Paragraph::new(text.nodes_empty)
                .block(block)
                .wrap(Wrap { trim: true }),
            area,
        );
        return;
    }
    let header = Row::new(vec![
        Cell::from(format!("  {}", text.nodes_name)),
        Cell::from(text.nodes_source),
        Cell::from(text.nodes_protocol),
        Cell::from(text.nodes_auto),
        Cell::from(text.nodes_latency),
    ])
    .style(Style::default().add_modifier(Modifier::BOLD));
    let active_tag = active_node_tag(view);
    let selected = view.selected.min(view.nodes.len().saturating_sub(1));
    let (start, end) = visible_row_range(view.nodes.len(), selected, area.height.saturating_sub(3));
    let rows = view.nodes[start..end].iter().map(|node| {
        let active = active_tag == Some(node.tag.as_str());
        let latency = if view.delay_testing.contains(node.tag.as_str()) {
            "…".to_string()
        } else {
            view.node_delays
                .get(node.tag.as_str())
                .map(|delay| format!("{delay} ms"))
                .unwrap_or_else(|| "—".to_string())
        };
        let row = Row::new(vec![
            Cell::from(format!("{} {}", if active { "◉" } else { " " }, node.name)),
            Cell::from(marquee_text(&node.source, NODE_SOURCE_WIDTH as usize, tick)),
            Cell::from(node.protocol.clone()),
            Cell::from(if view.auto_tags.contains(node.tag.as_str()) {
                "✓"
            } else {
                "—"
            }),
            Cell::from(latency),
        ]);
        if active {
            row.style(Style::default().fg(Color::Cyan))
        } else {
            row
        }
    });
    render_table(
        frame,
        area,
        block,
        header,
        rows.collect(),
        node_columns(text),
        selected,
        start,
        end,
    );
}

pub(super) const NODE_SOURCE_WIDTH: u16 = 14;

pub(super) fn node_columns(text: &Text) -> [Constraint; 5] {
    let auto_width = u16::try_from(UnicodeWidthStr::width(text.nodes_auto))
        .unwrap_or(4)
        .max(4);
    [
        Constraint::Fill(1),
        Constraint::Length(NODE_SOURCE_WIDTH),
        Constraint::Length(11),
        Constraint::Length(auto_width),
        Constraint::Length(8),
    ]
}

pub(super) fn active_node_tag(view: &View) -> Option<&str> {
    match view.metrics.selection.selected.as_deref() {
        Some(tags::AUTO) => view.metrics.selection.auto_now.as_deref(),
        Some(tag) => Some(tag),
        None => view
            .metrics
            .selection
            .auto_now
            .as_deref()
            .or(view.preferred_node.as_deref()),
    }
}
