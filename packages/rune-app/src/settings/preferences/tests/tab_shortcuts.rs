use super::{fixture, request, wait_until};
use serde_json::{Value, json};

#[cfg(not(mobile))]
#[test]
fn audit_prefs_command_palette_and_folder_picker_warn_about_shared_home_key() {
    let mut prefs = super::Preferences::default();
    prefs.fixture_shortcuts(json!({
        "open-command-palette": [{"key":"F8"}],
        "browse-folder": [{"key":"F8"}]
    }));
    let rows = crate::settings::shortcuts::catalog::rows(&prefs, "");
    let row = |id: &str| rows.iter().find(|row| row.id == id).unwrap();
    let palette = row("open-command-palette");
    let browse = row("browse-folder");
    for (action, other) in [(palette, browse), (browse, palette)] {
        assert!(
            action
                .conflicts
                .iter()
                .any(|(_, names)| names.contains(&other.label)),
            "{} is also active on Home",
            other.id
        );
    }
}

#[test]
fn reset_all_clears_the_map_without_writing_other_settings() {
    crate::platform::block_on(async {
        let (listener, mut prefs) = fixture().await;
        prefs.fixture_shortcuts(json!({"file-save": [], "session-search": [{"key":"f8"}]}));
        prefs.reset_shortcuts();
        prefs.stage_shortcut("file-save", json!([{"key":"f9"}]));
        assert!(prefs.shortcuts_pending());
        prefs.poll();
        let write = request(&listener).await;
        assert_eq!(write.body, json!({"settings":{"hotkeyOverrides":null}}));
        write.reply(200, json!({"settings":{"locale":"fr"}})).await;
        wait_until(|| prefs.poll()).await;
        assert!(!prefs.shortcuts_pending());
        assert!(prefs.shortcut("file-save").is_none());
        assert!(prefs.shortcut("session-search").is_none());
        assert_eq!(prefs.locale(), Some("fr"));
    });
}

#[test]
fn tab_shortcuts_save_independently_and_keep_the_file_binding() {
    crate::platform::block_on(async {
        let (listener, mut prefs) = fixture().await;
        let save = json!([{"key":"f8"}]);
        let binding = json!([{"key":"f9","mod":true}]);
        prefs.fixture_shortcuts(json!({"file-save":save,"close-instance":[]}));
        prefs.stage_shortcut("new-instance", binding.clone());
        prefs.stage_shortcut("close-instance", Value::Null);
        assert!(prefs.shortcut("new-instance").is_none());
        assert_eq!(prefs.shortcut("close-instance"), Some(&[][..]));
        prefs.poll();
        let write = request(&listener).await;
        assert_eq!(
            write.body,
            json!({"settings":{"hotkeyOverrides":{"new-instance":binding,"close-instance":null}}})
        );
        write
            .reply(
                200,
                json!({"settings":{"hotkeyOverrides":{"new-instance":binding,"file-save":save}}}),
            )
            .await;
        wait_until(|| prefs.poll()).await;
        assert_eq!(
            prefs.shortcut("new-instance"),
            binding.as_array().map(Vec::as_slice)
        );
        assert_eq!(
            prefs.shortcut("file-save"),
            save.as_array().map(Vec::as_slice)
        );
        assert!(prefs.shortcut("close-instance").is_none());
    });
}
