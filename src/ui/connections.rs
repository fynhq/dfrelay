use super::*;

pub(super) fn render_connections(frame: &mut Frame, view: &View, area: ratatui::layout::Rect) {
    let text = view.text();
    let block = titled_block(text.connections_title);
    if view.metrics.connections.is_empty() {
        frame.render_widget(
            Paragraph::new(text.connections_empty)
                .block(block)
                .wrap(Wrap { trim: true }),
            area,
        );
        return;
    }
    let header = Row::new(vec![
        Cell::from(text.connections_dest),
        Cell::from(text.connections_network),
        Cell::from(text.connections_traffic),
        Cell::from(text.connections_duration),
    ])
    .style(Style::default().add_modifier(Modifier::BOLD));
    let selected = view
        .selected
        .min(view.metrics.connections.len().saturating_sub(1));
    let (start, end) = visible_row_range(
        view.metrics.connections.len(),
        selected,
        area.height.saturating_sub(3),
    );
    let rows = view.metrics.connections[start..end]
        .iter()
        .map(|connection| {
            Row::new(vec![
                Cell::from(connection_target(connection)),
                Cell::from(connection.network.clone()),
                Cell::from(format!(
                    "↓ {} ↑ {}",
                    format_bytes(connection.download),
                    format_bytes(connection.upload)
                )),
                Cell::from(format_duration(connection.duration_secs)),
            ])
        });
    render_table(
        frame,
        area,
        block,
        header,
        rows.collect(),
        CONNECTION_COLUMNS,
        selected,
        start,
        end,
    );
}

pub(super) const CONNECTION_COLUMNS: [Constraint; 4] = [
    Constraint::Fill(1),
    Constraint::Length(7),
    Constraint::Length(21),
    Constraint::Length(9),
];

pub(super) fn connection_target(connection: &crate::singbox::clash::ConnectionInfo) -> String {
    connection.target().unwrap_or_else(|| "—".to_string())
}

pub(super) fn format_duration(seconds: Option<u64>) -> String {
    let Some(total) = seconds else {
        return "—".to_string();
    };
    let hours = total / 3600;
    let minutes = (total / 60) % 60;
    let seconds = total % 60;
    if hours > 0 {
        format!("{hours}:{minutes:02}:{seconds:02}")
    } else {
        format!("{minutes:02}:{seconds:02}")
    }
}
