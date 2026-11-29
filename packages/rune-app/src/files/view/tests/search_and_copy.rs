use super::*;
use base64::{Engine, engine::general_purpose::STANDARD};

fn press(rt: &mut Runtime<State>, key: Key, mods: Mods) {
    let ev = KeyEvent { key, mods };
    rt.key(ev.clone());
    rt.key_up(ev);
    rt.frame(0.02);
}

#[test]
fn copy_content_copies_full_text_and_resets_feedback_after_timeout() {
    crate::platform::block_on(async {
        let http = http::Http::new().await;
        let mut rt = runtime(http.ui(Store::default(), "copy-content"));
        let clipboard = rune::clipboard::memory();
        rt.use_clipboard(&clipboard);
        let source = "fn main() {\n    println!(\"hello\");\n}\n";
        open(&mut rt, &http, "main.rs", &STANDARD.encode(source)).await;

        let tree = rt.accessibility_json();
        let copy_before = accessible(&tree, "file-copy-content").expect("file-copy-content button");
        assert_eq!(copy_before["name"].as_str(), Some("Copy"));

        click(&mut rt, "file-copy-content");
        assert_eq!(
            clipboard.text().as_deref().map(String::as_str),
            Some(source)
        );
        let tree = rt.accessibility_json();
        let copy_after =
            accessible(&tree, "file-copy-content").expect("file-copy-content copied state");
        assert_eq!(copy_after["name"].as_str(), Some("Copied!"));

        // Advancing the file poll clock past the 2s feedback window reverts the label.
        rt.update(|s, tx| {
            let now = s.files.as_ref().unwrap().clock() + 2.5;
            crate::files::poll(s, now, tx);
        });
        rt.frame(0.02);
        let tree = rt.accessibility_json();
        let copy_reverted =
            accessible(&tree, "file-copy-content").expect("file-copy-content reverted");
        assert_eq!(copy_reverted["name"].as_str(), Some("Copy"));
    });
}

#[test]
fn file_search_ctrl_f_steps_matches_and_closes_on_escape() {
    crate::platform::block_on(async {
        let http = http::Http::new().await;
        let mut rt = runtime(http.ui(Store::default(), "file-search"));
        let source = "# Alpha Title\n\nFirst alpha line\nSecond ALPHA line\n";
        open(&mut rt, &http, "README.md", &STANDARD.encode(source)).await;

        // Markdown opens in rendered preview; Ctrl+F switches to source and opens search bar.
        assert!(!rt.state.files.as_ref().unwrap().presentation.source);
        click(&mut rt, "file-search-toggle");
        assert!(rt.state.files.as_ref().unwrap().presentation.source);
        assert!(rt.find("file-search-input").is_some());

        // Type query and verify 3 case-insensitive matches ("1 / 3").
        rt.paste("alpha");
        rt.frame(0.02);
        let count_text = |rt: &Runtime<State>| {
            rt.elements()
                .into_iter()
                .find(|el| el.key.as_deref() == Some("file-search-count"))
                .and_then(|el| el.text)
                .unwrap_or_default()
        };
        assert_eq!(count_text(&rt), "1 / 3");

        // Enter advances forward, Shift+Enter steps backward with wrap-around.
        press(&mut rt, Key::Enter, Mods::default());
        assert_eq!(count_text(&rt), "2 / 3");
        press(&mut rt, Key::Enter, Mods::default());
        assert_eq!(count_text(&rt), "3 / 3");
        press(&mut rt, Key::Enter, Mods::default());
        assert_eq!(count_text(&rt), "1 / 3");
        press(
            &mut rt,
            Key::Enter,
            Mods {
                shift: true,
                ..Mods::default()
            },
        );
        assert_eq!(count_text(&rt), "3 / 3");

        // Escape closes the search bar cleanly.
        press(&mut rt, Key::Escape, Mods::default());
        assert!(rt.find("file-search-bar").is_none());
        assert!(!rt.state.files.as_ref().unwrap().presentation.search.open);

        // Ctrl+F / Cmd+F reopens the search bar directly via Key::Command('f').
        press(
            &mut rt,
            Key::Command('f'),
            Mods {
                ctrl: true,
                cmd: true,
                ..Mods::default()
            },
        );
        assert!(rt.find("file-search-bar").is_some());
        assert!(rt.state.files.as_ref().unwrap().presentation.search.open);
    });
}

#[test]
fn attach_file_inserts_project_reference_into_composer_draft() {
    crate::platform::block_on(async {
        let http = http::Http::new().await;
        let mut rt = shell_runtime(http.ui(Store::default(), "attach-composer"));
        let source = "pub fn run() {}\n";
        open(&mut rt, &http, "lib.rs", &STANDARD.encode(source)).await;

        click(&mut rt, "file-attach-composer");
        assert!(
            rt.state.draft.text.contains("@./lib.rs "),
            "expected @./lib.rs in draft, got {:?}",
            rt.state.draft.text
        );
        assert!(
            rt.state
                .composer
                .draft
                .attachments
                .iter()
                .any(|item| matches!(
                    item,
                    crate::composer::draft::Attachment::Project { path, .. }
                        | crate::composer::draft::Attachment::Path(path)
                        if path == "./lib.rs"
                )),
            "expected attachment for ./lib.rs in composer draft"
        );
    });
}
