use super::*;

#[tokio::test]
async fn start_stop_reports_busy_state() {
    let (mut app, _dir) = test_app().await;
    app.proxy_runtime.status = ProxyStatus::Starting;
    app.handle_key(key(KeyCode::Char('s')));
    assert_eq!(
        app.ui_state.message.as_deref(),
        Some(app.text().msg_proxy_busy)
    );
}

#[tokio::test]
async fn restart_requires_two_presses_and_can_be_cancelled() {
    let (mut app, _dir) = test_app().await;
    app.proxy_runtime.status = ProxyStatus::Running;
    app.handle_key(key(KeyCode::Char('R')));
    assert_eq!(app.ui_state.confirm, ConfirmAction::Restart);
    assert!(app.view().restart_confirm);
    app.handle_key(key(KeyCode::Esc));
    assert_eq!(app.ui_state.confirm, ConfirmAction::None);

    app.proxy_runtime.status = ProxyStatus::Stopped;
    app.handle_key(key(KeyCode::Char('R')));
    assert_eq!(app.ui_state.confirm, ConfirmAction::None);
    assert_eq!(
        app.ui_state.message.as_deref(),
        Some(app.text().msg_proxy_not_running)
    );
}

#[tokio::test]
async fn language_key_opens_picker_and_enter_saves_selection() {
    let (mut app, _dir) = test_app().await;
    app.handle_key(key(KeyCode::Char('L')));
    assert!(matches!(
        app.ui_state.overlay,
        Some(Overlay::LanguagePicker { selected: 1 })
    ));
    app.handle_key(key(KeyCode::Char('j')));
    app.handle_key(key(KeyCode::Enter));
    assert_eq!(app.config.language, Lang::Ru);
    assert!(app.ui_state.overlay.is_none());

    app.handle_key(key(KeyCode::Char('L')));
    app.handle_key(key(KeyCode::Esc));
    assert!(app.ui_state.overlay.is_none());
    assert_eq!(app.config.language, Lang::Ru);
}

#[tokio::test]
async fn config_save_failure_keeps_the_in_memory_config() {
    let (mut app, _dir) = test_app().await;
    let _ = std::fs::remove_file(&app.paths.config_file);
    std::fs::create_dir(&app.paths.config_file).unwrap();
    let language = app.config.language;
    app.ui_state.overlay = Some(Overlay::LanguagePicker { selected: 0 });
    app.apply_language_selection();
    assert_eq!(app.config.language, language);
    assert!(app.ui_state.last_error.is_some());
}

#[tokio::test]
async fn lan_access_defaults_off_and_toggle_warns() {
    let (mut app, _dir) = test_app().await;
    assert!(!app.config.allow_lan);
    assert!(app.listen_addresses().starts_with("127.0.0.1"));

    app.toggle_allow_lan();
    assert!(app.config.allow_lan);
    assert!(app.listen_addresses().starts_with("0.0.0.0"));
    assert!(app
        .ui_state
        .message
        .as_deref()
        .unwrap_or_default()
        .contains(app.text().settings_lan_warning));

    app.toggle_allow_lan();
    assert!(!app.config.allow_lan);
}

#[tokio::test]
async fn settings_jk_selects_and_enter_toggles_or_edits() {
    let (mut app, _dir) = test_app().await;
    app.ui_state.page = Page::Settings;
    app.ui_state.selected = setting_index(&app, SettingsItem::Language);
    let language = app.config.language;
    app.handle_key(key(KeyCode::Enter));
    assert!(matches!(
        app.ui_state.overlay,
        Some(Overlay::LanguagePicker { .. })
    ));
    app.handle_key(key(KeyCode::Char('j')));
    app.handle_key(key(KeyCode::Enter));
    assert_eq!(app.config.language.index(), language.index() + 1);

    app.ui_state.selected = setting_index(&app, SettingsItem::AllowLan);
    app.handle_key(key(KeyCode::Enter));
    assert!(app.config.allow_lan);

    app.handle_key(key(KeyCode::Char('j')));
    assert_eq!(
        app.ui_state.selected,
        setting_index(&app, SettingsItem::LanAuth)
    );
    app.handle_key(key(KeyCode::Char('k')));
    assert_eq!(
        app.ui_state.selected,
        setting_index(&app, SettingsItem::AllowLan)
    );

    app.ui_state.selected = setting_index(&app, SettingsItem::KeywordsExclude);
    app.handle_key(key(KeyCode::Enter));
    assert_eq!(
        app.keyword_form().map(|form| form.field),
        Some(KeywordField::Exclude)
    );
}

#[tokio::test]
async fn test_url_is_read_only_and_copyable() {
    let (mut app, _dir) = test_app().await;
    let mut rx = attach_client(&mut app, 1, true).await;
    app.ui_state.page = Page::Settings;
    app.ui_state.selected = setting_index(&app, SettingsItem::TestUrl);
    let expected = app.config.test_url.clone();
    app.handle_key(key(KeyCode::Enter));
    assert!(app.settings_form().is_none());
    assert_eq!(
        app.ui_state.message.as_deref(),
        Some(app.text().settings_copied)
    );
    let mut copied = None;
    while let Ok(message) = rx.try_recv() {
        if let ServerMsg::Copy { text } = message {
            copied = Some(text);
        }
    }
    assert_eq!(copied.as_deref(), Some(expected.as_str()));
}

#[tokio::test]
async fn settings_read_only_item_copies_its_value() {
    let (mut app, _dir) = test_app().await;
    let mut rx = attach_client(&mut app, 1, true).await;
    app.ui_state.page = Page::Settings;
    app.ui_state.selected = setting_index(&app, SettingsItem::ConfigPath);
    let expected = app.paths.config_file.display().to_string();
    app.handle_key(key(KeyCode::Enter));
    assert!(app.settings_form().is_none());
    assert_eq!(
        app.ui_state.message.as_deref(),
        Some(app.text().settings_copied)
    );
    let mut copied = None;
    while let Ok(message) = rx.try_recv() {
        if let ServerMsg::Copy { text } = message {
            copied = Some(text);
        }
    }
    assert_eq!(copied.as_deref(), Some(expected.as_str()));
}

#[tokio::test]
async fn port_and_dns_are_read_only_and_copyable() {
    let (mut app, _dir) = test_app().await;
    let mut rx = attach_client(&mut app, 1, true).await;
    app.ui_state.page = Page::Settings;
    for (item, expected) in [
        (SettingsItem::Port, "12000".to_string()),
        (SettingsItem::DnsServers, "1.1.1.1, 8.8.8.8".to_string()),
    ] {
        app.ui_state.selected = setting_index(&app, item);
        app.handle_key(key(KeyCode::Enter));
        assert!(app.settings_form().is_none());
        let mut copied = None;
        while let Ok(message) = rx.try_recv() {
            if let ServerMsg::Copy { text } = message {
                copied = Some(text);
            }
        }
        assert_eq!(copied, Some(expected));
    }
}

#[tokio::test]
async fn lan_auth_is_one_setting_and_persists_both_fields() {
    let (mut app, _dir) = test_app().await;
    app.ui_state.page = Page::Settings;
    let base = settings_items(false).len();
    assert_eq!(settings_items(true).len(), base + 1);
    assert!(!settings_items(false).contains(&SettingsItem::LanAuth));

    app.toggle_allow_lan();
    assert!(app.config.allow_lan);
    assert!(settings_items(true).contains(&SettingsItem::LanAuth));

    app.ui_state.selected = setting_index(&app, SettingsItem::LanAuth);
    app.handle_key(key(KeyCode::Enter));
    let form = app.settings_form().expect("LAN auth form");
    assert_eq!(form.active, SettingsField::LanUsername);
    assert!(form.username.value.is_empty());
    assert!(form.password.value.is_empty());
    assert_eq!(form.title(app.text()), app.text().settings_lan_auth_title);

    if let Some(form) = app.settings_form_mut() {
        form.username = LineInput::new("alice");
    }
    app.handle_key(key(KeyCode::Tab));
    assert_eq!(
        app.settings_form().unwrap().active,
        SettingsField::LanPassword
    );
    if let Some(form) = app.settings_form_mut() {
        form.password = LineInput::new("s3cret");
    }
    app.handle_key(key(KeyCode::Enter));
    assert_eq!(app.config.lan_username, "alice");
    assert_eq!(app.config.lan_password, "s3cret");
    assert_eq!(app.config.lan_auth(), Some(("alice", "s3cret")));

    let (loaded, warnings) = Config::load_or_default(&app.paths.config_file, Lang::Zh);
    assert!(warnings.is_empty(), "{warnings:?}");
    assert_eq!(loaded.lan_auth(), Some(("alice", "s3cret")));

    let view = app.view();
    assert!(view.lan_password_set);
    assert!(view.lan_auth_configured());
    let encoded = serde_json::to_string(&view).unwrap();
    assert!(!encoded.contains("s3cret"));
    assert!(!encoded.contains("\"lan_password\":"));
}

#[tokio::test]
async fn lan_auth_form_keeps_password_visible_and_ignores_ctrl_r() {
    let (mut app, _dir) = test_app().await;
    app.ui_state.page = Page::Settings;
    app.config.allow_lan = true;
    app.config.lan_username = "alice".into();
    app.config.lan_password = "s3cret".into();
    app.ui_state.selected = setting_index(&app, SettingsItem::LanAuth);
    app.handle_key(key(KeyCode::Enter));
    let form = app.settings_form().expect("LAN auth form");
    assert_eq!(form.username.value, "alice");
    assert_eq!(form.password.value, "s3cret");
    app.handle_key(KeyEvent::new(KeyCode::Char('r'), KeyModifiers::CONTROL));
    assert_eq!(app.settings_form().unwrap().password.value, "s3cret");
    assert_eq!(
        app.settings_form().unwrap().active,
        SettingsField::LanUsername
    );
}

#[tokio::test]
async fn singbox_log_level_is_read_only_on_setup() {
    let (mut app, _dir) = test_app().await;
    app.ui_state.overlay = Some(Overlay::Setup { selected: 0 });
    let before = app.config.singbox_log_level;
    app.handle_key(key(KeyCode::Char('v')));
    assert_eq!(app.config.singbox_log_level, before);
    let (loaded, _) = Config::load_or_default(&app.paths.config_file, Lang::Zh);
    assert_eq!(loaded.singbox_log_level, before);
}

#[tokio::test]
async fn subscription_form_validates_and_saves_disabled_entry() {
    let (mut app, _dir) = test_app().await;
    app.ui_state.page = Page::Subscriptions;
    app.ui_state.overlay = Some(Overlay::Edit(EditForm::Subscription(
        SubscriptionForm::new(),
    )));
    if let Some(form) = app.subscription_form_mut() {
        form.url = LineInput::new("ftp://example.com/sub");
    }
    app.save_subscription_form();
    assert!(app.config.subscriptions.is_empty());
    assert!(app
        .subscription_form()
        .and_then(|form| form.error.as_ref())
        .is_some());

    if let Some(form) = app.subscription_form_mut() {
        form.url = LineInput::new("https://example.com/sub");
        form.enabled = false;
    }
    app.save_subscription_form();
    assert!(app.subscription_form().is_none());
    assert_eq!(app.config.subscriptions.len(), 1);
    assert!(!app.config.subscriptions[0].enabled);
    assert_eq!(app.subscription_state.subscriptions.len(), 1);
    assert!(app.config.subscriptions[0].name.contains("example.com"));

    let id = app.config.subscriptions[0].id.clone();
    app.delete_subscription(&id);
    assert!(app.config.subscriptions.is_empty());
    assert!(app.subscription_state.subscriptions.is_empty());
}

#[tokio::test]
async fn subscription_form_clears_its_error_when_the_user_edits() {
    let (mut app, _dir) = test_app().await;
    app.ui_state.page = Page::Subscriptions;
    app.ui_state.overlay = Some(Overlay::Edit(EditForm::Subscription(
        SubscriptionForm::new(),
    )));
    if let Some(form) = app.subscription_form_mut() {
        form.url = LineInput::new("ftp://example.com/sub");
    }
    app.save_subscription_form();
    assert!(app.subscription_form().unwrap().error.is_some());

    app.handle_key(key(KeyCode::Char('x')));
    assert!(app.subscription_form().unwrap().error.is_none());
}

#[tokio::test]
async fn subscription_delete_confirmation_is_persistent_and_cancellable() {
    let (mut app, _dir) = test_app().await;
    let config = SubscriptionConfig {
        id: "s-1".to_string(),
        name: "test".to_string(),
        url: "https://example.com/sub".to_string(),
        enabled: false,
    };
    app.config.subscriptions.push(config.clone());
    app.subscription_state
        .subscriptions
        .push(empty_runtime(config));
    app.ui_state.page = Page::Subscriptions;
    app.ui_state.selected = 0;

    app.handle_key(key(KeyCode::Char('d')));
    assert!(matches!(
        app.ui_state.confirm,
        ConfirmAction::DeleteSubscription(_)
    ));
    assert!(app.view().subscription_delete);
    assert!(
        app.ui_state.message.is_none(),
        "confirmations must not use the toast"
    );

    app.ui_state.message = Some("expired toast".to_string());
    app.ui_state.message_at = Some(Instant::now() - TOAST_TTL - Duration::from_secs(1));
    app.on_tick().await;
    assert!(
        matches!(app.ui_state.confirm, ConfirmAction::DeleteSubscription(_)),
        "toast expiry must not cancel the confirmation"
    );

    app.handle_key(key(KeyCode::Char('j')));
    assert_eq!(app.ui_state.confirm, ConfirmAction::None);

    app.handle_key(key(KeyCode::Char('d')));
    app.handle_key(key(KeyCode::Esc));
    assert_eq!(app.ui_state.confirm, ConfirmAction::None);
    assert_eq!(app.config.subscriptions.len(), 1);

    app.handle_key(key(KeyCode::Char('d')));
    assert!(matches!(
        app.ui_state.confirm,
        ConfirmAction::DeleteSubscription(_)
    ));
    app.handle_key(key(KeyCode::Char('d')));
    assert!(app.config.subscriptions.is_empty());
}

#[tokio::test]
async fn keyword_form_saves_each_field_separately() {
    let (mut app, _dir) = test_app().await;
    app.metrics_state.nodes = vec![node("香港 01"), node("日本 02")];
    app.config.keywords_exclude = vec!["过期".to_string()];
    let mut form = KeywordForm::from_config(&app.config, KeywordField::Include);
    form.value = LineInput::new("香港, HK");
    app.ui_state.overlay = Some(Overlay::Edit(EditForm::Keyword(form)));

    app.save_keyword_form();

    assert_eq!(app.config.keywords_include, vec!["香港", "HK"]);
    assert_eq!(app.config.keywords_exclude, vec!["过期"]);
    assert!(app.keyword_form().is_none());
    let message = app.ui_state.message.as_deref().unwrap_or_default();
    assert!(message.contains("1/2"), "{message}");

    let mut form = KeywordForm::from_config(&app.config, KeywordField::Exclude);
    form.value = LineInput::new("过期, 剩余");
    app.ui_state.overlay = Some(Overlay::Edit(EditForm::Keyword(form)));
    app.save_keyword_form();
    assert_eq!(app.config.keywords_include, vec!["香港", "HK"]);
    assert_eq!(app.config.keywords_exclude, vec!["过期", "剩余"]);
}

#[test]
fn line_input_moves_cursor_and_edits_at_position() {
    let mut input = LineInput::new("abcd");
    assert_eq!(input.cursor, 4);
    input.left();
    input.left();
    assert_eq!(input.cursor, 2);
    input.insert('X');
    assert_eq!(input.value, "abXcd");
    assert_eq!(input.cursor, 3);
    input.backspace();
    assert_eq!(input.value, "abcd");
    assert_eq!(input.cursor, 2);
    input.delete();
    assert_eq!(input.value, "abd");
    input.home();
    input.delete();
    assert_eq!(input.value, "bd");
    assert_eq!(input.cursor, 0);
    input.end();
    input.insert('尾');
    assert_eq!(input.value, "bd尾");
    assert_eq!(input.cursor, 3);
    input.left();
    input.insert('中');
    assert_eq!(input.value, "bd中尾");
}

#[tokio::test]
async fn pasted_text_is_inserted_into_the_active_form_and_sanitized() {
    let (mut app, _dir) = test_app().await;
    let _rx = attach_client(&mut app, 1, true).await;
    app.ui_state.overlay = Some(Overlay::Edit(EditForm::Subscription(
        SubscriptionForm::new(),
    )));
    if let Some(form) = app.subscription_form_mut() {
        form.focus = 1;
    }

    app.handle_event(AppEvent::Paste(
        "https://example.com/sub?id=1\n\u{202e}extra".to_string(),
    ))
    .await;

    let url = &app
        .subscription_form()
        .expect("subscription form")
        .url
        .value;
    assert_eq!(url, "https://example.com/sub?id=1 extra");
}

#[tokio::test]
async fn detached_viewer_input_is_ignored() {
    let (mut app, _dir) = test_app().await;
    let _rx = attach_client(&mut app, 1, true).await;
    app.handle_event(AppEvent::Key(key(KeyCode::Char('L'))))
        .await;
    assert!(matches!(
        app.ui_state.overlay,
        Some(Overlay::LanguagePicker { .. })
    ));
    app.close_overlay();
    app.detach_clients();
    assert!(!app.has_viewer());

    app.handle_event(AppEvent::Key(key(KeyCode::Char('L'))))
        .await;
    assert!(app.ui_state.overlay.is_none());

    app.ui_state.overlay = Some(Overlay::Edit(EditForm::Subscription(
        SubscriptionForm::new(),
    )));
    app.handle_event(AppEvent::Paste("https://example.com/sub".to_string()))
        .await;
    let form = app.subscription_form().expect("subscription form");
    assert!(form.url.value.is_empty());
}
