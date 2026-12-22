use super::setup::render_setup_popup;
use super::*;

pub(super) struct InputField<'a> {
    pub(super) marker: &'static str,
    pub(super) label: &'static str,
    pub(super) label_width: usize,
    pub(super) input: &'a LineInput,
    pub(super) focused: bool,
    pub(super) label_style: Style,
}

pub(super) fn cursor_style() -> Style {
    Style::default()
        .fg(Color::Cyan)
        .add_modifier(Modifier::BOLD)
}

pub(super) fn input_lines(field: InputField<'_>, width: usize) -> Vec<Line<'static>> {
    let InputField {
        marker,
        label,
        label_width,
        input,
        focused,
        label_style,
    } = field;
    let padding = " ".repeat(label_width.saturating_sub(UnicodeWidthStr::width(label)));
    let prefix_width = UnicodeWidthStr::width(marker) + label_width + UnicodeWidthStr::width(": ");
    let value_width = width.saturating_sub(prefix_width).saturating_sub(1).max(1);
    let chars: Vec<char> = input.value.chars().collect();
    let cursor = input.cursor.min(chars.len());
    let mut chunks: Vec<(usize, usize)> = Vec::new();
    let mut start = 0;
    let mut current_width = 0;
    for (index, ch) in chars.iter().enumerate() {
        let char_width = UnicodeWidthChar::width(*ch).unwrap_or(0);
        if index > start && current_width + char_width > value_width {
            chunks.push((start, index));
            start = index;
            current_width = 0;
        }
        current_width += char_width;
    }
    chunks.push((start, chars.len()));

    let marker_style = field_marker_style(focused);
    let caret_style = cursor_style();
    let mut caret_placed = false;
    let mut lines = Vec::new();
    for (line_index, (start, end)) in chunks.iter().copied().enumerate() {
        let mut spans = Vec::new();
        if line_index == 0 {
            if !marker.is_empty() {
                spans.push(Span::styled(marker, marker_style));
            }
            spans.push(Span::styled(format!("{label}{padding}"), label_style));
            spans.push(Span::raw(": "));
        } else {
            spans.push(Span::raw(" ".repeat(prefix_width)));
        }
        let mut text = String::new();
        for (index, ch) in chars.iter().enumerate().take(end).skip(start) {
            if focused && !caret_placed && index == cursor {
                if !text.is_empty() {
                    spans.push(Span::styled(std::mem::take(&mut text), Style::default()));
                }
                spans.push(Span::styled("▏", caret_style));
                caret_placed = true;
            }
            text.push(*ch);
        }
        // A caret at a chunk boundary belongs to the next chunk; only the final
        // chunk may render it at its end.
        if focused && !caret_placed && cursor == end && line_index + 1 == chunks.len() {
            if !text.is_empty() {
                spans.push(Span::styled(std::mem::take(&mut text), Style::default()));
            }
            spans.push(Span::styled("▏", caret_style));
            caret_placed = true;
        }
        if !text.is_empty() {
            spans.push(Span::styled(text, Style::default()));
        }
        if spans.is_empty() {
            spans.push(Span::raw(""));
        }
        lines.push(Line::from(spans));
    }
    lines
}

pub(super) fn popup_width(area: Rect, margin: u16, min: u16, max: u16) -> u16 {
    area.width
        .saturating_sub(margin)
        .clamp(min, max)
        .min(area.width)
}

pub(super) fn centered_rect(area: Rect, width: u16, height: u16) -> Rect {
    let width = width.min(area.width);
    let height = height.min(area.height);
    Rect::new(
        area.x + area.width.saturating_sub(width) / 2,
        area.y + area.height.saturating_sub(height) / 2,
        width,
        height,
    )
}

pub(super) fn popup_paragraph(title: &str, lines: Vec<Line<'static>>) -> Paragraph<'static> {
    Paragraph::new(lines).block(titled_block(title))
}

pub(super) fn popup_height(area: Rect, lines: &[Line<'static>]) -> u16 {
    let height = lines.len().saturating_add(2);
    u16::try_from(height).unwrap_or(u16::MAX).min(area.height)
}

pub(super) fn active_label_style() -> Style {
    Style::default()
        .fg(Color::Cyan)
        .add_modifier(Modifier::BOLD)
}

pub(super) fn inactive_label_style(palette: Palette) -> Style {
    Style::default().fg(palette.muted())
}

pub(super) fn field_label_style(focused: bool, palette: Palette) -> Style {
    if focused {
        active_label_style()
    } else {
        inactive_label_style(palette)
    }
}

pub(super) fn field_marker(focused: bool) -> &'static str {
    if focused {
        "▸ "
    } else {
        "  "
    }
}

pub(super) fn field_marker_style(focused: bool) -> Style {
    if focused {
        Style::default().fg(Color::Cyan)
    } else {
        Style::default()
    }
}

pub(super) fn edit_error_lines(error: Option<&str>, inner_width: usize) -> Vec<Line<'static>> {
    let Some(error) = error else {
        return Vec::new();
    };
    wrap_display_text(error, inner_width)
        .into_iter()
        .map(|chunk| Line::from(Span::styled(chunk, Style::default().fg(Color::Red))))
        .collect()
}

pub(super) fn edit_hint_lines(
    hint: &str,
    inner_width: usize,
    palette: Palette,
) -> Vec<Line<'static>> {
    wrap_display_text(hint, inner_width)
        .into_iter()
        .map(|chunk| Line::from(Span::styled(chunk, Style::default().fg(palette.muted()))))
        .collect()
}

pub(super) fn caret_line(lines: &[Line<'static>]) -> Option<usize> {
    let caret_style = cursor_style();
    lines.iter().position(|line| {
        line.spans
            .iter()
            .any(|span| span.content.as_ref() == "▏" && span.style == caret_style)
    })
}

pub(super) fn render_overlay(
    frame: &mut Frame,
    view: &View,
    area: Rect,
    tick: u64,
    palette: Palette,
) {
    let Some(overlay) = &view.overlay else {
        return;
    };
    match overlay {
        Overlay::Edit(form) => render_edit_form(frame, view.text(), form, area, palette),
        Overlay::Setup { selected } => {
            render_setup_popup(frame, view, *selected, area, tick, palette)
        }
        Overlay::LogDetail { line, scroll } => {
            render_log_detail(frame, view.text(), line, *scroll, area, palette)
        }
        Overlay::LanguagePicker { selected } => {
            render_language_picker(frame, view, *selected, area, palette)
        }
    }
}

pub(super) fn render_language_picker(
    frame: &mut Frame,
    view: &View,
    selected: usize,
    area: Rect,
    palette: Palette,
) {
    let text = view.text();
    let width = popup_width(area, 12, 32, 48);
    let inner_width = width.saturating_sub(4) as usize;
    let selected_style = Style::default().fg(Color::Black).bg(Color::Cyan);
    let current_style = active_label_style();
    let mut lines = Vec::new();
    for (index, lang) in Lang::ALL.iter().enumerate() {
        let label = truncate_to_width(lang.label(), inner_width.saturating_sub(2));
        if index == selected {
            let pad = inner_width.saturating_sub(2 + UnicodeWidthStr::width(label.as_str()));
            let mut spans = vec![Span::styled("▸ ", selected_style)];
            spans.push(Span::styled(label, selected_style));
            if pad > 0 {
                spans.push(Span::styled(" ".repeat(pad), selected_style));
            }
            lines.push(Line::from(spans));
        } else if *lang == view.config.language {
            lines.push(Line::from(vec![
                Span::raw("  "),
                Span::styled(label, current_style),
            ]));
        } else {
            lines.push(Line::from(vec![Span::raw("  "), Span::raw(label)]));
        }
    }
    lines.push(Line::from(""));
    for chunk in wrap_display_text(text.language_hint, inner_width) {
        lines.push(Line::from(Span::styled(
            chunk,
            Style::default().fg(palette.muted()),
        )));
    }
    let height = popup_height(area, &lines);
    let popup = centered_rect(area, width, height);
    frame.render_widget(Clear, popup);
    frame.render_widget(popup_paragraph(text.settings_language, lines), popup);
}

pub(super) fn render_edit_form(
    frame: &mut Frame,
    text: &Text,
    form: &EditForm,
    area: Rect,
    palette: Palette,
) {
    let width = popup_width(area, 12, 44, 88);
    let inner_width = width.saturating_sub(4) as usize;
    let body = match form {
        EditForm::Subscription(form) => subscription_form_lines(text, form, inner_width, palette),
        EditForm::Keyword(form) => keyword_form_lines(text, form, inner_width),
        EditForm::Settings(form) => settings_form_lines(text, form, inner_width, palette),
    };
    let error = match form {
        EditForm::Subscription(form) => form.error.as_deref(),
        EditForm::Keyword(form) => form.error.as_deref(),
        EditForm::Settings(form) => form.error.as_deref(),
    };
    let error_lines = edit_error_lines(error, inner_width);
    let hint_lines = edit_hint_lines(form.hint(text), inner_width, palette);

    let desired_height = body.len() + error_lines.len() + hint_lines.len() + 3;
    let height = u16::try_from(desired_height)
        .unwrap_or(u16::MAX)
        .min(area.height);
    let popup = centered_rect(area, width, height);
    frame.render_widget(Clear, popup);
    frame.render_widget(popup_paragraph(form.title(text), Vec::new()), popup);

    let inner = Rect {
        x: popup.x.saturating_add(2),
        y: popup.y.saturating_add(1),
        width: popup.width.saturating_sub(4),
        height: popup.height.saturating_sub(2),
    };
    if inner.width == 0 || inner.height == 0 {
        return;
    }

    // Keep a fixed feedback block (error plus hint) at the bottom and scroll
    // only the fields, capping the error so the hint and focus stay visible.
    let inner_height = inner.height as usize;
    let hint_height = hint_lines.len().min(inner_height);
    let half_body = (inner_height / 2).max(1);
    let min_body = body.len().min(half_body).min(inner_height);
    let error_capacity = inner_height
        .saturating_sub(hint_height + 1 + min_body)
        .min(error_lines.len());
    let feedback_height = (hint_height + 1 + error_capacity).min(inner_height);
    let body_height = inner_height - feedback_height;
    let focus_line = caret_line(&body).unwrap_or_else(|| body.len().saturating_sub(1));
    let max_offset = body.len().saturating_sub(body_height.max(1));
    let offset = focus_line
        .saturating_sub(body_height.saturating_sub(1))
        .min(max_offset);

    let body_area = Rect {
        height: u16::try_from(body_height).unwrap_or(u16::MAX),
        ..inner
    };
    let feedback_area = Rect {
        y: inner.y.saturating_add(body_area.height),
        height: u16::try_from(feedback_height).unwrap_or(u16::MAX),
        ..inner
    };
    let body = Paragraph::new(body).scroll((u16::try_from(offset).unwrap_or(u16::MAX), 0));
    frame.render_widget(body, body_area);
    if feedback_height > 0 {
        let mut feedback = vec![Line::from("")];
        feedback.extend(error_lines.into_iter().take(error_capacity));
        feedback.extend(hint_lines);
        frame.render_widget(Paragraph::new(feedback), feedback_area);
    }
}

pub(super) fn subscription_form_lines(
    text: &Text,
    form: &SubscriptionForm,
    inner_width: usize,
    palette: Palette,
) -> Vec<Line<'static>> {
    let label_width = [
        text.subscription_form_name,
        text.subscription_form_url,
        text.subscription_form_enabled,
    ]
    .iter()
    .map(|label| UnicodeWidthStr::width(*label))
    .max()
    .unwrap_or(0);

    let mut lines = input_lines(
        InputField {
            marker: field_marker(form.focus == 0),
            label: text.subscription_form_name,
            label_width,
            input: &form.name,
            focused: form.focus == 0,
            label_style: field_label_style(form.focus == 0, palette),
        },
        inner_width,
    );
    lines.extend(input_lines(
        InputField {
            marker: field_marker(form.focus == 1),
            label: text.subscription_form_url,
            label_width,
            input: &form.url,
            focused: form.focus == 1,
            label_style: field_label_style(form.focus == 1, palette),
        },
        inner_width,
    ));
    let enabled_label = text.subscription_form_enabled;
    let enabled_padding =
        " ".repeat(label_width.saturating_sub(UnicodeWidthStr::width(enabled_label)));
    lines.push(Line::from(vec![
        Span::styled(
            field_marker(form.focus == 2),
            field_marker_style(form.focus == 2),
        ),
        Span::styled(
            format!("{enabled_label}{enabled_padding}"),
            field_label_style(form.focus == 2, palette),
        ),
        Span::raw(": "),
        Span::raw(if form.enabled { "[✓]" } else { "[ ]" }),
        Span::raw("  Space"),
    ]));
    lines
}

pub(super) fn keyword_form_lines(
    text: &Text,
    form: &KeywordForm,
    inner_width: usize,
) -> Vec<Line<'static>> {
    let title = form.title(text);
    input_lines(
        InputField {
            marker: "",
            label: title,
            label_width: UnicodeWidthStr::width(title),
            input: &form.value,
            focused: true,
            label_style: active_label_style(),
        },
        inner_width,
    )
}

pub(super) fn settings_form_lines(
    text: &Text,
    form: &SettingsForm,
    inner_width: usize,
    palette: Palette,
) -> Vec<Line<'static>> {
    let label_width = UnicodeWidthStr::width(text.settings_lan_username)
        .max(UnicodeWidthStr::width(text.settings_lan_password));
    let username_focused = form.active == SettingsField::LanUsername;
    let password_focused = form.active == SettingsField::LanPassword;
    let mut lines = input_lines(
        InputField {
            marker: field_marker(username_focused),
            label: text.settings_lan_username,
            label_width,
            input: &form.username,
            focused: username_focused,
            label_style: field_label_style(username_focused, palette),
        },
        inner_width,
    );
    lines.extend(input_lines(
        InputField {
            marker: field_marker(password_focused),
            label: text.settings_lan_password,
            label_width,
            input: &form.password,
            focused: password_focused,
            label_style: field_label_style(password_focused, palette),
        },
        inner_width,
    ));
    lines
}
