use super::*;

pub(super) fn render_subscriptions(
    frame: &mut Frame,
    view: &View,
    area: ratatui::layout::Rect,
    tick: u64,
) {
    let text = view.text();
    let block = titled_block(subscription_title(view));
    if view.subscriptions.is_empty() {
        frame.render_widget(
            Paragraph::new(text.subscriptions_empty)
                .block(block)
                .wrap(Wrap { trim: true }),
            area,
        );
        return;
    }
    let (url_width, status_width) = subscription_value_widths(area);
    let header = Row::new(vec![
        Cell::from(text.subscriptions_name),
        Cell::from(text.subscriptions_url),
        Cell::from(text.subscriptions_nodes),
        Cell::from(text.subscriptions_updated),
    ])
    .style(Style::default().add_modifier(Modifier::BOLD));
    let selected = view
        .selected
        .min(view.subscriptions.len().saturating_sub(1));
    let (start, end) = visible_row_range(
        view.subscriptions.len(),
        selected,
        area.height.saturating_sub(3),
    );
    let rows = view.subscriptions[start..end].iter().map(|subscription| {
        let mut markers = Vec::new();
        if !subscription.enabled {
            markers.push(text.common_off.to_string());
        }
        if subscription.stale {
            markers.push(text.subscriptions_stale.to_string());
        }
        let status = subscription
            .error
            .clone()
            .or_else(|| {
                subscription
                    .last_updated
                    .as_deref()
                    .map(display_subscription_time)
            })
            .unwrap_or_else(|| "—".to_string());
        let status = if markers.is_empty() {
            status
        } else {
            markers.push(status);
            markers.join(" · ")
        };
        Row::new(vec![
            Cell::from(marquee_text(
                &subscription.name,
                SUBSCRIPTION_NAME_WIDTH as usize,
                tick,
            )),
            Cell::from(marquee_text(&subscription.url, url_width, tick)),
            Cell::from(format!(
                "{} (+{})",
                subscription.node_count, subscription.unsupported_count
            )),
            Cell::from(marquee_text(&status, status_width, tick)),
        ])
    });
    render_table(
        frame,
        area,
        block,
        header,
        rows.collect(),
        SUBSCRIPTION_COLUMNS,
        selected,
        start,
        end,
    );
}

pub(super) fn subscription_title(view: &View) -> String {
    let text = view.text();
    let Some(pending) = view.subscription_apply_pending else {
        return text.subscriptions_title.to_string();
    };
    let mut title = format!(
        "{} · {}",
        text.subscriptions_title, text.subscriptions_pending_apply
    );
    let mut detail = Vec::new();
    if pending.added > 0 {
        detail.push(format!("+{}", pending.added));
    }
    if pending.removed > 0 {
        detail.push(format!("-{}", pending.removed));
    }
    if !detail.is_empty() {
        title.push(' ');
        title.push_str(&detail.join(" "));
    }
    title
}

pub(super) const SUBSCRIPTION_NAME_WIDTH: u16 = 14;

const SUBSCRIPTION_COLUMNS: [Constraint; 4] = [
    Constraint::Length(SUBSCRIPTION_NAME_WIDTH),
    Constraint::Fill(1),
    Constraint::Length(10),
    Constraint::Length(15),
];

pub(super) fn display_subscription_time(timestamp: &str) -> String {
    let bytes = timestamp.as_bytes();
    if bytes.len() >= 16 && bytes[4] == b'-' && bytes[7] == b'-' && bytes[10] == b' ' {
        timestamp[5..].to_string()
    } else {
        timestamp.to_string()
    }
}

pub(super) fn subscription_value_widths(area: Rect) -> (usize, usize) {
    let table_width = area.width.saturating_sub(4);
    let columns_width = table_width.saturating_sub(2);
    let columns = Layout::horizontal(SUBSCRIPTION_COLUMNS)
        .spacing(TABLE_COLUMN_SPACING)
        .split(Rect::new(0, 0, columns_width, 1));
    (columns[1].width as usize, columns[3].width as usize)
}
