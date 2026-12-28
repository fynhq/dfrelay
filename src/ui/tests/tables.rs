use super::*;

#[test]
fn node_columns_keep_fixed_widths_and_an_adaptive_name() {
    assert_eq!(NODE_SOURCE_WIDTH, 14);
    let widths = |columns: [Constraint; 5], total: u16| {
        Layout::horizontal(columns)
            .spacing(TABLE_COLUMN_SPACING)
            .split(Rect::new(0, 0, total, 1))
            .iter()
            .map(|column| column.width)
            .collect::<Vec<_>>()
    };
    let en = widths(node_columns(Lang::En.text()), 94);
    assert_eq!(en[1], NODE_SOURCE_WIDTH);
    assert_eq!(en[2], 11);
    assert_eq!(en[3], 4);
    assert_eq!(en[4], 8);
    let en_fixed = NODE_SOURCE_WIDTH + 11 + 4 + 8;
    assert_eq!(en[0], 94 - 4 * 2 - en_fixed);
    assert!(widths(node_columns(Lang::En.text()), 74)[0] < en[0]);

    let fa = widths(node_columns(Lang::Fa.text()), 94);
    assert_eq!(fa[3], 6);
    assert_eq!(fa[0] + 2, en[0]);
}

#[test]
fn subscription_value_widths_follow_the_table_layout() {
    assert_eq!(SUBSCRIPTION_NAME_WIDTH, 14);
    let (url, status) = subscription_value_widths(Rect::new(0, 0, 100, 20));
    assert_eq!(status, 15);
    assert_eq!(url, 49);
    let (narrow_url, narrow_status) = subscription_value_widths(Rect::new(0, 0, 80, 20));
    assert_eq!(narrow_url, 29);
    assert!(narrow_url < url, "{narrow_url}");
    assert_eq!(narrow_status, status);
}

#[tokio::test]
async fn tables_keep_two_spaces_between_columns_and_one_at_the_right_edge() {
    for lang in Lang::ALL {
        let (app, _dir) = test_app(lang).await;
        let text = lang.text();
        let mut view = app.view();

        view.page = Page::Nodes;
        view.nodes = vec![crate::view::NodeView {
            tag: "n1".to_string(),
            name: "node".to_string(),
            source: "source".to_string(),
            protocol: "shadowsocks".to_string(),
        }];
        let rows = rendered_rows(&view, 100, 30);
        let header = rows
            .iter()
            .find(|row| {
                find_cell_text(row, text.nodes_source).is_some()
                    && find_cell_text(row, text.nodes_protocol).is_some()
            })
            .expect("nodes header");
        let source = find_cell_text(header, text.nodes_source).expect("source header");
        let protocol = find_cell_text(header, text.nodes_protocol).expect("protocol header");
        let auto = find_cell_text(header, text.nodes_auto).expect("auto header");
        let latency = find_cell_text(header, text.nodes_latency).expect("latency header");
        assert_eq!(
            protocol,
            source + NODE_SOURCE_WIDTH as usize + 2,
            "{lang:?}"
        );
        assert_eq!(auto, protocol + 11 + 2, "{lang:?}");
        assert_eq!(
            latency,
            auto + UnicodeWidthStr::width(text.nodes_auto).max(4) + 2,
            "{lang:?}"
        );
        assert_eq!(latency + 8, 98, "{lang:?}");
        assert_eq!(header[98], " ", "{lang:?}");
        let content: String = rows.iter().flatten().map(String::as_str).collect();
        assert!(content.contains("shadowsocks"), "{lang:?}");

        view.page = Page::Subscriptions;
        view.subscriptions = vec![crate::view::SubscriptionView {
            name: "example".to_string(),
            url: "https://example.com/sub".to_string(),
            enabled: true,
            node_count: 8,
            unsupported_count: 0,
            last_updated: Some("2026-10-31 12:34:56".to_string()),
            userinfo: None,
            error: None,
            stale: false,
        }];
        let rows = rendered_rows(&view, 100, 30);
        let header = rows
            .iter()
            .find(|row| find_cell_text(row, text.subscriptions_updated).is_some())
            .expect("subscriptions header");
        let name = find_cell_text(header, text.subscriptions_name).expect("name header");
        let url = find_cell_text(header, text.subscriptions_url).expect("url header");
        let nodes = find_cell_text(header, text.subscriptions_nodes).expect("nodes header");
        let updated = find_cell_text(header, text.subscriptions_updated).expect("updated header");
        assert_eq!(url, name + SUBSCRIPTION_NAME_WIDTH as usize + 2, "{lang:?}");
        let (url_width, _) = subscription_value_widths(Rect::new(0, 0, 100, 30));
        assert_eq!(nodes, url + url_width + 2, "{lang:?}");
        assert_eq!(updated, nodes + 10 + 2, "{lang:?}");
        assert_eq!(updated + 15, 98, "{lang:?}");
        assert_eq!(header[98], " ", "{lang:?}");
        let content: String = rows.iter().flatten().map(String::as_str).collect();
        assert!(content.contains("10-31 12:34:56"), "{lang:?}");

        view.page = Page::Connections;
        view.metrics.connections = vec![connection()];
        view.metrics.total_connections = 1;
        let rows = rendered_rows(&view, 100, 30);
        let header = rows
            .iter()
            .find(|row| {
                find_cell_text(row, text.connections_dest).is_some()
                    && find_cell_text(row, text.connections_traffic).is_some()
            })
            .expect("connections header");
        let dest = find_cell_text(header, text.connections_dest).expect("destination header");
        let network = find_cell_text(header, text.connections_network).expect("network header");
        let traffic = find_cell_text(header, text.connections_traffic).expect("traffic header");
        let duration = find_cell_text(header, text.connections_duration).expect("duration header");
        let columns = Layout::horizontal(CONNECTION_COLUMNS)
            .spacing(TABLE_COLUMN_SPACING)
            .split(Rect::new(0, 0, 94, 1));
        let dest_width = columns[0].width as usize;
        assert_eq!(network, dest + dest_width + 2, "{lang:?}");
        assert_eq!(traffic, network + 7 + 2, "{lang:?}");
        assert_eq!(duration, traffic + 21 + 2, "{lang:?}");
        assert_eq!(duration + 9, 98, "{lang:?}");
        assert_eq!(header[98], " ", "{lang:?}");
        let content: String = rows.iter().flatten().map(String::as_str).collect();
        assert!(content.contains("↓ 2.0 K ↑ 1.0 K"), "{lang:?}");
        assert!(content.contains("1:02:05"), "{lang:?}");
    }
}

#[tokio::test]
async fn list_headers_fit_at_sixty_columns_in_every_language() {
    for lang in Lang::ALL {
        let (app, _dir) = test_app(lang).await;
        let text = lang.text();
        let mut view = app.view();

        view.page = Page::Nodes;
        view.nodes = vec![crate::view::NodeView {
            tag: "n1".to_string(),
            name: "node".to_string(),
            source: "source".to_string(),
            protocol: "ss".to_string(),
        }];
        let rows = rendered_rows(&view, 60, 24);
        assert!(
            rows.iter().any(|row| {
                find_cell_text(row, text.nodes_source).is_some()
                    && find_cell_text(row, text.nodes_protocol).is_some()
                    && find_cell_text(row, text.nodes_auto).is_some()
                    && find_cell_text(row, text.nodes_latency).is_some()
            }),
            "{lang:?}: nodes header"
        );

        view.page = Page::Subscriptions;
        view.subscriptions = vec![crate::view::SubscriptionView {
            name: "example".to_string(),
            url: "https://example.com/sub".to_string(),
            enabled: true,
            node_count: 8,
            unsupported_count: 0,
            last_updated: Some("2026-10-31 12:34:56".to_string()),
            userinfo: None,
            error: None,
            stale: false,
        }];
        let rows = rendered_rows(&view, 60, 24);
        assert!(
            rows.iter().any(|row| {
                find_cell_text(row, text.subscriptions_name).is_some()
                    && find_cell_text(row, text.subscriptions_url).is_some()
                    && find_cell_text(row, text.subscriptions_nodes).is_some()
                    && find_cell_text(row, text.subscriptions_updated).is_some()
            }),
            "{lang:?}: subscriptions header"
        );

        view.page = Page::Connections;
        view.metrics.connections = vec![connection()];
        view.metrics.total_connections = 1;
        let rows = rendered_rows(&view, 60, 24);
        assert!(
            rows.iter().any(|row| {
                find_cell_text(row, text.connections_dest).is_some()
                    && find_cell_text(row, text.connections_network).is_some()
                    && find_cell_text(row, text.connections_traffic).is_some()
                    && find_cell_text(row, text.connections_duration).is_some()
            }),
            "{lang:?}: connections header"
        );
    }
}

#[test]
fn subscription_times_drop_the_year_for_display() {
    assert_eq!(
        display_subscription_time("2026-10-31 12:34:56"),
        "10-31 12:34:56"
    );
    assert_eq!(display_subscription_time("yesterday"), "yesterday");
}

#[tokio::test]
async fn subscriptions_title_shows_pending_apply_diff() {
    let (app, _dir) = test_app(Lang::Zh).await;
    let mut view = app.view();
    view.page = Page::Subscriptions;
    view.subscription_apply_pending = Some(crate::view::SubscriptionApplyView {
        added: 4,
        removed: 1,
        auto_changed: true,
    });
    let content: String = rendered_rows(&view, 100, 20)
        .iter()
        .flatten()
        .map(String::as_str)
        .collect();
    let compact: String = content.chars().filter(|ch| !ch.is_whitespace()).collect();
    assert!(compact.contains("待应用"), "{compact}");
    assert!(compact.contains("+4"), "{compact}");
    assert!(compact.contains("-1"), "{compact}");
}

fn subscription_view(
    name: &str,
    userinfo: Option<crate::subscription::SubscriptionUserinfo>,
) -> crate::view::SubscriptionView {
    crate::view::SubscriptionView {
        name: name.to_string(),
        url: format!("https://example.com/{name}"),
        enabled: true,
        node_count: 8,
        unsupported_count: 0,
        last_updated: Some("2026-12-28 10:00:00".to_string()),
        userinfo,
        error: None,
        stale: false,
    }
}

fn gib(value: u64) -> u64 {
    value * 1024 * 1024 * 1024
}

fn sample_userinfo() -> crate::subscription::SubscriptionUserinfo {
    crate::subscription::SubscriptionUserinfo {
        upload: Some(gib(1)),
        download: Some(gib(2)),
        total: Some(gib(10)),
        expire: Some(1_893_499_200),
    }
}

fn bottom_border_row(view: &View, width: u16, height: u16) -> String {
    rendered_rows(view, width, height)
        .into_iter()
        .rev()
        .map(|row| row.join(""))
        .find(|row| row.starts_with('└'))
        .expect("bottom border row")
}

#[tokio::test]
async fn subscriptions_show_selected_traffic_on_the_bottom_border() {
    let (app, _dir) = test_app(Lang::En).await;
    let mut view = app.view();
    view.page = Page::Subscriptions;
    view.subscriptions = vec![
        subscription_view("first", Some(sample_userinfo())),
        subscription_view("second", None),
    ];
    view.selected = 0;
    let border = bottom_border_row(&view, 100, 30);
    assert!(
        border.contains("Traffic 3.0 G / 10.0 G · Left 7.0 G · Expires 2030-01-01"),
        "{border}"
    );
    assert!(border.ends_with('┘'), "{border}");

    view.selected = 1;
    let border = bottom_border_row(&view, 100, 30);
    assert!(!border.contains("Traffic"), "{border}");
    assert!(!border.contains("2030-01-01"), "{border}");

    view.subscriptions[1].userinfo = Some(sample_userinfo());
    let border = bottom_border_row(&view, 100, 30);
    assert!(border.contains("Left 7.0 G"), "{border}");
}

#[test]
fn subscription_traffic_title_handles_missing_and_expired_fields() {
    let en = Lang::En.text();
    let now = 1_893_499_201;
    assert_eq!(
        subscription_traffic_title(en, sample_userinfo(), 100, now).unwrap(),
        "Traffic 3.0 G / 10.0 G · Left 7.0 G · Expired 2030-01-01"
    );

    let used_only = crate::subscription::SubscriptionUserinfo {
        upload: Some(gib(1)),
        download: Some(gib(1)),
        total: Some(0),
        expire: Some(0),
    };
    assert_eq!(
        subscription_traffic_title(en, used_only, 100, now).unwrap(),
        "Used 2.0 G"
    );

    let over_quota = crate::subscription::SubscriptionUserinfo {
        upload: Some(gib(4)),
        download: Some(gib(3)),
        total: Some(gib(5)),
        expire: None,
    };
    assert_eq!(
        subscription_traffic_title(en, over_quota, 100, now).unwrap(),
        "Traffic 7.0 G / 5.0 G · Left 0 B"
    );

    let empty = crate::subscription::SubscriptionUserinfo {
        upload: None,
        download: None,
        total: Some(0),
        expire: Some(0),
    };
    assert_eq!(subscription_traffic_title(en, empty, 100, now), None);

    let broken_expire = crate::subscription::SubscriptionUserinfo {
        total: Some(gib(10)),
        expire: Some(u64::MAX),
        ..Default::default()
    };
    assert_eq!(
        subscription_traffic_title(en, broken_expire, 100, now).unwrap(),
        "Traffic 0 B / 10.0 G · Left 10.0 G"
    );
}

#[test]
fn subscription_traffic_title_degrades_for_narrow_widths() {
    for lang in Lang::ALL {
        let text = lang.text();
        let now = 1_893_499_200;
        let full = subscription_traffic_title(text, sample_userinfo(), 56, now)
            .unwrap_or_else(|| panic!("{lang:?}: full title missing"));
        assert!(
            UnicodeWidthStr::width(full.as_str()) <= 56,
            "{lang:?}: {full}"
        );
        let compact = subscription_traffic_title(text, sample_userinfo(), 40, now)
            .unwrap_or_else(|| panic!("{lang:?}: compact title missing"));
        assert!(
            UnicodeWidthStr::width(compact.as_str()) <= 40,
            "{lang:?}: {compact}"
        );
        assert!(compact.contains("7.0 G"), "{lang:?}: {compact}");
        assert_eq!(
            subscription_traffic_title(text, sample_userinfo(), 8, now),
            None
        );
    }
}

#[tokio::test]
async fn subscriptions_fit_traffic_on_small_terminals_in_every_language() {
    for lang in Lang::ALL {
        let (app, _dir) = test_app(lang).await;
        let mut view = app.view();
        view.page = Page::Subscriptions;
        view.subscriptions = vec![subscription_view("example", Some(sample_userinfo()))];
        view.selected = 0;
        let rows = rendered_rows(&view, 60, 16);
        let border = rows
            .iter()
            .rev()
            .map(|row| row.join(""))
            .find(|row| row.starts_with('└'))
            .unwrap_or_else(|| panic!("{lang:?}: bottom border row"));
        assert!(border.contains("7.0 G"), "{lang:?}: {border}");
        assert!(border.ends_with('┘'), "{lang:?}: {border}");
    }
}

#[tokio::test]
async fn subscriptions_scroll_long_name_url_and_status_text() {
    let (app, _dir) = test_app(Lang::En).await;
    let mut view = app.view();
    view.page = Page::Subscriptions;
    let name = format!("subscription-{}", "n".repeat(20));
    let url = format!("https://example.com/{}", "0123456789".repeat(8));
    let status = format!("10-31 12:34:56 {}", "x".repeat(30));
    view.subscriptions = vec![crate::view::SubscriptionView {
        name: name.clone(),
        url: url.clone(),
        enabled: true,
        node_count: 8,
        unsupported_count: 0,
        last_updated: Some(status.clone()),
        userinfo: None,
        error: None,
        stale: false,
    }];
    let (url_width, status_width) = subscription_value_widths(Rect::new(0, 0, 100, 30));
    let name_width = SUBSCRIPTION_NAME_WIDTH as usize;
    let first_name = marquee_text(&name, name_width, 0);
    let first_url = marquee_text(&url, url_width, 0);
    let first_status = marquee_text(&status, status_width, 0);
    let tick = MARQUEE_PAUSE_TICKS + MARQUEE_STEP_TICKS * 4;
    let moved_name = marquee_text(&name, name_width, tick);
    let moved_url = marquee_text(&url, url_width, tick);
    let moved_status = marquee_text(&status, status_width, tick);
    assert_ne!(first_name, moved_name);
    assert_ne!(first_url, moved_url);
    assert_ne!(first_status, moved_status);

    let rendered = |tick| {
        let backend = TestBackend::new(100, 30);
        let mut terminal = Terminal::new(backend).unwrap();
        let view = view.clone();
        terminal
            .draw(|frame| render_at(frame, &view, tick, false, Palette::Dark))
            .unwrap();
        terminal
            .backend()
            .buffer()
            .content
            .iter()
            .map(|cell| cell.symbol())
            .collect::<String>()
    };
    assert!(rendered(0).contains(&first_name), "{first_name}");
    assert!(rendered(0).contains(&first_url), "{first_url}");
    assert!(rendered(0).contains(&first_status), "{first_status}");
    assert!(rendered(tick).contains(&moved_name), "{moved_name}");
    assert!(rendered(tick).contains(&moved_url), "{moved_url}");
    assert!(rendered(tick).contains(&moved_status), "{moved_status}");
}

#[tokio::test]
async fn nodes_scroll_long_source_names_inside_the_column() {
    let (app, _dir) = test_app(Lang::En).await;
    let mut view = app.view();
    view.page = Page::Nodes;
    let source = format!("source-{}", "s".repeat(24));
    view.nodes = vec![crate::view::NodeView {
        tag: "n1".to_string(),
        name: "node".to_string(),
        source: source.clone(),
        protocol: "ss".to_string(),
    }];
    let width = NODE_SOURCE_WIDTH as usize;
    let first = marquee_text(&source, width, 0);
    let tick = MARQUEE_PAUSE_TICKS + MARQUEE_STEP_TICKS * 4;
    let moved = marquee_text(&source, width, tick);
    assert_ne!(first, moved);

    let rendered = |tick| {
        let backend = TestBackend::new(100, 30);
        let mut terminal = Terminal::new(backend).unwrap();
        let view = view.clone();
        terminal
            .draw(|frame| render_at(frame, &view, tick, false, Palette::Dark))
            .unwrap();
        terminal
            .backend()
            .buffer()
            .content
            .iter()
            .map(|cell| cell.symbol())
            .collect::<String>()
    };
    assert!(rendered(0).contains(&first), "{first}");
    assert!(rendered(tick).contains(&moved), "{moved}");
}

#[test]
fn marquee_scrolls_truncated_text_back_and_forth() {
    let text = "abcdefghijklmnopqrstuvwxyz";
    assert_eq!(marquee_text(text, 10, 0), "abcdefghij");
    assert_eq!(marquee_text(text, text.len(), 0), text);
    let forward = MARQUEE_PAUSE_TICKS + MARQUEE_STEP_TICKS * 2;
    assert_eq!(marquee_text(text, 10, forward), "cdefghijkl");
    let at_end = MARQUEE_PAUSE_TICKS + (text.len() - 10) as u64 * MARQUEE_STEP_TICKS;
    assert_eq!(marquee_text(text, 10, at_end), "qrstuvwxyz");
    let back = 2 * MARQUEE_PAUSE_TICKS
        + (text.len() - 10) as u64 * MARQUEE_STEP_TICKS
        + MARQUEE_STEP_TICKS;
    assert_eq!(marquee_text(text, 10, back), "pqrstuvwxy");
}

#[test]
fn marquee_respects_display_width_for_wide_characters() {
    let text = "订阅链接https://example.com/very-long-path";
    let rendered = marquee_text(text, 12, MARQUEE_PAUSE_TICKS);
    assert!(UnicodeWidthStr::width(rendered.as_str()) <= 12);
    assert!(!rendered.is_empty());
}

#[test]
fn marquee_slice_stops_at_unfittable_wide_characters() {
    assert_eq!(marquee_slice("A中B", 3, 0), "A中");
    assert_eq!(marquee_slice("A中B", 2, 0), "A");
}

#[tokio::test]
async fn english_subscriptions_use_the_full_label() {
    let (mut app, _dir) = test_app(Lang::En).await;
    app.ui_state.page = Page::Subscriptions;
    let content: String = rendered(&app, 30)
        .chars()
        .filter(|c| !c.is_whitespace())
        .collect();
    assert!(content.contains("Subscriptions"), "{content}");
    assert_eq!(app.text().subscriptions_title, "Subscriptions");
}

#[test]
fn visible_row_range_follows_the_selection() {
    assert_eq!(visible_row_range(250, 249, 27), (223, 250));
    assert_eq!(visible_row_range(250, 0, 27), (0, 27));
    assert_eq!(visible_row_range(2, 1, 27), (0, 2));
    assert_eq!(visible_row_range(0, 0, 27), (0, 0));
    assert_eq!(visible_row_range(10, 0, 0), (0, 0));
    assert_eq!(visible_row_range(10, 99, 4), (6, 10));
}

#[tokio::test]
async fn nodes_beyond_the_old_render_cap_remain_selectable() {
    let (mut app, _dir) = test_app(Lang::En).await;
    app.ui_state.page = Page::Nodes;
    app.metrics_state.nodes = (0..250)
        .map(|index| crate::subscription::model::Node {
            tag: format!("n-{index:04}"),
            name: format!("node-{index:03}"),
            source: "test".to_string(),
            protocol: "ss".to_string(),
            server: "example.com".to_string(),
            port: 443,
            outbound: crate::subscription::model::Outbound::from_value(&serde_json::json!({})),
        })
        .collect();
    app.ui_state.selected = 249;
    let content = rendered(&app, 30);
    assert!(content.contains("node-249"), "{content}");
}

#[tokio::test]
async fn nodes_show_latency_for_every_node() {
    let (mut app, _dir) = test_app(Lang::Zh).await;
    app.ui_state.page = Page::Nodes;
    app.metrics_state.nodes = vec![node("n1", "香港 01"), node("n2", "日本 02")];
    app.metrics_state.node_delays.insert("n1".to_string(), 68);
    app.metrics_state.node_delays.insert("n2".to_string(), 120);
    let content: String = rendered(&app, 30)
        .chars()
        .filter(|ch| !ch.is_whitespace())
        .collect();
    assert!(content.contains("68ms"), "{content}");
    assert!(content.contains("120ms"), "{content}");

    app.metrics_state.node_delays.clear();
    app.metrics_state.delay_testing.insert("n1".to_string());
    let content: String = rendered(&app, 30)
        .chars()
        .filter(|ch| !ch.is_whitespace())
        .collect();
    assert!(content.contains('…'), "{content}");
}

#[tokio::test]
async fn nodes_mark_a_single_active_node() {
    let (mut app, _dir) = test_app(Lang::En).await;
    app.ui_state.page = Page::Nodes;
    app.metrics_state.nodes = vec![node("n1", "hk-01"), node("n2", "jp-02")];

    app.metrics_state.metrics.selection.selected = Some("n1".to_string());
    app.metrics_state.metrics.selection.auto_now = Some("n2".to_string());
    app.selection_state.preferred_node = Some("n1".to_string());
    let rows = rendered_rows(&app.view(), 100, 30);
    let marks: Vec<String> = rows
        .iter()
        .map(|row| row.concat())
        .filter(|row| row.contains('◉') && row.contains("test"))
        .collect();
    assert_eq!(marks.len(), 1, "{marks:?}");
    assert!(marks[0].contains("hk-01"), "{marks:?}");

    app.metrics_state.metrics.selection.selected = Some("auto".to_string());
    app.selection_state.preferred_node = None;
    let rows = rendered_rows(&app.view(), 100, 30);
    let marks: Vec<String> = rows
        .iter()
        .map(|row| row.concat())
        .filter(|row| row.contains('◉') && row.contains("test"))
        .collect();
    assert_eq!(marks.len(), 1, "{marks:?}");
    assert!(marks[0].contains("jp-02"), "{marks:?}");

    app.metrics_state.metrics = crate::singbox::clash::MetricsSnapshot::default();
    app.selection_state.preferred_node = Some("n2".to_string());
    let rows = rendered_rows(&app.view(), 100, 30);
    let marks: Vec<String> = rows
        .iter()
        .map(|row| row.concat())
        .filter(|row| row.contains('◉') && row.contains("test"))
        .collect();
    assert_eq!(marks.len(), 1, "{marks:?}");
    assert!(marks[0].contains("jp-02"), "{marks:?}");
}

#[tokio::test]
async fn nodes_dot_keeps_one_cell_and_one_blank_before_the_name() {
    let (mut app, _dir) = test_app(Lang::En).await;
    app.ui_state.page = Page::Nodes;
    app.metrics_state.nodes = vec![node("n1", "hk-01")];
    app.metrics_state.metrics.selection.selected = Some("n1".to_string());
    let rows = rendered_rows(&app.view(), 100, 30);
    let row = rows
        .iter()
        .find(|row| {
            let line = row.concat();
            line.contains("hk-01") && line.contains("test")
        })
        .expect("node row");
    let dot = row.iter().position(|cell| cell == "◉").expect("dot");
    assert_eq!(row[dot + 1], " ", "one blank cell after the dot");
    assert_eq!(row[dot + 2], "h", "name starts right after the gap");
    let header = rows
        .iter()
        .find(|row| row.concat().contains("Source"))
        .expect("header row");
    let label = header
        .iter()
        .position(|cell| cell == "N")
        .expect("name label");
    assert_eq!(label, dot + 2, "header label aligns with names");
}

#[tokio::test]
async fn nodes_active_row_uses_the_tab_accent_without_bold() {
    let (mut app, _dir) = test_app(Lang::En).await;
    app.ui_state.page = Page::Nodes;
    app.metrics_state.nodes = vec![
        node("n1", "hk-01"),
        node("n2", "jp-02"),
        node("n3", "sg-03"),
    ];
    app.metrics_state.metrics.selection.selected = Some("n1".to_string());
    app.ui_state.selected = 2;

    let backend = TestBackend::new(100, 30);
    let mut terminal = Terminal::new(backend).unwrap();
    let view = app.view();
    terminal.draw(|frame| render(frame, &view)).unwrap();
    let cells = terminal.backend().buffer().content.clone();
    let rows: Vec<&[ratatui::buffer::Cell]> = cells.chunks(100).collect();

    let active = rows
        .iter()
        .find(|row| {
            row.iter().any(|cell| cell.symbol() == "◉")
                && row
                    .iter()
                    .map(|cell| cell.symbol())
                    .collect::<String>()
                    .contains("hk-01")
        })
        .expect("active node row");
    let dot = active
        .iter()
        .position(|cell| cell.symbol() == "◉")
        .expect("active dot");
    for cell in active[dot..].iter().take_while(|cell| cell.symbol() != "│") {
        if cell.symbol() != " " {
            assert_eq!(cell.fg, Color::Cyan, "{cell:?}");
            assert!(!cell.modifier.contains(Modifier::BOLD), "{cell:?}");
        }
    }

    let inactive = rows
        .iter()
        .find(|row| {
            row.iter()
                .map(|cell| cell.symbol())
                .collect::<String>()
                .contains("jp-02")
        })
        .expect("inactive node row");
    let name = inactive
        .iter()
        .position(|cell| cell.symbol() == "j")
        .expect("inactive name");
    assert_ne!(inactive[name].fg, Color::Cyan);
}

#[tokio::test]
async fn subscriptions_keep_timestamp_when_some_nodes_are_unsupported() {
    let (app, _dir) = test_app(Lang::En).await;
    let mut view = app.view();
    view.page = Page::Subscriptions;
    view.subscriptions = vec![crate::view::SubscriptionView {
        name: "example".to_string(),
        url: "https://example.com/sub".to_string(),
        enabled: true,
        node_count: 8,
        unsupported_count: 2,
        last_updated: Some("2026-10-31 12:34:56".to_string()),
        userinfo: None,
        error: None,
        stale: false,
    }];
    let content: String = rendered_rows(&view, 100, 30)
        .iter()
        .flatten()
        .map(String::as_str)
        .collect();
    assert!(content.contains("10-31 12:34:56"), "{content}");
    assert!(content.contains("8 (+2)"), "{content}");
    assert!(!content.contains("unsupported"), "{content}");

    view.subscriptions[0].error = Some("HTTP 500".to_string());
    let content: String = rendered_rows(&view, 100, 30)
        .iter()
        .flatten()
        .map(String::as_str)
        .collect();
    assert!(
        content.contains("HTTP500") || content.contains("HTTP 500"),
        "{content}"
    );
}
