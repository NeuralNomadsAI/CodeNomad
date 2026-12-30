use super::{Editor, default_file_index};
use crate::settings::{Preferences, opencode::remote::Target};
use codenomad_client::settings::config_files as api;
use rune::TextEdit;

fn file(id: &str, language: &str, exists: Option<bool>) -> api::File {
    let ext = if language == "jsonc" { "jsonc" } else { "json" };
    api::File {
        id: id.into(),
        label: id.into(),
        path: format!("/home/user/.config/opencode/opencode.{ext}"),
        language: language.into(),
        exists,
    }
}

fn pair(json_exists: Option<bool>, jsonc_exists: Option<bool>) -> Vec<api::File> {
    vec![
        file("opencode-global-config", "json", json_exists),
        file("opencode-global-config-jsonc", "jsonc", jsonc_exists),
    ]
}

#[test]
fn default_file_index_follows_existence_precedence_and_remembered_choice() {
    assert_eq!(default_file_index(&[], None), None);
    // Single existing file wins even without a remembered choice.
    assert_eq!(
        default_file_index(&pair(Some(false), Some(true)), None),
        Some(1)
    );
    assert_eq!(
        default_file_index(&pair(Some(true), Some(false)), None),
        Some(0)
    );
    // OpenCode precedence: JSONC wins when both exist or neither exists yet.
    assert_eq!(
        default_file_index(&pair(Some(true), Some(true)), None),
        Some(1)
    );
    assert_eq!(
        default_file_index(&pair(Some(false), Some(false)), None),
        Some(1)
    );
    // Older servers omitting `exists` stay compatible with index 0.
    assert_eq!(default_file_index(&pair(None, None), None), Some(0));

    // Remembered choice wins while present or while neither exists yet.
    assert_eq!(
        default_file_index(
            &pair(Some(true), Some(true)),
            Some("opencode-global-config")
        ),
        Some(0)
    );
    assert_eq!(
        default_file_index(
            &pair(Some(false), Some(false)),
            Some("opencode-global-config")
        ),
        Some(0)
    );
    // If the remembered file was removed while the other exists, open the surviving file.
    assert_eq!(
        default_file_index(
            &pair(Some(false), Some(true)),
            Some("opencode-global-config")
        ),
        Some(1)
    );
    assert_eq!(
        default_file_index(
            &pair(Some(true), Some(false)),
            Some("opencode-global-config-jsonc")
        ),
        Some(0)
    );
}

#[test]
fn editor_remembers_confirmed_home_selection_only() {
    let mut prefs = Preferences::default();
    prefs.fixture_state(serde_json::json!({}));
    let files = pair(Some(true), Some(true));
    let mut editor = Editor {
        files: Some(pair(Some(true), Some(true))),
        active: Some(1),
        original: Some("{}\n".into()),
        draft: TextEdit::new("{}\n"),
        ..Editor::default()
    };

    // Reloading the active file does not overwrite the remembered choice.
    editor.choose_with_prefs(1, &mut prefs);
    assert_eq!(prefs.last_config_file_id(), None);

    // Clean switch to a different file saves the choice immediately.
    editor.choose_with_prefs(0, &mut prefs);
    assert_eq!(editor.goal, Some(0));
    assert_eq!(
        prefs.last_config_file_id().as_deref(),
        Some("opencode-global-config")
    );
    assert_eq!(editor.default_index(&files, &prefs), Some(0));

    // Dirty switch asks first without changing the remembered choice yet.
    editor.goal = None;
    editor.active = Some(0);
    editor.draft = TextEdit::new("{\"dirty\":true}\n");
    editor.choose_with_prefs(1, &mut prefs);
    assert_eq!(editor.confirm, Some(1));
    assert_eq!(
        prefs.last_config_file_id().as_deref(),
        Some("opencode-global-config")
    );

    // Accepting the discard records the newly selected file.
    editor.confirm = None;
    editor.remember_selection(1, &mut prefs);
    assert_eq!(
        prefs.last_config_file_id().as_deref(),
        Some("opencode-global-config-jsonc")
    );

    // Remote server selections ignore and never mutate the home server's remembered choice.
    editor.files = Some(pair(Some(true), Some(true)));
    editor.active = Some(1);
    editor.draft = TextEdit::new("{}\n");
    assert!(editor.server.select(Target::Remote("srv-1".into())));
    assert_eq!(
        editor.default_index(&pair(Some(true), Some(true)), &prefs),
        Some(1)
    );
    editor.choose_with_prefs(0, &mut prefs);
    assert_eq!(
        prefs.last_config_file_id().as_deref(),
        Some("opencode-global-config-jsonc")
    );
}
