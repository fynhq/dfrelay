use super::*;

pub(super) fn setup_lines(
    label: &str,
    value: String,
    label_width: usize,
    value_width: usize,
) -> Vec<Line<'static>> {
    let padding = " ".repeat(label_width.saturating_sub(UnicodeWidthStr::width(label)));
    let indent = " ".repeat(label_width);
    wrap_display_text(&value, value_width)
        .into_iter()
        .enumerate()
        .map(|(index, chunk)| {
            if index == 0 {
                Line::from(vec![
                    Span::raw(format!("{label}{padding}")),
                    Span::raw(chunk),
                ])
            } else {
                Line::from(vec![Span::raw(indent.clone()), Span::raw(chunk)])
            }
        })
        .collect()
}

pub(super) fn animated_status_line(
    label: &str,
    tick: u64,
    width: usize,
    palette: Palette,
    progress: bool,
) -> Line<'static> {
    let prefix = format!("{} {label}", spinner_frame(tick));
    let prefix_width = UnicodeWidthStr::width(prefix.as_str());
    let mut spans = vec![Span::styled(prefix, Style::default().fg(Color::Yellow))];
    if progress && prefix_width + 2 + PROGRESS_BAR_WIDTH + 2 <= width {
        let muted = Style::default().fg(palette.muted());
        let filled = Style::default().fg(Color::Yellow);
        let (offset, fill) = progress_fill(tick, PROGRESS_BAR_WIDTH);
        spans.push(Span::raw("  "));
        spans.push(Span::styled("[", muted));
        if offset > 0 {
            spans.push(Span::styled("░".repeat(offset), muted));
        }
        spans.push(Span::styled("█".repeat(fill), filled));
        let tail = PROGRESS_BAR_WIDTH.saturating_sub(offset + fill);
        if tail > 0 {
            spans.push(Span::styled("░".repeat(tail), muted));
        }
        spans.push(Span::styled("]", muted));
    }
    Line::from(spans)
}

pub(super) fn setup_content_lines(
    view: &View,
    inner_width: usize,
    selected: usize,
    tick: u64,
    palette: Palette,
) -> (Vec<Line<'static>>, usize) {
    let text = view.text();
    let installed = view.binary_status != BinaryStatus::NotInstalled;
    let mut rows: Vec<(&'static str, String)> = Vec::new();
    if installed {
        let current =
            binary_version_text(view.binary_version.as_deref()).unwrap_or_else(|| "—".to_string());
        rows.push((text.setup_current_version, current));
        let verified = match view.binary_verified {
            Some(true) => text.setup_verified_ok,
            Some(false) => text.setup_unverified,
            None => text.settings_unset,
        };
        rows.push((text.setup_verified, verified.to_string()));
    }
    if let Some(latest) = binary_version_text(view.latest_binary_version.as_deref()) {
        rows.push((text.setup_latest_version, latest));
    }
    if view.previous_binary_available {
        let previous = binary_version_text(view.previous_binary_version.as_deref())
            .unwrap_or_else(|| "—".to_string());
        rows.push((text.setup_previous_version, previous));
    }
    rows.push((text.setup_status, view.binary_status_text()));
    rows.push((
        text.settings_singbox_log_level,
        view.config.singbox_log_level.label().to_string(),
    ));
    rows.push((text.settings_binary, view.binary_path.clone()));
    rows.push((
        text.setup_official_url,
        "https://github.com/SagerNet/sing-box/releases".to_string(),
    ));
    rows.push((text.setup_inbox_path, view.inbox_path.clone()));

    let label_width = rows
        .iter()
        .map(|(label, _)| UnicodeWidthStr::width(*label))
        .max()
        .unwrap_or(0)
        + 2;
    let value_width = inner_width.saturating_sub(label_width).max(1);
    let mut lines = Vec::new();
    for (label, value) in rows {
        lines.extend(setup_lines(label, value, label_width, value_width));
    }
    let muted = Style::default().fg(palette.muted());
    // Pre-wrap fixed text so one logical line equals one rendered row and the
    // scroll offset computed from candidate lines stays accurate.
    for chunk in wrap_display_text(text.setup_formats, inner_width) {
        lines.push(Line::from(Span::styled(chunk, muted)));
    }
    for chunk in wrap_display_text(text.setup_checksum, inner_width) {
        lines.push(Line::from(Span::styled(chunk, muted)));
    }
    if view.setup.installing {
        lines.push(animated_status_line(
            text.setup_installing,
            tick,
            inner_width,
            palette,
            false,
        ));
    } else if view.setup.rollback_in_flight {
        lines.push(animated_status_line(
            text.setup_switching,
            tick,
            inner_width,
            palette,
            false,
        ));
    } else if view.setup.downloading {
        lines.push(animated_status_line(
            text.setup_downloading,
            tick,
            inner_width,
            palette,
            true,
        ));
    } else {
        for chunk in wrap_display_text(text.setup_install_hint, inner_width) {
            lines.push(Line::from(Span::styled(
                chunk,
                Style::default().fg(Color::Yellow),
            )));
        }
    }
    if let Some(message) = &view.setup.message {
        for chunk in wrap_display_text(message, inner_width) {
            lines.push(Line::from(Span::styled(
                chunk,
                Style::default().fg(Color::Red),
            )));
        }
    }
    lines.push(Line::from(""));
    let candidate_start = lines.len();
    if view.setup.candidates.is_empty() {
        lines.push(Line::from(text.setup_no_candidates));
    } else {
        let selected_style = Style::default().fg(Color::Black).bg(Color::Cyan);
        for (index, candidate) in view.setup.candidates.iter().enumerate() {
            let is_selected = index == selected;
            let suffix = if candidate.has_checksum {
                " [sha256]"
            } else {
                " [!]"
            };
            let suffix_width = UnicodeWidthStr::width(suffix);
            let label_available = inner_width.saturating_sub(2 + suffix_width).max(1);
            let label = truncate_to_width(&candidate.label, label_available);
            let mut spans = Vec::new();
            if is_selected {
                let content_width = 2 + UnicodeWidthStr::width(label.as_str()) + suffix_width;
                spans.push(Span::styled("▸ ", selected_style));
                spans.push(Span::styled(label, selected_style));
                spans.push(Span::styled(suffix, selected_style));
                let pad = inner_width.saturating_sub(content_width);
                if pad > 0 {
                    spans.push(Span::styled(" ".repeat(pad), selected_style));
                }
            } else {
                let suffix_style = if candidate.has_checksum {
                    muted
                } else {
                    Style::default().fg(Color::Yellow)
                };
                spans.push(Span::raw("  "));
                spans.push(Span::raw(label));
                spans.push(Span::styled(suffix, suffix_style));
            }
            lines.push(Line::from(spans));
        }
    }
    (lines, candidate_start)
}

pub(super) fn render_setup_popup(
    frame: &mut Frame,
    view: &View,
    selected: usize,
    area: ratatui::layout::Rect,
    tick: u64,
    palette: Palette,
) {
    let text = view.text();
    let width = popup_width(area, 12, 72, 100);
    let inner_width = width.saturating_sub(4) as usize;
    let (lines, candidate_start) = setup_content_lines(view, inner_width, selected, tick, palette);
    let height = popup_height(area, &lines);
    let inner_height = height.saturating_sub(2) as usize;
    let selected_line = candidate_start.saturating_add(selected);
    let offset = if view.setup.candidates.is_empty() {
        0
    } else {
        selected_line.saturating_sub(inner_height.saturating_sub(1))
    };
    let popup = centered_rect(area, width, height);
    frame.render_widget(Clear, popup);
    let title = format!("{}  {}", text.setup_title, text.setup_key_hints);
    let paragraph = Paragraph::new(lines)
        .block(titled_block(title))
        .scroll((u16::try_from(offset).unwrap_or(u16::MAX), 0));
    frame.render_widget(paragraph, popup);
}
