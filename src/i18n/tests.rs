use super::*;

#[test]
fn default_is_chinese() {
    assert_eq!(Lang::default(), Lang::Zh);
    assert_eq!(Lang::default().text().dashboard_title, "总览");
}

#[test]
fn locale_names_map_to_supported_languages() {
    assert_eq!(Lang::from_locale("zh_CN.UTF-8"), Some(Lang::Zh));
    assert_eq!(Lang::from_locale("zh-TW"), Some(Lang::Zh));
    assert_eq!(Lang::from_locale("en_US.UTF-8"), Some(Lang::En));
    assert_eq!(Lang::from_locale("fa_IR"), Some(Lang::Fa));
    assert_eq!(Lang::from_locale("ru_RU.UTF-8@euro"), Some(Lang::Ru));
    assert_eq!(Lang::from_locale("ar_EG.utf8"), Some(Lang::Ar));
    assert_eq!(Lang::from_locale("es_ES"), Some(Lang::Es));
    assert_eq!(Lang::from_locale("de_DE.UTF-8"), None);
    assert_eq!(Lang::from_locale("C"), None);
    assert_eq!(Lang::from_locale(""), None);
}

#[test]
fn locale_detection_prefers_lc_all_and_falls_back_to_english() {
    assert_eq!(Lang::from_locale_vars([None, None, None]), Lang::En);
    assert_eq!(
        Lang::from_locale_vars([None, None, Some("de_DE.UTF-8".into())]),
        Lang::En
    );
    assert_eq!(
        Lang::from_locale_vars([Some(String::new()), None, Some("zh_CN.UTF-8".into())]),
        Lang::Zh
    );
    assert_eq!(
        Lang::from_locale_vars([None, Some("fa_IR.UTF-8".into()), Some("en_US.UTF-8".into())]),
        Lang::Fa
    );
    assert_eq!(
        Lang::from_locale_vars([
            Some("de_DE.UTF-8".into()),
            Some("ru_RU.UTF-8".into()),
            Some("zh_CN.UTF-8".into()),
        ]),
        Lang::En
    );
}

#[test]
fn every_language_has_distinct_native_label_and_text() {
    let mut labels = std::collections::HashSet::new();
    for lang in Lang::ALL {
        assert!(labels.insert(lang.label()), "{lang:?}");
        assert!(!lang.text().logs_title.is_empty(), "{lang:?}");
    }
    assert_eq!(labels.len(), Lang::ALL.len());
    assert_ne!(Lang::Zh.text().logs_title, Lang::En.text().logs_title);
}

#[test]
fn language_indices_match_all_order() {
    for (index, lang) in Lang::ALL.iter().enumerate() {
        assert_eq!(lang.index(), index);
    }
    assert_eq!(
        Lang::ALL.map(Lang::label),
        ["English", "中文", "Русский", "Español", "فارسی", "العربية"]
    );
}

#[test]
fn help_documents_the_log_source_cycle() {
    for lang in [Lang::Zh, Lang::En] {
        let needle = match lang {
            Lang::Zh => "切换来源",
            _ => "cycle source",
        };
        assert!(
            lang.text()
                .help_sections
                .iter()
                .any(|section| section.lines.iter().any(|line| line.contains(needle))),
            "{needle}"
        );
    }
}

#[test]
fn running_status_includes_uptime_with_language_punctuation() {
    assert_eq!(
        Lang::Zh.running_with_uptime("运行中", "01:02:03"),
        "运行中（01:02:03）"
    );
    assert_eq!(
        Lang::En.running_with_uptime("Running", "01:02:03"),
        "Running (01:02:03)"
    );
    assert_eq!(
        Lang::Ar.running_with_uptime("قيد التشغيل", "01:02:03"),
        "قيد التشغيل (01:02:03)"
    );
}

#[test]
fn every_text_field_is_non_empty() {
    for text in Lang::ALL.iter().map(|lang| lang.text()) {
        assert!(!text.app_title.is_empty());
        assert!(!text.language_hint.is_empty());
        assert!(!text.setup_install_hint.is_empty());
        assert!(!text.setup_current_version.is_empty());
        assert!(!text.setup_latest_version.is_empty());
        assert!(!text.setup_previous_version.is_empty());
        assert!(!text.setup_status.is_empty());
        assert!(!text.setup_downloading.is_empty());
        assert!(!text.setup_installing.is_empty());
        assert!(!text.setup_switching.is_empty());
        assert!(!text.setup_busy.is_empty());
        assert!(!text.setup_switch_failed.is_empty());
        assert!(!text.settings_binary_info.is_empty());
        assert!(!text.settings_binary_installed.is_empty());
        assert!(!text.settings_binary_upgrade.is_empty());
        assert!(!text.msg_singbox_missing.is_empty());
        assert!(!text.msg_node_switching.is_empty());
        assert!(!text.msg_binary_switched.is_empty());
        assert!(!text.msg_rollback_confirm.is_empty());
        assert!(!text.msg_rollback_unavailable.is_empty());
    }
}

#[test]
fn non_chinese_help_sections_have_no_chinese() {
    fn has_cjk(value: &str) -> bool {
        value
            .chars()
            .any(|c| matches!(c, '\u{4e00}'..='\u{9fff}' | '\u{f900}'..='\u{faff}'))
    }
    for lang in Lang::ALL {
        if lang == Lang::Zh {
            continue;
        }
        let text = lang.text();
        assert!(
            text.help_sections.iter().all(|section| {
                !has_cjk(section.title) && section.lines.iter().all(|line| !has_cjk(line))
            }),
            "{lang:?}"
        );
    }
}

#[test]
fn edit_form_hint_mentions_navigation_and_save() {
    for lang in Lang::ALL {
        let text = lang.text();
        assert!(text.edit_form_hint.contains("←/→"), "{lang:?}");
        assert!(text.edit_form_hint.contains("Enter"), "{lang:?}");
        assert!(text.settings_keywords_hint.contains("←/→"), "{lang:?}");
        assert!(text.settings_keywords_hint.contains("Enter"), "{lang:?}");
    }
}
