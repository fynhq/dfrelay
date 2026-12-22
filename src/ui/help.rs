use super::*;

pub(super) fn help_content_lines(view: &View, width: usize) -> Vec<Line<'static>> {
    let text = view.text();
    let mut lines = Vec::new();
    push_help_line(
        &mut lines,
        &format!("{}: DFRelay v{}", text.version, crate::version::DISPLAY),
        Style::default(),
        width,
    );
    lines.push(Line::from(""));
    for (index, section) in text.help_sections.iter().enumerate() {
        if index > 0 {
            lines.push(Line::from(""));
        }
        push_help_line(
            &mut lines,
            section.title,
            Style::default()
                .fg(Color::Cyan)
                .add_modifier(Modifier::BOLD),
            width,
        );
        for line in section.lines {
            push_help_line(&mut lines, &format!("  {line}"), Style::default(), width);
        }
    }
    lines
}

pub(super) fn push_help_line(
    lines: &mut Vec<Line<'static>>,
    text: &str,
    style: Style,
    width: usize,
) {
    for chunk in wrap_help_text(text, width) {
        lines.push(Line::from(Span::styled(chunk, style)));
    }
}

pub(super) fn help_page_max_scroll(view: &View, width: u16, page_height: u16) -> usize {
    let visible = page_height.saturating_sub(2) as usize;
    let inner_width = width.saturating_sub(4).max(1) as usize;
    let total = help_content_lines(view, inner_width).len();
    total.saturating_sub(visible.max(1))
}

pub fn help_max_scroll(view: &View, width: u16, height: u16) -> usize {
    if view.page != Page::Help || width < 60 || height < 16 {
        return 0;
    }
    let page_height = height.saturating_sub(HEADER_HEIGHT + 2);
    help_page_max_scroll(view, width, page_height)
}

pub(super) fn render_help(frame: &mut Frame, view: &View, area: ratatui::layout::Rect) {
    let text = view.text();
    let inner_width = area.width.saturating_sub(4).max(1) as usize;
    let lines = help_content_lines(view, inner_width);
    let max_scroll = help_page_max_scroll(view, area.width, area.height);
    let offset = view.help_scroll.min(max_scroll);
    let paragraph = Paragraph::new(lines)
        .block(titled_block(text.help_title))
        .wrap(Wrap { trim: false })
        .scroll((offset as u16, 0));
    frame.render_widget(paragraph, area);
}
