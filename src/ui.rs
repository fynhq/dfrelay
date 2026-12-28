use std::time::{Duration, Instant};

use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{
    Block, Borders, Cell, Clear, List, ListItem, ListState, Padding, Paragraph, Row, Table,
    TableState, Tabs, Wrap,
};
use ratatui::Frame;
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

use crate::i18n::{Lang, Text};
use crate::logging::{LogLevel, LogLine, LogSource};
use crate::singbox::tags;
use crate::state::{
    settings_items, EditForm, KeywordForm, LineInput, Overlay, Page, ProxyStatus, SettingsField,
    SettingsForm, SettingsItem, SubscriptionForm, MAIN_PAGES,
};
use crate::theme::Palette;
use crate::view::{BinaryStatus, View};

const HEADER_HEIGHT: u16 = 4;
const FAST_TICK: Duration = Duration::from_millis(100);
pub const STATUS_PULSE: Duration = Duration::from_millis(800);
const SPINNER_FRAMES: [&str; 10] = ["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧", "⠇", "⠏"];
const PROGRESS_BAR_WIDTH: usize = 12;

pub fn needs_animation(view: &View) -> bool {
    let setup_busy = matches!(view.overlay, Some(Overlay::Setup { .. }))
        && (view.setup.downloading || view.setup.installing || view.setup.rollback_in_flight);
    matches!(view.page, Page::Nodes | Page::Subscriptions)
        || view.restart_in_progress
        || matches!(view.status, ProxyStatus::Starting | ProxyStatus::Stopping)
        || setup_busy
}

pub fn animation_period(view: &View) -> Option<Duration> {
    if needs_animation(view) {
        Some(FAST_TICK)
    } else if view.status == ProxyStatus::Running {
        Some(STATUS_PULSE)
    } else {
        None
    }
}

pub fn next_animation_deadline(period: Duration, status_start: Instant, now: Instant) -> Instant {
    if period == STATUS_PULSE {
        let elapsed = now.duration_since(status_start).as_millis();
        let remainder = elapsed % STATUS_PULSE.as_millis();
        now + Duration::from_millis((STATUS_PULSE.as_millis() - remainder) as u64)
    } else {
        now + period
    }
}

pub fn status_pulse_green(elapsed: Duration) -> bool {
    (elapsed.as_millis() / STATUS_PULSE.as_millis()) % 2 == 1
}

fn status_dot_style(green: bool, palette: Palette) -> Style {
    if green {
        Style::default().fg(Color::Green)
    } else {
        Style::default().fg(palette.muted())
    }
}

fn spinner_frame(tick: u64) -> &'static str {
    SPINNER_FRAMES[(tick % SPINNER_FRAMES.len() as u64) as usize]
}

fn progress_fill(tick: u64, width: usize) -> (usize, usize) {
    let width = width.max(4);
    let fill = (width / 3).max(2).min(width);
    let span = width - fill;
    if span == 0 {
        return (0, fill);
    }
    let cycle = tick as usize % (span * 2);
    let offset = if cycle <= span {
        cycle
    } else {
        span * 2 - cycle
    };
    (offset, fill)
}

pub fn render_at(frame: &mut Frame, view: &View, tick: u64, status_green: bool, palette: Palette) {
    let area = frame.area();
    frame.render_widget(Clear, area);
    if area.width < 60 || area.height < 16 {
        let paragraph = Paragraph::new(view.text().terminal_too_small)
            .block(titled_block(view.text().app_title))
            .wrap(Wrap { trim: true });
        frame.render_widget(paragraph, area);
        return;
    }

    let chunks = Layout::vertical([
        Constraint::Length(HEADER_HEIGHT),
        Constraint::Length(1),
        Constraint::Min(3),
        Constraint::Length(1),
    ])
    .split(area);

    render_header(frame, view, chunks[0], tick, status_green, palette);
    render_tabs(frame, view, chunks[1]);
    if view.overlay.is_none() {
        render_page(frame, view, chunks[2], tick, palette);
    }
    render_footer(frame, view, chunks[3], tick, palette);
    render_overlay(frame, view, area, tick, palette);
}

fn titled_block(title: impl Into<String>) -> Block<'static> {
    Block::default()
        .borders(Borders::ALL)
        .padding(Padding::horizontal(1))
        .title(format!(" {} ", title.into()))
}

fn render_header(
    frame: &mut Frame,
    view: &View,
    area: ratatui::layout::Rect,
    tick: u64,
    status_green: bool,
    palette: Palette,
) {
    let text = view.text();
    let status_text = match (view.status == ProxyStatus::Running, view.uptime_text()) {
        (true, Some(uptime)) => view
            .config
            .language
            .running_with_uptime(text.status_running, &uptime),
        _ => view.status.label(text).to_string(),
    };
    let status_style = match view.status {
        ProxyStatus::Running => Style::default().fg(Color::Green),
        ProxyStatus::Starting | ProxyStatus::Stopping => Style::default().fg(Color::Yellow),
        ProxyStatus::Failed => Style::default().fg(Color::Red),
        ProxyStatus::Stopped => Style::default().fg(palette.muted()),
    };
    let (status_prefix, prefix_style) = match view.status {
        ProxyStatus::Starting | ProxyStatus::Stopping => {
            (format!("{} ", spinner_frame(tick)), status_style)
        }
        ProxyStatus::Running => ("◉ ".to_string(), status_dot_style(status_green, palette)),
        ProxyStatus::Stopped | ProxyStatus::Failed => ("◉ ".to_string(), status_style),
    };
    let current = view.current_node().unwrap_or(text.no_nodes);
    let prefix = format!("{}: ", text.nodes_title);
    let middle = format!(
        "   {}: {}",
        text.connections, view.metrics.total_connections
    );
    let api_suffix = if view.metrics_stale {
        format!(" · {}", text.msg_clash_api_unknown)
    } else {
        String::new()
    };
    let network_suffix = format!(
        "   {}: ↓ {} ↑ {}",
        text.network,
        format_rate(view.down_speed),
        format_rate(view.up_speed)
    );
    let available = (area.width as usize).saturating_sub(4);
    let summary = header_summary(
        &prefix,
        current,
        &middle,
        &network_suffix,
        &api_suffix,
        available,
    );

    let left_width = UnicodeWidthStr::width(status_prefix.as_str())
        + UnicodeWidthStr::width(status_text.as_str());
    let mut first_line = vec![
        Span::styled(status_prefix, prefix_style.add_modifier(Modifier::BOLD)),
        Span::styled(status_text, status_style.add_modifier(Modifier::BOLD)),
    ];
    let (right_text, right_style) = if let Some(toast) = &view.toast {
        (toast.as_str(), Style::default().fg(Color::Yellow))
    } else {
        (text.slogan, Style::default().fg(palette.muted()))
    };
    let right_width = UnicodeWidthStr::width(right_text);
    if available >= left_width + right_width + 2 {
        first_line.push(Span::raw(" ".repeat(available - left_width - right_width)));
        first_line.push(Span::styled(right_text.to_string(), right_style));
    } else if available > left_width + 4 {
        let right_text = truncate_to_width(right_text, available - left_width - 2);
        let width = UnicodeWidthStr::width(right_text.as_str());
        first_line.push(Span::raw(" ".repeat(available - left_width - width)));
        first_line.push(Span::styled(right_text, right_style));
    }

    let lines = vec![Line::from(first_line), Line::from(summary)];
    let paragraph = Paragraph::new(lines)
        .block(titled_block(text.app_title))
        .wrap(Wrap { trim: true });
    frame.render_widget(paragraph, area);
}

fn header_summary(
    prefix: &str,
    current: &str,
    middle: &str,
    network_suffix: &str,
    api_suffix: &str,
    available: usize,
) -> String {
    let prefix_width = UnicodeWidthStr::width(prefix);
    let full_tail = format!("{middle}{network_suffix}{api_suffix}");
    let fixed = prefix_width + UnicodeWidthStr::width(full_tail.as_str());
    if fixed <= available {
        return format!(
            "{prefix}{}{full_tail}",
            truncate_to_width(current, available - fixed)
        );
    }
    let tail = format!("{network_suffix}{api_suffix}");
    let fixed = prefix_width + UnicodeWidthStr::width(tail.as_str());
    if fixed <= available {
        return format!(
            "{prefix}{}{tail}",
            truncate_to_width(current, available - fixed)
        );
    }
    let fixed = prefix_width + UnicodeWidthStr::width(network_suffix);
    if fixed <= available {
        return format!(
            "{prefix}{}{network_suffix}",
            truncate_to_width(current, available - fixed)
        );
    }
    truncate_to_width(&format!("{prefix}{current}"), available)
}

fn render_tabs(frame: &mut Frame, view: &View, area: ratatui::layout::Rect) {
    let titles: Vec<&str> = MAIN_PAGES
        .iter()
        .map(|page| page.title(view.text()))
        .collect();
    let tabs_area = Rect {
        x: area.x + 1,
        width: area.width.saturating_sub(1),
        ..area
    };
    let titles_width: usize = titles
        .iter()
        .map(|title| UnicodeWidthStr::width(*title))
        .sum();
    let available = usize::from(tabs_area.width);
    let expanded = titles_width + titles.len() * 2 + titles.len().saturating_sub(1);
    let tab_lines: Vec<Line<'static>>;
    let compact: bool;
    if expanded <= available {
        tab_lines = titles.iter().map(|title| Line::from(*title)).collect();
        compact = false;
    } else {
        compact = true;
        let compact_width = titles_width + titles.len().saturating_sub(1);
        if compact_width <= available {
            tab_lines = titles.iter().map(|title| Line::from(*title)).collect();
        } else {
            let per_tab = available
                .saturating_sub(titles.len().saturating_sub(1))
                .checked_div(titles.len())
                .unwrap_or(0)
                .max(1);
            tab_lines = titles
                .iter()
                .map(|title| Line::from(truncate_to_width(title, per_tab)))
                .collect();
        }
    }
    let tabs = if compact {
        Tabs::new(tab_lines)
            .select(view.tab_page.main_index())
            .highlight_style(
                Style::default()
                    .fg(Color::Cyan)
                    .add_modifier(Modifier::BOLD),
            )
            .padding("", "")
            .divider(" ")
    } else {
        Tabs::new(tab_lines)
            .select(view.tab_page.main_index())
            .highlight_style(
                Style::default()
                    .fg(Color::Cyan)
                    .add_modifier(Modifier::BOLD),
            )
            .padding(" ", " ")
            .divider("|")
    };
    frame.render_widget(tabs, tabs_area);
}

fn render_page(
    frame: &mut Frame,
    view: &View,
    area: ratatui::layout::Rect,
    tick: u64,
    palette: Palette,
) {
    match view.page {
        Page::Dashboard => render_dashboard(frame, view, area),
        Page::Nodes => render_nodes(frame, view, area, tick),
        Page::Subscriptions => render_subscriptions(frame, view, area, tick),
        Page::Connections => render_connections(frame, view, area),
        Page::Logs => render_logs(frame, view, area, palette),
        Page::Settings => render_settings(frame, view, area, palette),
        Page::Help => render_help(frame, view, area),
    }
}

#[allow(clippy::too_many_arguments)]
fn render_table<const N: usize>(
    frame: &mut Frame,
    area: Rect,
    block: Block<'static>,
    header: Row<'static>,
    rows: Vec<Row<'static>>,
    columns: [Constraint; N],
    selected: usize,
    start: usize,
    end: usize,
) {
    let table = Table::new(rows, columns)
        .header(header)
        .block(block)
        .column_spacing(TABLE_COLUMN_SPACING)
        .row_highlight_style(selected_style())
        .highlight_symbol("▸ ");
    let mut state = TableState::default();
    if start < end {
        state.select(Some(selected - start));
    }
    frame.render_stateful_widget(table, area, &mut state);
}

const TABLE_COLUMN_SPACING: u16 = 2;

pub(super) fn selected_style() -> Style {
    Style::default().fg(Color::Black).bg(Color::Cyan)
}

fn visible_row_range(total: usize, selected: usize, height: u16) -> (usize, usize) {
    if total == 0 || height == 0 {
        return (0, 0);
    }
    let height = usize::from(height).min(total);
    let selected = selected.min(total - 1);
    let start = (selected + 1).saturating_sub(height).min(total - height);
    (start, start + height)
}

const MARQUEE_STEP_TICKS: u64 = 2;
const MARQUEE_PAUSE_TICKS: u64 = 8;

fn marquee_text(text: &str, width: usize, tick: u64) -> String {
    if width == 0 {
        return String::new();
    }
    let text_width = UnicodeWidthStr::width(text);
    if text_width <= width {
        return text.to_string();
    }
    marquee_slice(text, width, marquee_offset(tick, text_width - width))
}

fn marquee_offset(tick: u64, overflow: usize) -> usize {
    if overflow == 0 {
        return 0;
    }
    let travel = overflow as u64;
    let scroll = travel * MARQUEE_STEP_TICKS;
    let cycle = 2 * (MARQUEE_PAUSE_TICKS + scroll);
    let phase = tick % cycle;
    if phase < MARQUEE_PAUSE_TICKS {
        0
    } else if phase < MARQUEE_PAUSE_TICKS + scroll {
        ((phase - MARQUEE_PAUSE_TICKS) / MARQUEE_STEP_TICKS).min(travel) as usize
    } else if phase < 2 * MARQUEE_PAUSE_TICKS + scroll {
        overflow
    } else {
        let back = (phase - 2 * MARQUEE_PAUSE_TICKS - scroll) / MARQUEE_STEP_TICKS;
        overflow.saturating_sub(back as usize)
    }
}

fn marquee_slice(text: &str, width: usize, offset: usize) -> String {
    let mut out = String::new();
    let mut position = 0usize;
    let mut out_width = 0usize;
    for ch in text.chars() {
        let char_width = UnicodeWidthChar::width(ch).unwrap_or(0);
        let leading_combining = out_width == 0 && offset > 0 && char_width == 0;
        if position < offset || leading_combining {
            position += char_width;
            continue;
        }
        if out_width + char_width > width {
            break;
        }
        out.push(ch);
        position += char_width;
        out_width += char_width;
    }
    out
}

fn render_footer(
    frame: &mut Frame,
    view: &View,
    area: ratatui::layout::Rect,
    tick: u64,
    palette: Palette,
) {
    let text = view.text();
    let area = Rect {
        x: area.x.saturating_add(2),
        width: area.width.saturating_sub(4),
        ..area
    };
    let mut spans = if view.restart_in_progress {
        vec![Span::styled(
            format!("{} {}", spinner_frame(tick), text.msg_restarting),
            Style::default().fg(Color::Yellow),
        )]
    } else if view.restart_confirm {
        vec![Span::styled(
            text.msg_restart_confirm,
            Style::default().fg(Color::Yellow),
        )]
    } else if view.rollback_confirm {
        vec![Span::styled(
            text.msg_rollback_confirm,
            Style::default().fg(Color::Yellow),
        )]
    } else if view.setup.pending_install.is_some() {
        vec![Span::styled(
            text.setup_confirm_unverified,
            Style::default().fg(Color::Yellow),
        )]
    } else if view.subscription_delete {
        vec![Span::styled(
            text.msg_subscription_delete_confirm,
            Style::default().fg(Color::Yellow),
        )]
    } else if view.overlay.is_some() {
        Vec::new()
    } else {
        footer_hint_spans(text, palette)
    };
    if view.page == Page::Settings && view.config.allow_lan {
        let (message, color) = if view.lan_auth_configured() {
            (text.settings_lan_auth_short, Color::Yellow)
        } else {
            (text.settings_lan_warning_short, Color::Red)
        };
        let left_width: usize = spans
            .iter()
            .map(|span| UnicodeWidthStr::width(span.content.as_ref()))
            .sum();
        let right_width = UnicodeWidthStr::width(message);
        let total = area.width as usize;
        if left_width + right_width + 2 <= total {
            spans.push(Span::raw(" ".repeat(total - left_width - right_width)));
            spans.push(Span::styled(message, Style::default().fg(color)));
        } else if right_width + 2 <= total {
            let left_budget = total - right_width - 2;
            let used = truncate_spans(&mut spans, left_budget);
            spans.push(Span::raw(" ".repeat(total - used - right_width)));
            spans.push(Span::styled(message, Style::default().fg(color)));
        }
    }
    frame.render_widget(Paragraph::new(Line::from(spans)), area);
}

fn truncate_spans(spans: &mut Vec<Span<'static>>, max_width: usize) -> usize {
    let mut used = 0usize;
    let mut out = Vec::new();
    for span in spans.drain(..) {
        if used >= max_width {
            break;
        }
        let remaining = max_width - used;
        let text = span.content.into_owned();
        let width = UnicodeWidthStr::width(text.as_str());
        if width <= remaining {
            used += width;
            out.push(Span::styled(text, span.style));
        } else {
            let truncated = truncate_to_width(&text, remaining);
            used += UnicodeWidthStr::width(truncated.as_str());
            out.push(Span::styled(truncated, span.style));
        }
    }
    *spans = out;
    used
}

fn footer_hint_spans(text: &Text, palette: Palette) -> Vec<Span<'static>> {
    let mut spans = Vec::new();
    for (index, hint) in text.help_footer.iter().enumerate() {
        if index > 0 {
            spans.push(Span::raw("   "));
        }
        spans.push(Span::styled(hint.key, Style::default()));
        spans.push(Span::raw(" "));
        spans.push(Span::styled(
            hint.label,
            Style::default().fg(palette.muted()),
        ));
    }
    spans
}

fn truncate_to_width(text: &str, max: usize) -> String {
    if max == 0 {
        return String::new();
    }
    if UnicodeWidthStr::width(text) <= max {
        return text.to_string();
    }
    let limit = max.saturating_sub(1);
    let mut out = String::new();
    let mut width = 0;
    for ch in text.chars() {
        let char_width = UnicodeWidthChar::width(ch).unwrap_or(0);
        if width + char_width > limit {
            break;
        }
        out.push(ch);
        width += char_width;
    }
    if width < max {
        out.push('…');
    }
    out
}

mod connections;
mod dashboard;
mod format;
mod help;
mod logs;
mod nodes;
mod overlay;
mod settings;
mod setup;
mod subscriptions;

use connections::*;
use dashboard::*;
use format::*;
use help::*;
use logs::*;
use nodes::*;
use overlay::*;
use settings::*;
use subscriptions::*;

pub use dashboard::dashboard_max_scroll;
pub use help::help_max_scroll;
pub use logs::log_detail_max_scroll;

#[cfg(test)]
mod tests;
