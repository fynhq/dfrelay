use super::*;

pub(super) fn render_settings(
    frame: &mut Frame,
    view: &View,
    area: ratatui::layout::Rect,
    palette: Palette,
) {
    let text = view.text();
    let block = titled_block(format!(
        "{}  {}",
        text.settings_title, text.settings_key_hints
    ));
    let rows: Vec<(&'static str, String, bool)> = settings_items(view.config.allow_lan)
        .iter()
        .map(|item| setting_content(view, *item))
        .collect();
    let label_width = rows
        .iter()
        .map(|(label, _, _)| UnicodeWidthStr::width(*label))
        .max()
        .unwrap_or(0)
        .max(16)
        + 2;
    let inner_width = area.width.saturating_sub(4) as usize;
    let value_width = inner_width.saturating_sub(2 + label_width).max(1);
    let item_count = rows.len();
    let items: Vec<ListItem> = rows
        .into_iter()
        .enumerate()
        .map(|(index, (label, value, read_only))| {
            ListItem::new(settings_lines(
                index == view.selected,
                label,
                value,
                read_only.then_some(text.settings_read_only),
                label_width,
                value_width,
                palette,
            ))
        })
        .collect();
    let mut state = ListState::default();
    state.select(Some(view.selected.min(item_count.saturating_sub(1))));
    let list = List::new(items)
        .block(block)
        .highlight_style(Style::default().fg(Color::Black).bg(Color::Cyan));
    frame.render_stateful_widget(list, area, &mut state);
}

pub(super) fn setting_content(view: &View, item: SettingsItem) -> (&'static str, String, bool) {
    (
        item.label(view.text()),
        view.setting_value(item),
        item.read_only(),
    )
}

pub(super) fn settings_lines(
    selected: bool,
    label: &str,
    value: String,
    read_only_marker: Option<&str>,
    label_width: usize,
    value_width: usize,
    palette: Palette,
) -> Vec<Line<'static>> {
    let padding = " ".repeat(label_width.saturating_sub(UnicodeWidthStr::width(label)));
    let indent = " ".repeat(2 + label_width);
    let (row_marker_style, label_style, value_style) = if selected {
        (
            Style::default().fg(Color::Black),
            Style::default().fg(Color::Black),
            Style::default().fg(Color::Black),
        )
    } else {
        (
            Style::default().fg(Color::Cyan),
            Style::default(),
            Style::default(),
        )
    };
    let ro_marker_style = if selected {
        Style::default().fg(Color::Black)
    } else {
        Style::default().fg(palette.muted())
    };
    let marker_width = read_only_marker
        .map(|marker| 1 + UnicodeWidthStr::width(marker))
        .unwrap_or(0);
    let wrap_width = value_width.saturating_sub(marker_width).max(1);
    let chunks = wrap_display_text(&value, wrap_width);
    let last_index = chunks.len().saturating_sub(1);
    chunks
        .into_iter()
        .enumerate()
        .map(|(index, chunk)| {
            let mut spans = if index == 0 {
                vec![
                    Span::styled(if selected { "▸ " } else { "  " }, row_marker_style),
                    Span::styled(format!("{label}{padding}"), label_style),
                ]
            } else {
                vec![Span::raw(indent.clone())]
            };
            spans.push(Span::styled(chunk, value_style));
            if index == last_index {
                if let Some(marker) = read_only_marker {
                    spans.push(Span::styled(format!(" {marker}"), ro_marker_style));
                }
            }
            Line::from(spans)
        })
        .collect()
}
