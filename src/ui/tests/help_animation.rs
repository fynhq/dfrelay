use super::*;

#[tokio::test]
async fn help_lists_global_and_page_sections() {
    let (mut app, _dir) = test_app(Lang::Zh).await;
    app.ui_state.page = Page::Help;
    let content = rendered(&app, 40);
    let compact: String = content.chars().filter(|c| !c.is_whitespace()).collect();
    assert!(compact.contains("全局"), "{compact}");
    assert!(compact.contains("节点"), "{compact}");
    assert!(compact.contains("订阅"), "{compact}");
    assert!(compact.contains("日志"), "{compact}");
    let help: String = help_content_lines(&app.view(), 100)
        .iter()
        .flat_map(|line| line.spans.iter())
        .map(|span| span.content.as_ref())
        .collect();
    assert!(help.contains("设置/sing-box"), "{help}");
    assert!(Lang::En
        .text()
        .help_sections
        .iter()
        .any(|section| section.title == "Settings/sing-box"));
}

#[tokio::test]
async fn help_max_scroll_follows_the_viewport() {
    let (mut app, _dir) = test_app(Lang::Zh).await;
    app.ui_state.page = Page::Help;
    let view = app.view();
    let small = help_max_scroll(&view, 80, 24);
    let large = help_max_scroll(&view, 80, 50);
    assert!(small > 0, "help content should overflow 80x24");
    assert!(large < small, "{large} should be less than {small}");
    assert_eq!(help_max_scroll(&view, 40, 10), 0);
}

#[test]
fn spinner_cycles_ten_frames_per_second() {
    assert_eq!(SPINNER_FRAMES.len(), 10);
    assert_eq!(spinner_frame(0), "⠋");
    assert_eq!(spinner_frame(9), "⠏");
    assert_eq!(spinner_frame(10), spinner_frame(0));
}

#[test]
fn download_bar_ping_pongs_across_the_track() {
    let width = PROGRESS_BAR_WIDTH;
    assert_eq!(progress_fill(0, width), (0, 4));
    assert_eq!(progress_fill(4, width), (4, 4));
    assert_eq!(progress_fill(8, width), (8, 4));
    assert_eq!(progress_fill(12, width), (4, 4));
    assert_eq!(progress_fill(16, width), (0, 4));
    let (offset, fill) = progress_fill(93, width);
    assert!(offset + fill <= width, "{offset}+{fill}");
}

#[tokio::test]
async fn animation_runs_only_while_motion_is_visible() {
    let (mut app, _dir) = test_app(Lang::En).await;
    app.ui_state.page = Page::Dashboard;
    assert!(!needs_animation(&app.view()));

    app.ui_state.page = Page::Nodes;
    assert!(needs_animation(&app.view()));
    app.ui_state.page = Page::Dashboard;

    app.set_restart_in_progress_for_test(true);
    assert!(needs_animation(&app.view()));
    app.set_restart_in_progress_for_test(false);

    app.proxy_runtime.status = ProxyStatus::Starting;
    assert!(needs_animation(&app.view()));
    assert_eq!(
        animation_period(&app.view()),
        Some(Duration::from_millis(100))
    );
    app.proxy_runtime.status = ProxyStatus::Running;
    assert!(!needs_animation(&app.view()));
    assert_eq!(animation_period(&app.view()), Some(STATUS_PULSE));
    app.proxy_runtime.status = ProxyStatus::Stopped;
    assert_eq!(animation_period(&app.view()), None);

    app.notify("saved");
    assert!(!needs_animation(&app.view()));
    app.ui_state.message = None;
    app.ui_state.message_at = None;

    app.ui_state.overlay = Some(Overlay::Setup { selected: 0 });
    app.binary_state.setup.downloading = true;
    assert!(needs_animation(&app.view()));
    assert_eq!(
        animation_period(&app.view()),
        Some(Duration::from_millis(100))
    );
    app.ui_state.overlay = None;
    assert!(!needs_animation(&app.view()));
}

#[test]
fn running_pulse_switches_every_800ms() {
    assert!(!status_pulse_green(Duration::ZERO));
    assert!(!status_pulse_green(Duration::from_millis(799)));
    assert!(status_pulse_green(Duration::from_millis(800)));
    assert!(!status_pulse_green(Duration::from_millis(1600)));
}

#[test]
fn pulse_redraws_stay_on_the_800ms_grid() {
    let start = Instant::now();
    assert_eq!(
        next_animation_deadline(STATUS_PULSE, start, start + Duration::from_millis(300)),
        start + Duration::from_millis(800)
    );
    assert_eq!(
        next_animation_deadline(STATUS_PULSE, start, start + Duration::from_millis(800)),
        start + Duration::from_millis(1600)
    );
    assert_eq!(
        next_animation_deadline(Duration::from_millis(100), start, start),
        start + Duration::from_millis(100)
    );
}
