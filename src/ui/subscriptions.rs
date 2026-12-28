use super::*;
use crate::subscription::SubscriptionUserinfo;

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
    let traffic_title = view
        .subscriptions
        .get(selected)
        .and_then(|subscription| subscription.userinfo)
        .and_then(|userinfo| {
            subscription_traffic_title(
                text,
                userinfo,
                area.width.saturating_sub(4) as usize,
                jiff::Timestamp::now().as_second(),
            )
        });
    let block = match traffic_title {
        Some(title) => block.title_bottom(Line::from(format!(" {title} ")).right_aligned()),
        None => block,
    };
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

fn traffic_expiry_text(text: &Text, expire: u64, now_secs: i64) -> Option<String> {
    let expire = i64::try_from(expire).ok().filter(|value| *value > 0)?;
    let timestamp = jiff::Timestamp::from_second(expire).ok()?;
    let date = timestamp
        .to_zoned_datetime(jiff::tz::TimeZone::system())
        .strftime("%Y-%m-%d")
        .to_string();
    let label = if expire <= now_secs {
        text.subscriptions_traffic_expired
    } else {
        text.subscriptions_traffic_expires
    };
    Some(format!("{label} {date}"))
}

pub(super) fn subscription_traffic_title(
    text: &Text,
    userinfo: SubscriptionUserinfo,
    max_width: usize,
    now_secs: i64,
) -> Option<String> {
    let used = userinfo
        .upload
        .unwrap_or(0)
        .saturating_add(userinfo.download.unwrap_or(0));
    let total = userinfo.total.filter(|total| *total > 0);
    let usage = match total {
        Some(total) => Some(format!(
            "{} {} / {}",
            text.subscriptions_traffic,
            format_bytes(used),
            format_bytes(total)
        )),
        None if userinfo.upload.is_some() || userinfo.download.is_some() => Some(format!(
            "{} {}",
            text.subscriptions_traffic_used,
            format_bytes(used)
        )),
        None => None,
    };
    let remaining = total.map(|total| {
        format!(
            "{} {}",
            text.subscriptions_traffic_remaining,
            format_bytes(total.saturating_sub(used))
        )
    });
    let expiry = userinfo
        .expire
        .and_then(|expire| traffic_expiry_text(text, expire, now_secs));
    let mut parts = Vec::new();
    if let Some(segment) = usage.as_deref() {
        parts.push(segment);
    }
    if let Some(segment) = remaining.as_deref() {
        parts.push(segment);
    }
    if let Some(segment) = expiry.as_deref() {
        parts.push(segment);
    }
    if parts.is_empty() {
        return None;
    }
    let full = parts.join(" · ");
    if UnicodeWidthStr::width(full.as_str()) <= max_width {
        return Some(full);
    }
    let mut compact_parts = Vec::new();
    if let Some(segment) = remaining.as_deref().or(usage.as_deref()) {
        compact_parts.push(segment);
    }
    if let Some(segment) = expiry.as_deref() {
        compact_parts.push(segment);
    }
    let compact = compact_parts.join(" · ");
    (UnicodeWidthStr::width(compact.as_str()) <= max_width).then_some(compact)
}
