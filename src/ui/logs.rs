use super::*;

pub(super) fn log_level_style(level: LogLevel, palette: Palette) -> Style {
    match level {
        LogLevel::Error => Style::default().fg(Color::Red),
        LogLevel::Warn => Style::default().fg(Color::Yellow),
        LogLevel::Info => Style::default(),
        LogLevel::Debug | LogLevel::Trace => Style::default().fg(palette.muted()),
    }
}

pub(super) fn render_logs(
    frame: &mut Frame,
    view: &View,
    area: ratatui::layout::Rect,
    palette: Palette,
) {
    let text = view.text();
    let follow = if view.log_follow {
        text.common_on
    } else {
        text.common_off
    };
    let title = format!(
        "{}  [{}] [{}]  {}:{}",
        text.logs_title,
        view.log_source.label(),
        view.log_filter.label(),
        text.logs_follow,
        follow
    );
    let block = titled_block(title);
    if view.logs.is_empty() {
        let empty = if view.log_source == LogSource::All {
            text.logs_empty
        } else {
            text.logs_empty_source
        };
        frame.render_widget(Paragraph::new(empty).block(block), area);
        return;
    }
    let selected = view.selected.min(view.logs.len().saturating_sub(1));
    let (start, end) = visible_row_range(view.logs.len(), selected, area.height.saturating_sub(2));
    let lines: Vec<ListItem> = view.logs[start..end]
        .iter()
        .map(|line| {
            ListItem::new(Line::from(Span::styled(
                line.display(view.log_timestamp),
                log_level_style(line.level, palette),
            )))
        })
        .collect();
    let mut state = ListState::default();
    if start < end {
        state.select(Some(selected - start));
    }
    frame.render_stateful_widget(
        List::new(lines)
            .block(block)
            .highlight_style(Style::default().fg(Color::Black).bg(Color::Cyan)),
        area,
        &mut state,
    );
}

pub(super) fn log_detail_lines(
    line: &LogLine,
    inner_width: usize,
    palette: Palette,
) -> Vec<Line<'static>> {
    let level_style = log_level_style(line.level, palette);
    let mut lines = vec![
        Line::from(vec![
            Span::styled(line.level.label(), level_style),
            Span::raw(format!("  [{}]", line.component.label())),
        ]),
        Line::from(Span::styled(
            line.timestamp.clone(),
            Style::default().fg(palette.muted()),
        )),
        Line::from(""),
    ];
    for chunk in wrap_display_text(&line.message, inner_width) {
        lines.push(Line::from(chunk));
    }
    lines
}

pub(super) fn log_detail_hint_lines(
    text: &Text,
    inner_width: usize,
    palette: Palette,
) -> Vec<Line<'static>> {
    wrap_display_text(text.logs_detail_hint, inner_width)
        .into_iter()
        .map(|chunk| Line::from(Span::styled(chunk, Style::default().fg(palette.muted()))))
        .collect()
}

pub(super) fn log_detail_area(area: Rect) -> (u16, u16) {
    let width = popup_width(area, 10, 40, 100);
    let height = area.height.saturating_sub(4).clamp(8, 14).min(area.height);
    (width, height)
}

pub(super) fn log_detail_max_scroll_for(
    text: &Text,
    line: &LogLine,
    area: Rect,
    palette: Palette,
) -> usize {
    let (width, height) = log_detail_area(area);
    let inner_width = width.saturating_sub(4) as usize;
    let content = log_detail_lines(line, inner_width, palette).len();
    let hint = log_detail_hint_lines(text, inner_width, palette).len();
    let visible = (height.saturating_sub(2) as usize)
        .saturating_sub(hint)
        .max(1);
    content.saturating_sub(visible)
}

pub fn log_detail_max_scroll(view: &View, width: u16, height: u16, palette: Palette) -> usize {
    if width < 60 || height < 16 {
        return 0;
    }
    let Some((line, _)) = view.overlay.as_ref().and_then(Overlay::log_detail) else {
        return 0;
    };
    log_detail_max_scroll_for(view.text(), line, Rect::new(0, 0, width, height), palette)
}

pub(super) fn render_log_detail(
    frame: &mut Frame,
    text: &Text,
    line: &LogLine,
    scroll: usize,
    area: Rect,
    palette: Palette,
) {
    let (width, height) = log_detail_area(area);
    let max_scroll = log_detail_max_scroll_for(text, line, area, palette);
    let offset = scroll.min(max_scroll);
    let popup = centered_rect(area, width, height);
    frame.render_widget(Clear, popup);
    frame.render_widget(
        Paragraph::new("").block(titled_block(text.logs_detail_title)),
        popup,
    );

    let inner = Rect {
        x: popup.x.saturating_add(2),
        y: popup.y.saturating_add(1),
        width: popup.width.saturating_sub(4),
        height: popup.height.saturating_sub(2),
    };
    if inner.width == 0 || inner.height == 0 {
        return;
    }
    let inner_width = inner.width as usize;
    let hint_lines = log_detail_hint_lines(text, inner_width, palette);
    let hint_height = u16::try_from(hint_lines.len())
        .unwrap_or(u16::MAX)
        .min(inner.height);
    let content_height = inner.height.saturating_sub(hint_height);
    let content_area = Rect {
        height: content_height,
        ..inner
    };
    let hint_area = Rect {
        y: inner.y.saturating_add(content_height),
        height: hint_height,
        ..inner
    };
    let content = Paragraph::new(log_detail_lines(line, inner_width, palette))
        .scroll((u16::try_from(offset).unwrap_or(u16::MAX), 0));
    frame.render_widget(content, content_area);
    frame.render_widget(Paragraph::new(hint_lines), hint_area);
}
