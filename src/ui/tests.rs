#![allow(clippy::field_reassign_with_default)]
use super::setup::*;
use super::*;
use crate::app::{App, ConfirmAction};
use crate::config::{Config, Paths};
use crate::i18n::Lang;
use crate::logging::{LogLevel, LogTimestamp, Logger};
use crate::state::{
    settings_items, EditForm, KeywordField, KeywordForm, LineInput, Overlay, SettingsField,
    SettingsForm, SettingsItem, SubscriptionForm,
};
use ratatui::backend::TestBackend;
use ratatui::Terminal;
use tempfile::TempDir;

async fn test_app(lang: Lang) -> (App, TempDir) {
    let dir = TempDir::new().unwrap();
    let paths = Paths::discover(
        Some(dir.path().join("config.toml")),
        Some(dir.path().join("data")),
    )
    .unwrap();
    paths.ensure().unwrap();
    let mut config = Config::default();
    config.language = lang;
    let logger = Logger::new(&paths.logs_dir, LogLevel::Info, LogLevel::Info).unwrap();
    let mut app = App::new(config, paths, logger).await;
    app.ui_state.overlay = None;
    (app, dir)
}

fn rendered(app: &App, height: u16) -> String {
    rendered_with_width(app, 100, height)
}

fn rendered_with_width(app: &App, width: u16, height: u16) -> String {
    let backend = TestBackend::new(width, height);
    let mut terminal = Terminal::new(backend).unwrap();
    let view = app.view();
    terminal.draw(|frame| render(frame, &view)).unwrap();
    terminal
        .backend()
        .buffer()
        .content
        .iter()
        .map(|cell| cell.symbol())
        .collect()
}

fn rendered_rows(view: &View, width: u16, height: u16) -> Vec<Vec<String>> {
    let backend = TestBackend::new(width, height);
    let mut terminal = Terminal::new(backend).unwrap();
    terminal.draw(|frame| render(frame, view)).unwrap();
    terminal
        .backend()
        .buffer()
        .content
        .chunks(width as usize)
        .map(|row| row.iter().map(|cell| cell.symbol().to_string()).collect())
        .collect()
}

fn assert_minimal_overlay_contains(app: &App, needles: &[&str]) {
    let content = rendered_with_width(app, 60, 16);
    let compact: String = content
        .chars()
        .filter(|ch| {
            !ch.is_whitespace() && !matches!(ch, '│' | '┌' | '┐' | '└' | '┘' | '─' | '├' | '┤')
        })
        .collect();
    for needle in needles {
        let needle: String = needle.chars().filter(|ch| !ch.is_whitespace()).collect();
        assert!(compact.contains(&needle), "missing {needle:?} in {compact}");
    }
}

fn find_cell(row: &[&str], needle: &str) -> Option<usize> {
    let chars: Vec<String> = needle.chars().map(|c| c.to_string()).collect();
    (0..=row.len().saturating_sub(chars.len())).find(|&start| {
        chars
            .iter()
            .enumerate()
            .all(|(offset, ch)| row[start + offset] == ch.as_str())
    })
}

fn find_cell_text(row: &[String], needle: &str) -> Option<usize> {
    for start in 0..row.len() {
        let mut column = start;
        let mut matched = true;
        for ch in needle.chars() {
            let Some(symbol) = row.get(column) else {
                matched = false;
                break;
            };
            if symbol != &ch.to_string() {
                matched = false;
                break;
            }
            column += UnicodeWidthChar::width(ch).unwrap_or(1).max(1);
        }
        if matched {
            return Some(start);
        }
    }
    None
}

fn input_line_text(line: &Line<'static>) -> String {
    line.spans
        .iter()
        .map(|span| span.content.as_ref())
        .collect()
}

fn connection() -> crate::singbox::clash::ConnectionInfo {
    crate::singbox::clash::ConnectionInfo {
        id: "id1".to_string(),
        host: "example.com".to_string(),
        destination_ip: "203.0.113.5".to_string(),
        destination_port: "443".to_string(),
        network: "tcp".to_string(),
        upload: 1024,
        download: 2048,
        duration_secs: Some(3725),
    }
}

fn node(tag: &str, name: &str) -> crate::subscription::model::Node {
    crate::subscription::model::Node {
        tag: tag.to_string(),
        name: name.to_string(),
        source: "test".to_string(),
        protocol: "ss".to_string(),
        server: "example.com".to_string(),
        port: 443,
        outbound: crate::subscription::model::Outbound::from_value(&serde_json::json!({})),
    }
}

fn footer_text(view: &View, tick: u64) -> String {
    let backend = TestBackend::new(80, 24);
    let mut terminal = Terminal::new(backend).unwrap();
    terminal
        .draw(|frame| render_at(frame, view, tick, false, Palette::Dark))
        .unwrap();
    terminal
        .backend()
        .buffer()
        .content
        .iter()
        .skip(80 * 23)
        .map(|cell| cell.symbol())
        .collect()
}

fn header_dot_color(view: &View, status_green: bool) -> Color {
    let backend = TestBackend::new(100, 24);
    let mut terminal = Terminal::new(backend).unwrap();
    terminal
        .draw(|frame| render_at(frame, view, 0, status_green, Palette::Dark))
        .unwrap();
    terminal
        .backend()
        .buffer()
        .content
        .iter()
        .find(|cell| cell.symbol() == "◉")
        .expect("status dot")
        .fg
}

fn render(frame: &mut Frame, view: &View) {
    render_at(frame, view, 0, false, Palette::Dark);
}

mod connections_logs;
mod dashboard_header;
mod help_animation;
mod overlays;
mod settings_footer;
mod setup;
mod tables;
