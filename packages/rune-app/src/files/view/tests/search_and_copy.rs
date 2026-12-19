use super::*;
use base64::{Engine, engine::general_purpose::STANDARD};

fn press(rt: &mut Runtime<State>, key: Key, mods: Mods) {
    let ev = KeyEvent { key, mods };
    rt.key(ev.clone());
    rt.key_up(ev);
    rt.frame(0.02);
}

fn primary_mods() -> Mods {
    Mods {
        ctrl: !cfg!(target_os = "macos"),
        cmd: true,
        logo: cfg!(target_os = "macos"),
        ..Mods::default()
    }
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
        let mut source = String::from("# Alpha Title\n\nFirst alpha line\n");
        for i in 0..50 {
            source.push_str(&format!("filler line {i}\n"));
        }
        source.push_str("Second ALPHA line\n");
        open(&mut rt, &http, "README.md", &STANDARD.encode(&source)).await;

        // Markdown opens in rendered preview; Ctrl+F from rendered view switches to source and opens search bar.
        assert!(!rt.state.files.as_ref().unwrap().presentation.source);
        click(&mut rt, "file-rendered-scroll");
        press(&mut rt, Key::Command('f'), primary_mods());
        assert!(rt.state.files.as_ref().unwrap().presentation.source);
        assert!(rt.find("file-search-input").is_some());
        assert!(
            rt.find("file-search-count").is_none(),
            "empty query must omit the match-count status element"
        );

        // Type query and verify 3 case-insensitive matches ("1 / 3").
        rt.paste("alpha");
        rt.frame(0.02);
        let count_text = |rt: &Runtime<State>| {
            rt.elements()
                .into_iter()
                .find(|el| el.key.as_deref() == Some("file-search-count"))
                .and_then(|el| el.label.or(el.text))
                .unwrap_or_default()
        };
        assert_eq!(count_text(&rt), "1 / 3");
        let tree = rt.accessibility_json();
        let count_node =
            accessible(&tree, "file-search-count").expect("file-search-count accessible node");
        assert_eq!(count_node["role"].as_str(), Some("status"));
        let scroll_y = |rt: &Runtime<State>| {
            rt.state
                .files
                .as_ref()
                .unwrap()
                .document
                .source_viewport()
                .captured_scroll()[1]
        };
        let initial_y = scroll_y(&rt);

        // Clicking prev/next steps matches while preserving focus in the search input.
        click(&mut rt, "file-search-next");
        assert_eq!(count_text(&rt), "2 / 3");
        assert!(
            rt.elements()
                .iter()
                .any(|el| el.focused && el.path.contains("file-search-input")),
            "clicking file-search-next must keep focus in file-search-input"
        );
        click(&mut rt, "file-search-prev");
        assert_eq!(count_text(&rt), "1 / 3");
        assert!(
            rt.elements()
                .iter()
                .any(|el| el.focused && el.path.contains("file-search-input")),
            "clicking file-search-prev must keep focus in file-search-input"
        );

        // IME preedit suppresses Enter stepping and Escape dismissal.
        rt.ime(rune::Ime::Preedit("かな".into(), None, Vec::new()));
        rt.frame(0.02);
        press(&mut rt, Key::Enter, Mods::default());
        assert_eq!(count_text(&rt), "1 / 3");
        press(&mut rt, Key::Escape, Mods::default());
        assert!(rt.find("file-search-bar").is_some());
        rt.ime(rune::Ime::Preedit(String::new(), None, Vec::new()));
        rt.frame(0.02);

        // Enter advances forward and scrolls down to the far match on line 54.
        press(&mut rt, Key::Enter, Mods::default());
        assert_eq!(count_text(&rt), "2 / 3");
        press(&mut rt, Key::Enter, Mods::default());
        assert_eq!(count_text(&rt), "3 / 3");
        rt.frame(0.02);
        let far_y = scroll_y(&rt);
        assert!(
            far_y > initial_y + 100.0,
            "stepping to a distant match must scroll the source viewport (initial={initial_y}, far={far_y})"
        );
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

        // Clicking Clear empties the query, hides file-search-count, and returns focus to the input.
        click(&mut rt, "file-search-input-clear");
        assert!(
            rt.find("file-search-count").is_none(),
            "clearing the query must omit file-search-count"
        );
        assert!(
            rt.elements()
                .iter()
                .any(|el| el.focused && el.path.contains("file-search-input")),
            "clicking file-search-input-clear must return focus to file-search-input"
        );

        // Escape closes the search bar cleanly and returns focus to file-search-toggle.
        press(&mut rt, Key::Escape, Mods::default());
        assert!(rt.find("file-search-bar").is_none());
        assert!(!rt.state.files.as_ref().unwrap().presentation.search.open);
        assert!(
            rt.elements()
                .iter()
                .any(|el| el.focused && el.key.as_deref() == Some("file-search-toggle")),
            "Escape from file search must return focus to file-search-toggle"
        );

        // Ctrl+F / Cmd+F reopens the search bar directly via Key::Command('f').
        press(&mut rt, Key::Command('f'), primary_mods());
        assert!(rt.find("file-search-bar").is_some());
        assert!(rt.state.files.as_ref().unwrap().presentation.search.open);
    });
}

#[test]
fn reader_attachments_distinguish_the_same_path_in_two_checkouts() {
    crate::platform::block_on(async {
        let http = http::Http::new().await;
        let mut rt = shell_runtime(http.ui(Store::default(), "attach-checkouts"));
        rt.update(|s, tx| {
            s.draft = rune::TextEdit::new("");
            s.composer.picker.set_attachments_supported(true);
            let hooks = AttachHooks {
                draft_admissible: crate::workspace::attachment_draft_admissible,
                draft_changed: crate::workspace::draft_changed,
            };
            for directory in ["/private", "/review", "/review"] {
                attach_path_to_composer(s, directory, "lib.rs", false, hooks, tx);
            }
        });
        let s = &rt.state;
        let (prompt, _) = s
            .composer
            .draft
            .prepare(
                &s.draft,
                "msg_review",
                codenomad_client::prompt::Delivery::Queue,
            )
            .unwrap();
        let uris: Vec<_> = prompt.files.iter().map(|file| file.uri.as_str()).collect();
        assert_eq!(uris, ["file:///private/lib.rs", "file:///review/lib.rs"]);
        assert_eq!(s.draft.text, "@./lib.rs @./lib.rs @./lib.rs ");
    });
}

#[test]
fn attach_file_respects_attachment_capability_shell_mode_and_existing_draft() {
    crate::platform::block_on(async {
        let http = http::Http::new().await;
        let mut rt = shell_runtime(http.ui(Store::default(), "attach-composer"));
        let source = "pub fn run() {}\n";
        open(&mut rt, &http, "lib.rs", &STANDARD.encode(source)).await;

        // 1. With attachments_supported = false: inserts plain ./lib.rs without blocking send.
        rt.update(|s, _| {
            s.composer.picker.set_attachments_supported(false);
            s.draft = rune::TextEdit::new("Inspect");
            let end = s.draft.text.len();
            s.draft.set_selection(end, end);
        });
        rt.frame(0.02);
        click(&mut rt, "file-attach-composer");
        assert_eq!(rt.state.draft.text, "Inspect ./lib.rs ");
        assert!(
            rt.state.composer.draft.attachments.is_empty(),
            "must not add a file attachment when attachments_supported is false"
        );

        // 2. With attachments_supported = true in shell_mode: still inserts plain ./lib.rs.
        rt.update(|s, _| {
            s.composer.picker.set_attachments_supported(true);
            s.composer.shell_mode = true;
            s.draft = rune::TextEdit::new("cat");
            let end = s.draft.text.len();
            s.draft.set_selection(end, end);
        });
        rt.frame(0.02);
        click(&mut rt, "file-attach-composer");
        assert_eq!(rt.state.draft.text, "cat ./lib.rs ");
        assert!(rt.state.composer.draft.attachments.is_empty());

        // 3. With attachments_supported = true and normal mode: attaches Project and inserts @./lib.rs.
        rt.update(|s, _| {
            s.composer.shell_mode = false;
            s.draft = rune::TextEdit::new("Review");
            let end = s.draft.text.len();
            s.draft.set_selection(end, end);
        });
        rt.frame(0.02);
        click(&mut rt, "file-attach-composer");
        assert_eq!(rt.state.draft.text, "Review @./lib.rs ");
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
