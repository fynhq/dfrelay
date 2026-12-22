use super::setup::setup_lines;
use super::*;

pub(super) fn render_dashboard(frame: &mut Frame, view: &View, area: ratatui::layout::Rect) {
    let text = view.text();
    let inner_width = area.width.saturating_sub(4) as usize;
    let lines = dashboard_lines(view, inner_width);
    let inner_height = area.height.saturating_sub(2) as usize;
    let max_scroll = lines.len().saturating_sub(inner_height.max(1));
    let offset = u16::try_from(view.dashboard_scroll.min(max_scroll)).unwrap_or(u16::MAX);
    let paragraph = Paragraph::new(lines)
        .block(titled_block(text.dashboard_title))
        .scroll((offset, 0));
    frame.render_widget(paragraph, area);
}

pub(super) fn binary_version_text(version: Option<&str>) -> Option<String> {
    version.map(|version| {
        if version.starts_with('v') {
            version.to_string()
        } else {
            format!("v{version}")
        }
    })
}

pub(super) fn dashboard_lines(view: &View, width: usize) -> Vec<Line<'static>> {
    let text = view.text();
    let label_width = dashboard_label_width(text);
    let binary_version =
        binary_version_text(view.binary_version.as_deref()).unwrap_or_else(|| "—".to_string());
    let mut lines = Vec::new();
    push_key_value(
        &mut lines,
        text.listen,
        view.listen_addresses().to_string(),
        width,
        label_width,
    );
    push_key_value(
        &mut lines,
        text.selection_mode,
        (if view.selection_mode_auto {
            text.selection_mode_auto
        } else {
            text.selection_mode_manual
        })
        .to_string(),
        width,
        label_width,
    );
    push_key_value(
        &mut lines,
        text.current_node,
        view.current_node()
            .map(str::to_string)
            .unwrap_or_else(|| text.no_nodes.to_string()),
        width,
        label_width,
    );
    push_key_value(
        &mut lines,
        text.latency,
        view.current_delay()
            .map(|delay| format!("{delay} ms"))
            .unwrap_or_else(|| "—".to_string()),
        width,
        label_width,
    );
    lines.extend(multi_value_lines(
        text.local_ip,
        &view.local_ips,
        width,
        label_width,
    ));
    lines.extend(multi_value_lines(
        text.proxy_ip,
        &view.proxy_ips,
        width,
        label_width,
    ));
    push_key_value(
        &mut lines,
        text.version,
        format!("v{}", crate::version::DISPLAY),
        width,
        label_width,
    );
    push_key_value(
        &mut lines,
        text.binary_version,
        binary_version,
        width,
        label_width,
    );
    push_key_value(
        &mut lines,
        text.subscription_summary,
        format!(
            "{} / {} {}",
            view.subscription_count, view.node_count, text.nodes_title
        ),
        width,
        label_width,
    );
    let error_lines = key_value_wrapped_with(
        text.last_error,
        view.last_error
            .clone()
            .unwrap_or_else(|| text.no_error.to_string()),
        width,
        label_width,
    );
    let error_style = if view.last_error.is_some() {
        Style::default().fg(Color::Red)
    } else {
        Style::default()
    };
    lines.extend(error_lines.into_iter().map(|line| line.style(error_style)));
    lines
}

pub(super) fn dashboard_label_width(text: &Text) -> usize {
    [
        text.listen,
        text.selection_mode,
        text.current_node,
        text.latency,
        text.local_ip,
        text.proxy_ip,
        text.version,
        text.binary_version,
        text.subscription_summary,
        text.last_error,
    ]
    .iter()
    .map(|label| UnicodeWidthStr::width(*label) + 2)
    .max()
    .unwrap_or(0)
    .max(DASHBOARD_LABEL_WIDTH)
}

pub(super) fn push_key_value(
    lines: &mut Vec<Line<'static>>,
    label: &str,
    value: String,
    width: usize,
    label_width: usize,
) {
    lines.extend(key_value_wrapped_with(label, value, width, label_width));
}

pub(super) fn multi_value_lines(
    label: &str,
    values: &[String],
    width: usize,
    label_width: usize,
) -> Vec<Line<'static>> {
    let mut lines = Vec::new();
    let mut values = values.iter();
    push_key_value(
        &mut lines,
        label,
        values.next().cloned().unwrap_or_else(|| "—".to_string()),
        width,
        label_width,
    );
    for value in values {
        push_key_value(&mut lines, "", value.clone(), width, label_width);
    }
    lines
}

pub fn dashboard_max_scroll(view: &View, width: u16, height: u16) -> usize {
    if view.page != Page::Dashboard || width < 60 || height < 16 {
        return 0;
    }
    let page_height = height.saturating_sub(HEADER_HEIGHT + 2);
    let inner_height = page_height.saturating_sub(2) as usize;
    let inner_width = width.saturating_sub(4) as usize;
    dashboard_lines(view, inner_width)
        .len()
        .saturating_sub(inner_height.max(1))
}

pub(super) const DASHBOARD_LABEL_WIDTH: usize = 15;

#[cfg(test)]
pub(super) fn key_value_wrapped(label: &str, value: String, width: usize) -> Vec<Line<'static>> {
    key_value_wrapped_with(label, value, width, DASHBOARD_LABEL_WIDTH)
}

pub(super) fn key_value_wrapped_with(
    label: &str,
    value: String,
    width: usize,
    label_width: usize,
) -> Vec<Line<'static>> {
    let value_width = width.saturating_sub(label_width).max(1);
    setup_lines(label, value, label_width, value_width)
}
